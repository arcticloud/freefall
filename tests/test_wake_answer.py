"""B2: a spoken yes or no for a confirmation.

Heffy asks by voice and in the panel. A spoken answer counts only for a
question the brain allowed (`voice: true`), only after the client says it is
ready and the real output level is silent, only within a few seconds after
the question, and never for the most dangerous confirmations (send, delete,
pay, password), which stay click-only.
"""

import asyncio
import json
from types import SimpleNamespace

import pytest

from freefall.commands import parse_line
from freefall.safety.gate import Verdict
from freefall.server import session as session_mod
from freefall.server import wake_listen
from freefall.server.dispatch import WireGate
from freefall.server.wake_listen import SOUNDS, voice_answer
from test_wake import QUIET, SPEECH, ScriptedDetector, mic, new_session, settle


def answers(text, want):
    assert voice_answer(text) == want


@pytest.mark.parametrize(
    ("text", "want"),
    [
        ("да", "yes"),
        ("Да!", "yes"),
        ("давай", "yes"),
        ("Давай, открой.", "yes"),
        ("yes", "yes"),
        ("Yes, open it", "yes"),
        ("нет", "no"),
        ("Нет.", "no"),
        ("отмена", "no"),
        ("Отмена!", "no"),
        ("no", "no"),
        ("maybe", None),
        ("", None),
        ("yes no", None),
    ],
)
def test_short_spoken_answers_in_russian_and_english(text, want):
    answers(text, want)


def confirm_voices(events):
    return [e["data"] for e in events if e["type"] == "confirm.voice"]


def done(events):
    return [e["data"] for e in events if e["type"] == "confirm.done"]


def asks(events):
    return [e["data"] for e in events if e["type"] == "confirm.request"]


async def start_wake(s):
    await s.receive(json.dumps({"type": "wake.start", "data": {"words": ["Heffy"]}}))
    await settle()
    assert s.wake is not None


async def say(ws, s, *data):
    env = {"type": "confirm.voice", "data": data[0]}
    assert env["data"]["sound"] in SOUNDS
    await s.receive(json.dumps(env))
    await settle()


def stub_stt(monkeypatch, heard):
    seen = []

    async def transcribe(pcm, rate):
        seen.append((len(pcm), rate))
        return heard

    monkeypatch.setattr(session_mod, "make_stt", lambda *_: SimpleNamespace(transcribe=transcribe))
    return seen


async def answer_audio(s, chunks=None):
    # enough speech to open the VAD and enough silence for its 700 ms hangover
    for payload in chunks if chunks is not None else [SPEECH] * 10 + [QUIET] * 45:
        await s.receive(mic(payload))
    await settle()


def test_a_spoken_yes_answers_an_allowed_question_and_closes_the_panel(monkeypatch):
    async def run():
        s, ws = await new_session(monkeypatch)
        await start_wake(s)
        stub_stt(monkeypatch, "да")
        started = []

        async def start(text, **kw):
            started.append((text, kw))

        monkeypatch.setattr(s, "start", start)
        task = asyncio.create_task(s.wake_ask("open the browser", "playing"))
        await settle()
        (q,) = asks(ws.events)
        assert q["wake"] is True and q["voice"] is True
        await say(ws, s, {"confirm_id": q["confirm_id"], "ready": True, "sound": "silent"})
        await answer_audio(s)
        await asyncio.wait_for(task, 2)
        assert started == [("open the browser", {"origin": "wake"})]
        assert done(ws.events) == [{"confirm_id": q["confirm_id"], "approved": True}]
        assert not any(e["type"] == "confirm.reply" for e in ws.events)

    asyncio.run(run())


def test_a_spoken_no_drops_it_and_a_wrong_word_is_not_an_answer(monkeypatch):
    async def run():
        s, ws = await new_session(monkeypatch)
        await start_wake(s)
        stub_stt(monkeypatch, "нет")
        started = []
        async def start(text, **kw):
            started.append((text, kw))

        monkeypatch.setattr(s, "start", start)
        task = asyncio.create_task(s.wake_ask("open the browser", "playing"))
        await settle()
        (q,) = asks(ws.events)
        await say(ws, s, {"confirm_id": q["confirm_id"], "ready": True, "sound": "silent"})
        # A word that is neither yes nor no keeps the window open.
        stub_stt(monkeypatch, "может быть")
        await answer_audio(s)
        await asyncio.sleep(0.05)
        assert not done(ws.events) and not started
        stub_stt(monkeypatch, "отмена")
        await answer_audio(s)
        await asyncio.wait_for(task, 2)
        assert started == []
        assert done(ws.events) == [{"confirm_id": q["confirm_id"], "approved": False}]

    asyncio.run(run())


