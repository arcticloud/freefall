"""B4: after the wake name Heffy listens until the person really says a request.

Synthetic PCM, a scripted detector, a scripted speech-to-text service and a
fake clock. No microphone, no model, no network. Checked here: a transcript
that is only the name or only filler words ("Okay.") is not a task: the
recording opens again for the real request, which may follow after a long
pause; the request itself ends on 1.2 s of silence after the last word and
is cut at the hard cap; the filler list is read from its UTF-8 data file.
"""

import asyncio
import json
from types import SimpleNamespace

from heffy.audio import wake
from heffy.server import session as session_mod
from heffy.server import wake_listen
from test_wake import QUIET, RATE, SPEECH, ScriptedDetector, mic, new_session, settle


def test_fillers_are_loaded_from_a_utf8_data_file():
    raw = wake.FILLERS_PATH.read_text(encoding="utf-8")
    assert raw.strip(), "the filler list is not empty"
    # The words from the task, including the Russian ones (escaped here; the
    # Cyrillic text itself lives only in the data file).
    for word in [
        "okay",
        "ok",
        "so",
        "\u043d\u0443",
        "\u0434\u0430\u0432\u0430\u0439",
        "\u043e\u043a\u0435\u0439",
        "\u0441\u043b\u0443\u0448\u0430\u0439",
        "\u044d\u0439",
    ]:
        assert wake.is_filler(word), word
    assert wake.is_filler("Okay.")
    assert wake.is_filler("\u041e\u043a\u0435\u0439.")
    assert wake.is_filler("okay, so")
    assert not wake.is_filler("open notepad")
    assert not wake.is_filler("open the browser")
    assert not wake.is_filler("")
    # Empty, only the name, or only a filler is not a request; a real one is.
    assert not wake.is_request("", "Heffy")
    assert not wake.is_request("Heffy.", "Heffy")
    assert not wake.is_request("Hey Heffy", "Heffy")
    assert not wake.is_request("Okay.", "Heffy")
    assert not wake.is_request("\u041d\u0443, Heffy.", "Heffy")
    assert wake.is_request("Heffy, open notepad", "Heffy")
    assert wake.is_request("open notepad", "Heffy")


class ScriptedSTT:
    """One scripted transcript per transcribed utterance; records each PCM.
    `hold_first`: an event the first transcript waits for (the person keeps
    talking while it is made)."""

    def __init__(self, lines, hold_first=None):
        self.lines = list(lines)
        self.calls = []
        self.hold_first = hold_first

    async def transcribe(self, pcm, rate):
        self.calls.append(pcm)
        if self.hold_first is not None and len(self.calls) == 1:
            await self.hold_first.wait()
        return self.lines.pop(0) if self.lines else ""


async def harness(monkeypatch, lines, hold_first=None):
    s, ws = await new_session(monkeypatch)
    stt = ScriptedSTT(lines, hold_first=hold_first)
    monkeypatch.setattr(session_mod, "make_stt", lambda *_: SimpleNamespace(transcribe=stt.transcribe))
    started, stops = [], []

    async def start(text, **kw):
        started.append(text)

    async def stop(notify=True):
        stops.append(notify)

    monkeypatch.setattr(s, "start", start)
    monkeypatch.setattr(s, "stop", stop)
    await s.receive(json.dumps({"type": "wake.start", "data": {"words": ["Heffy"]}}))
    return s, ws, stt, started, stops


async def feed(s, chunks, clock):
    """Send 20 ms synthetic chunks; the fake clock moves with the audio."""
    for c in chunks:
        clock[0] += 0.02
        await s.receive(mic(c))


async def quiesce():
    for _ in range(10):
        await asyncio.sleep(0)


