"""Wake word in a session: `wake.start`, `wake.stop` and the audio between them.

Before the name is heard, microphone audio (media kind 2) goes to the local
detector (audio/wake.py) and nowhere else. The detector's `local` must be
True or `wake.start` is refused. Once it hears the name, what follows is
recorded like push to talk until the speaker pauses (EnergyVAD, at most
MAX_REQUEST_S), then transcribed. "Heffy, stop" stops the running task like
the Stop button, and the client is told a spoken stop was heard.

Any other request is not one the person made with a key (S17): any voice the
microphone picks up, a video or a call included, can say the name. It becomes
a task with origin "wake" (no instant command, confirmations always on, never
in Memory), and only hands-free when the client says this computer was not
playing sound meanwhile (`wake.sound` "silent"). Playing, unknown, or no
report at all (an older client): the brain asks first ("Heard: ...",
`confirm.request` with `wake: true`) and only a yes starts it.
"""

from __future__ import annotations

import asyncio
import time
import uuid
from dataclasses import dataclass, field
from typing import Any

from ..audio import wake
from ..audio.vad import EnergyVAD

RATE = 24000
MAX_REQUEST_S = 15.0  # a request after the name is cut here
WAIT_S = 6.0  # the name alone, then nothing this long: no request
HANGOVER_MS = 700  # the pause that ends a request (push to talk ends on release instead)
JOINED_S = 0.3  # speech this soon after the name runs on from it: keep the words said with it
WAKE_SOUND_WAIT_S = 3.0  # the client's wake.sound after the transcript; none by then: "unknown"
WAKE_ASK_S = 30.0  # "Heard: ..." waits this long for a yes, then it is dropped
SOUNDS = ("silent", "playing", "unknown")
MAX_HEARD_CHARS = 500  # the most of a heard request the question shows
# S22: after the name with nothing said after it (a sound-alike in a video),
# further detections are ignored this long; longer for each such one in a row.
COOLDOWN_S = (5.0, 15.0, 30.0, 60.0)
_monotonic = time.monotonic
# S23: the detector runs on a worker thread, and what it is fed is bounded: no
# chunk over a second, and no faster than WAKE_RATE x real time after a
# WAKE_BURST_S head start (a client that floods audio cannot spin the CPU).
MAX_WAKE_CHUNK = RATE * 2
WAKE_RATE = 1.25
WAKE_BURST_S = 5.0


def default_detector(word: str, sensitivity: str):
    """The detector on this computer; WakeError when it cannot listen."""
    if why := wake.problem():
        raise wake.WakeError(why)
    return wake.WakeDetector(word, sensitivity)


@dataclass
class WakeRequest:
    word: str
    prefix: bytes  # what the detector heard right after the name
    vad: EnergyVAD = field(
        default_factory=lambda: EnergyVAD(rate=RATE, hangover_ms=HANGOVER_MS, max_utterance_s=MAX_REQUEST_S)
    )
    heard: int = 0  # bytes since the name
    started_at: int | None = None  # bytes since the name when speech started
    # Speech-to-text that streams (AssemblyAI) hears the request as it is
    # said, from the first sound after the name; None otherwise.
    stream: Any = None

    def cancel(self) -> None:
        if self.stream is not None:
            self.stream.cancel()
            self.stream = None


