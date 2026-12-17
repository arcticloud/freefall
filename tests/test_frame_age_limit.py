"""S8 (the brain half): a hard frame-age limit before a line that acts on what
is on screen, whatever the client reports.

The Windows client never reports frames_held: when every grab fails (a hung
app, a focused password field it cannot place) it only writes a log line and
the brain kept acting on the last frame it had, for as long as the planner
liked (dispatch.stale is silent while `latest is frame`). Now such a line
waits for a fresh frame, and without one it is not sent and the run stops
and says why. A client that reports frames_held keeps the hold handling."""

from __future__ import annotations

import asyncio
import json

import pytest
from test_server import ack, client, frame, send

from freefall.config import Config
from freefall.providers.fake import FakeProvider
from freefall.server import dispatch
from freefall.server.dispatch import FRAME_MAX_AGE_S, FRAME_WAIT_S, SCREEN_DEPENDENT


def test_the_limit_fits_how_clients_pace_frames():
    # Windows: a frame every second while a task runs (driver.rs FRAME_EVERY);
    # the macOS app: at least every second (Capture.swift heartbeat); the CLI
    # capture: every heartbeat_s. The limit is a few of those, and the wait
    # is bounded.
    windows_every = 1.0
    mac_heartbeat = 1.0
    assert FRAME_MAX_AGE_S == 3.0
    assert FRAME_MAX_AGE_S >= 3 * max(windows_every, mac_heartbeat)
    assert FRAME_MAX_AGE_S > Config().heartbeat_s
    assert FRAME_MAX_AGE_S < 5.0
    assert FRAME_MAX_AGE_S < FRAME_WAIT_S <= 15.0


def test_pointer_keys_and_typing_are_checked_and_release_is_not():
    assert {"click", "double", "drag", "scroll", "move", "press", "type", "hold"} <= SCREEN_DEPENDENT
    assert "release" not in SCREEN_DEPENDENT
    assert not {"say", "done", "note", "wait", "open", "el_press", "el_type"} & SCREEN_DEPENDENT


@pytest.fixture
def short_limits(monkeypatch):
    monkeypatch.setattr(dispatch, "FRAME_MAX_AGE_S", 0.3)
    monkeypatch.setattr(dispatch, "FRAME_WAIT_S", 0.6)


def slow_planner(monkeypatch, line: str):
    """Answers `line` after the client's only frame is older than the limit."""
    planner = FakeProvider(script=[f"{line}\n", 'done "ok"'], first_token_s=0.6)
    monkeypatch.setattr("freefall.server.session.get_provider", lambda *_: planner)


async def run_task(ws, text="do it", *, fresh_after=None, timeout=8.0):
    """Send a request and read events until the task ends. Acks every command;
    with `fresh_after`, a fresh frame arrives that many seconds in.
    Returns (lines sent, the error events, the final task.updated)."""
    sent, errors = [], []
    await send(ws, "input.text.append", text=text)
    loop = asyncio.get_running_loop()
    t0 = loop.time()
    async with asyncio.timeout(timeout):
        while True:
            if fresh_after is not None and loop.time() - t0 >= fresh_after:
                fresh_after = None
                await ws.send(frame(18))
                await send(ws, "media.frame.meta", seq=18, display=7)
            try:
                async with asyncio.timeout(0.1):
                    e = json.loads(await ws.recv())
            except TimeoutError:
                continue
            if e["type"] == "computer.commands":
                for c in e["data"]["cmds"]:
                    sent.append(c["line"])
                    await ack(ws, c)
            elif e["type"] == "confirm.request":
                await send(ws, "confirm.reply", confirm_id=e["data"]["confirm_id"], approved=True)
            elif e["type"] == "error":
                errors.append(e["data"])
            elif e["type"] == "task.updated" and e["data"].get("state") in ("done", "stopped", "failed"):
                return sent, errors, e["data"]


def said(errors, final) -> str:
    return json.dumps([errors, final])


@pytest.mark.parametrize("line", ["click 4 6", "press return", 'type "hello"', "scroll 4 6 0 3"])
def test_a_line_on_an_old_screenshot_is_not_sent_and_the_run_names_the_cause(line, monkeypatch, short_limits):
    slow_planner(monkeypatch, line)

    async def run():
        async with client("background", target_app="FixtureApp") as (ws, s):
            sent, errors, final = await run_task(ws)
            assert line not in sent
            assert final["state"] != "done"
            assert "no new screenshot" in said(errors, final), said(errors, final)

    asyncio.run(run())


def test_the_line_goes_out_once_a_fresh_frame_arrives(monkeypatch, short_limits):
    slow_planner(monkeypatch, "click 4 6")

    async def run():
        async with client("background", target_app="FixtureApp") as (ws, s):
            # The planner answers after the frame is too old; a fresh frame
            # arrives while the line waits for one.
            sent, errors, final = await run_task(ws, fresh_after=0.8)
            assert "click 4 6" in sent
            assert "no new screenshot" not in said(errors, final)

    asyncio.run(run())


def test_lines_that_do_not_depend_on_the_screen_are_not_held_back(monkeypatch, short_limits):
    slow_planner(monkeypatch, 'say "hello"')

    async def run():
        async with client("background", target_app="FixtureApp") as (ws, s):
            sent, errors, final = await run_task(ws)
            assert "no new screenshot" not in said(errors, final)
            assert final["state"] == "done"

    asyncio.run(run())


def test_dry_run_is_not_held_back(monkeypatch, short_limits):
    slow_planner(monkeypatch, "click 4 6")

    async def run():
        async with client("dry-run") as (ws, s):
            sent, errors, final = await run_task(ws)
            assert "click 4 6" in sent

    asyncio.run(run())


def test_a_reported_hold_keeps_the_hold_handling(monkeypatch, short_limits):
    """The Mac app (and a Rust client with frames_held) reports the hold: the
    run waits for it and names the client's reason, not the age limit's."""
    slow_planner(monkeypatch, "click 4 6")

    async def run():
        async with client("background", target_app="FixtureApp") as (ws, s):
            await send(
                ws,
                "client.state",
                held=[],
                frontmost_app=None,
                pointer={"x": 1, "y": 1},
                frames_held="frame held: focused password field has no bounds",
            )
            await asyncio.sleep(0.05)
            b = s.brain(planning=True)
            b.cfg.frames_held_max_s = 0.2
            result = await asyncio.wait_for(b.run("click it"), 10)
            assert result.commands == 0
            text = (result.summary or "") + (result.error or "")
            assert "password field" in text and "no new screenshot" not in text

    asyncio.run(run())
