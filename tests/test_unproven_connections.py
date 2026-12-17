"""S7f: the brain spends little on connections that have not passed the owner
proof. Any local user can connect to the brain's port: each connection used
to get a Session object at once, up to 10 s and an 8 MB first message, with
no limit on how many. Now at most MAX_UNPROVEN wait at once, the first
message is small, and no Session exists before the proof.

B2 review, N5: the limit must not lock the app out. A connection leaves the
count as soon as its first message is in (or it is refused) and before the
closing handshake; when the count is full a new connection pushes out the
oldest silent one, so a client that speaks at once always gets in."""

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


async def gone(ws, within=3.0) -> bool:
    """Did the brain drop this connection (a close frame or a cut)?"""
    try:
        async with asyncio.timeout(within):
            while True:
                await ws.recv()
    except ConnectionClosed:
        return True
    except TimeoutError:
        return False


@pytest.mark.parametrize("owner_token", [APP_OWNER_TOKEN, None])
def test_only_a_few_connections_may_wait_unproven(owner_token, built):
    async def run():
        hub = Hub(Config(provider="fake", decider="fake"), owner_token=owner_token)
        with socket_dir() as tmp:
            async with ws_endpoint(hub.websocket, tmp + "/ws") as connect_to:
                waiting = [await connect_to(URI).__aenter__() for _ in range(MAX_UNPROVEN)]
                await asyncio.sleep(0.1)
                assert hub.unproven == MAX_UNPROVEN
                # One more: the oldest silent one goes, the count stays.
                extra = await connect_to(URI).__aenter__()
                assert await gone(waiting[0])
                assert hub.unproven == MAX_UNPROVEN
                assert not await gone(extra, within=0.3)
                for ws in [*waiting[1:], extra]:
                    await ws.close()
                await asyncio.sleep(0.1)
        assert hub.unproven == 0

    asyncio.run(run())


@pytest.mark.parametrize("owner_token", [APP_OWNER_TOKEN, None])
def test_silent_sockets_cannot_keep_a_proving_client_out(owner_token, built):
    async def run():
        hub = Hub(Config(provider="fake", decider="fake"), owner_token=owner_token)
        with socket_dir() as tmp:
            async with ws_endpoint(hub.websocket, tmp + "/ws") as connect_to:
                silent = [await connect_to(URI).__aenter__() for _ in range(MAX_UNPROVEN)]
                await asyncio.sleep(0.1)
                for _ in range(2):  # and again, with the silent ones refilled
                    async with connect_to(URI) as app:
                        await app.send(create(**(owner_fields() if owner_token else {})))
                        async with asyncio.timeout(3):
                            assert json.loads(await app.recv())["type"] == "session.created"
                    silent.append(await connect_to(URI).__aenter__())
                    await asyncio.sleep(0.1)
                    assert hub.unproven <= MAX_UNPROVEN
                for ws in silent:
                    await ws.close()
                await asyncio.sleep(0.1)
        assert len(built) == 2 and hub.unproven == 0

    asyncio.run(run())


def test_the_slot_is_free_before_the_closing_handshake(monkeypatch, built):
    from websockets.asyncio.server import ServerConnection

    hub = Hub(Config(provider="fake", decider="fake"), owner_token=APP_OWNER_TOKEN)
    at_close = []
    real = ServerConnection.close

    async def close(self, *a, **kw):
        at_close.append(hub.unproven)
        return await real(self, *a, **kw)

    monkeypatch.setattr(ServerConnection, "close", close)
    monkeypatch.setattr(server, "FIRST_MESSAGE_S", 0.2)

    async def run():
        with socket_dir() as tmp:
            async with ws_endpoint(hub.websocket, tmp + "/ws") as connect_to:
                async with connect_to(URI) as ws:  # fails the proof
                    await ws.send(create())
                    assert (await closed(ws)).code == 1008
                async with connect_to(URI) as ws:  # never speaks
                    assert (await closed(ws)).code == 1008
                async with connect_to(URI) as ws:  # not JSON
                    await ws.send("{")
                    assert (await closed(ws)).code == 1008

    asyncio.run(run())
    assert at_close and all(n == 0 for n in at_close), at_close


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
