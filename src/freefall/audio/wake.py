"""Wake word: the assistant's name, heard on this computer.

While wake listening is on (`wake.start`), the app streams the microphone.
Until the name is heard, that audio goes to `WakeDetector` and nowhere else:
no speech-to-text, no early transcription, no cloud service, nothing written
to disk. The detector keeps at most `RING_S` of it in memory, only so the
first words said right after the name are not lost; everything older is
overwritten as it arrives.

Engine: sherpa-onnx keyword spotting (Apache-2.0), two small streaming
transducers run by its own ONNX Runtime on one CPU thread:

  en  k2-fsa zipformer KWS zh-en 3M (Apache-2.0). English phones (ARPAbet):
      the name is spelled from the CMU-style dictionary shipped with the
      model, or by letter rules for a made-up name.
  ru  Vosk small streaming zipformer for Russian (Apache-2.0). Russian
      SentencePiece pieces: a Latin name is transliterated ("Heffy" is
      "хеффи"), a Cyrillic one is used as it is.

Keywords are text, so a new name needs no training and no restart: the next
stream listens for it. An energy gate keeps both models idle while the room
is quiet, which is where idle CPU stays near zero.

Measured with Windows SAPI voices (135 positives: 6 English phrases x 5
voices x 3 rates, 5 Russian x 3 x 3; 22 min of negatives with many
near-misses; 58 min of long-form English and Russian speech), at "normal":
  clean      EN 73/90, RU 32/45; white noise SNR 15 dB EN 36/90, RU 29/45;
             babble SNR 10 dB EN 28/90, RU 4/45
  false      0 in 58 min of speech; 0 of 127 unrelated sentences; 15 of 243
             near-misses ("hefty fee", "Jeffy", "Taffy", "Хефе")
  CPU        0.07 % of one core in a quiet room, 7.6 % while people talk
  latency    440 ms median (620 ms p90) from the end of the name
"low" hears 51/90 + 28/45 clean with 12 near-misses; "high" 71/90 + 35/45
with 21. OneCore David's "Heffy" is missed at every setting.

Models are fetched once with `freefall wake-model install` (Settings > Voice
does the same), pinned and checked against the SHA-256 below, into the same
folder as the speech models (local_speech.models_root()).
"""

from __future__ import annotations

import hashlib
import importlib.metadata
import os
import re
import struct
import tarfile
import tempfile
import threading
import unicodedata
from dataclasses import dataclass, field
from functools import partial
from pathlib import Path
from typing import Callable, Iterable

import httpx

from .. import net
from .local_speech import CHUNK, LocalSpeechError, models_root, python_supported

RATE = 24000  # what the clients stream (media kind 2)
RING_S = 1.5  # the most audio kept before the name is heard
PREFIX_S = 0.5  # of that ring, what a request starts with (words said right after the name)
GATE_MIN_DB = -52.0  # quieter than this never wakes the models
GATE_MARGIN_DB = 7.0  # above the room's noise floor
GATE_PREROLL_S = 0.5  # fed to the models when the gate opens
GATE_HANGOVER_S = 1.2  # how long the gate stays open after the last loud chunk
GATE_RESET_S = 3.0  # closed this long: the next opening starts fresh streams
DECODE_S = 0.1  # feed the models in 100 ms pieces
# S24 (GLM W3): two letters ("ok", "да") and the everyday words below come up
# in ordinary speech and video all the time, so a name made only of them would
# wake Heffy all the time. The app (contracts.rs) and the panel (app.js) carry
# the same minimum and the same list; tests/test_wake.py keeps them equal.
MIN_LETTERS, MAX_LETTERS = 3, 20
COMMON_WORDS = frozenset(
    # English
    "hey hello hiya yes yeah yep yup nope okay alright sure fine good great cool right well "
    "stop wait cancel please thanks sorry what why who how where when the and you your "
    "this that then there here now just like really maybe not but for all one two "
    # Russian
    "нет вот так это как что где кто там тут уже еще ещё привет пока окей ага угу стоп алло "
    "слушай спасибо пожалуйста давай ладно хорошо понятно короче блин мне меня тебя его она "
    "они надо можно нужно сейчас потом тоже просто очень здесь извини".split()
)
EVERYDAY = "That word comes up in everyday speech, so Heffy would wake all the time. Pick a name people rarely say."
SENSITIVITIES = ("low", "normal", "high")
# (threshold, boosting score) per model and sensitivity; tuned on the bench
# (the numbers above). Higher threshold: harder to trigger.
TUNING = {
    "en": {"low": (0.25, 2.0), "normal": (0.12, 2.0), "high": (0.06, 2.5)},
    "ru": {"low": (0.25, 2.5), "normal": (0.15, 2.5), "high": (0.08, 3.0)},
}

NO_RUNTIME = (
    "Wake word listening needs sherpa-onnx, which is not part of this brain. The Heffy installer for "
    'Windows includes it; for a source install with Python 3.12 or 3.13 run: pip install -e ".[local-stt]"'
)


