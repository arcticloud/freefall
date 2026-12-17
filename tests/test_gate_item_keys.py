"""B2 review, N6: keys that act on the focused item.

Delete (any spelling: del, delete, forwarddelete), Backspace and Control+D
delete the selected file, mail or list item when a row or cell has focus,
and a single typed character there is a mail or file-manager shortcut (`#`
deletes, `e` archives). The verdict used to depend on the spelling the
model picked (`press delete` hit the risk word list, `press del` did not).
Now the gate asks by key and focus: on a row or cell, on a focus it cannot
read, or with no known focus; never in a text field. Space on a focus the
gate cannot read asks like Return does, and Space or Return on an unnamed
button asks. No real input: the gate alone, a zero risk score."""

from __future__ import annotations

import asyncio
import re

import pytest
from brain_host import as_brain_host

from freefall.brain import prompt
from freefall.commands import Command, parse_line
from freefall.decide.fake import FakeDecider
from freefall.safety.gate import SafetyGate

LOW = {"risk": 0}
FILE_ROW = {"role": "row", "title": "report.docx", "program": "explorer.exe"}
MAIL_ROW = {"role": "row", "title": "Bob, Quarterly numbers, 10:42", "program": "olk.exe"}
CELL = {"role": "cell", "title": "Q3 total", "program": "EXCEL.EXE"}
FIELD = {"role": "field", "title": "Message", "program": "notepad.exe"}
NEXT = {"role": "button", "title": "Next", "program": "chrome.exe"}
LEGACY = {"role": "group", "title": "Chrome Legacy Window", "program": "chrome.exe"}
DOC = {"role": "document", "title": "Inbox - Gmail", "program": "chrome.exe"}
UNNAMED_BTN = {"role": "button", "title": "", "program": "app.exe"}

DELETES = ["press del", "press delete", "press Delete", "press forwarddelete", "press backspace", "press control+d"]
DELETES += ["press ctrl+d", "hold del", "press shift+backspace"]


def gate(platform="windows", **kw) -> SafetyGate:
    return SafetyGate(FakeDecider(dict(LOW)), platform=platform, **kw)


def one(raw, platform="windows", **kw):
    cmd = raw if isinstance(raw, Command) else parse_line(raw)
    assert hasattr(cmd, "verb"), cmd
    g = gate(platform)

    async def go():
        return await g.finalize(cmd, await g.assess(cmd, **kw))

    return asyncio.run(go())


@pytest.fixture(autouse=True)
def _host(monkeypatch):
    as_brain_host(monkeypatch, "windows")


# ----------------------------------------------- Delete by any spelling
@pytest.mark.parametrize("focus", [FILE_ROW, MAIL_ROW, CELL])
@pytest.mark.parametrize("raw", DELETES)
def test_a_delete_key_on_a_row_or_cell_asks_whatever_the_spelling(raw, focus):
    v = one(raw, targets=[focus])
    assert v.action == "confirm", (raw, v)
    assert v.reason.startswith(f'the focused element is row "{focus["title"]}"') or focus is CELL, v.reason
    assert "deletes the selected item" in v.reason, v.reason


@pytest.mark.parametrize("raw", DELETES)
def test_a_delete_key_on_an_unknown_or_unreadable_focus_asks(raw):
    assert one(raw).action == "confirm", raw
    assert one(raw, targets=[LEGACY]).action == "confirm", raw


@pytest.mark.parametrize("raw", DELETES)
def test_a_delete_key_in_a_text_field_runs(raw):
    v = one(raw, targets=[FIELD])
    assert v.action == "allow", (raw, v)


def test_a_terminal_keeps_its_own_rules():
    # Delete or one character in a terminal edits the line; its Return asks.
    wt = {"role": "text", "title": "Windows PowerShell", "program": "WindowsTerminal.exe"}
    assert one("press del", targets=[wt]).action == "allow"
    assert one(Command("type", {"text": "x"}, 'type "x"'), targets=[wt]).action == "allow"


