"""computer.safety.started names where a line will act, so the overlay can fly
there. It goes out once the gate decided, and carries the point only for a
line the gate allows unasked (S14a): a line that asks shows no point before
the person answered, so the model cannot choose where the question appears.
Feedback only: a line the user declines never reaches the client."""

import asyncio
import json

from brain_host import as_brain_host
from test_server import ack, client, send

from freefall.providers.fake import FakeProvider


def planner(monkeypatch, *lines):
    as_brain_host(monkeypatch, "macos")

    class Planner(FakeProvider):
        async def stream(self, *a, **kw):
            for line in lines:
                yield line + "\n"

    monkeypatch.setattr("freefall.server.session.get_provider", lambda *_: Planner())


async def run_task(mode="dry-run", approve=True, stop_when=None):
    """Every event of one typed task: commands acknowledged, confirmations
    answered with `approve`, until the task ends (or, after a declined
    confirmation, half a second later, then Stop)."""
    seen = []
    async with client(mode, platform="macos") as (ws, s):
        await send(ws, "input.text.append", text="do the task")
        declined_at = None
        loop = asyncio.get_running_loop()
        async with asyncio.timeout(5):
            while declined_at is None or loop.time() < declined_at + 0.5:
                try:
                    raw = await asyncio.wait_for(ws.recv(), 0.1)
                except TimeoutError:
                    continue
                e = json.loads(raw)
                seen.append(e)
                d = e["data"]
                if e["type"] == "computer.commands":
                    for c in d["cmds"]:
                        await ack(ws, c)
                elif e["type"] == "confirm.request":
                    await send(ws, "confirm.reply", confirm_id=d["confirm_id"], approved=approve)
                    if not approve and declined_at is None:
                        declined_at = loop.time()
                elif (e["type"] == "task.updated" and d.get("state") in ("done", "stopped")) or (
                    stop_when and stop_when(e)
                ):
                    break
        await s.stop()
        return seen, list(s.acted)


def test_started_carries_the_target_of_an_allowed_line_before_the_command(monkeypatch):
    planner(monkeypatch, "click 4 6", 'done "ok"')
    seen, acted = asyncio.run(run_task())
    kinds = [e["type"] for e in seen]
    started = seen[kinds.index("computer.safety.started")]["data"]
    assert started["target"] == dict(x=4, y=6, display=7) and started["frame_seq"] == 17
    first = next(e["data"]["cmds"][0] for e in seen if e["type"] == "computer.commands")
    assert first["cmd_id"] == started["cmd_id"] and first["target"] == started["target"]
    assert kinds.index("computer.safety.started") < kinds.index("computer.commands")
    assert [a[2] for a in acted] == ["click 4 6"]


def test_lines_without_a_point_send_no_target(monkeypatch):
    planner(monkeypatch, 'say "hello"', 'done "ok"')
    seen, _ = asyncio.run(run_task())
    started = [e["data"] for e in seen if e["type"] == "computer.safety.started"]
    assert started and all("target" not in d and "frame_seq" not in d for d in started)


def test_a_line_that_asks_shows_no_target_and_never_reaches_the_client_when_declined(monkeypatch):
    from freefall.safety.gate import SafetyGate, Verdict

    async def risky(self, cmd, frame=None, context="", under="", targets=(), held=(), app=None, recent=()):
        return Verdict("confirm", "risk 0.90 >= 0.6", 0.9)

    from freefall.server import dispatch

    monkeypatch.setattr(SafetyGate, "assess", risky)
    # This planner stands in for a real model: Background asks before a
    # risky click, where dry-run would only record that it would ask.
    monkeypatch.setattr(dispatch, "SCRIPTED_VENDORS", set())
    planner(monkeypatch, "click 4 6", 'done "ok"')
    seen, acted = asyncio.run(run_task("background", approve=False))
    kinds = [e["type"] for e in seen]
    assert "confirm.request" in kinds
    # No point before the person answered: nothing for the overlay to fly
    # to, and so nothing to take back.
    assert not any("target" in e["data"] for e in seen if e["type"] == "computer.safety.started")
    assert kinds.index("computer.safety.started") < kinds.index("confirm.request")
    assert not any(
        c["line"] == "click 4 6" for e in seen if e["type"] == "computer.commands" for c in e["data"]["cmds"]
    )
    assert not acted
    assert withdrawn(seen) == []


