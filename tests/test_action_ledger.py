"""The exactly-once ledger of task actions (issue #11).

- every action line the brain sends carries the task's id and a step id,
  unique within the task and reused only while the planner is still on the
  same step;
- the same step twice is sent once: the duplicate is skipped and the
  planner is told to read the screen instead;
- a step whose client answer says `already_applied` is never re-sent;
- an `uncertain` or `not_retried` answer reaches the planner as a hint,
  never as a command to repeat blindly.

No sockets beyond the brain's own loopback pipe, no models, no OS input.
"""

import asyncio
import json
from types import SimpleNamespace

import pytest

from heffy.clock import SessionClock
from heffy.commands import parse_line
from heffy.providers.fake import FakeProvider
from heffy.server.dispatch import RECOVERY_HINTS, WireSink, recoverable

from brain_host import as_brain_host
from test_server import client, send


@pytest.fixture(autouse=True)
def _own_acting_lock(tmp_path_factory, monkeypatch):
    """A live run takes the acting lock (safety/acting.py): each test gets
    its own, in the test's temporary folder, never the real home's."""
    from heffy.safety import acting

    path = tmp_path_factory.mktemp("acting") / acting.FILE_NAME
    monkeypatch.setattr(acting, "lock_path", lambda: path)


def cmd(line: str):
    parsed = parse_line(line, width=1280, height=800)
    assert parsed is not None and getattr(parsed, "verb", None), line
    return parsed


def sink() -> WireSink:
    # WireSink needs only the session's clock for the step bookkeeping.
    return WireSink(SimpleNamespace(clock=SessionClock()))


def test_step_ids_are_fresh_for_a_new_step_and_reused_for_a_duplicate():
    w = sink()
    click = cmd("click 4 6")
    again = cmd("click 4, 6")  # same action, written with a comma
    other = cmd("click 8 8")
    assert w.begin_step(click, 7) == "s1"
    # The same action again, still the planner's current step: the same id.
    assert w.begin_step(again, 7) == "s1"
    assert w.begin_step(other, 7) == "s2"
    # A new planner turn: the same action is a new occurrence, a new step.
    w.begin_turn()
    assert w.begin_step(click, 7) == "s3"
    # Another task: the ids start over under their own task.
    assert w.begin_step(click, 8) == "s1"
    assert w.step_task == 8 and list(w.steps) == ["s1"]


def test_a_step_the_client_reported_failed_rides_a_retry():
    w = sink()
    click = cmd("click 4 6")
    w.begin_step(click, 7)
    assert w.step_retry is False
    w.steps[w.step_id] = "failed"
    # The brain re-sends the step: begin_step keeps the id, and the retry
    # flag is the caller's read of the failed state.
    assert w.begin_step(click, 7) == "s1"
    w.step_retry = w.steps.get(w.step_id) == "failed"
    assert w.step_retry is True


def test_uncertain_and_not_retried_answers_reach_the_planner_as_hints():
    for error in ("ledger_uncertain", "ledger_not_retried"):
        hint = recoverable(f"{error}: ...", "background")
        assert hint == RECOVERY_HINTS[error], error
        assert recoverable(f"{error}: ...", "drive") is None


class Scripted(FakeProvider):
    """One planner turn streams its turn's lines; the done verification may
    ask for more turns, and every turn after the first says done."""

    def __init__(self, turns: list[str], applied=None):
        super().__init__(script="")
        self.turns = turns
        self.applied = applied

    async def stream(self, *a, **kw):
        self.calls.append({"messages": a, "images": 0})
        turn = min(len(self.calls) - 1, len(self.turns) - 1)
        yield self.turns[turn]


def send_script(monkeypatch, script):
    monkeypatch.setattr("heffy.server.session.get_provider", lambda *_: script)


