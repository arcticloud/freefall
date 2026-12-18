"""Pluggable speech-to-text. Specs:

  openai:<model>          OpenAI /v1/audio/transcriptions (e.g. gpt-4o-mini-transcribe)
  groq:<model>            Groq's OpenAI-compatible endpoint (whisper-large-v3-turbo)
  assemblyai:<model>      AssemblyAI: upload, transcribe, poll, then delete (assemblyai-stt-3-7)
  deepgram:<model>        Deepgram /v1/listen, pre-recorded (nova-3)
  custom-stt:<model>      an OpenAI-compatible transcription server the user names with
                          stt_base_url (--stt-base-url); its key is optional
  gemini:<model>          Google Gemini generateContent with inline WAV audio
  whisper-local[:<model>] a Whisper server on this Mac (whisper.cpp or faster-whisper),
                          loopback only: the audio never leaves the machine (README: Voice that stays on your Mac)
  openai-compatible:<model> a local or self-hosted server; the key is optional
  deepseek:asr            DeepSeek /v1/tools/asr (one model, up to 120 s per request;
                          only when DeepSeek is the model, see cli.serve_notes)
  parakeet:v3, canary:180m-flash, whisper:small, whisper:turbo
                          a speech model on this computer, no key (audio/local_speech.py)
  fake:<text>             returns fixed text (tests)

`stt_language` (config, `--stt-language`) is an ISO 639-1 code such as "es"
sent as the transcription `language` (Gemini: named in its prompt); empty
means the service detects it.
"""

from __future__ import annotations

import asyncio
import base64
import io
import ipaddress
import math
import re
import sys
import time
import wave
from typing import Protocol

import httpx

from ..brand import words
from ..config import Config, split_spec
from ..providers._http import _safe_error_text, client
from .local_speech import LocalSpeechError, LocalTranscription, is_local

LOCAL_VENDOR = "whisper-local"
LOCAL_RATE = 16000  # what Whisper models take; resampling here keeps the server simple
LOCAL_DEFAULT_MODEL = "whisper-1"  # whisper.cpp ignores the name; faster-whisper servers want a real one

# Codes for the languages the docs and the app offer. Any ISO 639-1 code works.
LANGUAGES = {
    "en": "English",
    "es": "Spanish",
    "fr": "French",
    "de": "German",
    "pt": "Portuguese",
    "ar": "Arabic",
    "hi": "Hindi",
    "zh": "Chinese",
    "ja": "Japanese",
    "ko": "Korean",
    "ru": "Russian",
    "it": "Italian",
    "nl": "Dutch",
    "pl": "Polish",
    "tr": "Turkish",
    "uk": "Ukrainian",
}
_CODE = re.compile(r"^[a-z]{2,3}$")


def normalize_language(code: str | None) -> str:
    """ "es", "ES", "pt-BR", "pt_BR" -> "es", "es", "pt", "pt". "" or "auto" -> "".

    Whisper takes the bare ISO 639-1 code; the region only matters to the
    planner, which reads the same language either way."""
    raw = (code or "").strip().lower().replace("_", "-")
    if raw in {"", "auto", "detect"}:
        return ""
    base = raw.split("-", 1)[0]
    if not _CODE.match(base):
        raise ValueError(f"unknown language {code!r}: use an ISO 639-1 code such as es, fr or pt-BR, or auto")
    return base


def language_name(code: str | None) -> str:
    base = normalize_language(code)
    return LANGUAGES.get(base, base)


VENDOR_LABELS = {
    "openai": "OpenAI",
    "groq": "Groq",
    "deepseek": "DeepSeek",
    "gemini": "Gemini",
    "assemblyai": "AssemblyAI",
    "deepgram": "Deepgram",
    "custom-stt": "your speech server",
}
# The model a vendor gets when the spec names none ("groq" alone).
DEFAULT_MODELS = {
    "openai": "gpt-4o-mini-transcribe",
    "groq": "whisper-large-v3-turbo",
    "assemblyai": "assemblyai-stt-3-7",
    "deepgram": "nova-3",
}
# The most audio a service takes in one request, as its own documentation
# states it (checked before anything is sent; push to talk can run long):
# OpenAI and Groq's free tier take files up to 25 MB, AssemblyAI audio up to
# 10 hours (capped here at what a spoken request can be), Deepgram 2 GB.
MAX_BYTES = {"openai": 25 * 1000 * 1000, "groq": 25 * 1000 * 1000}
MAX_SECONDS = 600.0  # ten minutes: longer is not a request said to Heffy