class WakeError(LocalSpeechError):
    """The wake word cannot listen. The message is for the user."""


@dataclass(frozen=True)
class WakeModel:
    folder: str
    files: dict[str, tuple[str, int, str]]  # saved name: (name at the source, bytes, sha256)
    encoder: str
    decoder: str
    joiner: str
    # Where the files come from: a Hugging Face repo pinned to a revision, or
    # a release archive pinned by its own SHA-256 (the files inside are then
    # checked one by one too).
    repo: str = ""
    revision: str = ""
    archive: tuple[str, int, str] | None = None  # (url, bytes, sha256)
    extra: tuple[str, ...] = field(default=())  # files kept that are not model graphs


EN_ARCHIVE_DIR = "sherpa-onnx-kws-zipformer-zh-en-3M-2025-12-20/"
MODELS = {
    "en": WakeModel(
        "wake-kws-zipformer-zh-en-3m",
        {
            "encoder.int8.onnx": (
                EN_ARCHIVE_DIR + "encoder-epoch-13-avg-2-chunk-16-left-64.int8.onnx",
                4599656,
                "408bbd740838c42d5bf6d1c5b80b3c88b616c7860b92d980328b5b068c76ae48",
            ),
            "decoder.onnx": (
                EN_ARCHIVE_DIR + "decoder-epoch-13-avg-2-chunk-16-left-64.onnx",
                759829,
                "63a22dd60f40fff082ac3e09afa507f6787da36df76ded2fbe145fa233e22c21",
            ),
            "joiner.int8.onnx": (
                EN_ARCHIVE_DIR + "joiner-epoch-13-avg-2-chunk-16-left-64.int8.onnx",
                86629,
                "190d4067b4cc20b72a42a1916e69d92052000fb7051a427ebb1bc72a69207dc1",
            ),
            "tokens.txt": (
                EN_ARCHIVE_DIR + "tokens.txt",
                1928,
                "2d3f32311f9b692b964da3c90e830258d3e78e013cb0c992dbfb15cd5a1a71b0",
            ),
            "en.phone": (
                EN_ARCHIVE_DIR + "en.phone",
                3330061,
                "f7000ec3a90544c0c7c16090d8951779c2b322e14dad5006290f498567d439ea",
            ),
        },
        "encoder.int8.onnx",
        "decoder.onnx",
        "joiner.int8.onnx",
        archive=(
            "https://github.com/k2-fsa/sherpa-onnx/releases/download/kws-models/"
            "sherpa-onnx-kws-zipformer-zh-en-3M-2025-12-20.tar.bz2",
            32885699,
            "68447f4fbc67e70eee3a93961f36e81e98f47aef73ce7e7ca00885c6cd3616a6",
        ),
        extra=("en.phone",),
    ),
    "ru": WakeModel(
        "wake-zipformer-small-ru",
        {
            "encoder.int8.onnx": (
                "encoder.int8.onnx",
                26214060,
                "e0db705e94ec35d803b1df4f40cda23d064e1142977c80ab288430b109777a9d",
            ),
            "decoder.onnx": (
                "decoder.onnx",
                2093080,
                "89b3088a9e20e1ef7f2e85ce1a3478afe6a9c4ac57369cabcc4beb8e95328ea0",
            ),
            "joiner.int8.onnx": (
                "joiner.int8.onnx",
                259417,
                "b55784b071ab7512eab4c7c44e4f5478284ef33c83562cc6a249b972515a31e5",
            ),
            "tokens.txt": ("tokens.txt", 6388, "93bbbc0bae6b78c0bbb743d4aa9fded3bb5ff3aac5f0200e3a769a5a05e0fdf6"),
            "bpe.model": ("bpe.model", 246184, "c7a756aeb3550417d6b2ed3efde9a7aa3eea54787d4eac011e9cce6090c9c64a"),
        },
        "encoder.int8.onnx",
        "decoder.onnx",
        "joiner.int8.onnx",
        repo="csukuangfj/sherpa-onnx-streaming-zipformer-small-ru-vosk-int8-2025-08-16",
        revision="31fa603e4f31279c6e1f7600fed13dc4312663ab",
        extra=("bpe.model",),
    ),
}
DOWNLOAD_BYTES = sum(m.archive[1] if m.archive else sum(s for _, s, _ in m.files.values()) for m in MODELS.values())


# ---------------------------------------------------------------- the files


def model_dir(key: str) -> Path:
    return models_root() / MODELS[key].folder


def runtime_available() -> bool:
    """sherpa-onnx is installed (the `local-stt` extra). pip and uv write
    INSTALLER after a package's files, so an interrupted install does not count."""
    try:
        return all(importlib.metadata.distribution(d).read_text("INSTALLER") for d in ("sherpa-onnx", "numpy"))
    except importlib.metadata.PackageNotFoundError:
        return False


