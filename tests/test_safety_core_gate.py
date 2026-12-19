"""Uncovered statements of the safety gate core."""

from __future__ import annotations

import asyncio

import pytest
from brain_host import as_brain_host

from heffy.commands import parse_line
from heffy.decide.base import Answer, MalformedDecision
from heffy.safety import gate as g
from heffy.safety.gate import Lines, SafetyGate, Spot, Verdict


@pytest.fixture(autouse=True)
def _mac_brain(monkeypatch):
    as_brain_host(monkeypatch, "macos")


# ---------------------------------------------------------------- parsing and text helpers
def test_presses_return_covers_press_hold_and_other_verbs():
    assert g.presses_return(parse_line("press return")) is True
    assert g.presses_return(parse_line("hold return")) is True
    assert g.presses_return(parse_line("hold cmd")) is False
    assert g.presses_return(parse_line("click 1 2")) is False


def test_ansi_c_escape_at_end_and_nested_arithmetic():
    assert g._ansi_c_escape("\\", 0) == ("\\", 1)
    assert g.ansi_c_strings("$((1+(2)))") == "$((1+(2)))"
    assert g.ansi_c_strings("$'(nested)'", quotes=False) == "(nested)"


def test_element_surroundings_collects_named_fields_only():
    el = {
        "title": "Main",
        "ancestor": "  Parent  ",
        "dialog": "Delete report?",
        "layer": "Sheet",
        "context": "Composer",
        "role": "AXTextArea",
        "index": 3,
    }
    assert g.element_surroundings(el) == ["Main", "Parent", "Delete report?", "Sheet", "Composer"]
    assert g.element_surroundings({"title": "Only", "ancestor": " ", "dialog": None}) == ["Only"]


def test_editor_text_area_states():
    area = {"role": "AXTextArea", "title": "Note"}
    assert g.editor_text_area(area, "com.apple.notes") is True
    assert g.editor_text_area({**area, "title": "Chat message"}, "com.apple.notes") is False
    assert g.editor_text_area({**area, "title": "Terminal"}, "com.apple.notes") is False
    assert g.editor_text_area({**area, "ancestor": "terminal_output"}, "com.apple.notes") is False
    assert g.editor_text_area({**area, "role": "AXTextField"}, "com.apple.notes") is False
    assert g.editor_text_area(area, "com.example.other") is False
    code_editor = {"role": "AXTextArea", "title": "Editor content; file.py"}
    assert g.editor_text_area(code_editor, "com.microsoft.vscode") is True
    assert g.editor_text_area({"role": "AXTextArea", "title": "Chat"}, "com.microsoft.vscode") is False


def test_non_dict_arguments_are_safe():
    assert g.terminal_of(None) == ""
    assert g.launcher_of(None) is False
    assert g.plain_role(None) == ""
    assert g.return_may_send(None) is False
    assert g.SafetyGate.fast_field(None) is False
    assert g.SafetyGate.fast_field([]) is False


def test_clip_middle_short_text_and_shown_line_note_truncation(monkeypatch):
    assert g.clip_middle("short text") == "short text"
    monkeypatch.setattr(g, "GAP_NOTE_CHARS", 10)
    text = "a" * 60 + " https://example.com/verylongpath " + "b" * 120
    out = g.shown_line(text)
    assert "hosts exa…" in out and "example.com" not in out


# ---------------------------------------------------------------- URL rules
def test_url_of_edge_cases():
    assert g.url_of("example.com/path extra", typed=True) is None  # typed line with a blank: a search
    assert g.url_of("example.com:8080/path") == ("http", "example.com", "/path", "example.com:8080/path")
    assert g.url_of("mailto:user@example.com") is None
    assert g.url_of("http://[bad") == ("http", "", "http://[bad", "http://[bad")
    assert g.host_named("", "open anything") is False


# ---------------------------------------------------------------- typed line state
def test_lines_keeps_only_the_most_recent_places():
    lines = Lines()
    for i in range(Lines.PLACES + 1):
        lines.focus(Spot("other", f"place {i}", f"k{i}"))
    assert len(lines.records) == Lines.PLACES
    assert "k0" not in lines.records and "k1" in lines.records


def test_typed_overflow_setter_and_reason():
    gate = SafetyGate(platform="macos")
    gate.typed_overflow = True
    assert gate.typed_overflow is True and gate.line.overflow is True
    reason = gate.terminal_reason("Terminal", parse_line("press return"))
    assert "only the last 4000 characters typed were kept" in reason


def test_spot_of_none_or_empty_and_launcher_without_a_record():
    gate = SafetyGate(platform="macos")
    assert gate.spot_of(None) is None and gate.spot_of({}) is None
    gate.lines.spot = Spot("launcher", "the Run box", "?run")
    assert gate.launcher_submit(parse_line("click 1 2"), Verdict("allow")) is None


def test_launcher_floor_ignores_held_modifiers(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    gate = SafetyGate(platform="windows")
    assert gate.launcher_floor(parse_line("hold cmd"), []) == ""


# ---------------------------------------------------------------- scores, malformed deciders, confirmations
def test_normalized_score_rejects_unconvertible_values():
    assert g.normalized_score(Answer(name="risk", kind="score", score=object()), 5) is None
    assert g.normalized_score(Answer(name="risk", kind="score", score=1), 1) == 1.0


def test_malformed_decider_reply_asks_instead_of_running():
    class Malformed:
        name = "stub"

        async def decide(self, questions, *, text="", images=(), state=None):
            raise MalformedDecision("bad reply")

    gate = SafetyGate(Malformed(), platform="macos")
    v = asyncio.run(gate.check(parse_line("click 10 10"), None, "Task: delete the old notes"))
    assert v.action == "confirm"
    assert "malformed reply" in v.backend and "no risk answer" in v.backend


def test_a_failing_confirm_callback_counts_as_no():
    async def explode(cmd, verdict):
        raise RuntimeError("prompt closed")

    gate = SafetyGate(live=True, confirm=explode, platform="macos")
    v = asyncio.run(gate.finalize(parse_line("click 10 10"), Verdict("confirm", "test question")))
    assert v.action == "deny" and "(not confirmed)" in v.reason
