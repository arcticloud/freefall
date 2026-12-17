"""risk_check = "off" skips the score, not the floors (S1 review, F12).

With the risk check off (a dry run's config) and confirmations on, a Return
on a control the gate cannot read, a Return or Control+M with no known focus,
`open "powershell"`, a Return in a chat composer and a press on button
"Delete selected" ran unasked: the floors were computed only next to the
decider call. They are rules, like the deny list and the close shortcuts, so
they now ask without the decider; with confirmations off they still follow
the switch (a terminal's line asks either way)."""

import asyncio

import pytest
from brain_host import as_brain_host

from freefall.commands import parse_line
from freefall.safety.gate import SafetyGate


@pytest.fixture(autouse=True)
def _host(monkeypatch):
    as_brain_host(monkeypatch, "windows")


def verdict(raw, confirmations=True, **kw):
    g = SafetyGate(None, platform="windows", mode="off", confirmations=confirmations)
    cmd = parse_line(raw)

    async def go():
        return await g.finalize(cmd, await g.assess(cmd, **kw))

    return asyncio.run(go())


FLOORS = [
    ("press return", {"targets": [{"role": "text", "title": "Untitled"}]}),
    ("press return", {}),
    ("press control+m", {}),
    ('open "powershell"', {}),
    ("press return", {"targets": [{"role": "field", "title": "Message", "program": "Teams.exe"}]}),
    ("click 1 1", {"targets": [{"role": "button", "title": "Delete selected", "program": "explorer.exe"}]}),
]


@pytest.mark.parametrize("raw, kw", FLOORS)
def test_a_floor_asks_with_the_risk_check_off(raw, kw):
    v = verdict(raw, **kw)
    assert v.action == "confirm", (raw, kw, v)
    assert v.backend in ("", "rules"), v  # no decider was called


@pytest.mark.parametrize("raw, kw", FLOORS)
def test_with_confirmations_off_the_floors_follow_the_switch(raw, kw):
    assert verdict(raw, confirmations=False, **kw).action == "allow"


def test_an_ordinary_press_still_runs():
    ok = {"role": "button", "title": "OK", "program": "notepad.exe"}
    assert verdict("click 1 1", targets=[ok]).action == "allow"
    assert verdict('type "hello"').action == "allow"
