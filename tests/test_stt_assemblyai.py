"""AssemblyAI streaming speech-to-text (audio/assemblyai.py) against local fakes:
a token endpoint on 127.0.0.1 and a Universal-Streaming v3 WebSocket on
127.0.0.1. No real key, no call to AssemblyAI."""

import asyncio
import json
from contextlib import asynccontextmanager
from urllib.parse import parse_qs, urlsplit

import pytest
from websockets.asyncio.server import serve

from freefall.audio import assemblyai
from freefall.audio.assemblyai import AssemblyAIStream, AssemblyAITranscription
from freefall.audio.stt import MissingSTTKey, make_stt
from freefall.audio.voice import stt_failure_reason
from freefall.config import Config
from freefall.server.session import _transcription_error
from test_server import HEADER, client, send, until

KEY = "test-assemblyai-key-not-real"
TOKEN = "temporary-token-1"
RATE = 24000


def voiced(ms, rate=RATE):
    return b"\x00\x10\x00\xf0" * (rate * ms // 1000 // 2)


def quiet(ms, rate=RATE):
    return b"\x00\x00" * (rate * ms // 1000)


class FakeAssemblyAI:
    """Mints tokens and transcribes: each binary frame grows a partial turn,
    Terminate finalizes it and ends the session."""

    def __init__(self, words=("open", "the", "mail"), token_status=200, close_code=None, turns=1):
        self.words, self.token_status, self.close_code, self.turns = list(words), token_status, close_code, turns
        self.token_requests: list[dict] = []
        self.sessions: list[dict] = []
        self.frames: list[int] = []  # bytes per binary frame

    async def token_server(self, reader, writer):
        head = await reader.readuntil(b"\r\n\r\n")
        lines = head.decode().split("\r\n")
        headers = {k.lower(): v.strip() for k, _, v in (h.partition(":") for h in lines[1:] if h)}
        body = await reader.readexactly(int(headers.get("content-length", "0")))
        self.token_requests.append({"line": lines[0], "headers": headers, "body": json.loads(body or b"{}")})
        if self.token_status == 200:
            out, status = json.dumps({"token": TOKEN, "expires_in_seconds": 60}).encode(), "200 OK"
        else:
            out, status = b'{"error": "Invalid API key"}', f"{self.token_status} Unauthorized"
        writer.write(
            f"HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {len(out)}\r\n"
            "connection: close\r\n\r\n".encode()
            + out
        )
        await writer.drain()
        writer.close()

    async def stream_server(self, ws):
        req = ws.request
        self.sessions.append(
            {
                "path": urlsplit(req.path).path,
                "query": parse_qs(urlsplit(req.path).query),
                "auth": req.headers.get("Authorization"),
                "terminated": False,
            }
        )
        if req.headers.get("Authorization") != TOKEN:
            await ws.close(1008, "Invalid token")
            return
        if self.close_code:
            await ws.close(self.close_code, "closing")
            return
        await ws.send(json.dumps({"type": "Begin", "id": "sess-1", "expires_at": 0}))
        n = 0
        async for msg in ws:
            if isinstance(msg, bytes):
                self.frames.append(len(msg))
                n += 1
                said = " ".join(self.words[: min(len(self.words), n)])
                await ws.send(json.dumps({"type": "Turn", "turn_order": 0, "end_of_turn": False, "transcript": said}))
                continue
            if json.loads(msg).get("type") == "Terminate":
                self.sessions[-1]["terminated"] = True
                await ws.send(
                    json.dumps(
                        {
                            "type": "Turn",
                            "turn_order": 0,
                            "end_of_turn": True,
                            "turn_is_formatted": True,
                            "transcript": " ".join(self.words).capitalize() + ".",
                        }
                    )
                )
                for i in range(1, self.turns):
                    await ws.send(
                        json.dumps({"type": "Turn", "turn_order": i, "end_of_turn": True, "transcript": f"Part {i}."})
                    )
                await ws.send(json.dumps({"type": "Termination", "audio_duration_seconds": 1}))
                await ws.close()
                return


@asynccontextmanager
async def fake(**kw):
    f = FakeAssemblyAI(**kw)
    token = await asyncio.start_server(f.token_server, "127.0.0.1", 0)
    async with serve(f.stream_server, "127.0.0.1", 0) as ws_server:
        tport = token.sockets[0].getsockname()[1]
        wport = ws_server.sockets[0].getsockname()[1]
        f.stream_url = f"http://127.0.0.1:{wport}/v3"
        f.token_url = f"http://127.0.0.1:{tport}/v1"
        try:
            yield f
        finally:
            token.close()


def stt_for(f, language="", key=KEY, model=""):
    return AssemblyAITranscription(model, key, f.stream_url, f.token_url, language)


def test_batch_transcribe_mints_a_token_and_streams_with_it_never_the_key():
    async def run():
        async with fake() as f:
            stt = stt_for(f)
            text = await stt.transcribe(voiced(1000), RATE)
            return f, text, stt

    f, text, stt = asyncio.run(run())
    assert text == "Open the mail."
    [tok] = f.token_requests
    assert tok["line"].startswith("POST /v1/token ")
    assert tok["headers"]["authorization"] == KEY
    assert tok["body"]["product"] == "streaming"
    assert 1 <= tok["body"]["expires_in_seconds"] <= 600
    assert 60 <= tok["body"]["max_session_duration_seconds"] <= 10800
    [sess] = f.sessions
    assert sess["auth"] == TOKEN and sess["terminated"]
    assert sess["path"] == "/v3/ws"
    assert sess["query"]["speech_model"] == [assemblyai.DEFAULT_MODEL]
    assert sess["query"]["encoding"] == ["pcm_s16le"] and sess["query"]["sample_rate"] == ["16000"]
    assert "language_codes" not in sess["query"]
    assert KEY not in json.dumps(f.sessions)
    # 1 s at 24 kHz is 1 s at 16 kHz, sent in frames of 20 to 1000 ms.
    assert sum(f.frames) == 16000 * 2
    assert all(16000 * 2 * 20 // 1000 <= n <= 16000 * 2 for n in f.frames)
    assert stt.last_session == "sess-1"


def test_turns_join_in_order():
    async def run():
        async with fake(turns=3) as f:
            return await stt_for(f).transcribe(voiced(300), RATE)

    assert asyncio.run(run()) == "Open the mail. Part 1. Part 2."


@pytest.mark.parametrize("language, sent", [("es", ['["es"]']), ("pt-BR", ['["pt"]']), ("pl", None), ("", None)])
def test_language_steers_only_when_the_model_takes_it(language, sent):
    async def run():
        async with fake() as f:
            await stt_for(f, language).transcribe(voiced(200), RATE)
            return f.sessions[0]["query"].get("language_codes")

    assert asyncio.run(run()) == sent


def test_push_to_talk_streams_while_recording_and_quiet_alone_sends_nothing():
    async def run():
        async with fake() as f:
            stt = stt_for(f)
            s = stt.stream(RATE)
            for _ in range(25):  # 1 s of quiet: nothing opens
                s.feed(quiet(40))
            await asyncio.sleep(0.05)
            assert not s.started and f.token_requests == []
            for _ in range(25):  # 1 s of speech: the session opens and audio flows before the end
                s.feed(voiced(40))
                await asyncio.sleep(0.005)
            for _ in range(50):
                if f.frames:
                    break
                await asyncio.sleep(0.02)
            assert f.frames, "audio is sent while the person is still talking"
            text = await s.take()
            return f, text

    f, text = asyncio.run(run())
    assert text == "Open the mail."
    # Speech plus at most PREROLL_S of the quiet before it.
    sent_s = sum(f.frames) / 2 / 16000
    assert 1.0 <= sent_s <= 1.0 + assemblyai.PREROLL_S + 0.05


def test_a_quiet_recording_never_connects():
    async def run():
        async with fake() as f:
            s = stt_for(f).stream(RATE)
            for _ in range(10):
                s.feed(quiet(40))
            return f, await s.take()

    f, text = asyncio.run(run())
    assert text == "" and f.token_requests == [] and f.sessions == []


def test_a_rejected_key_fails_with_its_status_and_the_stream_falls_back():
    async def run():
        async with fake(token_status=401) as f:
            stt = stt_for(f)
            with pytest.raises(assemblyai.AssemblyAIError) as exc:
                await stt.transcribe(voiced(200), RATE)
            s = stt.stream(RATE)
            s.feed(voiced(200))
            fallback = await s.take()
            return f, exc.value, fallback

    f, err, fallback = asyncio.run(run())
    assert fallback is None  # the session then transcribes the whole recording, which reports it
    assert stt_failure_reason(err) == "HTTP 401"
    assert _transcription_error("assemblyai:x", err) == "Transcription failed (HTTP 401)."
    assert f.sessions == []  # no WebSocket without a token


def test_a_closed_stream_names_its_close_code():
    async def run():
        async with fake(close_code=3007) as f:
            with pytest.raises(assemblyai.AssemblyAIError) as exc:
                await stt_for(f).transcribe(voiced(200), RATE)
            return exc.value

    err = asyncio.run(run())
    assert "close code 3007" in str(err)
    assert _transcription_error("assemblyai:x", err) == "Transcription failed (code 3007)."


def test_no_key_raises_before_anything_is_sent():
    stt = AssemblyAITranscription("", None, "http://127.0.0.1:9/v3", "http://127.0.0.1:9/v1")
    assert stt.key_missing
    with pytest.raises(MissingSTTKey) as exc:
        asyncio.run(stt.transcribe(voiced(100), RATE))
    assert exc.value.vendor_label == "AssemblyAI"


def test_make_stt_reads_the_assemblyai_key_and_endpoints(monkeypatch):
    monkeypatch.setenv("ASSEMBLYAI_API_KEY", KEY)
    stt = make_stt("assemblyai", Config(stt_language="fr"))
    assert stt.name == f"assemblyai:{assemblyai.DEFAULT_MODEL}"
    assert stt.url().startswith("wss://streaming.assemblyai.com/v3/ws?")
    assert stt.token_url == "https://token.assemblyai.com/v1"
    assert stt.params()["language_codes"] == '["fr"]'
    assert not stt.key_missing


def test_groq_defaults_to_whisper_large_v3_turbo_on_groq(monkeypatch):
    monkeypatch.setenv("GROQ_API_KEY", "test-groq-key")
    stt = make_stt("groq", Config(stt_language="de"))
    assert stt.name == "groq:whisper-large-v3-turbo"
    assert stt.base_url == "https://api.groq.com/openai/v1"
    assert stt.form() == {"model": "whisper-large-v3-turbo", "response_format": "json", "language": "de"}
    assert not stt.key_missing


def test_session_streams_push_to_talk_and_starts_the_task(monkeypatch):
    async def run():
        async with fake() as f:
            async with client() as (ws, s):
                s.cfg.stt = "assemblyai:" + assemblyai.DEFAULT_MODEL
                s.cfg.base_urls["assemblyai"] = f.stream_url
                s.cfg.base_urls["assemblyai-token"] = f.token_url
                monkeypatch.setenv("ASSEMBLYAI_API_KEY", KEY)
                seq = 1
                for chunk in (quiet(200), voiced(600)):
                    for i in range(0, len(chunk), 1920):
                        await ws.send(HEADER.pack(2, 0, seq) + chunk[i : i + 1920])
                        seq += 1
                        await asyncio.sleep(0.002)
                for _ in range(100):
                    if f.frames:
                        break
                    await asyncio.sleep(0.02)
                assert f.frames, "streamed before release"
                await send(ws, "input.audio.end")
                await until(ws, "task.updated", title="Open the mail.")
                return f

    f = asyncio.run(run())
    assert len(f.sessions) == 1 and len(f.token_requests) == 1


def test_session_without_an_assemblyai_key_says_so(monkeypatch):
    async def run():
        async with client() as (ws, s):
            s.cfg.stt = "assemblyai:" + assemblyai.DEFAULT_MODEL
            monkeypatch.setattr(Config, "api_key", lambda self, vendor: None)
            await ws.send(HEADER.pack(2, 0, 1) + voiced(200))
            await send(ws, "input.audio.end")
            return (await until(ws, "error", code="audio"))["message"]

    message = asyncio.run(run())
    assert "AssemblyAI" in message and message.endswith("See Settings.")


def test_a_dropped_recording_closes_its_stream():
    async def run():
        async with fake() as f:
            s = stt_for(f).stream(RATE)
            s.feed(voiced(200))
            for _ in range(100):
                if f.sessions:
                    break
                await asyncio.sleep(0.02)
            s.cancel()
            await asyncio.sleep(0.1)
            return f, s

    f, s = asyncio.run(run())
    assert not s.started
    assert f.sessions and not f.sessions[0]["terminated"]


def test_stream_with_an_odd_chunk_keeps_every_sample():
    # 24 kHz -> 16 kHz takes whole triples; a chunk of 1001 samples carries two over.
    s = AssemblyAIStream(
        AssemblyAITranscription("", KEY, "http://127.0.0.1:9/v3", "http://127.0.0.1:9/v1"), RATE, wait_for_speech=False
    )
    s._start = lambda: None  # no network in this test
    s.feed(b"\x01\x00" * 1001)
    s.feed(b"\x01\x00" * 2)
    assert len(s._out) == 2 * 1002 * 2 // 3


def test_the_request_after_the_wake_word_streams_too(monkeypatch):
    from test_wake import QUIET, SPEECH, ScriptedDetector, mic, new_session, settle

    from freefall.server import wake_listen

    monkeypatch.setattr(wake_listen, "WAKE_SOUND_WAIT_S", 0.2)
    monkeypatch.setenv("ASSEMBLYAI_API_KEY", KEY)
    started = []

    async def run():
        async with fake() as f:
            s, ws = await new_session(monkeypatch)
            s.cfg.stt = "assemblyai:" + assemblyai.DEFAULT_MODEL
            s.cfg.base_urls["assemblyai"] = f.stream_url
            s.cfg.base_urls["assemblyai-token"] = f.token_url

            async def start(text, **kw):
                started.append(text)

            monkeypatch.setattr(s, "start", start)
            await s.receive(json.dumps({"type": "wake.start", "data": {"words": ["Heffy"]}}))
            await s.receive(mic(ScriptedDetector.NAME))
            for c in [SPEECH] * 20:
                await s.receive(mic(c))
                await asyncio.sleep(0.005)
            for _ in range(100):
                if f.frames:
                    break
                await asyncio.sleep(0.02)
            assert f.frames, "the request streams while it is said"
            for c in [QUIET] * 40:
                await s.receive(mic(c))
            await settle()
            await s.receive(json.dumps({"type": "wake.sound", "data": {"sound": "silent"}}))
            if s.transcription:
                await asyncio.wait_for(s.transcription, 5)
            await settle()
            return f

    f = asyncio.run(run())
    assert started == ["Open the mail."]
    assert len(f.sessions) == 1 and f.sessions[0]["terminated"]


def test_a_wake_word_with_nothing_after_it_sends_nothing(monkeypatch):
    from test_wake import QUIET, ScriptedDetector, mic, new_session, settle

    from freefall.server import wake_listen

    monkeypatch.setattr(wake_listen, "WAIT_S", 0.5)
    monkeypatch.setenv("ASSEMBLYAI_API_KEY", KEY)

    async def run():
        async with fake() as f:
            s, ws = await new_session(monkeypatch)
            s.cfg.stt = "assemblyai:" + assemblyai.DEFAULT_MODEL
            s.cfg.base_urls["assemblyai"] = f.stream_url
            s.cfg.base_urls["assemblyai-token"] = f.token_url
            await s.receive(json.dumps({"type": "wake.start", "data": {"words": ["Heffy"]}}))
            await s.receive(mic(ScriptedDetector.NAME))
            for c in [QUIET] * 40:
                await s.receive(mic(c))
            await settle()
            await asyncio.sleep(0.1)
            return f, [e["data"] for e in ws.events if e["type"] == "wake.ended"]

    f, ended = asyncio.run(run())
    assert ended == [{"heard": False}]
    assert f.token_requests == [] and f.sessions == []