def installed(key: str | None = None) -> bool:
    """Sizes only, for a quick status: the hashes are checked when the files
    are written and again before the first load in each brain run (verify)."""
    keys = [key] if key else list(MODELS)
    return all(
        (model_dir(k) / n).is_file() and (model_dir(k) / n).stat().st_size == size
        for k in keys
        for n, (_, size, _) in MODELS[k].files.items()
    )


def intact(key: str) -> bool:
    """Every file of model `key` is on disk with its pinned SHA-256."""
    for name, (_, size, sha) in MODELS[key].files.items():
        path = model_dir(key) / name
        try:
            if path.stat().st_size != size:
                return False
            digest = hashlib.sha256()
            with open(path, "rb") as f:
                for chunk in iter(partial(f.read, 1 << 20), b""):
                    digest.update(chunk)
        except OSError:
            return False
        if digest.hexdigest() != sha:
            return False
    return True


_verified: set[str] = set()
_verify_lock = threading.Lock()
DAMAGED = (
    "The wake word model on this PC is not the one Heffy downloaded (changed or damaged), so it counts as not "
    "downloaded. Download it again in Settings > Voice, or run: freefall wake-model install"
)


def verify(keys: Iterable[str] | None = None) -> None:
    """S23: before the first load in each brain run, every model file's
    SHA-256 (not only its size); WakeError when one does not match, and
    nothing of that model is read."""
    with _verify_lock:
        for key in keys or MODELS:
            if key in _verified:
                continue
            if not intact(key):
                raise WakeError(DAMAGED)
            _verified.add(key)


def problem() -> str | None:
    """Why the wake word cannot listen now and what to do about it, or None."""
    if not python_supported() or not runtime_available():
        return NO_RUNTIME
    if not installed():
        return (
            f"The wake word model ({DOWNLOAD_BYTES / 1e6:.0f} MB) is not downloaded. Download it in "
            "Settings > Voice, or run: freefall wake-model install"
        )
    return None


def _save(chunks: Iterable[bytes], target: Path, size: int, sha: str, progress: Callable[[int], None]) -> bool:
    """Write `target` only when the bytes are exactly `size` long and hash to `sha`."""
    digest, got = hashlib.sha256(), 0
    fd, temp_path = tempfile.mkstemp(prefix=f"{target.name}.", suffix=".part", dir=target.parent)
    part = Path(temp_path)
    try:
        with os.fdopen(fd, "wb") as f:
            for chunk in chunks:
                got += len(chunk)
                if got > size:
                    return False
                f.write(chunk)
                digest.update(chunk)
                progress(len(chunk))
        if got != size or digest.hexdigest() != sha:
            return False
        part.replace(target)
        return True
    finally:
        part.unlink(missing_ok=True)


def install(progress: Callable[[float], None] = lambda _: None, *, http: httpx.Client | None = None) -> None:
    """Download both models. A file appears under its name only after its
    hash matched, so a stopped download never looks installed."""
    total, done = DOWNLOAD_BYTES, 0

    def step(n: int) -> None:
        nonlocal done
        done += n
        progress(min(1.0, done / total))

    # Like every provider connection (S7a): no proxy or roots from the
    # environment, certifi only, no key log.
    client = http or net.sync_client("https://huggingface.co", follow_redirects=True, timeout=httpx.Timeout(30.0))
    try:
        for key, m in MODELS.items():
            folder = model_dir(key)
            try:
                folder.mkdir(parents=True, exist_ok=True)
            except OSError as exc:
                raise WakeError(f"Cannot create the wake word folder: {exc.strerror or exc}") from exc
            if intact(key):  # S23: a file with the wrong bytes is fetched again
                step(m.archive[1] if m.archive else sum(s for _, s, _ in m.files.values()))
                continue
            try:
                if m.archive:
                    _install_archive(m, folder, client, step)
                else:
                    for name, (remote, size, sha) in m.files.items():
                        url = f"https://huggingface.co/{m.repo}/resolve/{m.revision}/{remote}"
                        with client.stream("GET", url) as resp:
                            resp.raise_for_status()
                            if not _save(resp.iter_bytes(CHUNK), folder / name, size, sha, step):
                                raise WakeError(f"The downloaded file {name} is not the expected one. Try again.")
            except httpx.HTTPError as exc:
                raise WakeError(
                    f"Download failed ({type(exc).__name__}). Check your connection and try again."
                ) from exc
            except OSError as exc:
                raise WakeError(f"Cannot save the wake word model: {exc.strerror or exc}") from exc
            # sherpa-onnx wants a keywords file even when every keyword comes with the stream.
            (folder / "keywords.txt").write_bytes(b"")
    finally:
        if http is None:
            client.close()