def test_a_name_only_transcript_keeps_listening_for_the_real_request(monkeypatch):
    clock = [1000.0]
    monkeypatch.setattr(wake_listen, "_monotonic", lambda: clock[0])

    async def run():
        s, ws, stt, started, _ = await harness(monkeypatch, ["Heffy.", "open notepad"])
        await s.receive(mic(ScriptedDetector.NAME))
        await feed(s, [SPEECH] * 10 + [QUIET] * 65, clock)  # just the name, transcribed
        await quiesce()
        assert started == [] and len(stt.calls) == 1, "nothing was sent for the name alone"
        assert [d for k, d in ws.kinds() if k == "wake.ended"] == [{"heard": True}], "the first round ended as heard"
        assert s.wake_request is not None, "the recording is open again"
        # The real request follows in the same detection.
        await feed(s, [SPEECH] * 20 + [QUIET] * 65, clock)
        await quiesce()
        assert started == ["open notepad"]
        # The client learns of the recording once: the first round already
        # ended it (its fresh frame and sound report belong to it).
        assert [d for k, d in ws.kinds() if k == "wake.ended"] == [{"heard": True}]
        assert s.wake_request is None

    asyncio.run(run())


def test_okay_then_a_pause_then_open_notepad_is_one_task(monkeypatch):
    clock = [1000.0]
    monkeypatch.setattr(wake_listen, "_monotonic", lambda: clock[0])

    async def run():
        s, ws, stt, started, stops = await harness(monkeypatch, ["Okay.", "open notepad"])
        await s.receive(mic(ScriptedDetector.NAME))
        # "Okay." is heard, then a pause long enough to end a real request.
        await feed(s, [SPEECH] * 10 + [QUIET] * 65, clock)
        await quiesce()
        assert started == [] and not stops, "a filler alone is not a task"
        assert len(stt.calls) == 1
        assert [k for k, _ in ws.kinds() if k == "error"] == []
        # A one second pause follows: still listening, not a task.
        await feed(s, [QUIET] * 50, clock)
        await quiesce()
        assert started == [] and s.wake_request is not None
        # Then the real request.
        await feed(s, [SPEECH] * 20 + [QUIET] * 65, clock)
        await quiesce()
        assert started == ["open notepad"] and not stops
        assert len(stt.calls) == 2
        assert [d for k, d in ws.kinds() if k == "wake.ended"] == [{"heard": True}]
        assert ws.kinds()[-1][0] == "wake.ended"

    asyncio.run(run())


def test_a_four_second_pause_before_speaking_is_still_captured(monkeypatch):
    clock = [1000.0]
    monkeypatch.setattr(wake_listen, "_monotonic", lambda: clock[0])

    async def run():
        s, ws, stt, started, _ = await harness(monkeypatch, ["open notepad"])
        await s.receive(mic(ScriptedDetector.NAME))
        await feed(s, [QUIET] * 200, clock)  # 4 s of silence after the name
        await quiesce()
        assert started == [] and s.wake_request is not None, "still waiting for the request"
        await feed(s, [SPEECH] * 20 + [QUIET] * 65, clock)
        await quiesce()
        assert started == ["open notepad"] and len(stt.calls) == 1
        assert ws.kinds()[-1] == ("wake.ended", {"heard": True})

    asyncio.run(run())


def test_a_real_request_ends_1_2_seconds_after_the_last_word(monkeypatch):
    clock = [1000.0]
    monkeypatch.setattr(wake_listen, "_monotonic", lambda: clock[0])

    async def run():
        s, ws, stt, started, _ = await harness(monkeypatch, ["open notepad"])
        await s.receive(mic(ScriptedDetector.NAME))
        await feed(s, [SPEECH] * 20, clock)  # 0.4 s of speech
        await feed(s, [QUIET] * 55, clock)  # 1.1 s silence: not yet
        await quiesce()
        assert started == [] and stt.calls == [] and s.wake_request is not None
        assert [k for k, _ in ws.kinds() if k == "wake.ended"] == []
        await feed(s, [QUIET] * 10, clock)  # 1.3 s in all
        await quiesce()
        assert started == ["open notepad"] and len(stt.calls) == 1
        assert ws.kinds()[-1] == ("wake.ended", {"heard": True})

    asyncio.run(run())


def test_a_long_request_is_cut_at_30_seconds(monkeypatch):
    clock = [1000.0]
    monkeypatch.setattr(wake_listen, "_monotonic", lambda: clock[0])

    async def run():
        s, ws, stt, started, _ = await harness(monkeypatch, ["scroll down"])
        await s.receive(mic(ScriptedDetector.NAME))
        await feed(s, [SPEECH] * (31 * 50), clock)  # 31 s without a pause
        await quiesce()
        assert started == ["scroll down"] and len(stt.calls) == 1
        assert len(stt.calls[0]) <= (wake_listen.MAX_REQUEST_S + 0.6) * RATE * 2
        assert any(k == "wake.ended" and d == {"heard": True} for k, d in ws.kinds())

    asyncio.run(run())


