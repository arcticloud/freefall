"""A vision model Heffy runs itself on this PC ("Keep it on this PC").

llama.cpp's own Windows build of `llama-server` (Vulkan, falls back to the
CPU) serves an open vision model. Both come from their publishers' official
hosts, pinned by SHA-256 like the speech catalogue (audio/local_speech.py):
the runner from llama.cpp's GitHub release, the model from the publisher's
repository on Hugging Face. Downloads resume where they stopped; a file gets
its real name only after its hash matched.

The runner listens on 127.0.0.1 only, on a free port, with a fresh secret
in its environment (never on its command line). The brain starts it, and it
lives in the brain's kill-on-close job, so it ends with the brain. Before a
request goes out, the brain checks that the other end of the connection
belongs to the very process it started (the Windows TCP table), so another
program that takes the port never sees a screenshot. Nothing here connects
anywhere else: the runner runs with --offline.

Measured December 2026 on an i5-12400F and an RTX 3060: see
REPORT-ALT-OFFLINE.md and `freefall offline bench`.
"""

from __future__ import annotations

import asyncio
import atexit
import base64
import ctypes
import hashlib
import io
import os
import re
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import zipfile
from collections import deque
from dataclasses import dataclass
from pathlib import Path
from typing import Callable
from urllib.parse import urlsplit

import httpx

from . import net

CHUNK = 1 << 20
CREATE_NO_WINDOW = 0x08000000
START_TIMEOUT_S = 300.0  # a cold start reads 1.9 GB from disk
WINDOWS_ONLY = "Heffy runs its own model on Windows only. On this computer, connect Ollama or LM Studio instead."


class LocalVisionError(RuntimeError):
    """Something the person should read, as it is."""


@dataclass(frozen=True)
class Pinned:
    name: str  # saved file name
    url: str
    size: int
    sha256: str


@dataclass(frozen=True)
class Runner:
    folder: str
    archive: Pinned
    program: str = "llama-server.exe"


@dataclass(frozen=True)
class VisionModel:
    title: str
    folder: str
    model: Pinned
    mmproj: Pinned
    # Image tokens: Qwen3-VL points better with at least 1024 (llama.cpp's own
    # warning), 0 keeps llama.cpp's default.
    min_image_tokens: int = 0

    @property
    def files(self) -> tuple[Pinned, Pinned]:
        return (self.model, self.mmproj)


# llama.cpp b13368 is the build of release v1.2.0 (commit 7b923e6, 16 Dec
# 2026). The Vulkan zip runs on NVIDIA, AMD and Intel graphics and falls back
# to the CPU when there is no Vulkan driver (its CPU backends are inside).
RUNNER = Runner(
    "llama-b13368-vulkan-x64",
    Pinned(
        "llama-b13368-bin-win-vulkan-x64.zip",
        "https://github.com/ggml-org/llama.cpp/releases/download/b13368/llama-b13368-bin-win-vulkan-x64.zip",
        30696248,
        "77549767d85ad0fa04d8c5823394baad7b24ee032e2f444b065c65d51e125a07",
    ),
)

_QWEN3_VL_2B = "https://huggingface.co/Qwen/Qwen3-VL-2B-Instruct-GGUF/resolve/52d6c8ffea26cc873ac5ad116f8631268d7eb503/"
MODELS: dict[str, VisionModel] = {
    # Qwen's own GGUF build (Apache-2.0). Picked by the measurements in
    # REPORT-ALT-OFFLINE.md: the best hits per second of the models measured.
    "qwen3-vl-2b": VisionModel(
        "Qwen3-VL 2B",
        "qwen3-vl-2b-instruct-q4km",
        Pinned(
            "Qwen3VL-2B-Instruct-Q4_K_M.gguf",
            _QWEN3_VL_2B + "Qwen3VL-2B-Instruct-Q4_K_M.gguf",
            1107409952,
            "089d75c52f4b7ffc56ba998ffc50aae89fcafc755f9e7208aacca281dca6c2ae",
        ),
        Pinned(
            "mmproj-Qwen3VL-2B-Instruct-F16.gguf",
            _QWEN3_VL_2B + "mmproj-Qwen3VL-2B-Instruct-F16.gguf",
            819394848,
            "c3d5afbef5287953acd57b4043d2269456e5761a4eaccb3b71b062996970aea5",
        ),
    ),
}
DEFAULT = "qwen3-vl-2b"
VENDOR = "local"  # provider spec "local:qwen3-vl-2b"

