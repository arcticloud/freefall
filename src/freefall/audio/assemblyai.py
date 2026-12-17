"""AssemblyAI speech-to-text over its streaming WebSocket (Universal-Streaming v3).

Spec: assemblyai:<speech_model>, default assemblyai-stt-3-7-realtime-agent.

The brain owns the key (SECURITY.md): it trades ASSEMBLYAI_API_KEY for a
short-lived token at the token host (POST /v1/token, product "streaming"),
and only that token opens the WebSocket. Audio goes as 16 kHz mono PCM16 in
100 ms binary frames; the server answers with Turn messages (partial, then
end_of_turn), and {"type": "Terminate"} finalizes the open turn before a
Termination message closes the session.

Push to talk and the request after the wake word stream while the person is
still talking (`stream()`): by the time the keys are released most of the
speech is already transcribed, and Terminate only finalizes the last words.
The stream opens only once the recording has sound above the silence
threshold, so holding the keys in a quiet room sends nothing. `transcribe()`
is the batch fallback for a finished recording (the CLI, a stream that
failed): the same WebSocket, fed faster than real time (the server takes it
at about 1.25x real time).

Live mode does not use this: it streams to its own model.
"""

from __future__ import annotations

import asyncio
import json
import logging
import math
import time
from urllib.parse import urlencode

import httpx

from ..providers._http import _safe_error_text, client
from .stt import MissingSTTKey, normalize_language
from .utterance import heard_speech

log = logging.getLogger("freefall.stt")

VENDOR = "assemblyai"
DEFAULT_MODEL = "assemblyai-stt-3-7-realtime-agent"
RATE = 16000  # what the WebSocket is opened for (encoding pcm_s16le)
CHUNK_MS = 100  # the server takes 20 to 1000 ms per frame; 50 to 100 recommended
MIN_CHUNK_MS = 20
TOKEN_TTL_S = 60  # the token must open its session within this (1 to 600)
SESSION_MAX_S = 300  # what the token's session may last (60 to 10800); push to talk stops at 120 s
SERVER_SPEED = 1.25  # the server works through buffered audio at about this times real time
FINAL_WAIT_S = 5.0  # after the last audio is through, how long Terminate may take
CONNECT_TIMEOUT_S = 10.0
PREROLL_S = 1.0  # quiet kept before the first sound, so the first word is whole
IDLE_S = 20.0  # no audio and no end this long: the recording was lost, close the session

# The languages its streaming models take for `language_codes` (API reference,
# December 2026). Any other spoken language is left to the model to detect.
LANGUAGES = frozenset(
    "af ar yue ca da nl en et fi fr gl de he hi it ja ko zh mr no nn fa pt ro ru es sv tr ur vi xh zu".split()
)

# WebSocket close codes (AssemblyAI streaming network requirements).
CLOSE_REASONS = {
    1008: "refused the key or the account",
    1011: "had a server error",
    3005: "had a server error",
    3006: "refused a message",
    3007: "got audio in the wrong size or too fast",
    3008: "reached its session limit",
}


class AssemblyAIError(RuntimeError):
    """The streaming session failed. The message has a status or close code,
    never the server's text about the audio."""


