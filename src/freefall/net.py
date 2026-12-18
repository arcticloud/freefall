"""Every outbound HTTP(S) and WebSocket connection to a model, speech or
decision provider is set up here.

- No environment: `trust_env=False`, so HTTP(S)_PROXY, ALL_PROXY, NO_PROXY,
  SSL_CERT_FILE, SSL_CERT_DIR and ~/.netrc do nothing. A foreign proxy plus a
  foreign root in the user's environment used to read the key header and the
  screenshots of every planner call.
- TLS roots: certifi's bundle only (not the system store, not the
  environment), and no SSLKEYLOGFILE: Python's default context writes the
  session keys to that file when the variable is set.
- A proxy only from Freefall's own config (`proxy = "http://host:port"`; a
  working-directory freefall.toml and a brain the app started may not set it,
  config.CWD_CONFIG_UNTRUSTED). Never for a loopback host: a local model is
  reached directly.

`configure` is called once by load_config with the trusted value.
"""

from __future__ import annotations

import functools
import ssl
from typing import Any
from urllib.parse import urlsplit

import httpx

_proxy = ""


def check_proxy(value: str) -> str:
    """The proxy URL as given, or ValueError: http or https, with a host."""
    value = (value or "").strip()
    if not value:
        return ""
    try:
        parts = urlsplit(value)
        parts.port  # noqa: B018 - raises ValueError on a bad port
    except ValueError as exc:
        raise ValueError(f"proxy is not a valid URL: {exc}") from None
    if parts.scheme not in ("http", "https") or not parts.hostname:
        raise ValueError("proxy must be an http:// or https:// URL with a host, such as http://127.0.0.1:3128")
    if parts.path not in ("", "/") or parts.query or parts.fragment:
        raise ValueError("proxy must be scheme, host and port only")
    return value


def configure(proxy: str) -> None:
    global _proxy
    _proxy = check_proxy(proxy)


def configured_proxy() -> str:
    return _proxy


def _loopback(url: str) -> bool:
    from .config import _is_loopback

    try:
        return _is_loopback(httpx.URL(url).host) if url else False
    except (httpx.InvalidURL, ValueError):
        return False


def proxy_for(url: str) -> str | None:
    """The proxy for a connection to `url`: Freefall's own, never for a
    loopback host, else none."""
    return _proxy if _proxy and not _loopback(url) else None


@functools.cache
def ssl_context() -> ssl.SSLContext:
    """certifi's roots only, no key log. Built by hand because
    ssl.create_default_context opens SSLKEYLOGFILE as soon as it runs; the
    rest matches it (CERT_REQUIRED, host name check, strict X.509)."""
    import certifi

    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.load_verify_locations(cafile=certifi.where())
    for flag in ("VERIFY_X509_STRICT", "VERIFY_X509_PARTIAL_CHAIN"):
        ctx.verify_flags |= getattr(ssl, flag, 0)
    return ctx


def _options(url: str, kw: dict[str, Any]) -> dict[str, Any]:
    for banned in ("trust_env", "verify", "proxy", "mounts"):
        if banned in kw:
            raise TypeError(f"net clients set {banned} themselves")
    proxy = proxy_for(url)
    return {**kw, "trust_env": False, "verify": ssl_context(), **({"proxy": proxy} if proxy else {})}


def async_client(url: str = "", **kw: Any) -> httpx.AsyncClient:
    """An httpx.AsyncClient for connections to `url` (its origin decides the
    proxy; "" means a remote host)."""
    return httpx.AsyncClient(**_options(url or "https://remote.invalid", kw))


def sync_client(url: str = "", **kw: Any) -> httpx.Client:
    return httpx.Client(**_options(url or "https://remote.invalid", kw))


def loopback_client(url: str, *, transport: httpx.AsyncBaseTransport, **kw: Any) -> httpx.AsyncClient:
    """A client for a server on this computer only (the local model Heffy
    started): no environment, no proxy, and the caller's transport, which
    decides who may answer (local_vision.owned_transport)."""
    if not _loopback(url) or not url.startswith("http://127.0.0.1:"):
        raise ValueError(f"{url} is not a loopback address")
    for banned in ("trust_env", "verify", "proxy", "mounts"):
        if banned in kw:
            raise TypeError(f"net clients set {banned} themselves")
    return httpx.AsyncClient(transport=transport, trust_env=False, **kw)


def ws_options(url: str) -> dict[str, Any]:
    """`proxy` and `ssl` for websockets' connect."""
    return {"proxy": proxy_for(url), "ssl": ssl_context() if url.startswith("wss://") else None}
