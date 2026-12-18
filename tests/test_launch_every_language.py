"""Merge 7, seam 1: the launch step's refusals hold in every language that
alt-instant added.

The launch step (TASK-OPEN-APP, merge 6 F1-F6) lets only the person's own
instant `open` start a real program: one local request, one use (F1); a spoken
one only after a physical Yes on "Heard: ..." (F2); only safe installed-app
names and plain web links, never a file, a path, a shortcut or a scheme (F3).
`tests/test_open_launch.py` pins that for the English words. Here the same
checks run for every other language the brain understands, so that no new
phrase form becomes a way to start a program, click or press a key that the
English form would refuse.

No TCP, model or OS input: real WebSocket frames, a fake planner, a recording
socket, as in `test_open_launch.py`.
"""

import asyncio
import json
import pathlib
from types import SimpleNamespace

import pytest

from freefall import instant, instant_lang
from freefall.server import session as session_mod
from test_open_launch import LAUNCH, run_typed
from test_wake import SPEECH, new_session, settle

OTHER = [c for c in instant_lang.LANGS if c != "en"]
PHRASES = pathlib.Path(instant.__file__).parent / "instant_phrases"

# What English refuses to launch (test_open_launch.test_never_launchable).
NEVER = [
    "notepad.exe",
    "setup.lnk",
    "run.bat",
    "script.ps1",
    "payload.url",
    "installer.msi",
    "C:\\Windows\\notepad.exe",
    "\\\\server\\share",
    "~/Documents",
    "file:///C:/x",
    "ms-settings:",
    "shell:startup",
    "mailto:a@b.co",
    "javascript:alert(1)",
    "notepad /A secret.txt",
]
# A name every language's open table knows (German only opens known apps).
KNOWN = ["Notepad", "Editor", "Chrome"]


def file(code):
    return json.loads((PHRASES / f"{code}.json").read_text(encoding="utf-8"))


def open_forms(code):
    """Every way this language says "open {x}", as templates with `{x}`."""
    forms = []
    for template in file(code).get("args", {}).get("open", []):
        forms += instant_lang.expand(template)
    return forms


def say(form, name):
    return form.replace("{x}", name)


def open_request(code):
    """One (form, name) that this language turns into a launchable open."""
    for form in open_forms(code):
        for name in KNOWN:
            intent = instant.match(say(form, name), platform="windows")
            if intent is not None and intent.kind == "open" and instant.launchable(intent.text):
                return form, name
    raise AssertionError(f"{code} has no launchable spoken open: the launch step would never run in it")


def commands_of(code, kind):
    """The first phrase of a non-open command in this language."""
    for template in file(code)["commands"].get(kind, []):
        phrases = instant_lang.expand(template)
        if phrases:
            return phrases[0]
    return None


@pytest.mark.parametrize("code", OTHER)
def test_every_language_has_a_spoken_open_and_it_names_the_same_launch_as_english(code):
    form, name = open_request(code)
    intent = instant.match(say(form, name), platform="windows")
    english = instant.match("open " + intent.text, platform="windows")
    assert (intent.kind, intent.text) == (english.kind, english.text)
    assert instant.launchable(english.text)


@pytest.mark.parametrize("code", OTHER)
def test_no_language_turns_a_file_a_path_or_a_scheme_into_a_launch(code):
    """The open intent may exist, but `launchable` is the one gate the client
    sees: it must say no to every English refusal, in every phrasing."""
    refused = 0
    for form in open_forms(code):
        for name in NEVER:
            intent = instant.match(say(form, name), platform="windows")
            if intent is not None and intent.kind == "open":
                refused += 1
                assert not instant.launchable(intent.text), (code, form, name, intent.text)
    # German opens only apps and folders its table knows, so a file or a path
    # never reaches the parser at all (it goes to the model): nothing to refuse.
    assert refused or code in instant._KNOWN_OPEN_ONLY, f"{code}: no refusal reached the open parser"


