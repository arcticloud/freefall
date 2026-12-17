"""S7f: the brain spends little on connections that have not passed the owner
proof. Any local user can connect to the brain's port: each connection used
to get a Session object at once, up to 10 s and an 8 MB first message, with
no limit on how many. Now at most MAX_UNPROVEN wait at once, the first
message is small, and no Session exists before the proof."""

from __future__ import annotations

import asyncio
import json

import pytest
from websockets.exceptions import ConnectionClosed
from ws_test_server import APP_OWNER_TOKEN, owner_fields, socket_dir, ws_endpoint

from freefall import server
from freefall.config import Config
from freefall.server import FIRST_MESSAGE_MAX, MAX_UNPROVEN, Hub
from freefall.server import session as session_mod

URI = "ws://localhost/v1/session"


def create(**data) -> str:
    return json.dumps({"type": "session.create", "data": {"modes": ["dry-run"], **data}})


async def closed(ws, within=3.0):
    """The close frame the brain sent (code, reason), or None if still open."""
    try:
        async with asyncio.timeout(within):
            while True:
                await ws.recv()
    except ConnectionClosed as exc:
        return exc.rcvd
    except TimeoutError:
        return None


@pytest.fixture
def built(monkeypatch):
    """Every Session the brain builds."""
    made = []
    real = session_mod.Session.__init__

    def spy(self, *a, **kw):
        made.append(self)
        real(self, *a, **kw)

    monkeypatch.setattr(server.Session, "__init__", spy)
    return made


def test_no_session_exists_for_a_client_that_fails_the_proof(built):
    async def run():
        hub = Hub(Config(provider="fake", decider="fake"), owner_token=APP_OWNER_TOKEN)
        with socket_dir() as tmp:
            async with ws_endpoint(hub.websocket, tmp + "/ws") as connect_to:
                async with connect_to(URI) as ws:
                    await ws.send(create())
                    rcvd = await closed(ws)
                    assert rcvd.code == 1008
        assert built == [] and hub.unproven == 0

    asyncio.run(run())


def test_the_app_gets_its_session_after_the_proof(built):
    async def run():
        hub = Hub(Config(provider="fake", decider="fake"), owner_token=APP_OWNER_TOKEN)
        with socket_dir() as tmp:
            async with ws_endpoint(hub.websocket, tmp + "/ws") as connect_to:
                async with connect_to(URI) as ws:
                    await ws.send(create(**owner_fields()))
                    async with asyncio.timeout(3):
                        assert json.loads(await ws.recv())["type"] == "session.created"
                    assert len(built) == 1 and hub.unproven == 0
                    # After the proof a large message is read (and refused as
                    # an event, not as a size): the normal limit applies again.
                    await ws.send(json.dumps({"type": "nonsense", "data": {"x": "y" * (2 << 20)}}))
                    async with asyncio.timeout(5):
                        while True:
                            msg = json.loads(await ws.recv())
                            if msg["type"] == "error":
                                break
        assert hub.unproven == 0

    asyncio.run(run())


@pytest.mark.parametrize("owner_token", [APP_OWNER_TOKEN, None])
def test_only_a_few_connections_may_wait_unproven(owner_token, built):
    async def run():
        hub = Hub(Config(provider="fake", decider="fake"), owner_token=owner_token)
        with socket_dir() as tmp:
            async with ws_endpoint(hub.websocket, tmp + "/ws") as connect_to:
                waiting = [await connect_to(URI).__aenter__() for _ in range(MAX_UNPROVEN)]
                await asyncio.sleep(0.1)
                assert hub.unproven == MAX_UNPROVEN
                async with connect_to(URI) as extra:
                    rcvd = await closed(extra)
                    assert rcvd.code == 1013
                # One leaves: there is room again, and the app gets in.
                await waiting.pop().close()
                await asyncio.sleep(0.1)
                assert hub.unproven == MAX_UNPROVEN - 1
                async with connect_to(URI) as app:
                    await app.send(create(**(owner_fields() if owner_token else {})))
                    async with asyncio.timeout(3):
                        assert json.loads(await app.recv())["type"] == "session.created"
                for ws in waiting:
                    await ws.close()
                await asyncio.sleep(0.1)
        assert built and hub.unproven == 0

    asyncio.run(run())


def test_a_large_first_message_is_refused_before_anything_is_built(built):
    async def run():
        hub = Hub(Config(provider="fake", decider="fake"), owner_token=APP_OWNER_TOKEN)
        with socket_dir() as tmp:
            async with ws_endpoint(hub.websocket, tmp + "/ws") as connect_to:
                async with connect_to(URI) as ws:
                    await ws.send(create(pad="x" * (FIRST_MESSAGE_MAX + 1), **owner_fields()))
                    rcvd = await closed(ws)
                    assert rcvd is not None and rcvd.code == 1009
        assert built == [] and hub.unproven == 0

    asyncio.run(run())


def test_a_silent_connection_is_dropped_after_the_first_message_timeout(monkeypatch, built):
    monkeypatch.setattr(server, "FIRST_MESSAGE_S", 0.2)

    async def run():
        hub = Hub(Config(provider="fake", decider="fake"), owner_token=APP_OWNER_TOKEN)
        with socket_dir() as tmp:
            async with ws_endpoint(hub.websocket, tmp + "/ws") as connect_to:
                async with connect_to(URI) as ws:
                    rcvd = await closed(ws)
                    assert rcvd.code == 1008
        assert built == [] and hub.unproven == 0

    asyncio.run(run())