class MissingSTTKey(RuntimeError):
    """The configured speech-to-text vendor has no key."""

    def __init__(self, name: str):
        super().__init__(f"no API key for STT {name}")
        vendor = split_spec(name)[0]
        self.vendor_label = VENDOR_LABELS.get(vendor, vendor)


def missing_key(stt: object) -> bool:
    """True when `stt` would refuse every utterance for want of a key, so a
    caller can say so before recording instead of after each utterance.
    Local, scripted and keyless backends have no key to miss. The backends'
    own transcribe() checks the same `key_missing`, so the two never disagree."""
    return getattr(stt, "key_missing", False) is True


class STT(Protocol):
    name: str

    async def transcribe(self, pcm: bytes, rate: int) -> str: ...


def pcm_to_wav(pcm: bytes, rate: int) -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(pcm)
    return buf.getvalue()


# Local OpenAI-compatible servers (LiteLLM, vLLM, faster-whisper-server, ...)
# often run without a key, like the openai-compatible planner provider.
KEYLESS_VENDORS = {"openai-compatible", "custom-stt"}


class OpenAITranscription:
    def __init__(self, model: str, api_key: str | None, base_url: str, vendor: str = "openai", language: str = ""):
        self.model = model
        self.vendor = vendor
        self.name = f"{vendor}:{model}"
        self._key = api_key
        self.base_url = base_url
        self.language = normalize_language(language)
        self.last_ms = 0.0
        self.last_request: dict[str, str] = {}  # form fields of the last call (tests, logs); never the key

    def form(self) -> dict[str, str]:
        data = {"model": self.model, "response_format": "json"}
        if self.language:
            data["language"] = self.language
        return data

    @property
    def key_missing(self) -> bool:
        return not self._key and self.vendor not in KEYLESS_VENDORS

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        if self.key_missing:
            raise MissingSTTKey(self.name)
        wav = pcm_to_wav(pcm, rate)
        limit = MAX_BYTES.get(self.vendor)
        if limit and len(wav) > limit:
            raise AudioTooLong(VENDOR_LABELS.get(self.vendor, self.vendor), pcm_seconds(pcm, rate), limit / (2 * rate))
        t0 = time.perf_counter()
        data = self.form()
        self.last_request = data
        resp = await client(self.base_url).post(
            f"{self.base_url}/audio/transcriptions",
            headers={"authorization": f"Bearer {self._key}"} if self._key else {},
            data=data,
            files={"file": ("audio.wav", wav, "audio/wav")},
            timeout=httpx.Timeout(30.0),
        )
        self.last_ms = (time.perf_counter() - t0) * 1000
        if resp.status_code >= 400:
            raise RuntimeError(f"STT HTTP {resp.status_code}: {_safe_error_text(resp.content, 200)}")
        return (resp.json().get("text") or "").strip()


class GeminiTranscription:
    _PROMPT = "Transcribe this audio verbatim. Return only the spoken words, or an empty string if there is no speech."

    def __init__(self, model: str, api_key: str | None, base_url: str, language: str = ""):
        self.model = (model or "gemini-3.5-flash-lite").removeprefix("models/")
        self.name = f"gemini:{self.model}"
        self._key = api_key
        self.base_url = base_url
        self.language = normalize_language(language)
        self.last_ms = 0.0

    @property
    def prompt(self) -> str:
        if not self.language:
            return self._PROMPT
        return f"The speaker uses {language_name(self.language)}. " + self._PROMPT

    @property
    def key_missing(self) -> bool:
        return not self._key

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        if self.key_missing:
            raise MissingSTTKey(self.name)
        audio_b64 = base64.b64encode(pcm_to_wav(pcm, rate)).decode("ascii")
        payload = {
            "contents": [
                {
                    "role": "user",
                    "parts": [
                        {"inline_data": {"mime_type": "audio/wav", "data": audio_b64}},
                        {"text": self.prompt},
                    ],
                }
            ],
            "generationConfig": {"temperature": 0.0, "maxOutputTokens": 256},
        }
        t0 = time.perf_counter()
        resp = await client(self.base_url).post(
            f"{self.base_url}/models/{self.model}:generateContent",
            headers={"x-goog-api-key": self._key, "content-type": "application/json"},
            json=payload,
            timeout=httpx.Timeout(30.0),
        )
        self.last_ms = (time.perf_counter() - t0) * 1000
        if resp.status_code >= 400:
            raise RuntimeError(f"STT HTTP {resp.status_code}: {_safe_error_text(resp.content, 200)}")
        parts = [
            part.get("text", "")
            for cand in resp.json().get("candidates", [])
            for part in cand.get("content", {}).get("parts", [])
            if part.get("text") and not part.get("thought")
        ]
        return "".join(parts).strip()