@pytest.mark.parametrize("code", OTHER)
def test_a_typed_open_in_any_language_launches_exactly_like_the_english_one(monkeypatch, code):
    form, name = open_request(code)
    text = say(form, name)
    sent, done, brains = run_typed(monkeypatch, text)
    english, _, _ = run_typed(monkeypatch, "open " + instant.match(text, platform="windows").text)
    assert [c["line"] for c in sent] == [c["line"] for c in english]
    assert sent[0]["launch"] is True and sent[0]["mode"] == "dry-run"
    assert done["planned_by"] == "builtin" and done["origin"] == "user"
    b = brains[0]
    assert b.gate.origin == "user" and b.gate.request == text


@pytest.mark.parametrize("code", OTHER)
def test_a_typed_file_or_path_open_in_any_language_never_launches(monkeypatch, code):
    form, _ = open_request(code)
    for name in ("notepad.exe", "setup.lnk", "run.bat", "~/Documents"):
        sent, _, _ = run_typed(monkeypatch, say(form, name))
        assert all("launch" not in c for c in sent), (code, form, name)


@pytest.mark.parametrize("code", OTHER)
def test_a_history_replay_in_any_language_never_launches(monkeypatch, code):
    form, name = open_request(code)
    sent, _, _ = run_typed(monkeypatch, say(form, name), replay=True)
    assert all("launch" not in c for c in sent)


@pytest.mark.parametrize("code", OTHER)
def test_nothing_else_in_any_language_acts_in_the_launch_step(monkeypatch, code):
    """A scroll, a zoom and a click said in this language are still only shown
    as a plan in Dry-run: no `launch`, the gate never goes live."""
    seen = 0
    for kind in ("scroll_down", "zoom_in", "click", "next_tab"):
        text = commands_of(code, kind)
        if text is None:
            continue
        sent, _, brains = run_typed(monkeypatch, text)
        seen += 1
        assert all("launch" not in c and c["mode"] == "dry-run" for c in sent), (code, kind, text)
        assert brains[-1].gate.live is False and brains[-1].cfg.dry_run is True, (code, kind, text)
    assert seen, f"{code}: no command phrase was exercised"


@pytest.mark.parametrize("code", OTHER)
def test_a_spoken_open_in_any_language_waits_for_the_physical_yes(monkeypatch, code):
    form, name = open_request(code)
    spoken = say(form, name)

    async def run():
        s, ws = await new_session(monkeypatch, capabilities=LAUNCH)
        s.mode = "dry-run"
        started = []

        async def transcribe(*_):
            return spoken

        async def start(text, **kw):
            started.append((text, kw))

        monkeypatch.setattr(session_mod, "make_stt", lambda *_: SimpleNamespace(transcribe=transcribe))
        monkeypatch.setattr(s, "start", start)
        await s.listen(SPEECH * 20)
        await settle()
        questions = [e["data"] for e in ws.events if e["type"] == "confirm.request"]
        assert not started and len(questions) == 1, (code, spoken)
        assert questions[0]["summary"] == "Heard: " + spoken and questions[0]["wake"] is True
        reply = {"confirm_id": questions[0]["confirm_id"], "approved": True}
        await s.receive(json.dumps({"type": "confirm.reply", "data": reply}))
        await s.wake_question
        assert started == [(spoken, {"user": True})]

    asyncio.run(run())


@pytest.mark.parametrize("code", OTHER)
def test_the_launch_request_check_says_no_to_every_refusal_in_any_language(monkeypatch, code):
    """`Session.launch_request` is what lets a heard sentence take the real
    launch step; a file, a path or a scheme never does, whatever the language."""

    async def run():
        s, _ = await new_session(monkeypatch, capabilities=LAUNCH)
        s.mode = "dry-run"
        form, name = open_request(code)
        assert s.launch_request(say(form, name)) is True
        for bad in NEVER:
            for f in open_forms(code):
                assert s.launch_request(say(f, bad)) is False, (code, f, bad)

    asyncio.run(run())
