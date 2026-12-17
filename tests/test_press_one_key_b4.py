"""B2 review, N15: `press shift delete` (a space, not `+`) and `press enter,
del` are parse errors instead of pressing only the first key; so are words
after the key of `hold` and `release`."""

from __future__ import annotations

import pytest

from freefall.commands import Command, Rejected, parse_line


@pytest.mark.parametrize(
    "line",
    [
        "press shift delete",
        "press enter, del",
        "press return harmless cancel",
        "press control c",
        "hold shift now",
        "release shift please",
    ],
)
def test_more_than_one_key_without_plus_is_a_parse_error(line):
    assert isinstance(parse_line(line), Rejected), line


@pytest.mark.parametrize(
    "line, keys",
    [
        ("press shift+delete", ["shift", "forwarddelete"]),
        ("press shift + delete", ["shift", "forwarddelete"]),
        ("press return", ["return"]),
        ("press ctrl+c", ["control", "c"]),
    ],
)
def test_one_key_or_a_plus_combo_still_parses(line, keys, monkeypatch):
    monkeypatch.setattr("sys.platform", "win32")
    cmd = parse_line(line)
    assert isinstance(cmd, Command), cmd
    assert list(cmd.args["keys"]) == keys