# Where a download may go, redirects included: the publishers' hosts and
# their CDNs (GitHub release assets, Hugging Face's xet/LFS storage).
DOWNLOAD_HOSTS = ("github.com", "release-assets.githubusercontent.com", "objects.githubusercontent.com", "huggingface.co")
DOWNLOAD_DOMAINS = (".hf.co", ".huggingface.co")


def supported() -> bool:
    return sys.platform == "win32"


def models_root() -> Path:
    from .audio.local_speech import models_root as root

    return root()


def runner_dir() -> Path:
    return models_root() / RUNNER.folder


def model_dir(spec: str) -> Path:
    return models_root() / MODELS[spec].folder


def spec_model(spec: str) -> str:
    """"local:qwen3-vl-2b" or "qwen3-vl-2b" -> "qwen3-vl-2b", else ValueError."""
    name = spec.split(":", 1)[1] if spec.startswith(VENDOR + ":") else spec
    if name not in MODELS:
        raise ValueError(f"unknown local model {name!r}; known: {', '.join(MODELS)}")
    return name


# --- what is on disk ---------------------------------------------------------


_MARK = ".verified"  # in the runner folder: the zip's SHA-256 it came from


def runner_installed() -> bool:
    d = runner_dir()
    try:
        return (d / RUNNER.program).is_file() and (d / _MARK).read_text(encoding="ascii").strip() == RUNNER.archive.sha256
    except OSError:
        return False


def model_installed(spec: str) -> bool:
    d = model_dir(spec)
    return all((d / f.name).is_file() and (d / f.name).stat().st_size == f.size for f in MODELS[spec].files)


def installed(spec: str = DEFAULT) -> bool:
    return supported() and runner_installed() and model_installed(spec)


def _part(target: Path) -> Path:
    return target.with_name(target.name + ".part")


def _have(target: Path, size: int) -> int:
    """Bytes of `target` already here, finished or partial."""
    for p in (target, _part(target)):
        try:
            n = p.stat().st_size
        except OSError:
            continue
        if p == target and n == size:
            return size
        if p != target:
            return min(n, size)
    return 0


def to_download(spec: str = DEFAULT) -> tuple[int, int]:
    """(bytes still to fetch, total bytes) of the runner and the model."""
    total = RUNNER.archive.size + sum(f.size for f in MODELS[spec].files)
    have = RUNNER.archive.size if runner_installed() else _have(models_root() / RUNNER.archive.name, RUNNER.archive.size)
    d = model_dir(spec)
    have += sum(_have(d / f.name, f.size) for f in MODELS[spec].files)
    return total - have, total


def problem(spec: str = DEFAULT) -> str | None:
    if not supported():
        return WINDOWS_ONLY
    if not installed(spec):
        return f"The model {MODELS[spec].title} is not on this PC yet. Download it in Settings > Models."
    return None


# --- downloads ---------------------------------------------------------------


def allowed_download(url: httpx.URL | str) -> bool:
    u = httpx.URL(str(url))
    host = (u.host or "").lower()
    return u.scheme == "https" and (host in DOWNLOAD_HOSTS or host.endswith(DOWNLOAD_DOMAINS))


def download_client(transport: httpx.BaseTransport | None = None) -> httpx.Client:
    """net.py's client (no proxy or roots from the environment, certifi), and
    every request, each redirect included, only to the publishers' hosts.
    `transport`: tests only."""

    def check(request: httpx.Request) -> None:
        if not allowed_download(request.url):
            raise httpx.UnsupportedProtocol(f"Heffy does not download from {request.url.host or request.url}")

    return net.sync_client(
        "https://huggingface.co",
        follow_redirects=True,
        timeout=httpx.Timeout(30.0),
        event_hooks={"request": [check]},
        **({"transport": transport} if transport is not None else {}),
    )


def download_problem(exc: httpx.HTTPError, name: str) -> str:
    from .audio.local_speech import download_problem as words

    return words(exc, name)


