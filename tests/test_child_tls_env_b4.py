"""B2 review, N14 (the S7a leftovers). A brain the app started does not hand
SSL_CERT_FILE, SSL_CERT_DIR or SSLKEYLOGFILE to the programs it starts (the
Codex CLI of the ChatGPT plan): a planted root plus a proxy would read the
frames and the session token there, while the brain's own connections
already trust certifi only. The Dexter websocket uses the same certifi-only
context as every other provider connection. No network, nothing started."""

from __future__ import annotations

import asyncio
import os
import ssl

import pytest

from freefall import config
from freefall.point import dexter
from freefall.providers import chatgpt

TLS_VARS = {
    "SSL_CERT_FILE": "C:/planted/root.pem",
    "SSL_CERT_DIR": "C:/planted",
    "SSLKEYLOGFILE": "C:/planted/keys.log",
}


@pytest.fixture
def no_config(monkeypatch, tmp_path):
    absent = tmp_path / "absent.toml"
    monkeypatch.setattr(config, "CONFIG_PATHS", [absent])
    monkeypatch.setattr(config, "CWD_CONFIG", absent)
    for name, value in TLS_VARS.items():
        monkeypatch.setenv(name, value)
    monkeypatch.setenv("HTTPS_PROXY", "http://127.0.0.1:3128")


def test_an_app_started_brain_gives_its_programs_no_planted_roots(no_config):
    config.load_config(app_owned=True)
    for name in TLS_VARS:
        assert name not in os.environ, name
    child = chatgpt.child_env("C:/Program Files/codex/codex.exe")
    assert not set(TLS_VARS) & {k.upper() for k in child}
    # A proxy alone sees host names, not the traffic: kept for networks that
    # need one to reach the provider at all.
    assert child.get("HTTPS_PROXY") == "http://127.0.0.1:3128"


def test_a_brain_started_by_hand_keeps_them(no_config):
    config.load_config()
    assert os.environ["SSL_CERT_FILE"] == TLS_VARS["SSL_CERT_FILE"]


def test_the_dexter_socket_trusts_certifi_only(monkeypatch):
    seen = {}

    async def fake_connect(url, **kw):
        seen[url] = kw
        return object()

    import websockets.asyncio.client as wsc

    monkeypatch.setattr(wsc, "connect", fake_connect)

    async def go():
        await dexter.DexterPointer("wss://dexter.example/ws")._open()
        await dexter.DexterPointer("ws://127.0.0.1:9/ws")._open()

    asyncio.run(go())
    tls = seen["wss://dexter.example/ws"].get("ssl")
    assert isinstance(tls, ssl.SSLContext) and tls.verify_mode == ssl.CERT_REQUIRED
    assert tls.keylog_filename is None
    assert "ssl" not in seen["ws://127.0.0.1:9/ws"]  # websockets refuses ssl= on ws://
