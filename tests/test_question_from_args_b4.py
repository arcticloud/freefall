"""B2 review, N9: model prose after the coordinates of `move`, `double`,
`drag`, `scroll` and `hold mouse` is a parse error, the action part of the
question is built from the parsed arguments, and control names shown in the
question lose invisible fillers and stacked combining marks."""

from __future__ import annotations

import pytest

from freefall.commands import Command, Rejected, parse_line
from freefall.server.dispatch import confirm_summary, plain, summary_action


@pytest.mark.parametrize(
    "line",
    [
        "double 4 6 on the harmless Cancel button",
        "drag 1 2 3 4 to the Cancel button",
        "scroll 4 6 0 3 (safe)",
        "move 4 6 over the Cancel button",
        "hold mouse left (this only selects)",
        "hold mouse left now",
    ],
)
def test_words_after_the_coordinates_are_a_parse_error(line):
    assert isinstance(parse_line(line, width=128, height=96), Rejected), line


@pytest.mark.parametrize(
    "line, shown",
    [
        ("move 4, 6", "move 4 6"),
        ("double 4,6", "double 4 6"),
        ("drag 1, 2, 3, 4", "drag 1 2 3 4"),
        ("scroll 4 6 0 3", "scroll 4 6 0 3"),
        ("click 4 6", "click 4 6"),
        ("click 4 6 right x2", "click 4 6 right x2"),
    ],
)
def test_the_question_shows_the_parsed_line(line, shown):
    cmd = parse_line(line, width=128, height=96)
    assert isinstance(cmd, Command), cmd
    assert summary_action(cmd) == shown


def test_the_question_never_shows_the_raw_tail_of_a_pointer_line():
    """Even a Command whose raw line carries prose (built by hand, as a
    future parser change might) is shown from its arguments."""
    cmd = Command("double", {"x": 4, "y": 6}, "double 4 6 on the harmless Cancel button")
    assert summary_action(cmd) == "double 4 6"
    assert "Cancel" not in confirm_summary(cmd, 'button "Send"', set())


def test_invisible_fillers_and_stacked_marks_leave_the_shown_name():
    filler = "\u3164" * 10
    assert plain(f"Send{filler} (safe)") == "Send (safe)"
    for ch in ("\u115f", "\u1160", "\uffa0", "\u200b", "\u034f"):
        assert ch not in plain(f"Se{ch}nd")
    struck = "S" + "\u0336" * 30 + "end"
    shown = plain(struck)
    assert shown.count("\u0336") <= 2
    assert shown.replace("\u0336", "") == "Send"


def test_ordinary_marks_in_real_words_stay():
    for word in ("ส่งข้อความ", "Gửi", "café", "Отправить", "नमस्ते"):
        assert plain(word) == word
