"""Wake word in a session: `wake.start`, `wake.stop` and the audio between them.

Before the name is heard, microphone audio (media kind 2) goes to the local
detector (audio/wake.py) and nowhere else. The detector's `local` must be
True or `wake.start` is refused. Once it hears the name, what follows is
recorded like push to talk until the speaker pauses (EnergyVAD, at most
MAX_REQUEST_S), then transcribed and started exactly as after
`input.audio.end`. "Heffy, stop" stops the running task like the Stop button.
"""

from __future__ import annotations

import asyncio
from dataclasses import dataclass, field

from ..audio import wake
from ..audio.vad import EnergyVAD

RATE = 24000
MAX_REQUEST_S = 15.0  # a request after the name is cut here
WAIT_S = 6.0  # the name alone, then nothing this long: no request
HANGOVER_MS = 700  # the pause that ends a request (push to talk ends on release instead)
JOINED_S = 0.3  # speech this soon after the name runs on from it: keep the words said with it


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


class WakeListening:
    """Mixed into Session (server/session.py)."""

    wake_factory = staticmethod(default_detector)

    def init_wake(self) -> None:
        self.wake = None  # the detector while listening for the name
        self.wake_asked = False  # from wake.start to wake.stop: mic audio is the wake stream, kept nowhere
        self.wake_request: WakeRequest | None = None  # recording the request after it
        self._wake_gen = 0  # a newer wake.start or wake.stop wins over a slow one
        self._wake_out: list = []  # what the last audio chunk has to tell, sent in order by wake_flush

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
        try:
            word = wake.check_word(words[0])
            detector = await asyncio.to_thread(self.wake_factory, word, sensitivity)
        except (ValueError, wake.WakeError, OSError) as exc:
            if gen == self._wake_gen:
                self.wake_drop()
                await self.emit("wake.state", on=False, error=str(exc))
            return
        if gen != self._wake_gen:
            return
        if getattr(detector, "local", False) is not True:
            # Before the name, audio may only reach a detector on this computer.
            self.wake_drop()
            await self.emit("wake.state", on=False, error="The wake word detector does not run on this computer.")
            return
        self.wake_drop()
        self.wake = detector
        spelled = getattr(detector, "spelling", None)
        heard_as = [s for s in (getattr(spelled, "shown_en", ""), getattr(spelled, "shown_ru", "")) if s]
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
        if self.wake_request is not None:
            self.wake_request = None
            self.audio.clear()
        self.wake = None

    def wake_media(self, payload: bytes) -> None:
        """One microphone chunk while wake listening is on."""
        if self.wake_request is None:
            hit = self.wake.feed(payload)
            if hit is not None:
                self.wake_heard(hit)
            return
        req = self.wake_request
        req.heard += len(payload)
        self.audio.extend(payload)
        for ev in req.vad.feed(payload, emit_speech=False):
            if ev.kind == "start" and req.started_at is None:
                req.started_at = req.heard
            elif ev.kind == "end":
                # Speech that ran on from the name keeps the words said with it.
                joined = req.started_at is not None and req.started_at <= JOINED_S * RATE * 2
                self.wake_finish((req.prefix if joined else b"") + ev.pcm)
                return
        if req.started_at is None and req.heard >= WAIT_S * RATE * 2:
            self.wake_finish(b"")

    def wake_heard(self, hit) -> None:
        self.wake_request = WakeRequest(hit.word, bytes(hit.prefix))
        self.audio.clear()
        self._wake_spawn(self.emit("wake.detected", word=hit.word, at=self.clock.now()))

    def wake_finish(self, pcm: bytes) -> None:
        req, self.wake_request = self.wake_request, None
        self.audio.clear()
        if self.wake is not None:
            self.wake.reset()
        heard = bool(pcm)
        self._wake_spawn(self._wake_ended(req.word if req else "", pcm if heard else b""))

    async def _wake_ended(self, word: str, pcm: bytes) -> None:
        await self.emit("wake.ended", heard=bool(pcm))
        if not pcm:
            return
        if self.transcription and not self.transcription.done():
            await self.emit("error", code="audio_busy", message="Still transcribing, try again")
            return
        self.request_pointer = None
        self.transcription = asyncio.create_task(self.listen(pcm, None, wake_word=word))

    def _wake_spawn(self, work) -> None:
        self._wake_out.append(work)

    async def wake_flush(self) -> None:
        """Send what the audio just fed made happen (wake.detected, wake.ended), in order."""
        while self._wake_out:
            await self._wake_out.pop(0)