class WakeListening:
    """Mixed into Session (server/session.py)."""

    wake_factory = staticmethod(default_detector)

    def init_wake(self) -> None:
        self.wake = None  # the detector while listening for the name
        self.wake_asked = False  # from wake.start to wake.stop: mic audio is the wake stream, kept nowhere
        self.wake_request: WakeRequest | None = None  # recording the request after it
        self._wake_gen = 0  # a newer wake.start or wake.stop wins over a slow one
        self._wake_out: list = []  # what the last audio chunk has to tell, sent in order by wake_flush
        self.wake_sound: str | None = None  # the client's wake.sound for the last request heard
        self._wake_sound_seen = asyncio.Event()
        self.wake_question: asyncio.Task | None = None  # "Heard: ..." waiting for the person
        self._wake_question_key: str | None = None
        # Brain time the last request after the name ended (wake.ended heard).
        # A task it starts plans only on a frame shown after it: the client
        # takes one right after wake.ended (driver.rs try_fresh).
        self.wake_heard_t: float | None = None
        self.wake_tasks: set = set()  # task ids heard after the wake word (origin "wake")
        self._wake_empty = 0  # triggers in a row with nothing said after the name (S22)
        self._wake_quiet_until = 0.0  # detections before this are ignored (S22)
        self._wake_in: bytes | None = None  # the chunk media() took for the wake stream
        self._wake_t0 = 0.0  # last refill of the detector's input budget
        self._wake_credit = 0.0  # seconds of real time, capped even after a long pause
        self._wake_dropped = 0  # chunks over the bounds since
        self._wake_streams: set = set()  # streams of finished requests not yet handed to listen()

    async def wake_start(self, d: dict) -> None:
        if "wake" not in self.capabilities:
            raise ValueError("wake unavailable")
        words, sensitivity = d.get("words"), d.get("sensitivity", "normal")
        if not (isinstance(words, list) and len(words) == 1 and isinstance(words[0], str) and len(words[0]) <= 41):
            raise ValueError("invalid wake words")
        if sensitivity not in wake.SENSITIVITIES:
            raise ValueError("invalid wake sensitivity")
        self.wake_asked = True
        self._wake_gen += 1
        gen = self._wake_gen
        if self.wake_request is not None:
            # GLM W5: a new name or sensitivity drops the request being said,
            # and says so, so the client does not stay "heard".
            self.wake_request.cancel()
            self.wake_request = None
            self.audio.clear()
            await self.emit("wake.ended", heard=False)
        try:
            word = wake.check_word(words[0])
            detector = await asyncio.to_thread(self.wake_factory, word, sensitivity)
            if getattr(detector, "local", False) is not True:
                raise wake.WakeError("The wake word detector does not run on this computer.")
            spelled = getattr(detector, "spelling", None)
            heard_as = [s for s in (getattr(spelled, "shown_en", ""), getattr(spelled, "shown_ru", "")) if s]
        except Exception as exc:  # S23: any failure answers off with the reason, the session lives on
            if gen == self._wake_gen:
                self.wake_drop()
                await self.emit("wake.state", on=False, error=wake_error(exc))
            return
        if gen != self._wake_gen:
            return
        self.wake_drop()
        self.wake = detector
        self._wake_t0, self._wake_credit, self._wake_dropped = _monotonic(), WAKE_BURST_S, 0
        await self.emit("wake.state", on=True, word=word, heard_as=heard_as)

    async def wake_stop(self) -> None:
        self.wake_asked = False
        self._wake_gen += 1
        if self.wake_request is not None:
            self.wake_drop()
            await self.emit("wake.ended", heard=False)
        self.wake_drop()
        await self.emit("wake.state", on=False)

    def wake_drop(self) -> None:
        """Forget the detector and any unfinished request: nothing of it is kept."""
        while self._wake_out:
            self._wake_out.pop().close()
        while self._wake_streams:
            self._wake_streams.pop().cancel()  # its wake.ended was dropped unsent
        if self.wake_request is not None:
            self.wake_request.cancel()
            self.wake_request = None
            self.audio.clear()
        self.wake = None

    async def wake_audio(self, payload: bytes) -> None:
        """One microphone chunk while wake listening is on. Before the name the
        detector hears it on a worker thread, within the bounds (S23); any
        failure turns listening off with the reason instead of ending the
        session."""
        # The wire has one unnumbered sound report per utterance. Leave the
        # report and the frame timestamp with the pending transcription.
        if self.wake_request is None and self.transcription and not self.transcription.done():
            return
        if not payload or len(payload) > MAX_WAKE_CHUNK or (
            self.wake_request is None and not self._wake_budget(len(payload))
        ):
            self._wake_dropped += 1
            if self._wake_dropped == 1:
                log_wake("wake: audio over the bounds, dropped")
            return
        det = self.wake
        try:
            if self.wake_request is not None:
                req = self.wake_request
                pcm = self.wake_request_audio(payload)
                if pcm is not None:
                    await asyncio.to_thread(det.reset)
                    if self.wake is det and self.wake_request is req:
                        self.wake_finish(pcm)
                return
            hit = await asyncio.to_thread(det.feed, payload)
            if hit is None or self.wake is not det or self.wake_request is not None:
                return
            if _monotonic() < self._wake_quiet_until:
                # S22: cooling down after a trigger with nothing after it.
                await asyncio.to_thread(det.reset)
                return
            self.wake_heard(hit)
        except Exception as exc:
            if self.wake is det:
                await self.wake_broke(exc)

    def _wake_budget(self, n: int) -> bool:
        now = _monotonic()
        self._wake_credit = min(WAKE_BURST_S, self._wake_credit + max(0, now - self._wake_t0))
        self._wake_t0 = now
        cost = n / (WAKE_RATE * RATE * 2)
        if cost > self._wake_credit:
            return False
        self._wake_credit -= cost
        return True

    async def wake_broke(self, exc: Exception) -> None:
        log_wake(f"wake: detector failed: {type(exc).__name__}")
        self.wake_drop()
        await self.emit(
            "wake.state",
            on=False,
            error=f"The wake word detector stopped ({type(exc).__name__}). Turn the wake word off and on to try again.",
        )

    def wake_request_audio(self, payload: bytes) -> bytes | None:
        """Return the finished request (possibly empty), or None while waiting."""
        req = self.wake_request
        req.heard += len(payload)
        self.audio.extend(payload)
        if req.stream is not None:
            req.stream.feed(payload)
        for ev in req.vad.feed(payload, emit_speech=False):
            if ev.kind == "start" and req.started_at is None:
                req.started_at = req.heard
            elif ev.kind == "end":
                # Speech that ran on from the name keeps the words said with it.
                joined = req.started_at is not None and req.started_at <= JOINED_S * RATE * 2
                return (req.prefix if joined else b"") + ev.pcm
        if req.started_at is None and req.heard >= WAIT_S * RATE * 2:
            return b""
        return None

    def wake_heard(self, hit) -> None:
        self.wake_request = WakeRequest(hit.word, bytes(hit.prefix), stream=self.speech_stream())
        if self.wake_request.stream is not None and hit.prefix:
            self.wake_request.stream.feed(bytes(hit.prefix))
        self.audio.clear()
        self._wake_spawn(self.emit("wake.detected", word=hit.word, at=self.clock.now()))

    def wake_finish(self, pcm: bytes) -> None:
        req, self.wake_request = self.wake_request, None
        self.audio.clear()
        heard = bool(pcm)
        stream = req.stream if req else None
        if not heard and stream is not None:
            stream.cancel()
            stream = None
        if stream is not None:
            self._wake_streams.add(stream)
        if heard:
            self.wake_sound = None
            self._wake_sound_seen.clear()
            self._wake_empty = 0
            self.wake_heard_t = self.clock.now()
        else:
            # S22: nothing said after the name: nothing goes to speech-to-text,
            # and the next detections wait (longer for each one in a row).
            self._wake_empty += 1
            self._wake_quiet_until = _monotonic() + COOLDOWN_S[min(self._wake_empty, len(COOLDOWN_S)) - 1]
        self._wake_spawn(self._wake_ended(req.word if req else "", pcm if heard else b"", stream))

    async def _wake_ended(self, word: str, pcm: bytes, stream=None) -> None:
        self._wake_streams.discard(stream)
        try:
            await self.emit("wake.ended", heard=bool(pcm))
        except BaseException:
            if stream is not None:
                stream.cancel()
            raise
        if not pcm:
            return
        if self.transcription and not self.transcription.done():
            if stream is not None:
                stream.cancel()
            await self.emit("error", code="audio_busy", message="Still transcribing, try again")
            return
        self.request_pointer = None
        self.transcription = asyncio.create_task(self.listen(pcm, stream, wake_word=word))

    def wake_sound_reported(self, d: dict) -> None:
        """`wake.sound` from the client: was this computer playing sound
        while the name and the request were heard."""
        if set(d) != {"sound"} or d["sound"] not in SOUNDS:
            raise ValueError("invalid wake sound")
        if self.wake_sound is not None or not self.transcription or self.transcription.done():
            return
        self.wake_sound = d["sound"]
        self._wake_sound_seen.set()

    async def wake_sound_report(self) -> str:
        """The client's report for the request just heard; "unknown" when it
        sends none in time (an older client, or one that cannot tell)."""
        if self.wake_sound is None:
            try:
                async with asyncio.timeout(WAKE_SOUND_WAIT_S):
                    await self._wake_sound_seen.wait()
            except TimeoutError:
                return "unknown"
        return self.wake_sound or "unknown"

    async def wake_heard_request(self, text: str) -> None:
        """A request transcribed after the name (not a stop): hands-free only
        when nothing played, else asked first. Busy: refused like any other
        request (ValueError, the caller reports it)."""
        sound = await self.wake_sound_report()
        if self.guard_tripped():
            return
        self.idle()
        await self.withdraw_wake_question()
        if sound == "silent":
            log_wake(f"request heard, nothing playing: started (origin wake, {len(text)} characters)")
            await self.start(text, origin="wake")
            return
        log_wake(f"request heard while sound was {sound}: asked first ({len(text)} characters)")
        self.wake_question = asyncio.create_task(self.wake_ask(text, sound))

    async def wake_ask(self, text: str, sound: str) -> None:
        """Show "Heard: <request>" with Yes / No; only a yes starts it."""
        key = uuid.uuid4().hex
        self._wake_question_key = key
        started = cancelled = False
        try:
            await self.label("Waiting for you")
            from .dispatch import confirm_detail

            heard, extra = text, {}
            if len(text) > MAX_HEARD_CHARS:
                keep = (MAX_HEARD_CHARS - 3) // 2
                heard = f"{text[:keep]} … {text[-keep:]}"
                if detail := confirm_detail(text):
                    extra["detail"] = detail
            approved = await self.request(
                key, "confirm.request", WAKE_ASK_S, confirm_id=key, summary=f"Heard: {heard}",
                countdown_s=WAKE_ASK_S, wake=True, **extra,
            )
            self._wake_question_key = None
            if approved is True and not self.turn_busy() and not self.guard_tripped():
                log_wake(f"heard request approved by the person (sound was {sound})")
                started = True
                await self.start(text, origin="wake")
            else:
                log_wake("heard request not started: " + ("no" if approved is False else "no answer"))
        except asyncio.CancelledError:
            cancelled = True  # withdrawn: whoever withdrew it tells the client
            raise
        except Exception as exc:  # the start failed: said like a push-to-talk failure
            await self.wake_failed(exc)
        finally:
            self._wake_question_key = None
            if self.wake_question is asyncio.current_task():
                self.wake_question = None
            if not started and not cancelled and not self.turn_busy():
                await self.label("Listening")

    async def wake_failed(self, exc: Exception) -> None:
        from .dispatch import MissingKey

        if isinstance(exc, MissingKey):
            self.last_error = str(exc)
            await self.emit("error", code="missing_key", message=str(exc))
            return
        await self.audio_error("Speech recognized. Task did not start.", f"{type(exc).__name__}: {exc}"[:300])

    async def withdraw_wake_question(self) -> bool:
        """The person made a request of their own, or stopped: a waiting
        "Heard: ..." goes (the client denies it on the Listening label)."""
        job = self.wake_question
        if job is None or job.done() or job is asyncio.current_task():
            return False
        self.wake_question = None
        job.cancel()
        await asyncio.gather(job, return_exceptions=True)
        try:
            await self.label("Listening")
        except Exception as exc:
            # The client went away (closing): the question is gone already,
            # and whoever withdrew it (stop, close) must still finish.
            log_wake(f"question withdrawn, the client could not be told ({type(exc).__name__})")
        return True

    def _wake_spawn(self, work) -> None:
        self._wake_out.append(work)

    async def wake_flush(self) -> None:
        """Send what the audio just fed made happen (wake.detected, wake.ended), in order."""
        while self._wake_out:
            await self._wake_out.pop(0)


def wake_error(exc: Exception) -> str:
    """What wake.state says when the detector cannot start."""
    if isinstance(exc, (ValueError, wake.WakeError, OSError)):
        return str(exc)
    return f"The wake word detector could not start ({type(exc).__name__})."


def log_wake(line: str) -> None:
    from .session import log

    log("wake: " + line)