class LocalURLError(ValueError):
    """The local speech-to-text URL is not a loopback address."""


def loopback_url(url: str) -> str:
    """The base URL if it points at this Mac's loopback interface, else raise.

    Only literal 127.0.0.0/8 or ::1 pass: a name such as "localhost" could be
    pointed elsewhere in /etc/hosts, and anything else would send the audio
    off the Mac."""
    try:
        u = httpx.URL(url)
    except Exception as exc:
        raise LocalURLError(f"bad local speech-to-text URL {url!r}") from exc
    if u.scheme not in {"http", "https"} or not u.host:
        raise LocalURLError(f"local speech-to-text URL must be http://127.0.0.1:PORT/v1, got {url!r}")
    try:
        ok = ipaddress.ip_address(u.host).is_loopback
    except ValueError:
        ok = False
    if not ok:
        raise LocalURLError(
            f"local speech-to-text must listen on 127.0.0.1 ({words().computer} only), got host {u.host!r}"
        )
    if u.userinfo:
        raise LocalURLError("local speech-to-text URL must not carry a user name or password")
    return str(u).rstrip("/")


def no_whisper_detail(where: str, exc: BaseException) -> str:
    """The full words when no local Whisper server answers (brain.log and
    the app's Voice settings), in the platform's own terms."""
    w = words()
    head = f"No local Whisper server answers at {where} ({type(exc).__name__})."
    if sys.platform == "darwin":
        return (
            f"{head} Start it as in the README section Voice that stays on your Mac, pick a speech model on "
            f"{w.computer}, or turn off Voice stays on this Mac in Settings > Voice."
        )
    return f"{head} Start the Whisper server again, or pick a speech model on {w.computer} in Settings > Voice."


class LocalWhisper(OpenAITranscription):
    """OpenAI-compatible transcription on a Whisper server bound to loopback.

    Audio stays on this Mac: the URL must be 127.0.0.1 or ::1, redirects are
    refused (never followed), proxy settings from the environment are ignored
    (a proxy would carry the audio off the Mac), and no key is sent."""

    def __init__(self, model: str, base_url: str, language: str = "", timeout_s: float = 60.0):
        super().__init__(model or LOCAL_DEFAULT_MODEL, None, loopback_url(base_url), LOCAL_VENDOR, language)
        self.timeout_s = timeout_s

    @property
    def key_missing(self) -> bool:
        return False  # a Whisper server on this Mac takes no key

    def _client(self) -> httpx.AsyncClient:
        return httpx.AsyncClient(
            trust_env=False, follow_redirects=False, timeout=httpx.Timeout(self.timeout_s, connect=2.0)
        )

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        from .sources import resample

        t0 = time.perf_counter()
        data = self.form()
        self.last_request = data
        wav = pcm_to_wav(resample(pcm, rate, LOCAL_RATE), LOCAL_RATE)
        url = f"{self.base_url}/audio/transcriptions"
        try:
            async with self._client() as c:
                resp = await c.post(url, data=data, files={"file": ("audio.wav", wav, "audio/wav")})
        except httpx.TransportError as exc:
            # The message is the whole hint the app's 40-character overlay
            # shows; brain.log gets the detail. Only the loopback host and
            # port are named, never the URL's path or query.
            where = httpx.URL(self.base_url).netloc.decode("ascii")
            raise LocalSpeechError("No local Whisper server. See Settings.", no_whisper_detail(where, exc)) from exc
        self.last_ms = (time.perf_counter() - t0) * 1000
        if resp.is_redirect or 300 <= resp.status_code < 400:
            # The audio reached the loopback server; only the redirect is not followed.
            raise LocalSpeechError(
                f"Local Whisper redirected (HTTP {resp.status_code}).",
                f"Local Whisper redirected (HTTP {resp.status_code}); not followed.",
            )
        if resp.status_code >= 400:
            # No server text: it can echo the transcript or the request.
            raise LocalSpeechError(
                f"Local Whisper error (HTTP {resp.status_code}).",
                f"Local Whisper error (HTTP {resp.status_code}). Try again or type.",
            )
        try:
            return (resp.json().get("text") or "").strip()
        except (ValueError, AttributeError):
            raise LocalSpeechError(
                "Local Whisper answer unreadable.", "Local Whisper returned an unreadable answer."
            ) from None


