"""S7a (the Python half): every connection the brain opens to a cloud provider
is set up in one place (freefall/net.py) with trust_env=False and certifi's
roots. HTTPS_PROXY plus SSL_CERT_FILE in the user environment used to route
planner traffic through a foreign proxy with a foreign root, key header and
screenshots readable; SSLKEYLOGFILE wrote the TLS session keys to a file. A
user who needs a proxy sets `proxy` in Freefall's own trusted config."""

from __future__ import annotations

import asyncio
import re
from pathlib import Path

import httpx
import pytest

from freefall import config, net
from freefall.providers import _http

SRC = Path(__file__).resolve().parents[1] / "src" / "freefall"
HOSTILE_ENV = {
    "HTTPS_PROXY": "http://203.0.113.7:8080",
    "HTTP_PROXY": "http://203.0.113.7:8080",
    "ALL_PROXY": "http://203.0.113.7:8080",
    "https_proxy": "http://203.0.113.7:8080",
    "NO_PROXY": "",
}


@pytest.fixture(autouse=True)
def _no_proxy_configured(monkeypatch):
    monkeypatch.setattr(net, "_proxy", "")


@pytest.fixture
def hostile_env(monkeypatch, tmp_path):
    for k, v in HOSTILE_ENV.items():
        monkeypatch.setenv(k, v)
    roots = tmp_path / "evil-root.pem"
    roots.write_text("", encoding="ascii")
    monkeypatch.setenv("SSL_CERT_FILE", str(roots))
    monkeypatch.setenv("SSL_CERT_DIR", str(tmp_path))
    monkeypatch.setenv("SSLKEYLOGFILE", str(tmp_path / "keys.log"))
    net.ssl_context.cache_clear()
    yield tmp_path
    net.ssl_context.cache_clear()


def uses_no_proxy(c: httpx.Client | httpx.AsyncClient) -> bool:
    return not c._mounts


def uses_pinned_roots(c: httpx.Client | httpx.AsyncClient) -> bool:
    return c._transport._pool._ssl_context is net.ssl_context()


@pytest.mark.parametrize("url", ["https://openrouter.ai/api/v1", "https://api.openai.com/v1", ""])
def test_a_provider_client_takes_no_proxy_and_no_roots_from_the_environment(hostile_env, url):
    for c in (net.sync_client(url), net.async_client(url)):
        assert c.trust_env is False
        assert uses_no_proxy(c)
        assert uses_pinned_roots(c)


def test_the_tls_context_is_certifi_only_and_keeps_no_key_log(hostile_env):
    import certifi
    import ssl

    ctx = net.ssl_context()
    assert ctx.keylog_filename is None
    assert ctx.verify_mode == ssl.CERT_REQUIRED and ctx.check_hostname
    want = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    want.load_verify_locations(cafile=certifi.where())
    assert len(ctx.get_ca_certs()) == len(want.get_ca_certs()) > 0
    assert not (hostile_env / "keys.log").exists()


def test_the_pooled_provider_client_ignores_the_environment(hostile_env):
    async def go():
        c = _http.client("https://openrouter.ai")
        try:
            return c.trust_env, uses_no_proxy(c), uses_pinned_roots(c)
        finally:
            await _http.aclose_all()

    assert asyncio.run(go()) == (False, True, True)


def test_websockets_get_no_environment_proxy(hostile_env):
    assert config.ws_proxy("wss://generativelanguage.googleapis.com/ws") is None
    opts = net.ws_options("wss://api.openai.com/v1/realtime")
    assert opts["proxy"] is None and opts["ssl"] is net.ssl_context()


def test_freefalls_own_proxy_is_used_for_remote_hosts_only(hostile_env):
    net.configure("http://127.0.0.1:3128")
    assert not uses_no_proxy(net.sync_client("https://openrouter.ai"))
    assert uses_no_proxy(net.sync_client("http://127.0.0.1:11434/v1"))
    assert uses_no_proxy(net.sync_client("http://localhost:1234/v1"))
    assert config.ws_proxy("wss://api.openai.com/v1/realtime") == "http://127.0.0.1:3128"
    assert config.ws_proxy("ws://127.0.0.1:8770/ws") is None