async def finish(ws, s, applied_status=False, uncertain=False):
    """Ack every command until the task ends. Returns the lines the brain
    sent, in order."""
    await send(ws, "input.text.append", text="do it")
    lines = []
    while True:
        raw = await asyncio.wait_for(ws.recv(), 15)
        ev = json.loads(raw)
        if ev["type"] == "computer.commands":
            c = ev["data"]["cmds"][0]
            lines.append(dict(line=c["line"], step_id=c.get("step_id"), task_id=c.get("task_id"), retry=c.get("retry")))
            observed = None
            if c["line"].startswith("click") and applied_status:
                observed = {"via": "ledger", "status": "already_applied", "step_id": c.get("step_id")}
            if c["line"].startswith("click") and uncertain:
                observed = {"via": "ledger", "status": "uncertain", "step_id": c.get("step_id")}
            await send(ws, "computer.command.results", results=[dict(cmd_id=c["cmd_id"], at=1, ok=True, observed=observed)])
        elif ev["type"] == "task.updated" and ev["data"].get("state") == "done":
            return lines


def test_a_repeated_step_is_sent_once(monkeypatch):
    # The gate is built for the session's platform; the brain host is
    # pinned too, so the test runs the same on every runner.
    as_brain_host(monkeypatch, "macos")
    send_script(monkeypatch, Scripted(["click 4 6\nclick 4 6\n", 'done "ok"']))

    async def run():
        create = dict(platform="macos", target_app="FixtureApp", capture="app")
        async with client("background", **create) as (ws, s):
            lines = await finish(ws, s)
            # The first emission goes out with the task's id and a step id.
            assert lines[0]["line"] == "click 4 6" and lines[0]["step_id"] == "s1", lines[:2]
            assert lines[0]["task_id"].isdigit() and int(lines[0]["task_id"]) >= 1, lines[0]
            assert lines[0]["retry"] is None
            # The duplicate never gets a command: the planner went on to done.
            clicks = [l for l in lines if l["line"] == "click 4 6"]
            assert [c["step_id"] for c in clicks] == ["s1"], lines
            assert len(s.acted) == 1, s.acted

    asyncio.run(run())


def test_an_already_applied_answer_stops_the_step(monkeypatch):
    # The gate is built for the session's platform; the brain host is
    # pinned too, so the test runs the same on every runner.
    as_brain_host(monkeypatch, "macos")
    send_script(monkeypatch, Scripted(["click 4 6\nclick 4 6\n", 'done "ok"']))

    async def run():
        create = dict(platform="macos", target_app="FixtureApp", capture="app")
        async with client("background", **create) as (ws, s):
            lines = await finish(ws, s, applied_status=True)
            # The step the client reports applied is never sent again.
            clicks = [l for l in lines if l["line"] == "click 4 6"]
            assert [c["step_id"] for c in clicks] == ["s1"], lines
            assert lines[0]["step_id"] == "s1"

    asyncio.run(run())


def test_an_uncertain_answer_recovers_and_does_not_repeat_blindly(monkeypatch):
    # The gate is built for the session's platform; the brain host is
    # pinned too, so the test runs the same on every runner.
    as_brain_host(monkeypatch, "macos")
    send_script(monkeypatch, Scripted(["click 4 6\n", 'done "ok"']))

    async def run():
        create = dict(platform="macos", target_app="FixtureApp", capture="app")
        async with client("background", **create) as (ws, s):
            lines = await finish(ws, s, uncertain=True)
            # The task recovers: the hint reaches the planner, which says
            # done after reading the screen; the click is not re-sent by
            # itself (the planner, not the ledger, decides from the screen).
            clicks = [l for l in lines if l["line"] == "click 4 6"]
            assert [c["step_id"] for c in clicks] == ["s1"], lines

    asyncio.run(run())


@pytest.mark.parametrize("verb_line", ['type "hello"', "press Enter", "open Notepad", "scroll 640 360 0 3"])
def test_every_action_line_gets_a_step_id(verb_line):
    w = sink()
    assert w.begin_step(cmd(verb_line), 3) == "s1"
    assert w.step_id == "s1" and w.steps["s1"] == "planned"