def test_a_spoken_answer_needs_ready_and_a_silent_real_output_level(monkeypatch):
    async def run():
        s, ws = await new_session(monkeypatch)
        await start_wake(s)
        stub_stt(monkeypatch, "да")
        started = []

        async def start(text, **kw):
            started.append((text, kw))

        monkeypatch.setattr(s, "start", start)
        task = asyncio.create_task(s.wake_ask("open the browser", "playing"))
        await settle()
        (q,) = asks(ws.events)
        # Before confirm.voice ready: audio is the wake stream, not an answer.
        await answer_audio(s)
        assert not done(ws.events) and not started
        # Ready, but speakers are playing: the answer is ignored.
        await say(ws, s, {"confirm_id": q["confirm_id"], "ready": True, "sound": "playing"})
        await answer_audio(s)
        await asyncio.sleep(0.05)
        assert not done(ws.events) and not started
        # Sound starts halfway through the answer: that one is ignored too.
        await say(ws, s, {"confirm_id": q["confirm_id"], "ready": True, "sound": "silent"})
        await answer_audio(s, [SPEECH] * 10)
        await say(ws, s, {"confirm_id": q["confirm_id"], "ready": True, "sound": "playing"})
        await answer_audio(s, [QUIET] * 45)
        assert not done(ws.events) and not started
        # Silent again: now the spoken yes counts.
        await say(ws, s, {"confirm_id": q["confirm_id"], "ready": True, "sound": "silent"})
        await answer_audio(s)
        await asyncio.wait_for(task, 2)
        assert started == [("open the browser", {"origin": "wake"})]
        assert done(ws.events) == [{"confirm_id": q["confirm_id"], "approved": True}]

    asyncio.run(run())


def test_a_spoken_answer_counts_only_within_a_few_seconds_after_the_question(monkeypatch):
    monkeypatch.setattr(wake_listen, "WAKE_ANSWER_S", 0.12)

    async def run():
        s, ws = await new_session(monkeypatch)
        await start_wake(s)
        stub_stt(monkeypatch, "да")
        started = []
        async def start(text, **kw):
            started.append((text, kw))

        monkeypatch.setattr(s, "start", start)
        task = asyncio.create_task(s.wake_ask("open the browser", "playing"))
        await settle()
        (q,) = asks(ws.events)
        await say(ws, s, {"confirm_id": q["confirm_id"], "ready": True, "sound": "silent"})
        await asyncio.sleep(0.15)
        await answer_audio(s)
        await asyncio.sleep(0.05)
        assert not done(ws.events) and not started
        # The panel still answers a click after the spoken window ended.
        assert not task.done()
        await s.receive(
            json.dumps({"type": "confirm.reply", "data": {"confirm_id": q["confirm_id"], "approved": True}})
        )
        await asyncio.wait_for(task, 2)
        assert started == [("open the browser", {"origin": "wake"})]
        assert not done(ws.events)

    asyncio.run(run())


@pytest.mark.parametrize("text", ["open the browser", "open Notepad"])
def test_an_ordinary_question_allows_a_spoken_answer(monkeypatch, text):
    async def run():
        s, ws = await new_session(monkeypatch)
        task = asyncio.create_task(s.wake_ask(text, "playing"))
        await settle()
        (q,) = asks(ws.events)
        assert q["voice"] is True
        await s.receive(
            json.dumps({"type": "confirm.reply", "data": {"confirm_id": q["confirm_id"], "approved": False}})
        )
        await asyncio.wait_for(task, 2)

    asyncio.run(run())


@pytest.mark.parametrize("text", ["delete the file", "send the email", "pay for the order", "type my password"])
def test_the_most_dangerous_questions_are_click_only(monkeypatch, text):
    async def run():
        s, ws = await new_session(monkeypatch)
        await start_wake(s)
        stub_stt(monkeypatch, "да")
        started = []
        async def start(text, **kw):
            started.append((text, kw))

        monkeypatch.setattr(s, "start", start)
        task = asyncio.create_task(s.wake_ask(text, "playing"))
        await settle()
        (q,) = asks(ws.events)
        assert q["voice"] is False
        await say(ws, s, {"confirm_id": q["confirm_id"], "ready": True, "sound": "silent"})
        await answer_audio(s)
        await asyncio.sleep(0.05)
        assert not done(ws.events) and not started
        await s.receive(
            json.dumps({"type": "confirm.reply", "data": {"confirm_id": q["confirm_id"], "approved": True}})
        )
        await asyncio.wait_for(task, 2)
        assert started == [(text, {"origin": "wake"})]

    asyncio.run(run())


def test_a_risky_command_question_allows_a_spoken_answer_but_send_delete_pay_password_do_not(monkeypatch):
    async def run():
        for raw, risky in [
            ("click 10 10", False),
            ("type hello", False),
            ("press return", False),
            ("type \"send email\"", True),  # a send
            ("press delete", True),
            ("type pay", True),
            ("type my password", True),
        ]:
            s, ws = await new_session(monkeypatch)
            s.cmd_id = "c1"
            got = []

            async def ask(key, kind, timeout, **data):
                got.append(data)
                return False

            monkeypatch.setattr(s, "request", ask)
            gate = WireGate(s, None)
            await gate.ask(parse_line(raw), Verdict("confirm", "risk 0.9"))
            (data,) = got
            assert data["voice"] is (not risky), (raw, data)

    asyncio.run(run())


def test_confirm_voice_fields_are_validated(monkeypatch):
    async def run():
        s, _ = await new_session(monkeypatch)
        for bad in (
            {"confirm_id": "x", "ready": True},
            {"confirm_id": "x", "ready": "yes", "sound": "silent"},
            {"confirm_id": "x", "ready": True, "sound": "loud"},
            {"confirm_id": 7, "ready": True, "sound": "silent"},
            {"confirm_id": "x", "ready": True, "sound": "silent", "extra": 1},
        ):
            with pytest.raises(ValueError):
                await s.receive(json.dumps({"type": "confirm.voice", "data": bad}))
        # An unknown confirm_id is ignored, not an error.
        await s.receive(
            json.dumps(
                {"type": "confirm.voice", "data": {"confirm_id": "missing", "ready": True, "sound": "silent"}}
            )
        )

    asyncio.run(run())
