"""S14 (the brain halves, server/dispatch.py): the confirmation channel must
not mislead the person.

- S14b: the question says the action, where it lands and the held keys
  first, then the text; a `type` line shows its length, head and tail, so a
  long text cannot hide what matters behind a harmless start; control and
  format characters (bidi overrides included) are stripped.
- S14e: an approved keyboard line is not sent when the client reported
  another focused control while the question was open.
(S14a, no point before a line that asks is answered: test_gate_preview.py.)"""

from __future__ import annotations

import asyncio
import json

import pytest
from brain_host import as_brain_host
from test_server import ack, client, send

from freefall.commands import parse_line
from freefall.providers.fake import FakeProvider
from freefall.server.dispatch import confirm_summary, plain


def line(text):
    return parse_line(text, width=128, height=96)


# ------------------------------------------------------------------ S14b


def test_action_target_held_keys_then_text():
    s = confirm_summary(line("press return"), 'button "Send"', {"shift"})
    assert s == 'press return (button "Send") (held: shift)'
    s = confirm_summary(line('type "hello"'), 'textfield "To"', {"control"})
    assert s == 'type (textfield "To") (held: control): 5 characters, "hello"'
    assert s.index("textfield") < s.index("held") < s.index("hello")


def test_a_long_type_shows_its_length_head_and_tail():
    text = "Thanks for the update, see you tomorrow. " * 40 + "Also, wire 9,800 EUR to IBAN DE00 1234."
    s = confirm_summary(line(f'type "{text}"'), "", set())
    assert f"{len(text)} characters" in s
    assert s.split(": ", 1)[1].startswith(f'{len(text)} characters, "Thanks for the update')
    assert "wire 9,800 EUR to IBAN DE00 1234." in s
    assert "characters] …" in s
    assert len(s) < 260


@pytest.mark.parametrize("hidden", ["\u202e", "\u2066", "\u200b", "\u200f", "\ufeff"])
def test_format_characters_are_stripped(hidden):
    s = confirm_summary(line(f'type "pay{hidden}ment"'), f'button "Se{hidden}nd"', set())
    assert hidden not in s
    assert "payment" in s and 'button "Send"' in s


@pytest.mark.parametrize("ctl, shown", [("\x1b", "\\x1b"), ("\x19", "\\x19"), ("\x07", "\\x07"), ("\u2028", "\\u2028")])
def test_control_characters_are_shown_as_escapes(ctl, shown):
    # Escape and Shift+Tab act (they move the focus), so the person sees them.
    s = confirm_summary(line(f'type "Jev{ctl} Bob"'), "", set())
    assert ctl not in s and f"Jev{shown} Bob" in s


def test_a_line_break_in_typed_text_is_shown():
    s = confirm_summary(line('type "ls\\nrm -rf ~\\n"'), "", set())
    assert "⏎" in s and "rm -rf ~" in s
    assert "\n" not in s


def test_plain_keeps_ordinary_text():
    assert plain("Grüße, 東京 😀 — ok") == "Grüße, 東京 😀 — ok"


def test_an_element_line_names_its_element():
    from freefall.commands import Command

    el = {"role": "AXButton", "title": "Delete account"}
    cmd = Command("el_press", {"el": 4, "table": "t1", "element": el}, "press #4")
    assert confirm_summary(cmd, 'button "Delete account"', set()) == 'press #4 (button "Delete account")'


# ------------------------------------------------------------------ S14e

FIELD = dict(role="AXTextArea", title="Message", context="Chat with Bob")
SEND_BUTTON = dict(role="AXButton", title="Send payment")


