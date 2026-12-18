"""The launch step of "Do it for me" (TASK-OPEN-APP): the person picked
Background but no app yet, so the Windows client runs the session in Dry-run
and offers `open.launch`. Only the person's own instant `open` (typed, the
talk key, or heard after the name with every wake rule) goes out with
`launch: true`; nothing else acts, and a model, a model-added task, a History
replay or an MCP client never gets it.

No TCP, model or OS input: real WebSocket frames, a fake planner, a recording
socket.
"""

import asyncio
import json

import pytest

from freefall import instant
from freefall.server import session as session_mod
from brain_host import as_brain_host
from test_background_recovery import planner
from test_server import ack, client, send
from test_wake import new_session

LAUNCH = ["ax.query", "ax.elements", "open", "open.launch"]


async def commands_until_done(ws, title):
    """Every command sent until the task `title` ends (each acknowledged)."""
    sent = []
    async with asyncio.timeout(5):
        while True:
            event = json.loads(await ws.recv())
            if event["type"] == "computer.commands":
                for c in event["data"]["cmds"]:
                    sent.append(c)
                    await ack(ws, c)
            if (
                event["type"] == "task.updated"
                and event["data"]["title"] == title
                and event["data"]["state"] in ("done", "stopped")
            ):
                return sent, event["data"]


def run_typed(monkeypatch, text, *, mode="dry-run", capabilities=LAUNCH, replay=False, **create):
    as_brain_host(monkeypatch, "windows")
    brains = []
    real = session_mod.Session.brain

    def record(self, *a, **kw):
        b = real(self, *a, **kw)
        brains.append(b)
        return b

    monkeypatch.setattr(session_mod.Session, "brain", record)

    async def run():
        async with client(mode, platform="windows", capabilities=capabilities, **create) as (ws, s):
            extra = {"replay": True} if replay else {}
            await send(ws, "input.text.append", text=text, **extra)
            return await commands_until_done(ws, text)

    sent, done = asyncio.run(run())
    return sent, done, brains


def test_the_persons_typed_open_launches_for_real_and_says_no_model(monkeypatch):
    sent, done, brains = run_typed(monkeypatch, "open Microsoft Edge")
    assert [c["line"] for c in sent] == ['open "Microsoft Edge"']
    assert sent[0]["launch"] is True and sent[0]["mode"] == "dry-run"
    assert done["state"] == "done" and done["planned_by"] == "builtin" and done["origin"] == "user"
    # The gate checks it as a line that acts: it would ask, not just report.
    b = brains[-1]
    assert b.gate.live is True and b.cfg.dry_run is False
    assert b.gate.origin == "user" and b.gate.request == "open Microsoft Edge"


def test_a_web_link_launches_too(monkeypatch):
    sent, _, _ = run_typed(monkeypatch, "open example.com")
    assert [c["line"] for c in sent] == ['open "https://example.com"'] and sent[0]["launch"] is True


def test_spoken_launch_confirms_the_transcript_before_start(monkeypatch):
    from types import SimpleNamespace
    from test_wake import SPEECH, settle

    async def run():
        s, ws = await new_session(monkeypatch, capabilities=LAUNCH)
        s.mode = "dry-run"
        started = []

        async def transcribe(*_):
            return "open Notepad"

        async def start(text, **kw):
            started.append((text, kw))

        monkeypatch.setattr(session_mod, "make_stt", lambda *_: SimpleNamespace(transcribe=transcribe))
        monkeypatch.setattr(s, "start", start)
        await s.listen(SPEECH * 20)
        await settle()
        questions = [e["data"] for e in ws.events if e["type"] == "confirm.request"]
        assert not started and len(questions) == 1
        question = questions[0]
        assert question["summary"] == "Heard: open Notepad" and question["wake"] is True
        await s.receive(json.dumps({"type": "confirm.reply", "data": {"confirm_id": question["confirm_id"], "approved": True}}))
        await s.wake_question
        assert started == [("open Notepad", {"user": True})]

    asyncio.run(run())