async def probe_local(base_url: str, timeout_s: float = 1.0) -> str:
    """Does a local Whisper server answer? Plain words, never raises.

    Asks for a tiny GET (the model list when the server has one, else its
    front page); sends no audio. Same loopback, no-redirect, no-proxy rules."""
    try:
        base = loopback_url(base_url)
    except LocalURLError as exc:
        return f"REFUSED: {exc}"
    origin = str(httpx.URL(base).copy_with(path="/", query=None, fragment=None))
    async with httpx.AsyncClient(trust_env=False, follow_redirects=False, timeout=timeout_s) as c:
        for url in (f"{base}/models", origin):
            try:
                r = await c.get(url)
            except httpx.TransportError:
                return f"not running ({base})"
            if r.is_redirect:
                return f"REFUSED: {url} redirects elsewhere"
            if r.status_code < 400:
                return f"answers at {base}"
    return f"answers at {base} (HTTP {r.status_code} on GET; transcription not checked)"


class AudioTooLong(RuntimeError):
    """The speech service takes shorter audio than this. Nothing was sent."""

    def __init__(self, vendor_label: str, seconds: float, limit_s: float):
        super().__init__(
            f"{vendor_label} speech-to-text takes at most {limit_s:.0f} s at a time; "
            f"this was {math.ceil(seconds)} s, so nothing was sent"
        )
        self.vendor_label, self.seconds, self.limit_s = vendor_label, seconds, limit_s


def pcm_seconds(pcm: bytes, rate: int) -> float:
    """Length of 16-bit mono PCM."""
    return len(pcm) / (2 * rate) if rate > 0 else 0.0


class DeepSeekTranscription:
    """The endpoint has no model field and detects the language itself."""

    MAX_SECONDS = 120.0  # DeepSeek's per-request audio cap

    def __init__(self, api_key: str | None, base_url: str):
        self.name = "deepseek:asr"
        self._key = api_key
        self.base_url = base_url
        self.last_ms = 0.0

    @property
    def key_missing(self) -> bool:
        return not self._key

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        if self.key_missing:
            raise MissingSTTKey(self.name)
        # Checked before upload: a longer recording would only come back as an
        # error after leaving the Mac. (Push to talk can run past 2 minutes.)
        if (seconds := pcm_seconds(pcm, rate)) > self.MAX_SECONDS:
            raise AudioTooLong("DeepSeek", seconds, self.MAX_SECONDS)
        t0 = time.perf_counter()
        resp = await client(self.base_url).post(
            f"{self.base_url}/v1/tools/asr",
            headers={"authorization": f"Bearer {self._key}"},
            files={"file": ("audio.wav", pcm_to_wav(pcm, rate), "audio/wav")},
            timeout=httpx.Timeout(30.0),
        )
        self.last_ms = (time.perf_counter() - t0) * 1000
        if resp.status_code >= 400:
            raise RuntimeError(f"STT HTTP {resp.status_code}: {_safe_error_text(resp.content, 200)}")
        return (resp.json().get("text") or "").strip()