class AssemblyAITranscription:
    vendor = VENDOR
    streams = True  # server/session.py streams push to talk through stream()

    def __init__(self, model: str, api_key: str | None, stream_url: str, token_url: str, language: str = ""):
        self.model = model or DEFAULT_MODEL
        self.name = f"{VENDOR}:{self.model}"
        self._key = api_key
        self.stream_url = stream_url.rstrip("/")
        self.token_url = token_url.rstrip("/")
        self.language = normalize_language(language)
        self.last_ms = 0.0
        self.last_session = ""  # the Begin id of the last session (support asks for it)

    @property
    def key_missing(self) -> bool:
        return not self._key

    def params(self) -> dict[str, str]:
        p = {"speech_model": self.model, "encoding": "pcm_s16le", "sample_rate": str(RATE)}
        if self.language in LANGUAGES:
            p["language_codes"] = json.dumps([self.language])
        return p

    def url(self) -> str:
        base = self.stream_url
        if base.startswith("https://"):
            base = "wss://" + base.removeprefix("https://")
        elif base.startswith("http://"):
            base = "ws://" + base.removeprefix("http://")  # a loopback test server (config.check_base_url)
        return f"{base}/ws?{urlencode(self.params())}"

    async def token(self) -> str:
        """A temporary token for one session. The key goes to the token host
        only, never into a URL or the WebSocket."""
        if self.key_missing:
            raise MissingSTTKey(self.name)
        resp = await client(self.token_url).post(
            f"{self.token_url}/token",
            headers={"authorization": self._key, "content-type": "application/json"},
            json={
                "product": "streaming",
                "expires_in_seconds": TOKEN_TTL_S,
                "max_session_duration_seconds": SESSION_MAX_S,
            },
            timeout=httpx.Timeout(10.0),
        )
        if resp.status_code >= 400:
            raise AssemblyAIError(f"STT token HTTP {resp.status_code}: {_safe_error_text(resp.content, 200)}")
        try:
            token = resp.json()["token"]
        except (ValueError, KeyError, TypeError):
            token = None
        if not isinstance(token, str) or not token:
            raise AssemblyAIError("STT token answer had no token")
        return token

    def stream(self, rate: int, wait_for_speech: bool = True) -> AssemblyAIStream:
        if self.key_missing:
            raise MissingSTTKey(self.name)
        return AssemblyAIStream(self, rate, wait_for_speech)

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        if self.key_missing:
            raise MissingSTTKey(self.name)
        t0 = time.perf_counter()
        s = AssemblyAIStream(self, rate, wait_for_speech=False)
        try:
            s.feed(pcm)
            text = await s.finish()
        finally:
            s.cancel()
        self.last_ms = (time.perf_counter() - t0) * 1000
        return text


