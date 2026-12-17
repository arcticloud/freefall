"""S15: `say`, `done` and `note` have a length cap, and the cut is marked.

The panel clamps the answer it shows to 4000 characters (history.rs
MAX_ANSWER_CHARS, overlay MAX_ANSWER). Megabytes of model text used to reach
the panel whole and freeze its UI thread; the brain now cuts them first."""

from __future__ import annotations

import pytest

from freefall.commands import CUT_MARK, MAX_REPLY_CHARS, Command, parse_line


def parsed(line: str) -> Command:
    p = parse_line(line)
    assert isinstance(p, Command), p
    return p


def test_the_cap_matches_the_panel_answer_clamp():
    assert MAX_REPLY_CHARS == 4000


@pytest.mark.parametrize("verb", ["say", "done", "note"])
def test_a_long_reply_is_cut_to_the_cap_and_marked(verb):
    text = "a" * 3000 + "b" * 5_000_000
    c = parsed(f'{verb} "{text}"')
    out = c.args["text"]
    assert len(out) == MAX_REPLY_CHARS
    assert out.endswith(CUT_MARK)
    assert out.startswith("a" * 3000)


@pytest.mark.parametrize("verb", ["say", "done", "note"])
def test_a_reply_at_the_cap_is_kept_whole(verb):
    text = "x" * MAX_REPLY_CHARS
    assert parsed(f'{verb} "{text}"').args["text"] == text


@pytest.mark.parametrize("verb", ["say", "done", "note"])
def test_a_short_reply_is_untouched(verb):
    assert parsed(f'{verb} "All done, the file is saved."').args["text"] == "All done, the file is saved."


def test_the_cut_does_not_split_a_surrogate_free_character_or_leave_a_lone_escape():
    # Python strings are code points, so the cut never halves a character;
    # an emoji right at the cut is kept or dropped whole.
    text = "😀" * (MAX_REPLY_CHARS + 10)
    out = parsed(f'say "{text}"').args["text"]
    assert len(out) == MAX_REPLY_CHARS
    assert set(out[: -len(CUT_MARK)]) == {"😀"}


def test_type_keeps_its_own_limit():
    p = parse_line('type "' + "x" * 2_001 + '"')
    assert not isinstance(p, Command)