@pytest.mark.parametrize(
    "text",
    ["scroll down", "press ctrl+c", 'type "hello"', "zoom in"],
)
def test_nothing_else_acts_in_the_launch_step(monkeypatch, text):
    sent, _, brains = run_typed(monkeypatch, text)
    assert sent, "the line is still shown as a plan"
    assert all("launch" not in c and c["mode"] == "dry-run" for c in sent)
    assert brains[-1].gate.live is False and brains[-1].cfg.dry_run is True


@pytest.mark.parametrize("text", ["open notepad.exe", "open setup.lnk", "open run.bat", "open ~/Documents"])
def test_a_file_or_a_path_never_launches(monkeypatch, text):
    sent, _, _ = run_typed(monkeypatch, text)
    assert all("launch" not in c for c in sent)


def test_without_the_capability_open_stays_a_plan(monkeypatch):
    sent, _, _ = run_typed(monkeypatch, "open Notepad", capabilities=["ax.query", "ax.elements", "open"])
    assert [c["line"] for c in sent] == ['open "Notepad"'] and "launch" not in sent[0]


def test_a_history_replay_never_launches(monkeypatch):
    sent, done, _ = run_typed(monkeypatch, "open Notepad", replay=True)
    assert "launch" not in sent[0] and done["origin"] == "model"


def test_with_an_app_picked_open_keeps_its_private_rules(monkeypatch):
    """Background with a target app is not the launch step (S11b: `open`
    there is the bound instance, the client decides)."""
    sent, _, _ = run_typed(monkeypatch, "open Notepad", mode="background", target_app="notepad")
    assert sent and all("launch" not in c for c in sent)