def _install_archive(m: WakeModel, folder: Path, client: httpx.Client, step: Callable[[int], None]) -> None:
    url, size, sha = m.archive  # type: ignore[misc]
    fd, temp_path = tempfile.mkstemp(prefix="archive.", suffix=".part", dir=folder)
    os.close(fd)
    part = Path(temp_path)
    try:
        part.unlink()
        with client.stream("GET", url) as resp:
            resp.raise_for_status()
            if not _save(resp.iter_bytes(CHUNK), part, size, sha, step):
                raise WakeError("The downloaded wake word archive is not the expected one. Try again.")
        wanted = {remote: (name, fsize, fsha) for name, (remote, fsize, fsha) in m.files.items()}
        with tarfile.open(part, "r:bz2") as tar:
            for member in tar:
                if member.name not in wanted or not member.isfile():
                    continue  # only the listed files, never a path the archive picks
                name, fsize, fsha = wanted.pop(member.name)
                src = tar.extractfile(member)
                if src is None or not _save(
                    iter(partial(src.read, CHUNK), b""), folder / name, fsize, fsha, lambda _: None
                ):
                    raise WakeError(f"The wake word file {name} is not the expected one. Try again.")
        if wanted:
            raise WakeError("The wake word archive is missing files. Try again.")
    finally:
        part.unlink(missing_ok=True)


def remove() -> None:
    import shutil

    with _spotters_lock:
        _spotters.clear()
    with _verify_lock:
        _verified.clear()
    for key in MODELS:
        try:
            shutil.rmtree(model_dir(key))
        except FileNotFoundError:
            pass
        except OSError as exc:
            raise WakeError(f"Cannot remove the wake word model: {exc.strerror or exc}") from exc


# ---------------------------------------------------------------- the name

# S24: a name the models can hear has a vowel (the same rule in the app).
_VOWEL = re.compile(r"[AEIOUYaeiouyАЕЁИОУЫЭЮЯаеёиоуыэюя]")
NO_VOWEL = "The name needs a vowel, or Heffy cannot hear it."
_LATIN = re.compile(r"^[A-Za-z]+(?:[ -][A-Za-z]+)*$")
_CYRILLIC = re.compile(r"^[А-Яа-яЁё]+(?:[ -][А-Яа-яЁё]+)*$")


def check_word(word) -> str:
    """The name, tidied; ValueError with a line for the user when it cannot be one."""
    if not isinstance(word, str):
        raise ValueError("The name must be text.")
    w = " ".join(unicodedata.normalize("NFC", word).split())
    letters = sum(ch.isalpha() for ch in w)
    if not MIN_LETTERS <= letters <= MAX_LETTERS:
        raise ValueError(f"The name needs {MIN_LETTERS} to {MAX_LETTERS} letters.")
    if not (_LATIN.match(w) or _CYRILLIC.match(w)):
        raise ValueError("Use only Latin or only Cyrillic letters, with a space or hyphen between words.")
    if not _VOWEL.search(w):
        # S24: "Ъъ" or "Hmm" give the models nothing to listen for.
        raise ValueError(NO_VOWEL)
    if all(part.lower() in COMMON_WORDS for part in re.split(r"[ -]", w)):
        raise ValueError(EVERYDAY)
    return w


_VOWELS = "AEIOUY"
# Latin letters to ARPAbet, longest match first; stress digits are added later.
_EN_GROUPS = [
    ("TCH", "CH"), ("SCH", "SH"), ("EIGH", "EY"), ("IGH", "AY"),
    ("PH", "F"), ("SH", "SH"), ("CH", "CH"), ("TH", "TH"), ("CK", "K"), ("QU", "K W"), ("WH", "W"),
    ("NG", "NG"), ("KH", "HH"), ("ZH", "ZH"), ("EE", "IY"), ("EA", "IY"), ("OO", "UW"), ("OU", "AW"),
    ("OW", "OW"), ("AI", "EY"), ("AY", "EY"), ("EI", "EY"), ("OA", "OW"), ("OI", "OY"), ("OY", "OY"),
    ("AU", "AO"), ("AW", "AO"), ("EW", "UW"), ("UE", "UW"), ("AR", "AA R"), ("ER", "ER"), ("IR", "ER"),
    ("UR", "ER"), ("OR", "AO R"),
]  # fmt: skip
_EN_ONE = {
    "A": "AE", "B": "B", "D": "D", "E": "EH", "F": "F", "G": "G", "I": "IH", "J": "JH", "K": "K", "L": "L",
    "M": "M", "N": "N", "O": "AA", "P": "P", "Q": "K", "R": "R", "S": "S", "T": "T", "U": "AH", "V": "V",
    "W": "W", "X": "K S", "Z": "Z",
}  # fmt: skip
_LONG = {"A": "EY", "E": "IY", "I": "AY", "O": "OW", "U": "UW", "Y": "AY"}
_ARPA_VOWELS = {"AA", "AE", "AH", "AO", "AW", "AY", "EH", "ER", "EY", "IH", "IY", "OW", "OY", "UH", "UW"}

