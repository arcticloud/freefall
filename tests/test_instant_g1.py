"""Review G1 of the alt-instant branch (C:/ft-app/REVIEW-ALT7-INSTANT-G1.md).
No TCP, model, key or real input."""

import asyncio

from test_instant import NoNetwork, client, send, until

from freefall.server import dispatch


async def routines(ws, *rows):
    await send(ws, "local_routines.set", routines=list(rows))


def test_G1_a_saved_routine_never_runs_a_click(monkeypatch):
    NoNetwork(monkeypatch)

    async def run():
        async with client("drive") as (ws, s):
            await routines(ws, dict(name="pick", steps=["click"]))
            s.request_pointer = {"x": 4.0, "y": 6.0}  # the cursor, sent with the push to talk
            await send(ws, "input.text.append", text="run pick")
            err = await until(ws, "error", code="instant")
            assert "Step 1" in err["message"] and "did not run" in err["message"]
            await asyncio.wait_for(s.job, 1)
            assert len(s.acted) == 0

    asyncio.run(run())


def test_G6_a_denied_instant_scroll_does_not_adopt_a_model_scroll(monkeypatch):
    NoNetwork(monkeypatch)

    async def deny(self, lines, *, task="Direct commands"):
        return None  # nothing acted, nothing timed: as a denial leaves it

    monkeypatch.setattr(dispatch.SessionBrain, "raw", deny)

    async def run():
        async with client("drive") as (ws, s):
            s.last_scroll = (s.clock.now(), 0, 360)  # a model's scroll down
            await send(ws, "input.text.append", text="scroll up")
            await until(ws, "task.updated", state="stopped")
            await asyncio.wait_for(s.job, 1)
            assert s.last_instant_scroll is None

    asyncio.run(run())