def test_the_models_open_never_launches(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    seen = []
    planner(monkeypatch, [['open "Notepad"'], ['done "opened"']], seen)

    async def run():
        async with client("dry-run", platform="windows", capabilities=LAUNCH) as (ws, s):
            s.cfg.provider = "openrouter:test/planner"
            await send(ws, "input.text.append", text="get notepad up for me")
            return await commands_until_done(ws, "get notepad up for me")

    sent, done = asyncio.run(run())
    opens = [c for c in sent if c["line"].startswith("open ")]
    assert opens and all("launch" not in c for c in opens)
    assert done["planned_by"] == "openrouter:test/planner"


def test_an_mcp_clients_open_never_launches(monkeypatch):
    async def run():
        s, _ = await new_session(monkeypatch, capabilities=LAUNCH)
        s.mode = "dry-run"
        got = {}

        async def run_instant(t, intent, *a, **kw):
            got.update(kw)

        monkeypatch.setattr(s, "run_instant", run_instant)
        await s.start("open Notepad", user=False)  # an MCP run_task or Live
        await s.job
        return got

    assert asyncio.run(run())["launch"] is False


# ------------------------------------------------------------------ after the name
def wake_start(monkeypatch, text, *, capabilities=LAUNCH, mode="dry-run", target=None):
    seen = {}

    async def run():
        s, _ = await new_session(monkeypatch, capabilities=capabilities)
        s.modes, s.consent = {"dry-run", "background", "drive"}, True
        s.mode, s.target_app = mode, target
        s.confirmations = False  # the switch is off; a wake task still asks

        async def run_instant(t, intent, *a, **kw):
            seen.update(kw, kind=intent.kind, via="instant")

        async def plan(b, t, routine=None):
            seen.update(via="planner", origin=b.gate.origin)

        monkeypatch.setattr(s, "run_instant", run_instant)
        monkeypatch.setattr(s, "plan", plan)
        monkeypatch.setattr(session_mod, "scripted", lambda *_: False)  # the fake planner in Drive
        d = await s.start(text, origin="wake")
        await s.job
        seen["described"] = d
        seen["wake_task"] = d["task_id"] in s.wake_tasks and d["task_id"] not in s.user_tasks

    asyncio.run(run())
    return seen


def test_open_heard_after_the_name_launches_with_the_wake_gate(monkeypatch):
    seen = wake_start(monkeypatch, "open Notepad")
    assert seen["via"] == "instant" and seen["launch"] is True
    assert seen["origin"] == "wake" and seen["request"] == "open Notepad"
    assert seen["described"]["origin"] == "wake" and seen["wake_task"]


def test_the_wake_gate_asks_whatever_the_switch(monkeypatch):
    """The brain the launch runs with keeps every wake rule."""
    got = {}

    async def run():
        s, _ = await new_session(monkeypatch, capabilities=LAUNCH)
        s.mode, s.confirmations = "dry-run", False
        b = s.brain(model=session_mod.NoModel(), origin="wake", request="open Notepad")
        got.update(confirmations=b.gate.confirmations, origin=b.gate.origin, request=b.gate.request)

    asyncio.run(run())
    assert got == {"confirmations": True, "origin": "wake", "request": "open Notepad"}


@pytest.mark.parametrize("text", ["scroll down", 'type "hello"', "press ctrl+w", "open notepad.exe"])
def test_after_the_name_anything_but_a_launchable_open_goes_to_the_planner(monkeypatch, text):
    seen = wake_start(monkeypatch, text)
    assert seen["via"] == "planner" and seen["origin"] == "wake"


@pytest.mark.parametrize(
    "where",
    [
        dict(capabilities=["open"]),  # no launch step offered
        dict(mode="background", target="notepad"),  # an app is picked
        dict(mode="drive"),
    ],
)
def test_outside_the_launch_step_a_wake_request_is_never_instant(monkeypatch, where):
    seen = wake_start(monkeypatch, "open Notepad", **where)
    assert seen["via"] == "planner"


def test_do_it_for_real_on_a_wake_result_starts_it_as_wake_again(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    brains = []
    real = session_mod.Session.brain

    def record(self, *a, **kw):
        b = real(self, *a, **kw)
        brains.append(b)
        return b

    monkeypatch.setattr(session_mod.Session, "brain", record)

    async def run():
        async with client("dry-run", platform="windows", capabilities=LAUNCH) as (ws, s):
            await send(ws, "input.text.append", text="open Notepad", replay=True, wake=True)
            sent, done = await commands_until_done(ws, "open Notepad")
            return sent, done

    sent, done = asyncio.run(run())
    assert sent[0]["launch"] is True and done["origin"] == "wake"
    b = brains[-1]
    assert b.gate.live and not b.cfg.dry_run and b.gate.mode == "mutating"
    assert b.gate.confirmations and b.gate.origin == "wake" and b.gate.request == "open Notepad"


def test_the_wake_flag_needs_a_replay():
    async def run():
        async with client("dry-run", platform="windows", capabilities=LAUNCH) as (ws, s):
            with pytest.raises(ValueError):
                await s.receive(json.dumps({"type": "input.text.append", "data": {"text": "x", "wake": True}}))

    asyncio.run(run())


# ------------------------------------------------------------------ what may launch
@pytest.mark.parametrize("text", ["Microsoft Edge", "Notepad", "Paint.NET", "Notepad++", "https://example.com/a?b=1"])
def test_launchable_names_and_links(text):
    assert instant.launchable(text)


@pytest.mark.parametrize(
    "text",
    [
        "notepad.exe",
        "notepad.exe. ",
        "notepad.exe\u200b",
        "NUL",
        "COM1.txt",
        "C:\\Windows\\notepad.exe",
        "setup.lnk",
        "run.bat",
        "script.ps1",
        "payload.url",
        "payload.scr",
        "installer.msi",
        "\\\\server\\share",
        "~/Documents",
        "file:///C:/x",
        "ms-settings:",
        "shell:startup",
        "mailto:a@b.co",
        "https://user:pass@example.com",
        "https://example.com/" + "a" * 200,
        "javascript:alert(1)",
        "notepad /A secret.txt",
        "-flag",
        "",
        "x" * 61,
    ],
)
def test_never_launchable(text):
    assert not instant.launchable(text)