class AssemblyAITranscription:
    """AssemblyAI's pre-recorded API (docs: assemblyai.com/docs, December
    2026): POST /v2/upload with the raw WAV, POST /v2/transcript with its
    upload_url, then GET /v2/transcript/{id} until `completed` or `error`.
    The transcript, and with it the uploaded audio, is deleted right after
    (DELETE /v2/transcript/{id}); AssemblyAI would otherwise keep the audio
    for a day or two and the text for 30 days. The key goes in the
    `authorization` header as it is, with no "Bearer"."""

    MIN_SECONDS = 0.16  # shorter audio is refused as "too short"
    POLL_S = 1.0  # the API allows 60 polls a minute per transcript

    def __init__(self, model: str, api_key: str | None, base_url: str, language: str = ""):
        self.model = model or DEFAULT_MODELS["assemblyai"]
        self.name = f"assemblyai:{self.model}"
        self._key = api_key
        self.base_url = base_url
        self.language = normalize_language(language)
        self.last_ms = 0.0
        self.last_request: dict = {}  # the transcript request of the last call; never the key
        self.sleep = asyncio.sleep  # tests
        self.clock = time.monotonic  # tests

    @property
    def key_missing(self) -> bool:
        return not self._key

    def request(self, audio_url: str) -> dict:
        body: dict = {"audio_url": audio_url, "speech_models": [self.model]}
        if self.language:
            body["language_code"] = self.language
        else:
            body["language_detection"] = True
        return body

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        if self.key_missing:
            raise MissingSTTKey(self.name)
        seconds = pcm_seconds(pcm, rate)
        if seconds > MAX_SECONDS:
            raise AudioTooLong("AssemblyAI", seconds, MAX_SECONDS)
        if seconds < self.MIN_SECONDS:
            return ""
        http = client(self.base_url)
        auth = {"authorization": self._key}
        t0 = time.perf_counter()
        resp = await http.post(
            f"{self.base_url}/v2/upload",
            headers={**auth, "content-type": "application/octet-stream"},
            content=pcm_to_wav(pcm, rate),
            timeout=httpx.Timeout(30.0),
        )
        _raise_for(resp, self._key)
        upload_url = _json_field(resp, "upload_url")
        self.last_request = self.request(upload_url)
        resp = await http.post(
            f"{self.base_url}/v2/transcript", headers=auth, json=self.last_request, timeout=httpx.Timeout(30.0)
        )
        _raise_for(resp, self._key)
        tid = _json_field(resp, "id")
        try:
            deadline = self.clock() + 30.0 + seconds
            while True:
                resp = await http.get(f"{self.base_url}/v2/transcript/{tid}", headers=auth, timeout=httpx.Timeout(30.0))
                _raise_for(resp, self._key)
                body = resp.json()
                status = body.get("status")
                if status == "completed":
                    self.last_ms = (time.perf_counter() - t0) * 1000
                    return (body.get("text") or "").strip()
                if status == "error":
                    why = _safe_error_text(str(body.get("error") or "").encode(), 200)
                    raise RuntimeError(f"STT error: {why.replace(self._key or '', '[redacted]')}")
                if self.clock() > deadline:
                    raise RuntimeError("STT timed out: AssemblyAI did not finish the transcript in time")
                await self.sleep(self.POLL_S)
        finally:
            await self._delete(http, tid, auth)

    async def _delete(self, http: httpx.AsyncClient, tid: str, auth: dict) -> None:
        """Best effort: a failure here never hides the transcript or its error."""
        try:
            await http.delete(f"{self.base_url}/v2/transcript/{tid}", headers=auth, timeout=httpx.Timeout(10.0))
        except httpx.HTTPError:
            pass


class DeepgramTranscription:
    """Deepgram's pre-recorded API (docs: developers.deepgram.com, December
    2026): POST /v1/listen with the WAV as the body, `Authorization: Token
    <key>`. `language=multi` lets nova-3 pick the language (and switch
    within one request) when none is set."""

    def __init__(self, model: str, api_key: str | None, base_url: str, language: str = ""):
        self.model = model or DEFAULT_MODELS["deepgram"]
        self.name = f"deepgram:{self.model}"
        self._key = api_key
        self.base_url = base_url
        self.language = normalize_language(language)
        self.last_ms = 0.0
        self.last_request: dict[str, str] = {}

    @property
    def key_missing(self) -> bool:
        return not self._key

    def params(self) -> dict[str, str]:
        return {"model": self.model, "smart_format": "true", "language": self.language or "multi"}

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        if self.key_missing:
            raise MissingSTTKey(self.name)
        if (seconds := pcm_seconds(pcm, rate)) > MAX_SECONDS:
            raise AudioTooLong("Deepgram", seconds, MAX_SECONDS)
        self.last_request = self.params()
        t0 = time.perf_counter()
        resp = await client(self.base_url).post(
            f"{self.base_url}/v1/listen",
            params=self.last_request,
            headers={"authorization": f"Token {self._key}", "content-type": "audio/wav"},
            content=pcm_to_wav(pcm, rate),
            timeout=httpx.Timeout(30.0),
        )
        self.last_ms = (time.perf_counter() - t0) * 1000
        _raise_for(resp, self._key)
        try:
            alt = resp.json()["results"]["channels"][0]["alternatives"][0]
        except (ValueError, KeyError, IndexError, TypeError):
            raise RuntimeError("STT answer unreadable: no transcript in Deepgram's reply") from None
        return (alt.get("transcript") or "").strip()