def fetch(
    client: httpx.Client,
    item: Pinned,
    target: Path,
    progress: Callable[[int], None] = lambda _: None,
) -> None:
    """Download `item` to `target`, continuing a `.part` file a stopped
    download left. progress(bytes of this file so far)."""
    if target.is_file() and target.stat().st_size == item.size:
        # Hashed when it was written (it got its name only then).
        progress(item.size)
        return
    part = _part(target)
    target.parent.mkdir(parents=True, exist_ok=True)
    for attempt in (0, 1):  # a second, clean attempt if the partial file was bad
        digest = hashlib.sha256()
        have = part.stat().st_size if part.is_file() else 0
        if have > item.size:
            part.unlink()
            have = 0
        if have:
            with part.open("rb") as f:
                while chunk := f.read(CHUNK):
                    digest.update(chunk)
        progress(have)
        headers = {"range": f"bytes={have}-"} if 0 < have < item.size else {}
        if have < item.size:
            with client.stream("GET", item.url, headers=headers) as resp:
                if resp.status_code == 416 and have:
                    part.unlink()
                    continue
                resp.raise_for_status()
                mode = "ab"
                if have and resp.status_code != 206:
                    # The server sent the whole file: start over.
                    digest, have, mode = hashlib.sha256(), 0, "wb"
                elif have:
                    start = re.match(r"bytes (\d+)-", resp.headers.get("content-range", ""))
                    if not start or int(start.group(1)) != have:
                        digest, have, mode = hashlib.sha256(), 0, "wb"
                        resp.close()
                        part.unlink()
                        continue
                with part.open(mode) as f:
                    for chunk in resp.iter_bytes(CHUNK):
                        have += len(chunk)
                        if have > item.size:
                            break
                        f.write(chunk)
                        digest.update(chunk)
                        progress(have)
        if have == item.size and digest.hexdigest() == item.sha256:
            part.replace(target)
            return
        part.unlink(missing_ok=True)
        if attempt:
            break
    raise LocalVisionError(f"The downloaded file {item.name} is not the expected one, so it was deleted. Try again.")


def _sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(CHUNK):
            digest.update(chunk)
    return digest.hexdigest()


def _extract(zip_path: Path, folder: Path) -> None:
    """The runner's files, flat, into `folder` (made in one rename)."""
    tmp = Path(tempfile.mkdtemp(prefix=folder.name + ".", suffix=".tmp", dir=folder.parent))
    try:
        with zipfile.ZipFile(zip_path) as z:
            for info in z.infolist():
                if info.is_dir():
                    continue
                name = info.filename
                # The release zip is flat: a folder, drive or ".." in a name is not it.
                if not name or name in (".", "..") or any(c in name for c in '/\\:') or name != Path(name).name:
                    raise LocalVisionError("The runner archive has an unexpected file name.")
                with z.open(info) as src, (tmp / name).open("wb") as dst:
                    shutil.copyfileobj(src, dst, CHUNK)
        if not (tmp / RUNNER.program).is_file():
            raise LocalVisionError("The runner archive has no llama-server.exe.")
        (tmp / _MARK).write_text(RUNNER.archive.sha256, encoding="ascii")
        if folder.exists():
            shutil.rmtree(folder)
        tmp.replace(folder)
    finally:
        if tmp.exists():
            shutil.rmtree(tmp, ignore_errors=True)


def install(
    spec: str = DEFAULT,
    progress: Callable[[int, int], None] = lambda done, total: None,
    *,
    client: httpx.Client | None = None,
) -> None:
    """Runner and model, resumable. progress(bytes done, bytes in all)."""
    if not supported():
        raise LocalVisionError(WINDOWS_ONLY)
    m = MODELS[spec]
    total = RUNNER.archive.size + sum(f.size for f in m.files)
    http = client or download_client()
    root = models_root()
    try:
        root.mkdir(parents=True, exist_ok=True)
        base = 0
        if runner_installed():
            progress(RUNNER.archive.size, total)
        else:
            z = root / RUNNER.archive.name
            fetch(http, RUNNER.archive, z, lambda n: progress(n, total))
            _extract(z, runner_dir())
            z.unlink(missing_ok=True)
        base = RUNNER.archive.size
        d = model_dir(spec)
        for f in m.files:
            fetch(http, f, d / f.name, lambda n, b=base: progress(b + n, total))
            base += f.size
    except httpx.HTTPError as exc:
        raise LocalVisionError(download_problem(exc, "the local model")) from exc
    except OSError as exc:
        raise LocalVisionError(f"Cannot save the local model: {exc.strerror or exc}") from exc
    finally:
        if client is None:
            http.close()


def remove(spec: str = DEFAULT) -> None:
    """The runner (stopped first) and the model, with any partial files."""
    stop()
    root = models_root()
    for p in (runner_dir(), model_dir(spec)):
        try:
            shutil.rmtree(p)
        except FileNotFoundError:
            pass
        except OSError as exc:
            raise LocalVisionError(f"Cannot remove the local model: {exc.strerror or exc}") from exc
    _part(root / RUNNER.archive.name).unlink(missing_ok=True)
    (root / RUNNER.archive.name).unlink(missing_ok=True)


# --- which process is on the other end ---------------------------------------


