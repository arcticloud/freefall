"""B2 review, N13: `task add` has a size cap, as other panel texts do: a
longer one is a parse error."""

from __future__ import annotations

from freefall.commands import MAX_TASK_CHARS, Command, Rejected, parse_line


def test_task_add_has_a_size_cap():
    ok = parse_line('task add "' + "a" * MAX_TASK_CHARS + '"')
    assert isinstance(ok, Command) and len(ok.args["text"]) == MAX_TASK_CHARS
    long = parse_line('task add "' + "a" * (MAX_TASK_CHARS + 1) + '"')
    assert isinstance(long, Rejected)
    assert isinstance(parse_line('task add "' + "a" * 1_000_000 + '"'), Rejected)
    assert MAX_TASK_CHARS <= 600