def _raise_for(resp: httpx.Response, key: str | None) -> None:
    """A short error that never carries the key, even when a server echoes it."""
    if resp.status_code >= 400:
        text = _safe_error_text(resp.content, 200)
        raise RuntimeError(f"STT HTTP {resp.status_code}: {text.replace(key, '[redacted]') if key else text}")


def _json_field(resp: httpx.Response, key: str) -> str:
    try:
        value = resp.json()[key]
    except (ValueError, KeyError, TypeError):
        value = None
    if not isinstance(value, str) or not value:
        raise RuntimeError(f"STT answer unreadable: no {key} in the reply")
    return value


class SpeechOff(RuntimeError):
    """Push to talk is off: the planner runs on this computer and no speech
    model was picked for it (public #1220, safety/egress.keep_local)."""


class OffSTT:
    """stt = "off": refuses every utterance before any audio goes anywhere."""

    name = "off"

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        raise SpeechOff("push to talk is off: pick a speech model on this computer, or set stt")


class FakeSTT:
    def __init__(self, text: str = ""):
        self.text = text
        self.name = "fake"
        self.calls = 0

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        self.calls += 1
        # Partial transcripts grow with audio length, like a real recognizer.
        words = self.text.split()
        secs = len(pcm) / 2 / rate
        n = max(1, min(len(words), int(secs * 3)))
        return " ".join(words[:n])


def voice_stays_local(config: Config) -> bool:
    """True when speech-to-text is the loopback Whisper server or a speech
    model the brain runs itself ("Voice stays on this Mac"). Live mode, which
    streams the mic to its model, is refused then. A planner Heffy runs
    itself ("Keep it on this PC", vendor `local:`) counts too: that choice
    sends nothing off the computer."""
    if split_spec(getattr(config, "provider", "") or "")[0] == "local":
        return True
    return split_spec(config.stt)[0] == LOCAL_VENDOR or is_local(config.stt)


def custom_stt_url(config: Config) -> str:
    """The user's own speech server (stt_base_url, --stt-base-url), checked
    like every provider URL: https, or http to this computer only."""
    from ..config import check_base_url

    url = (getattr(config, "stt_base_url", "") or "").strip().rstrip("/")
    if not url:
        raise ValueError("custom-stt needs the server's address: set stt_base_url (--stt-base-url)")
    check_base_url("custom-stt", url)
    return url


def make_stt(spec: str, config: Config) -> STT:
    vendor, model = split_spec(spec)
    language = getattr(config, "stt_language", "")
    if vendor == "fake":
        return FakeSTT(model)
    if vendor == "off":
        return OffSTT()
    if vendor == LOCAL_VENDOR:
        return LocalWhisper(model, config.base_url_unchecked(LOCAL_VENDOR), language)
    if vendor in {"openai", "groq", "openai-compatible"}:
        model = model or DEFAULT_MODELS.get(vendor, "")
        return OpenAITranscription(model, config.api_key(vendor), config.base_url(vendor), vendor, language)
    if vendor == "custom-stt":
        return OpenAITranscription(model, config.api_key(vendor), custom_stt_url(config), vendor, language)
    if vendor == "assemblyai":
        return AssemblyAITranscription(model, config.api_key(vendor), config.base_url(vendor), language)
    if vendor == "deepgram":
        return DeepgramTranscription(model, config.api_key(vendor), config.base_url(vendor), language)
    if vendor == "deepseek":
        return DeepSeekTranscription(config.api_key("deepseek"), config.base_url("deepseek"))
    if is_local(spec):
        return LocalTranscription(spec, normalize_language(language))
    if vendor == "gemini":
        return GeminiTranscription(model, config.api_key("gemini"), config.base_url("gemini"), language)
    raise ValueError(f"unknown STT {spec!r}")