# Cyrillic to ARPAbet for the English model.
_RU_EN = {
    "а": "AA", "б": "B", "в": "V", "г": "G", "д": "D", "е": "EH", "ё": "Y AO", "ж": "ZH", "з": "Z", "и": "IY",
    "й": "Y", "к": "K", "л": "L", "м": "M", "н": "N", "о": "AO", "п": "P", "р": "R", "с": "S", "т": "T",
    "у": "UW", "ф": "F", "х": "HH", "ц": "T S", "ч": "CH", "ш": "SH", "щ": "SH", "ъ": "", "ы": "IH", "ь": "",
    "э": "EH", "ю": "Y UW", "я": "Y AA",
}  # fmt: skip
# Latin to Cyrillic for the Russian model, longest match first.
_LAT_RU = [
    ("SHCH", "щ"), ("SCH", "ш"), ("TCH", "ч"), ("SH", "ш"), ("CH", "ч"), ("ZH", "ж"), ("KH", "х"), ("TH", "т"),
    ("PH", "ф"), ("TS", "ц"), ("CK", "к"), ("QU", "кв"), ("YA", "я"), ("YU", "ю"), ("YO", "йо"), ("EE", "и"),
    ("EA", "и"), ("OO", "у"), ("AY", "ей"), ("EY", "ей"), ("AI", "ей"), ("OY", "ой"), ("OI", "ой"),
    ("A", "а"), ("B", "б"), ("C", "к"), ("D", "д"), ("E", "е"), ("F", "ф"), ("G", "г"), ("H", "х"), ("I", "и"),
    ("J", "дж"), ("K", "к"), ("L", "л"), ("M", "м"), ("N", "н"), ("O", "о"), ("P", "п"), ("Q", "к"), ("R", "р"),
    ("S", "с"), ("T", "т"), ("U", "у"), ("V", "в"), ("W", "у"), ("X", "кс"), ("Y", "и"), ("Z", "з"),
]  # fmt: skip


def _en_letters(word: str) -> list[str]:
    """Letter rules for a word the dictionary does not have ("HEFFY")."""
    w = word.upper()
    out: list[str] = []
    i = 0
    while i < len(w):
        ch = w[i]
        rest = w[i + 1 :]
        # A double consonant is one sound ("FF" in Heffy).
        if ch not in _VOWELS and rest[:1] == ch:
            i += 1
            continue
        # Magic e: vowel, one consonant, final E ("Kate", "Mike").
        if ch in "AEIOU" and len(rest) == 2 and rest[0] not in _VOWELS and rest[1] == "E":
            out += [_LONG[ch], *_EN_ONE.get(rest[0], rest[0]).split()]
            break
        if ch == "E" and not rest and len(w) > 2 and out:
            break  # final silent e
        for g, p in _EN_GROUPS:
            if w.startswith(g, i):
                out += p.split()
                i += len(g)
                break
        else:
            if ch == "C":
                out.append("S" if rest[:1] in ("E", "I", "Y") else "K")
            elif ch == "H":
                if rest[:1] in _VOWELS:
                    out.append("HH")  # a silent h before a consonant or at the end
            elif ch == "Y":
                out += ["Y"] if i == 0 and rest[:1] in "AEIOU" else (["IY"] if not rest else ["IH"])
            elif ch == "O" and not rest:
                out.append("OW")
            else:
                out += _EN_ONE[ch].split()
            i += 1
    return out


def _stress(phones: list[str], final_stress: int = 0) -> str:
    out, first = [], True
    for p in phones:
        if p in _ARPA_VOWELS:
            s = 1 if first else 0
            first = False
            out.append(f"{p}{s}")
        else:
            out.append(p)
    if final_stress and out and out[-1][:-1] in _ARPA_VOWELS and len([p for p in out if p[-1:].isdigit()]) > 1:
        out[-1] = out[-1][:-1] + str(final_stress)
    return " ".join(out)


# ARPAbet phones with an optional stress digit, one space apart (S23): what a
# dictionary line must be before it reaches the keyword string.
_PHONES = re.compile(r"^[A-Z]+[0-2]?( [A-Z]+[0-2]?)*$")
# A keyword line never holds sherpa-onnx's own separators.
_TOKENS = re.compile(r"^[^:#@/\r\n]+$")


def _lexicon(word: str) -> str | None:
    path = model_dir("en") / "en.phone"
    key = word.upper() + " "
    try:
        with open(path, encoding="utf-8") as f:
            for line in f:
                if line.startswith(key):
                    phones = line[len(key) :].strip()
                    return phones if _PHONES.match(phones) else None
    except OSError:
        return None
    return None


def _ru_from_latin(word: str) -> str:
    w, out, i = word.upper(), [], 0
    while i < len(w):
        for g, r in _LAT_RU:
            if w.startswith(g, i):
                # "e" opening a word is "э" ("Emma" is "эмма"); final "y" is "и".
                out.append("э" if g == "E" and i == 0 else r)
                i += len(g)
                break
        else:
            i += 1
    return "".join(out)


