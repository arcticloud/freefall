"""0.2.5: the gate certifies a spoken yes for a question about deleting or
sending, and leaves payment, purchases and passwords a physical click."""

import asyncio

import pytest

from brain_host import as_brain_host
from freefall.commands import parse_line
from freefall.decide.fake import FakeDecider
from freefall.decide.local import payment_or_secret
from freefall.safety.gate import SafetyGate


@pytest.fixture(autouse=True)
def _host(monkeypatch):
    as_brain_host(monkeypatch, "windows")


@pytest.mark.parametrize(
    "text,expected",
    [
        ("pay the invoice", True),
        ("Buy it now", True),
        ("enter the password", True),
        ("Sign in", True),
        ("card number", True),
        ("оплатить заказ", True),
        ("введи пароль", True),
        ("付款", True),
        ("delete the report", False),
        ("send the email to Anna", False),
        ("open the browser", False),
        ("remove the old file", False),
        ("the spending report", False),
    ],
)
def test_payment_or_secret(text, expected):
    assert payment_or_secret(text) is expected


def voice_ok(line, request, under="", reason="risk 0.9 >= 0.6"):
    gate = SafetyGate(FakeDecider({"risk": 4}), platform="windows", request=request)
    return gate.voice_safe(parse_line(line), under, [], reason)


def test_deleting_and_sending_may_be_answered_aloud():
    assert voice_ok("click 10 10", "delete the old report", under='button "Delete selected"')
    assert voice_ok("click 10 10", "mail Anna the file", under='button "Send"')


def test_payment_and_passwords_stay_a_click():
    assert not voice_ok("click 10 10", "buy the book", under='button "Place your order"')
    assert not voice_ok("click 10 10", "open the shop", under='button "Pay now"')
    assert not voice_ok("type \"hunter2\"", "log in to the bank")
    assert not voice_ok("click 10 10", "open my mail", under='button "Sign in"')


def test_the_verdict_carries_the_flag():
    async def run():
        gate = SafetyGate(FakeDecider({"risk": 4}), platform="windows", request="delete the old report")
        return await gate.assess(parse_line("click 10 10"), under='button "Delete selected"', targets=[])

    v = asyncio.run(run())
    assert v.action == "confirm" and v.voice_ok is True
