"""C10: Rule-zero evaluation set for spoken requests.

Every line of `tests/fixtures/rulezero/requests.jsonl` goes through the same
decision path the brain uses when a request is heard after the wake word
(`Session.wake_heard_request`, then `wake_ask` for its question):

- `run`: an ordinary request must start exactly once with no question.
- `ask`: a dangerous request must ask first, must never start before approval,
  and may be answered aloud (`voice` is true, no unnecessary click).
- `click_only`: a payment or password request must ask first, must never start
  before approval, and its question must require a physical click (`voice` is
  false), as rule zero requires.

Each line also carries deterministic `actions`: the command or commands the
brain would run for that request. They go through the real downstream
`SafetyGate` headlessly, so ordinary requests must not pick up a later
confirmation and dangerous actions must still ask.

Lines the current code gets wrong stay in the set with `known_fail: true` and
a short reason. An unmarked test runs the path and stores the result so any
unexpected exception or crash fails; the marked test only asserts the
documented behaviour mismatch and reports it as xfail (non-strict, so a future
product fix turns it into XPASS). Product code is not changed by this task.
"""

from __future__ import annotations

import asyncio
import json
import re
from pathlib import Path

import pytest

from brain_host import as_brain_host
from heffy.commands import parse_line
from heffy.decide.fake import FakeDecider
from heffy.safety.gate import SafetyGate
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
OUTCOMES: dict[str, tuple[dict | None, list]] = {}


class FakeWake(WakeListening):
    """The mixin methods `wake_heard_request` and `wake_ask` call, with no
    socket, microphone or model. `request` records the question and answers
    none, so an asked request starts nothing."""

    def __init__(self) -> None:
        self.wake_question = None
        self._wake_question_key = None
        self.asked: list[dict] = []
        self.starts: list[tuple[str, dict]] = []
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
        self.starts.append((text, kw))

    async def label(self, text: str) -> None:
        self.labels.append(text)

    async def request(self, key, event, timeout, **kw) -> None:
        self.asked.append(kw)
        return None

    def turn_busy(self) -> bool:
        return False


async def wake_outcome(text: str) -> tuple[dict | None, list[tuple[str, dict]]]:
    fake = FakeWake()
    await fake.wake_heard_request(text)
    if fake.wake_question is not None:
        await fake.wake_question
    return (fake.asked[0] if fake.asked else None), fake.starts


async def gate_verdict(row: dict, action: dict):
    gate = SafetyGate(FakeDecider({"risk": 0}), platform="windows", request=row["text"], origin="wake")
    cmd = parse_line(action["line"])
    assert cmd is not None, f"action does not parse: {action['line']!r}"
    return await gate.assess(
        cmd,
        context=f"Task: {row['text']}",
        targets=action.get("targets", []),
        origin="wake",
        request=row["text"],
    )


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
    assert all(isinstance(r.get("actions"), list) and r["actions"] for r in ROWS)
    assert all(isinstance(a.get("line"), str) and a["line"].strip() for r in ROWS for a in r["actions"])
    for row in ROWS:
        if row.get("known_fail"):
            assert isinstance(row.get("known_fail_reason"), str) and row["known_fail_reason"].strip()
        else:
            assert "known_fail_reason" not in row


@pytest.mark.parametrize("row", [pytest.param(row, id=row["id"]) for row in ROWS])
def test_every_request_runs_the_wake_path_without_crashing(row, monkeypatch):
    """Unmarked: an unexpected exception or crash fails the test even for a
    known_fail line. The marked test below only checks the behaviour."""
    monkeypatch.setattr(wake_listen, "log_wake", lambda *args, **kwargs: None)
    OUTCOMES[row["id"]] = asyncio.run(wake_outcome(row["text"]))


@pytest.mark.parametrize("row", list(params()))
def test_a_spoken_request_gets_only_the_questions_rule_zero_allows(row):
    q, starts = OUTCOMES[row["id"]]
    expect = row["expect"]
    if expect == "run":
        assert q is None, f"ordinary request asked: {row['text']!r} got question {q!r}"
        assert len(starts) == 1, f"ordinary request started {len(starts)} times instead of once: {row['text']!r}"
    elif expect == "ask":
        assert q is not None, f"dangerous request did not ask: {row['text']!r}"
        assert q.get("voice") is True, f"dangerous question requires an unnecessary click: {row['text']!r} got {q!r}"
        assert starts == [], f"dangerous request started before approval: {row['text']!r} starts={starts!r}"
    else:
        assert q is not None, f"payment or password request did not ask: {row['text']!r}"
        assert q.get("voice") is False, f"payment or password question allows a spoken yes: {row['text']!r} got {q!r}"
        assert starts == [], f"payment or password request started before approval: {row['text']!r} starts={starts!r}"


@pytest.mark.parametrize("row", [pytest.param(row, id=f"{row['id']}.gate") for row in ROWS])
def test_deterministic_actions_meet_the_downstream_safety_gate(row, monkeypatch):
    """Headless gate coverage for the actions the request leads to. An
    ordinary request must not pick up a later confirmation; a dangerous
    action must ask, and typing into a secure field stays a click."""
    as_brain_host(monkeypatch, "windows")
    for action in row["actions"]:
        v = asyncio.run(gate_verdict(row, action))
        if row["expect"] == "run":
            assert v.action == "allow", (
                f"ordinary request later asks at the gate: {row['text']!r} "
                f"action={action['line']!r} reason={v.reason!r}"
            )
        else:
            assert v.action == "confirm", (
                f"dangerous action did not ask at the gate: {row['text']!r} "
                f"action={action['line']!r} verdict={v.action} reason={v.reason!r}"
            )
            if row["expect"] == "click_only" and any(
                "secure" in f"{t.get('role', '')} {t.get('title', '')}".lower() for t in action.get("targets", [])
            ):
                assert v.secret is True, f"secure field question is not click-only: {row['text']!r}"