class AssemblyAIStream:
    """One recording, streamed while it is recorded.

    feed(chunk, audio) for each chunk as it arrives (`audio`, the recording
    so far, is not needed: the stream keeps what it has not sent); take() when
    it ends: the transcript, "" when nothing above silence was heard, or None
    when the stream failed (the caller then transcribes the whole recording);
    cancel() when the recording is thrown away. Same shape as
    audio/early.EarlyTranscriber, so the session handles both alike."""

    def __init__(self, stt: AssemblyAITranscription, rate: int, wait_for_speech: bool = True):
        if rate <= 0:
            raise ValueError("bad sample rate")
        self.stt = stt
        self.rate = rate
        self._block = rate // math.gcd(rate, RATE)  # input samples that map to whole output samples
        self._carry = b""  # input not resampled yet (less than one block)
        self._out = bytearray()  # 16 kHz audio not sent yet
        self._open = not wait_for_speech  # sound was heard: the session may open
        self._ended = False
        self._wake = asyncio.Event()
        self._task: asyncio.Task | None = None
        self._turns: dict[int, str] = {}
        self._sent_s = 0.0  # audio sent so far
        self._first_send: float | None = None
        self.error: BaseException | None = None

    @property
    def started(self) -> bool:
        return self._task is not None

    def _resample(self, chunk: bytes) -> bytes:
        from .sources import resample

        data = self._carry + chunk
        whole = len(data) - len(data) % (2 * self._block)
        self._carry = data[whole:]
        return resample(data[:whole], self.rate, RATE) if whole else b""

    def feed(self, chunk: bytes, audio=None) -> None:
        if self._ended or not chunk:
            return
        self._out += self._resample(bytes(chunk))
        if not self._open:
            if not heard_speech(bytes(chunk), self.rate):
                # Quiet before any sound: keep only the last moment of it.
                keep = int(PREROLL_S * RATE) * 2
                if len(self._out) > keep:
                    del self._out[: len(self._out) - keep]
                return
            self._open = True
        self._start()
        self._wake.set()

    def _start(self) -> None:
        if self._task is not None:
            return
        try:
            loop = asyncio.get_running_loop()
        except RuntimeError:
            return  # no event loop: take() gives None and the caller transcribes
        self._task = loop.create_task(self._run())

    def _chunk(self, final: bool) -> bytes | None:
        n = RATE * CHUNK_MS // 1000 * 2
        if len(self._out) >= n:
            out = bytes(self._out[:n])
            del self._out[:n]
            return out
        if final and self._out:
            out = bytes(self._out)
            self._out.clear()
            short = RATE * MIN_CHUNK_MS // 1000 * 2 - len(out)
            return out + b"\x00" * short if short > 0 else out  # the server refuses frames under 20 ms
        return None

    async def _run(self) -> str:
        from websockets.asyncio.client import connect
        from websockets.exceptions import ConnectionClosed, InvalidStatus

        from ..config import ws_proxy
        from ..net import ssl_context

        token = await self.stt.token()
        url = self.stt.url()
        try:
            async with connect(
                url,
                additional_headers={"Authorization": token},
                ssl=ssl_context() if url.startswith("wss://") else None,
                proxy=ws_proxy(url),
                open_timeout=CONNECT_TIMEOUT_S,
                max_size=1 << 20,
            ) as ws:
                reader = asyncio.ensure_future(self._read(ws))
                try:
                    while True:
                        if reader.done():
                            await reader  # closed early: raises why
                            raise AssemblyAIError("AssemblyAI ended the session early")
                        chunk = self._chunk(self._ended)
                        if chunk is not None:
                            if self._first_send is None:
                                self._first_send = time.monotonic()
                            await ws.send(chunk)
                            self._sent_s += len(chunk) / 2 / RATE
                            continue
                        if self._ended:
                            break
                        self._wake.clear()
                        waiter = asyncio.ensure_future(self._wake.wait())
                        done, _ = await asyncio.wait(
                            {waiter, reader}, timeout=IDLE_S, return_when=asyncio.FIRST_COMPLETED
                        )
                        waiter.cancel()
                        if not done:
                            # Nobody feeds or ends it (a dropped recording):
                            # never keep a billed session open.
                            raise AssemblyAIError("no audio for a while, session closed")
                    await ws.send(json.dumps({"type": "Terminate"}))
                    # The server is through the audio about when real time or
                    # its 1.25x catch-up says, whichever is later.
                    done_at = (self._first_send or time.monotonic()) + self._sent_s / SERVER_SPEED
                    wait = max(0.0, done_at - time.monotonic()) + FINAL_WAIT_S
                    try:
                        async with asyncio.timeout(wait):
                            await asyncio.shield(reader)
                    except TimeoutError:
                        if not self._turns:
                            raise AssemblyAIError("AssemblyAI did not finish the transcript in time") from None
                        log.warning("assemblyai: no Termination in %.1f s, using the turns so far", wait)
                finally:
                    reader.cancel()
                    await asyncio.gather(reader, return_exceptions=True)
        except InvalidStatus as exc:
            raise AssemblyAIError(f"STT stream HTTP {exc.response.status_code}") from None
        except ConnectionClosed as exc:
            raise _closed(exc) from None
        return self.text

    async def _read(self, ws) -> None:
        from websockets.exceptions import ConnectionClosedOK

        try:
            async for raw in ws:
                if isinstance(raw, bytes):
                    continue
                try:
                    msg = json.loads(raw)
                except ValueError:
                    continue
                if not isinstance(msg, dict):
                    continue
                kind = msg.get("type")
                if kind == "Begin":
                    self.stt.last_session = str(msg.get("id", ""))[:64]
                elif kind == "Turn":
                    order = msg.get("turn_order")
                    if isinstance(order, int) and isinstance(msg.get("transcript"), str):
                        self._turns[order] = msg["transcript"]
                elif kind == "Termination":
                    return
                elif "error" in msg:
                    raise AssemblyAIError("AssemblyAI reported an error in the session")
        except ConnectionClosedOK:
            return
        # The socket closed with a non-error code before Termination.

    @property
    def text(self) -> str:
        return " ".join(t.strip() for _, t in sorted(self._turns.items()) if t.strip())

    async def finish(self) -> str:
        """End the recording and wait for the transcript. Raises on failure."""
        self._ended = True
        if not self._open:
            self.cancel()
            return ""  # nothing above silence: nothing was sent
        self._start()
        self._wake.set()
        if self._task is None:
            raise AssemblyAIError("no event loop to stream on")
        return await self._task

    async def take(self) -> str | None:
        try:
            return await self.finish()
        except asyncio.CancelledError:
            raise
        except Exception as exc:
            self.error = exc
            log.warning("assemblyai: stream failed (%s), transcribing the whole recording", type(exc).__name__)
            return None

    def cancel(self) -> None:
        self._ended = True
        task, self._task = self._task, None
        if task is not None:
            if task.done():
                if not task.cancelled():
                    task.exception()  # retrieved: no "never retrieved" warning
            else:
                task.cancel()


def _closed(exc) -> AssemblyAIError:
    rcvd = getattr(exc, "rcvd", None)
    code = getattr(rcvd, "code", None)
    if code is None:
        return AssemblyAIError("AssemblyAI closed the connection")
    why = CLOSE_REASONS.get(code, "closed the stream")
    return AssemblyAIError(f"AssemblyAI {why} (close code {code})")