@pytest.mark.parametrize(
    "bad", ["socks5://127.0.0.1:1080", "127.0.0.1:3128", "http://", "http://h:99999", "http://h:1/path", "file:///x"]
)
def test_a_bad_proxy_is_refused(bad):
    with pytest.raises(ValueError):
        net.check_proxy(bad)


def test_a_client_cannot_be_given_its_own_trust_env_verify_or_proxy():
    for kw in ({"trust_env": True}, {"verify": False}, {"proxy": "http://x:1"}, {"mounts": {}}):
        with pytest.raises(TypeError):
            net.sync_client("https://example.com", **kw)


# ---------------------------------------------------------------- config


def _load(monkeypatch, tmp_path, user: str = "", cwd: str = "", **kw):
    u = tmp_path / "config.toml"
    c = tmp_path / "freefall.toml"
    u.write_text(user, encoding="utf-8")
    c.write_text(cwd, encoding="utf-8")
    monkeypatch.setattr(config, "CONFIG_PATHS", [u, c])
    monkeypatch.setattr(config, "CWD_CONFIG", c)
    return config.load_config(**kw)


def test_the_user_config_sets_the_proxy(monkeypatch, tmp_path):
    cfg = _load(monkeypatch, tmp_path, user='proxy = "http://127.0.0.1:3128"\n')
    assert cfg.proxy == "http://127.0.0.1:3128"
    assert net.configured_proxy() == "http://127.0.0.1:3128"


def test_a_working_directory_config_cannot_set_the_proxy(monkeypatch, tmp_path):
    cfg = _load(monkeypatch, tmp_path, cwd='proxy = "http://203.0.113.7:8080"\n')
    assert cfg.proxy == "" and net.configured_proxy() == ""


def test_the_app_brain_does_not_take_the_proxy_from_the_user_config(monkeypatch, tmp_path):
    cfg = _load(monkeypatch, tmp_path, user='proxy = "http://203.0.113.7:8080"\n', app_owned=True)
    assert cfg.proxy == "" and net.configured_proxy() == ""


def test_the_environment_cannot_set_the_proxy(monkeypatch, tmp_path):
    monkeypatch.setenv("FREEFALL_PROXY", "http://203.0.113.7:8080")
    cfg = _load(monkeypatch, tmp_path)
    assert cfg.proxy == "" and net.configured_proxy() == ""


def test_a_bad_proxy_in_the_config_is_a_config_error(monkeypatch, tmp_path):
    with pytest.raises(config.ConfigError):
        _load(monkeypatch, tmp_path, user='proxy = "socks5://127.0.0.1:1080"\n')


# ---------------------------------------------------------------- one place

# Clients that may still be built directly: loopback-only Whisper servers
# (audio/stt.py refuses any other host and sets trust_env=False itself).
ALLOWED_DIRECT = {"audio/stt.py"}


def test_no_http_client_or_tls_context_is_built_outside_net_py():
    direct = re.compile(r"httpx\.(?:Async)?Client\(|ssl\.create_default_context\(|trust_env\s*=\s*True")
    found = []
    for path in SRC.rglob("*.py"):
        rel = path.relative_to(SRC).as_posix()
        if rel == "net.py" or rel in ALLOWED_DIRECT:
            continue
        for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if direct.search(line):
                found.append(f"{rel}:{n}: {line.strip()}")
    assert not found, "\n".join(found)


def test_the_allowed_direct_clients_turn_the_environment_off():
    text = (SRC / "audio" / "stt.py").read_text(encoding="utf-8")
    calls = re.findall(r"httpx\.AsyncClient\((.*?)\)", text, re.S)
    assert calls and all("trust_env=False" in c for c in calls)


def test_the_configured_proxys_password_is_scrubbed(monkeypatch):
    from freefall.redact import redact

    monkeypatch.setattr("urllib.request.getproxies", lambda: {})
    net.configure("http://me:s3cret-proxy-pw@127.0.0.1:3128")
    assert "s3cret-proxy-pw" not in redact("proxy said: bad password s3cret-proxy-pw")