def test_the_name_alone_then_silence_ends_with_nothing_heard(monkeypatch):
    clock = [1000.0]
    monkeypatch.setattr(wake_listen, "_monotonic", lambda: clock[0])

    async def run():
        s, ws, stt, started, _ = await harness(monkeypatch, ["unused"])
        await s.receive(mic(ScriptedDetector.NAME))
        await feed(s, [QUIET] * (int(wake_listen.WAIT_S * 50) + 5), clock)
        await quiesce()
        assert stt.calls == [] and started == []
        assert ws.kinds()[-1] == ("wake.ended", {"heard": False})
        assert s.wake_request is None

    asyncio.run(run())


def test_a_filler_with_nothing_real_after_it_ends_quietly(monkeypatch):
    clock = [1000.0]
    monkeypatch.setattr(wake_listen, "_monotonic", lambda: clock[0])

    async def run():
        s, ws, stt, started, _ = await harness(monkeypatch, ["Okay."])
        await s.receive(mic(ScriptedDetector.NAME))
        await feed(s, [SPEECH] * 10 + [QUIET] * 65, clock)  # "Okay."
        await quiesce()
        assert len(stt.calls) == 1 and s.wake_request is not None
        await feed(s, [QUIET] * (int(wake_listen.WAIT_S * 50) + 5), clock)
        await quiesce()
        assert started == []
        assert ws.kinds()[-1] == ("wake.ended", {"heard": False})
        assert not [e for e in ws.events if e["type"] == "error"], "no error for a filler only"

    asyncio.run(run())


def test_words_said_while_the_filler_is_transcribed_are_kept(monkeypatch):
    """The person may go on talking while the filler's transcript is made:
    those words lead the recording that opens again."""
    clock = [1000.0]
    monkeypatch.setattr(wake_listen, "_monotonic", lambda: clock[0])

    async def run():
        slow = asyncio.Event()
        s, ws, stt, started, _ = await harness(monkeypatch, ["Okay.", "open notepad"], hold_first=slow)
        await s.receive(mic(ScriptedDetector.NAME))
        await feed(s, [SPEECH] * 10 + [QUIET] * 65, clock)
        await settle()  # the transcript of "Okay." is being made now
        assert s.transcription is not None and not s.transcription.done()
        await feed(s, [SPEECH] * 15, clock)  # "open notepad" starts meanwhile
        slow.set()
        await s.transcription
        await quiesce()
        assert s.wake_request is not None, "listening again with those words kept"
        await feed(s, [SPEECH] * 15 + [QUIET] * 65, clock)
        await quiesce()
        assert started == ["open notepad"]
        # The words said during the transcription lead the second recording.
        assert SPEECH * 15 in stt.calls[1]
        assert len(stt.calls[1]) >= 30 * len(SPEECH)

    asyncio.run(run())


def test_filler_rounds_end_after_the_cap_and_the_name_listens_again(monkeypatch):
    clock = [1000.0]
    monkeypatch.setattr(wake_listen, "_monotonic", lambda: clock[0])

    async def run():
        lines = ["Okay."] * (wake_listen.FILLER_ROUNDS + 1)
        s, ws, stt, started, _ = await harness(monkeypatch, lines)
        await s.receive(mic(ScriptedDetector.NAME))
        for _ in range(wake_listen.FILLER_ROUNDS):
            await feed(s, [SPEECH] * 10 + [QUIET] * 65, clock)
            await quiesce()
            assert s.wake_request is not None, "one more try for the real request"
        # The last filler ends the episode: the name listens again, no task.
        await feed(s, [SPEECH] * 10 + [QUIET] * 65, clock)
        await quiesce()
        assert started == []
        assert s.wake_request is None
        assert ws.kinds()[-1] == ("wake.ended", {"heard": False})
        # A detection after that still works: no cooldown for real speech.
        await s.receive(mic(ScriptedDetector.NAME))
        await feed(s, [SPEECH] * 10 + [QUIET] * 65, clock)
        await quiesce()
        assert stt.calls, "still transcribing"

    asyncio.run(run())