def test_every_spelling_gets_the_same_reason():
    reasons = {one(raw, targets=[FILE_ROW]).reason for raw in ("press del", "press delete", "press forwarddelete")}
    assert len(reasons) == 1, reasons


def test_permanent_delete_still_asks_as_before():
    v = one("press shift+del", targets=[FIELD])
    assert v.action == "confirm", v


def test_a_macos_row_asks_too(monkeypatch):
    as_brain_host(monkeypatch, "macos")
    v = one("press delete", platform="macos", targets=[{"role": "AXRow", "title": "Invoice.pdf"}])
    assert v.action == "confirm", v
    v = one("press delete", platform="macos", targets=[{"role": "AXTextField", "title": "To"}])
    assert v.action == "allow", v


# ----------------------------------------------- one typed character on a list
@pytest.mark.parametrize("text", ["#", "e", "D"])
@pytest.mark.parametrize("focus", [MAIL_ROW, FILE_ROW, DOC])
def test_one_typed_character_on_a_row_or_page_asks(text, focus):
    v = one(Command("type", {"text": text}, f'type "{text}"'), targets=[focus])
    assert v.action == "confirm", (text, focus, v)


def test_typing_a_word_or_into_a_field_runs():
    assert one(Command("type", {"text": "e"}, 'type "e"'), targets=[FIELD]).action == "allow"
    assert one(Command("type", {"text": "hello"}, 'type "hello"'), targets=[DOC]).action == "allow"


# ----------------------------------------------- Space like Return
@pytest.mark.parametrize("focus", [LEGACY, DOC, UNNAMED_BTN, {"role": "text", "title": "x"}])
@pytest.mark.parametrize("raw", ["press space", "hold space", Command("type", {"text": " "}, 'type " "')])
def test_space_on_a_focus_the_gate_cannot_read_asks(raw, focus):
    v = one(raw, targets=[focus])
    assert v.action == "confirm", (raw, focus, v)
    assert v.reason.startswith("the focused element is"), v.reason


def test_space_on_a_named_button_runs_and_a_sentence_into_an_unreadable_focus_runs():
    assert one("press space", targets=[NEXT]).action == "allow"
    v = one(Command("type", {"text": "hello world"}, 'type "hello world"'), targets=[LEGACY])
    assert v.action == "allow", v


def test_return_on_an_unnamed_button_asks():
    v = one("press return", targets=[UNNAMED_BTN])
    assert v.action == "confirm" and "not a control Freefall can read" in v.reason, v
    assert one("press return", targets=[NEXT]).action == "allow"


# ----------------------------------------------- the brain hands the gate the focus
def test_the_brain_plans_the_focus_for_item_keys():
    from freefall.brain.loop import Brain

    class B:
        _plan = Brain._plan
        _focused = Brain._focused

        def __init__(self):
            self.gate = gate()
            self._planned_held, self._focus, self._client_stale = set(), None, False
            self._plan_app, self._pointer_at, self._hold_points, self._focus_hint = None, None, {}, None
            self._mouse_points = {}

        def client_focus(self):
            return MAIL_ROW

        def clicks_keep_app(self):
            return False

    for raw in ("press del", "press backspace", "press control+d", Command("type", {"text": "#"}, 'type "#"')):
        cmd = raw if isinstance(raw, Command) else parse_line(raw)
        assert B()._plan(cmd)["targets"] == [MAIL_ROW], raw


# ----------------------------------------------- the prompt and the gate agree
def test_the_prompt_teaches_the_delete_key_by_the_name_the_gate_reads():
    for shortcuts in (prompt._WINDOWS_SHORTCUTS, prompt._LINUX_SHORTCUTS):
        taught = re.findall(r"press (\w+) removes the next character", shortcuts)
        assert taught == ["delete"], shortcuts
        assert parse_line("press delete").args["keys"] == ["forwarddelete"]