class _MIB_TCPROW_OWNER_PID(ctypes.Structure):
    _fields_ = [
        ("state", ctypes.c_uint32),
        ("local_addr", ctypes.c_uint32),
        ("local_port", ctypes.c_uint32),
        ("remote_addr", ctypes.c_uint32),
        ("remote_port", ctypes.c_uint32),
        ("pid", ctypes.c_uint32),
    ]


def _tcp_rows() -> list[tuple[int, int, int, int, int]]:
    """(local addr, local port, remote addr, remote port, pid) of every IPv4
    TCP socket (GetExtendedTcpTable, TCP_TABLE_OWNER_PID_ALL)."""
    iphlpapi = ctypes.WinDLL("iphlpapi")
    size = ctypes.c_uint32(0)
    af_inet, owner_pid_all = 2, 5
    iphlpapi.GetExtendedTcpTable(None, ctypes.byref(size), False, af_inet, owner_pid_all, 0)
    for _ in range(5):
        buf = ctypes.create_string_buffer(size.value + 4096)
        size = ctypes.c_uint32(len(buf))
        rc = iphlpapi.GetExtendedTcpTable(buf, ctypes.byref(size), False, af_inet, owner_pid_all, 0)
        if rc == 0:
            break
        if rc != 122:  # ERROR_INSUFFICIENT_BUFFER: the table grew, try again
            raise OSError(rc, "GetExtendedTcpTable failed")
    else:
        raise OSError(122, "GetExtendedTcpTable kept growing")
    count = ctypes.c_uint32.from_buffer(buf).value
    rows = (_MIB_TCPROW_OWNER_PID * count).from_buffer(buf, 4)

    def port(p: int) -> int:
        return socket.ntohs(p & 0xFFFF)

    return [(r.local_addr, port(r.local_port), r.remote_addr, port(r.remote_port), r.pid) for r in rows]


_LOOPBACK = int.from_bytes(socket.inet_aton("127.0.0.1"), "little")


def peer_pid(client_port: int, server_port: int) -> int | None:
    """The process holding the server end of our loopback connection from
    `client_port` to 127.0.0.1:`server_port`, or None."""
    for laddr, lport, raddr, rport, pid in _tcp_rows():
        if laddr == _LOOPBACK and lport == server_port and raddr == _LOOPBACK and rport == client_port:
            return pid
    return None


class NotOurs(httpx.ConnectError):
    pass


def owned_transport(pid: Callable[[], int | None], *, check: Callable[[int, int], int | None] = peer_pid):
    """An httpx transport that connects to 127.0.0.1 only and drops the
    connection before anything is sent unless its other end belongs to the
    process `pid()` names (the runner the brain started)."""
    import httpcore

    class Backend(httpcore.AsyncNetworkBackend):
        def __init__(self) -> None:
            self.inner = httpcore.AnyIOBackend()

        async def connect_tcp(self, host, port, timeout=None, local_address=None, socket_options=None):
            if host not in ("127.0.0.1", b"127.0.0.1"):
                raise NotOurs("the local model is reached on 127.0.0.1 only")
            stream = await self.inner.connect_tcp(host, port, timeout, local_address, socket_options)
            sock = stream.get_extra_info("socket")
            want = pid()
            try:
                mine = sock.getsockname()[1]
                ok = want is not None and await asyncio.to_thread(check, mine, port) == want
            except OSError:
                ok = False
            if not ok:
                await stream.aclose()
                raise NotOurs("another program answered on the local model's port, so nothing was sent")
            return stream

        async def connect_unix_socket(self, *a, **k):  # pragma: no cover - never used
            raise NotOurs("no unix sockets")

        async def sleep(self, seconds: float) -> None:
            await self.inner.sleep(seconds)

    transport = httpx.AsyncHTTPTransport(trust_env=False)
    transport._pool = httpcore.AsyncConnectionPool(network_backend=Backend(), http1=True, http2=False)
    return transport


# --- the runner process ------------------------------------------------------


def _free_port() -> int:
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    try:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]
    finally:
        s.close()


def _child_env(key: str) -> dict[str, str]:
    """Only what Windows needs to run a program, and the secret. Nothing
    from the brain's environment: llama.cpp reads LLAMA_ARG_* variables, and
    one of them could move it off 127.0.0.1 or turn downloads on."""
    keep = ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE", "TEMP", "TMP", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE")
    env = {k: v for k, v in os.environ.items() if k.upper() in keep}
    root = env.get("SYSTEMROOT") or os.environ.get("SystemRoot", r"C:\Windows")
    env["PATH"] = os.pathsep.join([str(Path(root) / "System32"), root])
    env["LLAMA_API_KEY"] = key
    return env