def _collapse(s: str) -> str:
    return re.sub(r"(.)\1", r"\1", s)


@dataclass(frozen=True)
class Spelling:
    """How the detector listens for the name: keyword tokens per model, and
    the two readable forms the app shows ("HEH-fee", "хеффи")."""

    word: str
    en: tuple[str, ...]
    ru: tuple[str, ...]
    shown_en: str
    shown_ru: str


def spell(word: str) -> Spelling:
    w = check_word(word)
    parts = re.split(r"[ -]", w)
    cyrillic = bool(_CYRILLIC.match(w))
    # English phones: per word, dictionary first, then letter rules.
    en_words: list[list[str]] = []
    for p in parts:
        if cyrillic:
            ph = [x for c in p.lower() for x in _RU_EN[c].split()]
            en_words.append([_stress(_merge(ph))])
            continue
        lex = _lexicon(p)
        rules = _en_letters(p)
        forms = [lex] if lex else []
        forms += [_stress(rules), _stress(rules, final_stress=1)]
        en_words.append(list(dict.fromkeys(f for f in forms if f)))
    en = [" ".join(c) for c in _combos(en_words)][:6]
    # Russian: as written, or transliterated; with single consonants and an
    # unstressed е said as и ("хиффи"), the way Russian speakers reduce it.
    ru_text = " ".join(p.lower() if cyrillic else _ru_from_latin(p) for p in parts)
    ru_forms = [ru_text, _collapse(ru_text)]
    if "е" in ru_text:
        ru_forms += [ru_text.replace("е", "и", 1), _collapse(ru_text.replace("е", "и", 1))]
    ru_forms = list(dict.fromkeys(ru_forms))
    shown_en = "-".join(_readable(c[0]) for c in en_words) if en_words else ""
    return Spelling(w, tuple(dict.fromkeys(en)), tuple(ru_forms), shown_en, ru_text)


def _merge(phones: list[str]) -> list[str]:
    out: list[str] = []
    for p in phones:
        if not out or out[-1] != p:
            out.append(p)
    return out


def _combos(lists: list[list[str]]) -> list[list[str]]:
    acc: list[list[str]] = [[]]
    for options in lists:
        acc = [a + [o] for a in acc for o in options][:8]
    return acc


_READ = {
    "AA": "ah", "AE": "a", "AH": "uh", "AO": "aw", "AW": "ow", "AY": "eye", "EH": "eh", "ER": "er", "EY": "ay",
    "IH": "ih", "IY": "ee", "OW": "oh", "OY": "oy", "UH": "u", "UW": "oo", "HH": "h", "JH": "j", "CH": "ch",
    "SH": "sh", "ZH": "zh", "TH": "th", "DH": "th", "NG": "ng", "Y": "y",
}  # fmt: skip


def _readable(phones: str) -> str:
    """ARPAbet to a spelling people read: "HH EH1 F IY0" is "HEH-fee"
    (consonants go with the vowel after them, the stressed syllable in capitals)."""
    sylls: list[str] = []
    onset = last = ""
    for p in phones.split():
        base, stress = (p[:-1], p[-1]) if p[-1:].isdigit() else (p, "")
        txt = _READ.get(base, base.lower())
        if stress:
            if sylls and len(onset) > 1 and base in _ARPA_VOWELS:
                cut = len(onset) - len(_READ.get(last, last.lower()))
                tail = onset[:cut]
                sylls[-1] += tail.upper() if sylls[-1].isupper() else tail
                onset = onset[cut:]
            syl = onset + txt
            sylls.append(syl.upper() if stress == "1" else syl)
            onset = ""
        else:
            onset += txt
            last = base
    if onset:
        if sylls:
            sylls[-1] += onset.upper() if sylls[-1].isupper() else onset
        else:
            sylls.append(onset)
    return "-".join(sylls)


# ---------------------------------------------------------------- SentencePiece


def _varint(b: bytes, i: int) -> tuple[int, int]:
    shift = r = 0
    while True:
        c = b[i]
        i += 1
        r |= (c & 0x7F) << shift
        if c < 0x80:
            return r, i
        shift += 7


def _fields(b: bytes):
    i = 0
    while i < len(b):
        key, i = _varint(b, i)
        f, wt = key >> 3, key & 7
        if wt == 0:
            v, i = _varint(b, i)
        elif wt == 1:
            v, i = b[i : i + 8], i + 8
        elif wt == 2:
            n, i = _varint(b, i)
            v, i = b[i : i + n], i + n
        elif wt == 5:
            v, i = b[i : i + 4], i + 4
        else:
            raise ValueError("not a SentencePiece model")
        yield f, wt, v


