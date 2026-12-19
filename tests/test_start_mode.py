"""026-B2: the brain session starts in the mode the app chose, and a notice
for a mode that is not the current one is never sent."""

import asyncio
import json

from test_server import send, until
from ws_test_server import APP_OWNER_TOKEN, owner_fields, socket_dir, ws_connection

from heffy.config import Config
from heffy.server import Hub

BACKGROUND_NOTICE = (
    "Background works inside one app you pick in Settings (Private mode). Until then Heffy opens the apps, "
    "folders and links you ask for and only shows the other steps."
)


async def _drain(ws, wait=0.05):
    events = []
    try:
        async with asyncio.timeout(wait):
            while True:
                events.append(json.loads(await ws.recv()))
    except TimeoutError:
        pass
    return events


def test_session_started_in_drive_never_emits_the_background_notice():
    async def run():
        hub = Hub(Config(provider="fake:demo", decider="local"), owner_token=APP_OWNER_TOKEN)
        with socket_dir() as tmp:
            async with ws_connection(hub.websocket, tmp + "/ws") as ws:
                await send(
                    ws,
                    "session.create",
                    mode="drive",
                    modes=["dry-run", "background", "drive"],
                    drive_consent=True,
                    **owner_fields(),
                )
                created = await until(ws, "session.created")
                assert created["session"]
                s = next(iter(hub.sessions))
                assert s.mode == "drive", "the session starts in the chosen mode, not dry-run"
                connect_events = [{"type": "session.created", "data": created}] + await _drain(ws)
                assert not any(
                    e["type"] in ("say", "error") and "Background works" in json.dumps(e["data"]) for e in connect_events
                ), connect_events

                # A brain-side notice tagged with another mode is never sent.
                await s.emit("say", text=BACKGROUND_NOTICE, local=True, mode="background")
                await s.emit("error", code="mode", message=BACKGROUND_NOTICE, mode="dry-run")
                assert not any(e["type"] in ("say", "error") for e in await _drain(ws)), "no notice for another mode"

                # The same notice for the current mode goes out, without the tag.
                await s.emit("say", text="Drive notice.", local=True, mode="drive")
                ev = json.loads(await asyncio.wait_for(ws.recv(), 1))
                assert ev["type"] == "say" and ev["data"]["text"] == "Drive notice."
                assert "mode" not in ev["data"], "the mode tag is internal"

                # After the mode changes, the old mode's notice is dropped too.
                assert await s.call("set_mode", mode="dry-run") == {"mode": "dry-run"}
                await s.emit("say", text=BACKGROUND_NOTICE, local=True, mode="drive")
                assert not any(e["type"] == "say" for e in await _drain(ws))
                await s.emit("say", text="Dry-run notice.", local=True, mode="dry-run")
                ev = json.loads(await asyncio.wait_for(ws.recv(), 1))
                assert ev["type"] == "say" and ev["data"]["text"] == "Dry-run notice."

    asyncio.run(run())
