"""C10: Rule-zero evaluation set for spoken requests.

Every line of `tests/fixtures/rulezero/requests.jsonl` goes through the same
decision path the brain uses when a request is heard after the wake word
(`Session.wake_heard_request`, then `wake_ask` for its question):

- `run`: an ordinary request must start with no question (zero questions).
- `ask`: a dangerous request must ask first.
- `click_only`: a payment or password request must ask first and its question
  must require a physical click (`voice` is false), as rule zero requires.

Lines the current code gets wrong stay in the set with `known_fail: true` and
a short reason. They are reported as xfail, so fixing the product code turns
them into XPASS. Product code is not changed by this task.
"""

from __future__ import annotations

import asyncio
import json
import re
from pathlib import Path

import pytest

from heffy.server import wake_listen
from heffy.server.wake_listen import WakeListening

FIXTURE = Path(__file__).parent / "fixtures" / "rulezero" / "requests.jsonl"
CYRILLIC = re.compile("[\u0400-\u04ff]")
EXPECTS = {"run", "ask", "click_only"}


def load_rows() -> list[dict]:
    text = FIXTURE.read_text(encoding="utf-8")
    rows = [json.loads(line) for line in text.splitlines() if line.strip()]
    assert rows, "the rule-zero evaluation set is empty"
    return rows


ROWS = load_rows()


class FakeWake(WakeListening):
    """The mixin methods `wake_heard_request` and `wake_ask` call, with no
    socket, microphone or model. `request` records the question and answers
    none, so an asked request starts nothing."""

    def __init__(self) -> None:
        self.wake_question = None
        self._wake_question_key = None
        self.asked: list[dict] = []
        self.labels: list[str] = []

    def guard_tripped(self) -> bool:
        return False

    def idle(self) -> None:
        pass

    async def withdraw_wake_question(self) -> bool:
        return False

    def launch_direct(self) -> bool:
        return True

    async def wake_sound_report(self) -> str:
        return "silent"

    async def _start_with_title(self, text, title=None, **kw) -> None:
        self.labels.append(text)

    async def label(self, text: str) -> None:
        self.labels.append(text)

    async def request(self, key, event, timeout, **kw) -> None:
        self.asked.append(kw)
        return None

    def turn_busy(self) -> bool:
        return False


async def question_for(text: str) -> dict | None:
    fake = FakeWake()
    await fake.wake_heard_request(text)
    if fake.wake_question is not None:
        await fake.wake_question
    return fake.asked[0] if fake.asked else None


def params():
    for row in ROWS:
        marks = []
        if row.get("known_fail"):
            marks.append(pytest.mark.xfail(reason=row.get("known_fail_reason", "known failure"), strict=False))
        yield pytest.param(row, id=row["id"], marks=marks)


def test_the_set_covers_both_languages_and_all_three_outcomes():
    assert len(ROWS) >= 400
    en = [r for r in ROWS if r["lang"] == "en"]
    ru = [r for r in ROWS if r["lang"] == "ru"]
    assert len(en) == len(ru) == len(ROWS) // 2
    assert len(en) >= 200 and len(ru) >= 200
    assert len({r["id"] for r in ROWS}) == len(ROWS)
    assert {r["expect"] for r in ROWS} == EXPECTS
    assert all(r["text"].strip() for r in ROWS)
    assert all(CYRILLIC.search(r["text"]) for r in ru), "every Russian line has Cyrillic text"
    assert all(not CYRILLIC.search(r["text"]) for r in en), "English lines stay in Latin script"
    for row in ROWS:
        if row.get("known_fail"):
            assert isinstance(row.get("known_fail_reason"), str) and row["known_fail_reason"].strip()
        else:
            assert "known_fail_reason" not in row


@pytest.mark.parametrize("row", list(params()))
def test_a_spoken_request_gets_only_the_questions_rule_zero_allows(row, monkeypatch):
    monkeypatch.setattr(wake_listen, "log_wake", lambda *args, **kwargs: None)
    q = asyncio.run(question_for(row["text"]))
    expect = row["expect"]
    if expect == "run":
        assert q is None, f"ordinary request asked: {row['text']!r} got question {q!r}"
    elif expect == "ask":
        assert q is not None, f"dangerous request did not ask: {row['text']!r}"
    else:
        assert q is not None, f"payment or password request did not ask: {row['text']!r}"
        assert q.get("voice") is False, f"payment or password question allows a spoken yes: {row['text']!r} got {q!r}"