def load_pieces(path: Path) -> dict[str, float]:
    """The normal pieces of a SentencePiece model and their scores (its
    protobuf read by hand: no sentencepiece package needed for a few words)."""
    pieces: dict[str, float] = {}
    for f, wt, v in _fields(path.read_bytes()):
        if f == 1 and wt == 2:
            piece, score, kind = None, 0.0, 1
            for ff, _, vv in _fields(v):
                if ff == 1:
                    piece = bytes(vv).decode("utf-8")
                elif ff == 2:
                    score = struct.unpack("<f", vv)[0]
                elif ff == 3:
                    kind = vv
            if piece is not None and kind == 1:
                pieces[piece] = score
    return pieces


def segment(text: str, pieces: dict[str, float], n: int = 2) -> list[str]:
    """The `n` best ways to write `text` in pieces (unigram scores), as
    space-separated token strings; [] when it cannot be written at all."""
    out = []
    for word_options in [_nbest(w, pieces, n) for w in text.split()]:
        if not word_options:
            return []
        out = [f"{a} {b}".strip() for a in (out or [""]) for b in word_options][: n * 2]
    return out


def _nbest(word: str, pieces: dict[str, float], n: int, maxlen: int = 12) -> list[str]:
    s = "▁" + word
    best: list[list[tuple[float, list[str]]]] = [[] for _ in range(len(s) + 1)]
    best[0] = [(0.0, [])]
    for j in range(1, len(s) + 1):
        cands = []
        for i in range(max(0, j - maxlen), j):
            p = s[i:j]
            if p in pieces:
                cands += [(sc + pieces[p], seg + [p]) for sc, seg in best[i]]
        cands.sort(key=lambda c: -c[0])
        best[j] = cands[:n]
    return [" ".join(seg) for _, seg in best[len(s)]]


# ---------------------------------------------------------------- listening

_spotters: dict[str, object] = {}
_spotters_lock = threading.Lock()


def _spotter(key: str):
    """One loaded model per process; streams are per detector."""
    with _spotters_lock:
        if key not in _spotters:
            import sherpa_onnx

            m, folder = MODELS[key], model_dir(key)
            keywords = folder / "keywords.txt"
            if not keywords.is_file():
                keywords.write_bytes(b"")  # holds no audio: sherpa-onnx just needs the file
            # sherpa-onnx ends the process on a missing file instead of raising:
            # check every path here first.
            for name in (m.encoder, m.decoder, m.joiner, "tokens.txt"):
                if not (folder / name).is_file():
                    raise WakeError("The wake word model is not downloaded. See Settings > Voice.")
            _spotters[key] = sherpa_onnx.KeywordSpotter(
                tokens=str(folder / "tokens.txt"),
                encoder=str(folder / m.encoder),
                decoder=str(folder / m.decoder),
                joiner=str(folder / m.joiner),
                keywords_file=str(keywords),
                num_threads=1,
                max_active_paths=4,
                num_trailing_blanks=1,
                provider="cpu",
            )
        return _spotters[key]


_pieces: dict[str, dict[str, float]] = {}


def keywords(spelling: Spelling, sensitivity: str) -> dict[str, str]:
    """The keyword line each model listens for (sherpa-onnx's format)."""
    out = {}
    for key, forms in (("en", spelling.en), ("ru", spelling.ru)):
        thr, boost = TUNING[key][sensitivity]
        if key == "ru":
            if "ru" not in _pieces:
                _pieces["ru"] = load_pieces(model_dir("ru") / "bpe.model")
            # A bare "▁" piece is a worse spelling of the same word: skip it.
            token_lines = [t for f in forms for t in segment(f, _pieces["ru"], 3) if not t.startswith("▁ ")]
        else:
            token_lines = [t for t in forms if _PHONES.match(t)]
        token_lines = list(dict.fromkeys(t for t in token_lines if _TOKENS.match(t)))
        if token_lines:
            out[key] = "/".join(f"{t} :{boost} #{thr} @W" for t in token_lines)
    return out


@dataclass
class Detection:
    word: str
    model: str  # which model heard it: en or ru
    at: float  # seconds of audio the detector had been fed
    prefix: bytes  # the audio right after the name (at most PREFIX_S), PCM16 24 kHz


