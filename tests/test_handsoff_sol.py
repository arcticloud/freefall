"""Sol's review of alt-handsoff (SOL-1 ... SOL-11): the brain side.

No real input: a scripted websocket client answers like the Windows app."""

from __future__ import annotations

import asyncio
import json
from contextlib import asynccontextmanager

import pytest
from test_pointer_target import DOCS, client
from test_server import send

from brain_host import as_brain_host

FIND = ("ax.query", "ax.at", "ax.find")


@pytest.fixture(autouse=True)
def _windows_brain(monkeypatch):
    as_brain_host(monkeypatch, "windows")


def run(coro):
    asyncio.run(coro)


@asynccontextmanager
async def drive(capabilities=FIND):
    """A Windows client in Drive mode, with the person's consent."""
    async with client(capabilities=capabilities) as (ws, s):
        s.consent = True  # the person's consent, as the app gives it
        await s.call("set_mode", mode="drive")
        yield ws, s


async def play(s, ws, lines, via, *, at=DOCS, approve=True):
    """Run `lines` as one `act`; the client answers every pixel line with
    `observed.via` from `via(line)` and names `at` under any point. Returns
    (lines sent, questions asked)."""
    work = asyncio.create_task(s.call("act", lines=lines))
    sent, asked = [], []
    async with asyncio.timeout(8):
        while not work.done():
            try:
                async with asyncio.timeout(0.1):
                    e = json.loads(await ws.recv())
            except TimeoutError:
                continue
            d = e["data"]
            if e["type"] == "ax.query" and "at" in d:
                await send(ws, "ax.result", query_id=d["query_id"], app=None, elements=[], at=at)
            elif e["type"] == "confirm.request":
                asked.append(d["summary"])
                await send(ws, "confirm.reply", confirm_id=d["confirm_id"], approved=approve)
            elif e["type"] == "computer.commands":
                for c in d["cmds"]:
                    sent.append(c["line"])
                    r = dict(cmd_id=c["cmd_id"], at=1, ok=True, observed={"via": via(c["line"])})
                    await send(ws, "computer.command.results", results=[r])
    await work
    return sent, asked


def ui_automation_click(line):
    return "ax-press" if line.startswith("click") else "hid-events"


def test_a_mouse_press_after_a_click_through_ui_automation_is_never_sent():
    """SOL-1: `click` through UI Automation leaves the person's pointer
    where it was; the planner believes it is on the control it judged. A
    `hold mouse` or `release mouse` with no point of its own would press
    under their cursor, on a control nobody checked."""

    async def go():
        async with drive() as (ws, s):
            sent, _ = await play(s, ws, ["click 4 6", "hold mouse", "release mouse"], ui_automation_click)
            assert sent == ["click 4 6"], sent

    run(go())


def test_a_mouse_press_after_a_real_click_is_sent_as_before():
    async def go():
        async with drive() as (ws, s):
            sent, _ = await play(s, ws, ["click 4 6", "hold mouse", "release mouse"], lambda line: "hid-events")
            assert sent == ["click 4 6", "hold mouse", "release mouse"], sent

    run(go())


def test_a_move_after_a_click_through_ui_automation_lets_a_press_follow():
    async def go():
        async with drive() as (ws, s):
            lines = ["click 4 6", "move 8 8", "hold mouse", "release mouse"]
            sent, _ = await play(s, ws, lines, ui_automation_click)
            assert sent == ["click 4 6", "move 8 8", "hold mouse", "release mouse"], sent

    run(go())