def test_a_line_that_asks_shows_its_target_only_with_the_command_after_a_yes(monkeypatch):
    from freefall.safety.gate import SafetyGate, Verdict
    from freefall.server import dispatch

    async def risky(self, cmd, frame=None, context="", under="", targets=(), held=(), app=None, recent=()):
        return Verdict("confirm", "risk 0.90 >= 0.6", 0.9)

    monkeypatch.setattr(SafetyGate, "assess", risky)
    monkeypatch.setattr(dispatch, "SCRIPTED_VENDORS", set())
    planner(monkeypatch, "click 4 6", 'done "ok"')
    seen, acted = asyncio.run(run_task("background", approve=True))
    kinds = [e["type"] for e in seen]
    asked = kinds.index("confirm.request")
    assert not any("target" in e["data"] for e in seen[:asked] if e["type"] == "computer.safety.started")
    sent = next(e["data"]["cmds"][0] for e in seen if e["type"] == "computer.commands")
    assert sent["line"] == "click 4 6" and sent["target"]["x"] == 4
    assert [a[2] for a in acted] == ["click 4 6"]


def withdrawn(seen):
    return [e["data"]["cmd_id"] for e in seen if e["type"] == "computer.safety.finished" and e["data"].get("withdrawn")]


def turns(monkeypatch, *replies):
    """A planner that writes `replies[i]` on turn i, then only `done`."""
    as_brain_host(monkeypatch, "macos")
    calls = []

    class Planner(FakeProvider):
        async def stream(self, *a, **kw):
            calls.append(1)
            for line in replies[len(calls) - 1] if len(calls) <= len(replies) else ['done "ok"']:
                yield line + "\n"

    monkeypatch.setattr("freefall.server.session.get_provider", lambda *_: Planner())


def test_a_sent_line_is_never_withdrawn(monkeypatch):
    planner(monkeypatch, "click 4 6", 'done "ok"')
    seen, acted = asyncio.run(run_task())
    assert acted and withdrawn(seen) == []


def test_an_allowed_line_dropped_as_stale_is_withdrawn(monkeypatch):
    from freefall.server import dispatch

    monkeypatch.setattr(dispatch, "stale", lambda *a: True)  # the screen moved under the target
    turns(monkeypatch, ["click 4 6"])
    # The brain then waits for a fresh frame to replan: stop at the withdrawal.
    seen, acted = asyncio.run(run_task(stop_when=lambda e: e["data"].get("withdrawn") is True))
    started = next(e["data"] for e in seen if e["type"] == "computer.safety.started" and "target" in e["data"])
    assert started["cmd_id"] in withdrawn(seen)
    sent = [c["cmd_id"] for e in seen if e["type"] == "computer.commands" for c in e["data"]["cmds"]]
    assert started["cmd_id"] not in sent and not acted


def test_a_line_the_repeat_guard_skips_shows_no_target(monkeypatch):
    # The guard denies the line in the gate: no point goes out, so there is
    # nothing to withdraw.
    from freefall.brain.loop import Brain

    monkeypatch.setattr(Brain, "_repeats", lambda self, cmd: cmd.verb == "click")
    turns(monkeypatch, ["click 4 6"])
    seen, acted = asyncio.run(run_task())
    assert not any("target" in e["data"] for e in seen if e["type"] == "computer.safety.started")
    assert withdrawn(seen) == [] and not acted


def test_a_line_stopped_after_the_working_label_is_withdrawn(monkeypatch):
    # #168: WireSink checks the stop again after its "Working" label and posts
    # nothing; that line never went out, so its preview is taken back.
    from freefall.brain.loop import Brain
    from freefall.server.session import Session

    stopped = []
    label, stopping = Session.label, Brain._stopping

    async def label_then_stop(self, value):
        await label(self, value)
        if value == "Working":
            stopped.append(1)  # the stop lands while the label goes out

    monkeypatch.setattr(Session, "label", label_then_stop)
    monkeypatch.setattr(Brain, "_stopping", lambda self: bool(stopped) or stopping(self))
    turns(monkeypatch, ["click 4 6"])
    seen, acted = asyncio.run(run_task(stop_when=lambda e: e["data"].get("withdrawn") is True))
    started = next(e["data"] for e in seen if e["type"] == "computer.safety.started" and "target" in e["data"])
    assert stopped and started["cmd_id"] in withdrawn(seen)
    sent = [c["cmd_id"] for e in seen if e["type"] == "computer.commands" for c in e["data"]["cmds"]]
    assert started["cmd_id"] not in sent and not acted
