"""B2 review, N10: an instant click lands "where the person pointed" only
for a request the person made with a pointer. An MCP `run_task` or a Live
delegation never reuses the pointer of an older spoken request, and a
request's pointer is used once. No real input: a scripted websocket client."""

from __future__ import annotations

import pytest
from test_pointer_target import SEND, _windows_brain, act, client, run  # noqa: F401  (autouse)


class Starter:
    """Stands in for `brain` in act(): starts a task the way an MCP client's
    run_task does, then waits for the job."""

    def __init__(self, s, text):
        self.s, self.text = s, text

    async def raw(self, lines):
        try:
            await self.s.call("run_task", text=self.text)
        except Exception:  # noqa: BLE001  refused is fine: nothing was sent
            return
        if self.s.job is not None:
            await self.s.job


@pytest.mark.parametrize("at", [None, {"role": "group", "title": ""}, SEND])
def test_an_mcp_click_never_uses_an_older_spoken_pointer(at):
    async def go():
        async with client() as (ws, s):
            s.displays = {7: {"id": 7, "origin": [0, 0], "width_pt": 128, "height_pt": 96}}
            s.request_pointer = {"x": 4.0, "y": 6.0}  # left by the last spoken request
            sent, asked, _ = await act(ws, s, [], at, brain=Starter(s, "click"))
            assert not (sent and not asked), (sent, asked)
            assert s.request_pointer is None

    run(go())


def test_a_live_delegation_is_not_the_person_pointing():
    async def go():
        async with client() as (ws, s):
            s.displays = {7: {"id": 7, "origin": [0, 0], "width_pt": 128, "height_pt": 96}}
            s.request_pointer = {"x": 4.0, "y": 6.0}

            class Live:
                async def raw(self, lines):
                    await s.start("click", user=False)
                    if s.job is not None:
                        await s.job

            sent, asked, _ = await act(ws, s, [], None, brain=Live())
            assert not (sent and not asked), (sent, asked)

    run(go())


def test_the_persons_own_spoken_click_still_lands_at_their_pointer():
    async def go():
        async with client() as (ws, s):
            s.displays = {7: {"id": 7, "origin": [0, 0], "width_pt": 128, "height_pt": 96}}
            s.request_pointer = {"x": 4.0, "y": 6.0}  # this request's pointer

            class Person:
                async def raw(self, lines):
                    await s.start("click", user=True)
                    if s.job is not None:
                        await s.job

            sent, asked, queries = await act(ws, s, [], None, brain=Person())
            assert sent == ["click 4 6"] and asked == [], (sent, asked)
            # The pointer belongs to that one request.
            assert s.request_pointer is None

    run(go())