class WakeDetector:
    """Listens for one name in PCM16 24 kHz mono. Everything runs in this
    process; nothing is sent, transcribed or written. `local` says so to the
    session, which refuses a detector that is not."""

    local = True

    def __init__(self, word: str, sensitivity: str = "normal", models: Iterable[str] = ("en", "ru")):
        if sensitivity not in SENSITIVITIES:
            raise ValueError("sensitivity must be low, normal or high")
        import numpy as np

        self.np = np
        models = tuple(models)
        verify(models)  # S23: the files' hashes, before anything of them is read
        self.spelling = spell(word)
        self.word = self.spelling.word
        self.sensitivity = sensitivity
        lines = keywords(self.spelling, sensitivity)
        self.models = {k: (_spotter(k), lines[k]) for k in models if k in lines}
        if not self.models:
            raise WakeError("This name cannot be heard by the wake word model. Try another name.")
        self.streams: dict[str, object] = {}
        for k, (spotter, line) in self.models.items():
            self.streams[k] = spotter.create_stream(line)  # ValueError on a line it cannot encode
        self.ring = bytearray()  # the newest audio, at most RING_S
        self.pending = bytearray()  # fed to the models in DECODE_S pieces
        self.samples = 0
        self.floor = -70.0
        self.open_until = -1.0
        self.closed_since = 0.0
        self.paused = False

    @property
    def ring_limit(self) -> int:
        return int(RING_S * RATE) * 2

    def _fresh_streams(self) -> None:
        for k, (spotter, line) in self.models.items():
            self.streams[k] = spotter.create_stream(line)

    def reset(self) -> None:
        """Forget everything heard so far (after a request, a pause)."""
        self.ring.clear()
        self.pending.clear()
        self.open_until = -1.0
        self._fresh_streams()

    def feed(self, pcm: bytes) -> Detection | None:
        np = self.np
        pcm = pcm[: len(pcm) // 2 * 2]
        if not pcm:
            return None
        self.ring += pcm
        del self.ring[: max(0, len(self.ring) - self.ring_limit)]
        self.samples += len(pcm) // 2
        t = self.samples / RATE
        x = np.frombuffer(pcm, np.int16).astype(np.float32)
        rms = float(np.sqrt(np.mean(x * x))) / 32768 if len(x) else 0.0
        db = 20 * np.log10(rms) if rms > 0 else -120.0
        loud = db > max(GATE_MIN_DB, self.floor + GATE_MARGIN_DB)
        was_open = t - len(pcm) / 2 / RATE < self.open_until
        if not loud and not was_open:
            self.floor = 0.97 * self.floor + 0.03 * db if db > self.floor else 0.8 * self.floor + 0.2 * db
        if loud:
            if not was_open:
                if t - self.closed_since > GATE_RESET_S:
                    self._fresh_streams()
                pre = int(GATE_PREROLL_S * RATE) * 2
                self.pending = bytearray(self.ring[-pre:])  # includes this chunk
            else:
                self.pending += pcm
            self.open_until = t + GATE_HANGOVER_S
        elif was_open:
            self.pending += pcm
            if t >= self.open_until:
                self.closed_since = t
        else:
            return None
        step = int(DECODE_S * RATE) * 2
        while len(self.pending) >= step or (self.pending and t >= self.open_until):
            piece, self.pending = bytes(self.pending[:step]), self.pending[step:]
            hit = self._decode(piece)
            if hit is not None:
                prefix = bytes(self.ring[-int(PREFIX_S * RATE) * 2 :])
                self.reset()
                return Detection(self.word, hit, t, prefix)
        return None

    def _decode(self, piece: bytes) -> str | None:
        np = self.np
        wave = np.frombuffer(piece, np.int16).astype(np.float32) / 32768
        for k, (spotter, _) in self.models.items():
            s = self.streams[k]
            s.accept_waveform(RATE, wave)
            while spotter.is_ready(s):
                spotter.decode_stream(s)
                if spotter.get_result(s):
                    spotter.reset_stream(s)
                    return k
        return None


# ---------------------------------------------------------------- the request

_LEAD_NAME = r"^(?:(?:hey|hi|ok|okay|эй|ну|окей)[\s,]+)?{name}[\s,.!?:;-]*"


def strip_name(text: str, word: str) -> str:
    """The request without the name it may start with ("Heffy, open mail" is
    "open mail"). Speech-to-text may spell a made-up name its own way, so the
    first word is dropped when it sounds like the name in letters (Heffy,
    Hefi, Хеффи)."""
    forms = {word.lower(), _ru_from_latin(word).lower() if _LATIN.match(word) else word.lower()}
    forms |= {_collapse(f) for f in forms}
    names = "|".join(sorted((re.escape(f) for f in forms), key=len, reverse=True))
    out = re.sub(_LEAD_NAME.format(name=f"(?:{names})"), "", text.strip(), count=1, flags=re.IGNORECASE)
    if out != text.strip():
        return out.strip()
    first, _, rest = text.strip().partition(" ")
    if rest and _sounds_like(first.strip(",.!?:;").lower(), forms):
        return rest.strip(" ,.!?:;-")
    return text.strip()


def _sounds_like(a: str, forms: set[str]) -> bool:
    a = _collapse(_ru_from_latin(a) if a.isascii() else a)
    return any(_distance(a, _collapse(f)) <= max(1, len(f) // 4) for f in forms)


def _distance(a: str, b: str) -> int:
    prev = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        cur = [i]
        for j, cb in enumerate(b, 1):
            cur.append(min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (ca != cb)))
        prev = cur
    return prev[-1]