class Server:
    """One llama-server the brain started. `command` replaces the real
    program in tests (a fake server that is still our own child)."""

    def __init__(self, spec: str = DEFAULT, *, gpu: bool = True, command: list[str] | None = None, cwd: Path | None = None):
        self.spec = spec_model(spec)
        self.gpu = gpu
        self._command = command
        self._cwd = cwd
        self.proc: subprocess.Popen | None = None
        self.port = 0
        self.key = ""
        self.output: deque[str] = deque(maxlen=40)
        self.load_ms = 0.0
        self._client: httpx.AsyncClient | None = None
        self._client_loop: asyncio.AbstractEventLoop | None = None

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    def running(self) -> bool:
        return self.proc is not None and self.proc.poll() is None

    def pid(self) -> int | None:
        return self.proc.pid if self.running() else None

    def args(self) -> list[str]:
        m = MODELS[self.spec]
        if self._command is not None:
            return [*self._command, "--port", str(self.port)]
        a = [
            str(runner_dir() / RUNNER.program),
            "--host", "127.0.0.1", "--port", str(self.port),
            # Relative names: the program cannot open a path outside the
            # Windows code page (a Cyrillic user name), so it runs in the folder.
            "--model", m.model.name, "--mmproj", m.mmproj.name,
            # Two slots of 8192 tokens: the pointing question runs while
            # the plan is still being written, not after it.
            "--ctx-size", "16384", "--parallel", "2",
            "--offline", "--no-webui", "--no-webui-mcp-proxy", "--jinja", "--no-slots",
        ]  # fmt: skip
        if m.min_image_tokens:
            a += ["--image-min-tokens", str(m.min_image_tokens)]
        a += ["-ngl", "99"] if self.gpu else ["-ngl", "0", "--device", "none", "--no-mmproj-offload"]
        return a

    def start(self, timeout: float = START_TIMEOUT_S) -> None:
        """Start and wait until it answers. Up to three ports, in case
        another program takes the free one first."""
        if self.running():
            return
        if self._command is None:
            if why := problem(self.spec):
                raise LocalVisionError(why)
        last = ""
        for _ in range(3):
            self.port = _free_port()
            self.key = secrets.token_urlsafe(24)
            t0 = time.perf_counter()
            self.proc = subprocess.Popen(
                self.args(),
                cwd=str(self._cwd or model_dir(self.spec)),
                env=_child_env(self.key),
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                creationflags=CREATE_NO_WINDOW if sys.platform == "win32" else 0,
            )
            threading.Thread(target=self._read, args=(self.proc,), name="local-model-output", daemon=True).start()
            if self._wait(timeout):
                self.load_ms = (time.perf_counter() - t0) * 1000
                return
            last = "\n".join(self.output)
            self.stop()
            if "bind" not in last.lower() and "address" not in last.lower():
                break
        raise LocalVisionError(
            "The local model could not start." + (f" It said: {_last_line(last)}" if last.strip() else "")
        )

    def _read(self, proc: subprocess.Popen) -> None:
        assert proc.stdout is not None
        for raw in proc.stdout:
            line = raw.decode("utf-8", "replace").rstrip()
            if line:
                self.output.append(line[:300])

    def _wait(self, timeout: float) -> bool:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if not self.running():
                return False
            try:
                with socket.create_connection(("127.0.0.1", self.port), timeout=1.0) as s:
                    if peer_pid(s.getsockname()[1], self.port) != self.pid():
                        return False  # not our child on this port
                    s.sendall(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
                    s.settimeout(5.0)
                    reply = s.recv(64)
                if reply.startswith(b"HTTP/1.1 200"):
                    return True
            except OSError:
                pass
            time.sleep(0.25)
        return False

    def client(self) -> httpx.AsyncClient:
        """This event loop's client for the runner: our child only."""
        loop = asyncio.get_running_loop()
        if self._client is None or self._client_loop is not loop or self._client.is_closed:
            self._client = net.loopback_client(
                self.url,
                transport=owned_transport(self.pid),
                timeout=httpx.Timeout(connect=5.0, read=120.0, write=30.0, pool=5.0),
                headers={"authorization": f"Bearer {self.key}"},
            )
            self._client_loop = loop
        return self._client

    def stop(self) -> None:
        proc, self.proc = self.proc, None
        self._client = None
        if proc is None:
            return
        if proc.poll() is None:
            proc.kill()
        try:
            proc.wait(30)
        except subprocess.TimeoutExpired:
            pass


def _last_line(text: str) -> str:
    lines = [x for x in text.splitlines() if x.strip()]
    errs = [x for x in lines if " E " in x or "error" in x.lower()]
    return (errs or lines or [""])[-1][-200:]


_server: Server | None = None
_lock = threading.Lock()


def _device_file(spec: str) -> Path:
    return model_dir(spec) / "device.txt"


def preferred_gpu(spec: str) -> bool:
    """What the setup test found works here: the graphics card, or the CPU."""
    try:
        return _device_file(spec).read_text(encoding="ascii").strip() != "cpu"
    except OSError:
        return True


# --- is there a graphics card llama-server would use? ------------------------

# Vulkan device types (VkPhysicalDeviceType).
VK_INTEGRATED, VK_DISCRETE, VK_CPU = 1, 2, 4
# The model, its vision file and a 16k context take about 4.5 GB on the card;
# with less, llama-server keeps layers on the processor and it gets slow.
FAST_VRAM = 5 * 1024**3


@dataclass(frozen=True)
class GpuDevice:
    kind: int
    name: str
    vram: int  # device-local memory, bytes


def _vulkan_devices() -> list[GpuDevice]:
    """The Vulkan devices of this PC as the runner's Vulkan build sees them
    (the same loader and calls). Empty without a Vulkan driver."""
    if sys.platform != "win32":
        return []
    from ctypes import POINTER, byref, c_char_p, c_int, c_uint32, c_void_p

    system = os.environ.get("SystemRoot") or r"C:\Windows"
    try:
        vk = ctypes.WinDLL(str(Path(system) / "System32" / "vulkan-1.dll"))
    except OSError:
        return []

    class AppInfo(ctypes.Structure):
        _fields_ = [("sType", c_int), ("pNext", c_void_p), ("pApplicationName", c_char_p),
                    ("applicationVersion", c_uint32), ("pEngineName", c_char_p),
                    ("engineVersion", c_uint32), ("apiVersion", c_uint32)]

    class CreateInfo(ctypes.Structure):
        _fields_ = [("sType", c_int), ("pNext", c_void_p), ("flags", c_uint32),
                    ("pApplicationInfo", POINTER(AppInfo)), ("enabledLayerCount", c_uint32),
                    ("ppEnabledLayerNames", c_void_p), ("enabledExtensionCount", c_uint32),
                    ("ppEnabledExtensionNames", c_void_p)]

    vk.vkCreateInstance.argtypes = [POINTER(CreateInfo), c_void_p, POINTER(c_void_p)]
    vk.vkCreateInstance.restype = c_int
    vk.vkDestroyInstance.argtypes = [c_void_p, c_void_p]
    vk.vkEnumeratePhysicalDevices.argtypes = [c_void_p, POINTER(c_uint32), c_void_p]
    vk.vkEnumeratePhysicalDevices.restype = c_int
    vk.vkGetPhysicalDeviceProperties.argtypes = [c_void_p, c_void_p]
    vk.vkGetPhysicalDeviceMemoryProperties.argtypes = [c_void_p, c_void_p]
    app = AppInfo(0, None, b"heffy", 1, None, 0, (1 << 22) | (2 << 12))  # Vulkan 1.2
    info = CreateInfo(1, None, 0, ctypes.pointer(app), 0, None, 0, None)
    instance = c_void_p()
    if vk.vkCreateInstance(byref(info), None, byref(instance)) != 0 or not instance:
        return []
    out = []
    try:
        count = c_uint32(0)
        if vk.vkEnumeratePhysicalDevices(instance, byref(count), None) != 0 or not count.value:
            return []
        handles = (c_void_p * count.value)()
        if vk.vkEnumeratePhysicalDevices(instance, byref(count), handles) not in (0, 5):  # 5: VK_INCOMPLETE
            return []
        for h in handles[: count.value]:
            props = ctypes.create_string_buffer(1024)  # VkPhysicalDeviceProperties: 824 bytes
            vk.vkGetPhysicalDeviceProperties(h, props)
            kind = int.from_bytes(props.raw[16:20], "little", signed=True)
            name = props.raw[20:276].split(b"\0")[0].decode("utf-8", "replace")
            mem = ctypes.create_string_buffer(1024)  # VkPhysicalDeviceMemoryProperties: 520 bytes
            vk.vkGetPhysicalDeviceMemoryProperties(h, mem)
            heaps = min(int.from_bytes(mem.raw[260:264], "little"), 16)
            vram = 0
            for i in range(heaps):
                at = 264 + 16 * i
                if int.from_bytes(mem.raw[at + 8 : at + 12], "little") & 1:  # DEVICE_LOCAL
                    vram += int.from_bytes(mem.raw[at : at + 8], "little")
            out.append(GpuDevice(kind, name, vram))
    finally:
        vk.vkDestroyInstance(instance, None)
    return out


def runner_device(devices: list[GpuDevice]) -> GpuDevice | None:
    """The card llama.cpp's Vulkan build picks by default: a dedicated one,
    else the first that is not the processor; None means it runs on the CPU."""
    discrete = [d for d in devices if d.kind == VK_DISCRETE]
    if discrete:
        return max(discrete, key=lambda d: d.vram)
    return next((d for d in devices if d.kind != VK_CPU), None)


def fast_on(device: GpuDevice | None) -> bool:
    """A dedicated card with room for the whole model: steps take seconds.
    Anything else means about a minute a step (measured on the processor)."""
    return device is not None and device.kind == VK_DISCRETE and device.vram >= FAST_VRAM


def speed(spec: str = DEFAULT, devices: Callable[[], list[GpuDevice]] | None = None) -> tuple[bool, str]:
    """(fast, the card's name) for the choice's size line. Once the setup
    test ran, what it found counts more than the card list."""
    try:
        d = runner_device((devices or _vulkan_devices)())
    except (OSError, ValueError, AttributeError):
        d = None
    name = re.sub(r"[^\x20-\x7e]", "", d.name)[:80].strip() if d else ""
    try:
        if _device_file(spec_model(spec)).read_text(encoding="ascii").strip() == "cpu":
            return False, name
    except (OSError, ValueError):
        pass
    return fast_on(d), name


def server(spec: str = DEFAULT, *, factory: Callable[[str], Server] | None = None) -> Server:
    """The one running runner for `spec`, started on first use (blocking)."""
    global _server
    spec = spec_model(spec)
    with _lock:
        if _server is not None and (_server.spec != spec or not _server.running()):
            _server.stop()
            _server = None
        if _server is None:
            s = factory(spec) if factory else Server(spec, gpu=preferred_gpu(spec))
            try:
                s.start()
            except LocalVisionError:
                if factory is not None or not s.gpu:
                    raise
                s = Server(spec, gpu=False)  # no working graphics driver: the CPU
                s.start()
            _server = s
        return _server


def stop() -> None:
    global _server
    with _lock:
        if _server is not None:
            _server.stop()
            _server = None


# The runner is the brain's child: it goes when the brain exits (the app's
# job kills both when the app goes away).
atexit.register(stop)


def preload(spec: str) -> None:
    """Start the runner in the background, so the first request does not wait."""
    try:
        name = spec_model(spec)
    except ValueError:
        return
    if problem(name) is None:
        threading.Thread(target=lambda: _quiet(server, name), name="local-model-start", daemon=True).start()


def _quiet(fn, *a):
    try:
        fn(*a)
    except Exception:
        pass


# --- pointing ----------------------------------------------------------------

# The pointing prompt, the model (Qwen3-VL 2B Q4_K_M with its F16 vision
# file, at the same Hugging Face revision) and starting llama-server from the
# model folder with relative paths come from Opensky (app/local-vision.js,
# app/on-device.js; MIT License, Copyright (c) 2026 Saad Kamal and Opensky
# contributors). The prompt sentence is theirs word for word; the code is ours.
GROUND = (
    "Point to the center of the {target} in this screenshot. Return only one [x,y] pair, "
    "normalized from 0 to 1000 with origin at the top left. No explanation or markdown."
)
_PAIR = re.compile(r"(-?\d+(?:\.\d+)?)\s*,\s*(-?\d+(?:\.\d+)?)")


def parse_point(text: str) -> tuple[int, int] | None:
    m = _PAIR.search(text)
    if not m:
        return None
    x, y = round(float(m.group(1))), round(float(m.group(2)))
    if not (0 <= x <= 1000 and 0 <= y <= 1000):
        return None
    return x, y


async def ground(srv: Server, data_url: str, target: str) -> tuple[int, int] | None:
    """Where `target` is on the screenshot, on the 0-1000 grid, or None."""
    payload = {
        "model": srv.spec,
        "stream": False,
        "max_tokens": 24,
        "temperature": 0.0,
        "messages": [
            {
                "role": "user",
                "content": [
                    {"type": "image_url", "image_url": {"url": data_url}},
                    {"type": "text", "text": GROUND.format(target=target.strip().rstrip("."))},
                ],
            }
        ],
    }
    resp = await srv.client().post(f"{srv.url}/v1/chat/completions", json=payload)
    if resp.status_code >= 400:
        raise LocalVisionError(f"The local model answered HTTP {resp.status_code}.")
    try:
        text = resp.json()["choices"][0]["message"]["content"] or ""
    except (ValueError, KeyError, IndexError, TypeError):
        return None
    return parse_point(text)


# --- the setup test ----------------------------------------------------------

SAMPLE_SIZE = (1280, 720)


def sample_screen() -> tuple[bytes, tuple[int, int, int, int]]:
    """A Save As dialog drawn here (no file to ship), as a JPEG, and the
    Save button's box in its pixels."""
    from PIL import Image, ImageDraw, ImageFont

    w, h = SAMPLE_SIZE
    img = Image.new("RGB", (w, h), (32, 84, 150))
    d = ImageDraw.Draw(img)

    def font(size: int):
        for name in ("segoeui.ttf", "arial.ttf", "DejaVuSans.ttf"):
            try:
                return ImageFont.truetype(name, size)
            except OSError:
                continue
        return ImageFont.load_default(size)

    small, title = font(15), font(14)
    d.rectangle((0, h - 48, w, h), fill=(236, 240, 246))
    d.rounded_rectangle((300, 110, 980, 540), 8, fill=(255, 255, 255), outline=(190, 190, 190))
    d.rectangle((301, 111, 979, 150), fill=(243, 243, 243))
    d.text((314, 121), "Save As", fill=(30, 30, 30), font=title)
    d.text((950, 119), "X", fill=(60, 60, 60), font=title)
    d.rectangle((320, 165, 960, 190), outline=(210, 210, 210))
    d.text((328, 169), "This PC > Documents", fill=(40, 40, 40), font=small)
    for i, name in enumerate(("Invoices", "Taxes 2026", "Quarterly report.docx", "Lease agreement.pdf")):
        d.text((330, 210 + 28 * i), name, fill=(30, 30, 30), font=small)
    d.text((330, 430), "File name:", fill=(30, 30, 30), font=small)
    d.rectangle((420, 425, 960, 452), outline=(160, 160, 160))
    d.text((428, 430), "Quarterly report.docx", fill=(20, 20, 20), font=small)
    save = (775, 492, 864, 520)
    d.rounded_rectangle(save, 4, fill=(0, 95, 184))
    d.text((803, 497), "Save", fill=(255, 255, 255), font=small)
    d.rounded_rectangle((873, 492, 962, 520), 4, fill=(253, 253, 253), outline=(200, 200, 200))
    d.text((893, 497), "Cancel", fill=(20, 20, 20), font=small)
    buf = io.BytesIO()
    img.save(buf, format="JPEG", quality=70)
    return buf.getvalue(), save


async def selftest(srv: Server) -> float:
    """Ask the model where the Save button is on the sample screen. Returns
    the milliseconds it took; raises when it points anywhere else."""
    jpeg, (x0, y0, x1, y1) = sample_screen()
    url = "data:image/jpeg;base64," + base64.b64encode(jpeg).decode("ascii")
    t0 = time.perf_counter()
    point = await ground(srv, url, "Save button")
    ms = (time.perf_counter() - t0) * 1000
    if point is None:
        raise LocalVisionError("The local model started but gave no answer to the test question.")
    w, h = SAMPLE_SIZE
    x, y = point[0] * w / 1000, point[1] * h / 1000
    if not (x0 <= x <= x1 and y0 <= y <= y1):
        raise LocalVisionError("The local model started but pointed at the wrong place in the test picture.")
    return ms


def check(spec: str = DEFAULT, *, factory: Callable[[str], Server] | None = None) -> tuple[float, str]:
    """Start the runner and pass the test: on the graphics card, or else on
    the CPU, and remember which one worked. Returns (ms, "gpu"|"cpu")."""
    spec = spec_model(spec)
    stop()
    if factory is not None:
        devices: tuple[bool, ...] = (True,)
    else:
        # No card the runner would use: straight to the CPU, so the test
        # says honestly where it ran.
        try:
            on_card = runner_device(_vulkan_devices()) is not None
        except (OSError, ValueError, AttributeError):
            on_card = True
        devices = (True, False) if on_card else (False,)
    error: Exception | None = None
    for gpu in devices:
        srv = factory(spec) if factory else Server(spec, gpu=gpu)
        try:
            srv.start()
            asyncio.run(selftest(srv))  # the first answer warms the model up
            ms = asyncio.run(selftest(srv))
        except (LocalVisionError, httpx.HTTPError) as exc:
            error = exc
            continue
        finally:
            srv.stop()
        device = "gpu" if gpu else "cpu"
        if factory is None:
            _device_file(spec).write_text(device, encoding="ascii")
        return ms, device
    if isinstance(error, LocalVisionError):
        raise error
    raise LocalVisionError(f"The local model did not answer ({type(error).__name__}).")


def loopback_only(url: str) -> bool:
    return urlsplit(url).hostname == "127.0.0.1"