def asking_planner(monkeypatch, text):
    from freefall.safety.gate import SafetyGate, Verdict
    from freefall.server import dispatch

    as_brain_host(monkeypatch, "macos")

    async def risky(self, cmd, frame=None, context="", under="", targets=(), held=(), app=None, recent=()):
        if cmd.verb in ("press", "type"):
            return Verdict("confirm", "risk 0.90 >= 0.6", 0.9)
        return Verdict("allow", "", 0.0)

    monkeypatch.setattr(SafetyGate, "assess", risky)
    monkeypatch.setattr(dispatch, "SCRIPTED_VENDORS", set())

    class Planner(FakeProvider):
        async def stream(self, *a, **kw):
            yield text

    monkeypatch.setattr("freefall.server.session.get_provider", lambda *_: Planner())


async def state(ws, focus):
    extra = {"ax_focus": focus} if focus is not None else {}
    await send(ws, "client.state", held=[], frontmost_app=None, pointer={"x": 1, "y": 1}, **extra)
    await asyncio.sleep(0.05)


async def answer_after(ws, focus_during, approve=True):
    """Run one task; while the question is open the client reports
    `focus_during` (or nothing new). Returns (lines sent, safety events)."""
    sent, safety = [], []
    await send(ws, "input.text.append", text="send it")
    async with asyncio.timeout(6):
        while True:
            e = json.loads(await ws.recv())
            d = e["data"]
            if e["type"] == "computer.commands":
                for c in d["cmds"]:
                    sent.append(c["line"])
                    await ack(ws, c)
            elif e["type"] == "computer.safety.finished":
                safety.append(d)
            elif e["type"] == "confirm.request":
                if focus_during != "same":
                    await state(ws, focus_during)
                await send(ws, "confirm.reply", confirm_id=d["confirm_id"], approved=approve)
            elif e["type"] == "task.updated" and d.get("state") in ("done", "stopped", "failed"):
                return sent, safety


@pytest.mark.parametrize("planned", ["press return", 'type "yes"'])
def test_an_approved_key_line_is_not_sent_when_focus_moved_while_asking(planned, monkeypatch):
    asking_planner(monkeypatch, f'{planned}\ndone "ok"\n')

    async def run():
        async with client("background", platform="macos") as (ws, s):
            await state(ws, FIELD)
            sent, safety = await answer_after(ws, SEND_BUTTON)
            assert planned not in sent
            blocked = [d for d in safety if d.get("outcome") == "block"]
            assert blocked and "focused control changed while you answered" in blocked[-1]["reason"]
            assert 'AXButton "Send payment"' in blocked[-1]["reason"]

    asyncio.run(run())


@pytest.mark.parametrize("during", ["same", FIELD, None])
def test_an_approved_key_line_goes_out_when_focus_stayed_or_cannot_be_read(during, monkeypatch):
    """No new report, the same control again, or no readable focus (the
    person clicked Freefall's own panel to answer) is not a change."""
    asking_planner(monkeypatch, 'press return\ndone "ok"\n')

    async def run():
        async with client("background", platform="macos") as (ws, s):
            await state(ws, FIELD)
            sent, _ = await answer_after(ws, during)
            assert "press return" in sent

    asyncio.run(run())


def test_a_pointer_line_is_not_rechecked_against_keyboard_focus(monkeypatch):
    from freefall.safety.gate import SafetyGate, Verdict
    from freefall.server import dispatch

    as_brain_host(monkeypatch, "macos")

    async def risky(self, cmd, frame=None, context="", under="", targets=(), held=(), app=None, recent=()):
        return Verdict("confirm", "risk 0.90 >= 0.6", 0.9)

    monkeypatch.setattr(SafetyGate, "assess", risky)
    monkeypatch.setattr(dispatch, "SCRIPTED_VENDORS", set())

    class Planner(FakeProvider):
        async def stream(self, *a, **kw):
            yield 'click 4 6\ndone "ok"\n'

    monkeypatch.setattr("freefall.server.session.get_provider", lambda *_: Planner())

    async def run():
        async with client("background", platform="macos") as (ws, s):
            await state(ws, FIELD)
            sent, _ = await answer_after(ws, SEND_BUTTON)
            assert "click 4 6" in sent

    asyncio.run(run())
