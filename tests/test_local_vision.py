"""Keep it on this PC: the vision model Heffy runs itself (local_vision.py,
providers/local_vision.py, `freefall offline`).

No real model and no network: downloads come from httpx.MockTransport, the
runner is tests/fake_llama_server.py started as our own child process.
"""

import asyncio
import hashlib
import io
import json
import socket
import sys
import threading
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import httpx
import pytest

from freefall import cli, local_vision as lv
from freefall.brain.prompt import system_prompt
from freefall.config import Config
from freefall.providers import get_provider
from freefall.providers import local_vision as lvp
from freefall.providers.base import ProviderError
from freefall.safety import egress
from freefall.types import Frame, Message

pytestmark = pytest.mark.skipif(sys.platform != "win32", reason="the runner and the TCP-table check are Windows only")

FAKE = Path(__file__).with_name("fake_llama_server.py")
PYTHON = getattr(sys, "_base_executable", sys.executable)  # the real python.exe, not the venv's launcher


def pinned(name: str, data: bytes, url: str = "") -> lv.Pinned:
    return lv.Pinned(name, url or f"https://huggingface.co/x/resolve/abc/{name}", len(data), hashlib.sha256(data).hexdigest())


class Files:
    """A MockTransport host serving `files` (url -> bytes), with Range."""

    def __init__(self, files: dict[str, bytes], ranges: bool = True):
        self.files, self.ranges, self.requests = files, ranges, []

    def __call__(self, request: httpx.Request) -> httpx.Response:
        self.requests.append(request)
        data = self.files.get(str(request.url))
        if data is None:
            return httpx.Response(404)
        rng = request.headers.get("range")
        if rng and self.ranges:
            start = int(rng.split("=")[1].split("-")[0])
            if start >= len(data):
                return httpx.Response(416)
            return httpx.Response(
                206, content=data[start:], headers={"content-range": f"bytes {start}-{len(data) - 1}/{len(data)}"}
            )
        return httpx.Response(200, content=data)


def client(files: Files) -> httpx.Client:
    return lv.download_client(httpx.MockTransport(files))


# --- downloads ---------------------------------------------------------------


def test_a_download_is_named_only_after_its_hash_matched(tmp_path):
    data = b"model" * 1000
    item = pinned("m.gguf", data)
    seen = []
    lv.fetch(client(Files({item.url: data})), item, tmp_path / "m.gguf", seen.append)
    assert (tmp_path / "m.gguf").read_bytes() == data
    assert not (tmp_path / "m.gguf.part").exists()
    assert seen[-1] == len(data)


def test_a_stopped_download_continues_where_it_stopped(tmp_path):
    data = bytes(range(256)) * 400
    item = pinned("m.gguf", data)
    (tmp_path / "m.gguf.part").write_bytes(data[:30000])
    files = Files({item.url: data})
    lv.fetch(client(files), item, tmp_path / "m.gguf")
    assert (tmp_path / "m.gguf").read_bytes() == data
    assert files.requests[0].headers["range"] == "bytes=30000-"


def test_a_server_that_ignores_the_range_starts_the_file_over(tmp_path):
    data = b"abc" * 5000
    item = pinned("m.gguf", data)
    (tmp_path / "m.gguf.part").write_bytes(data[:100])
    lv.fetch(client(Files({item.url: data}, ranges=False)), item, tmp_path / "m.gguf")
    assert (tmp_path / "m.gguf").read_bytes() == data


def test_a_bad_partial_file_is_fetched_again_and_a_bad_download_is_deleted(tmp_path):
    data = b"good" * 3000
    item = pinned("m.gguf", data)
    (tmp_path / "m.gguf.part").write_bytes(b"evil" * 100)  # wrong bytes: hash fails, one clean retry
    lv.fetch(client(Files({item.url: data})), item, tmp_path / "m.gguf")
    assert (tmp_path / "m.gguf").read_bytes() == data

    with pytest.raises(lv.LocalVisionError, match="not the expected one"):
        lv.fetch(client(Files({item.url: b"bad!" * 3000})), item, tmp_path / "other.gguf")
    assert not (tmp_path / "other.gguf").exists() and not (tmp_path / "other.gguf.part").exists()


@pytest.mark.parametrize(
    "url, ok",
    [
        ("https://github.com/ggml-org/llama.cpp/releases/download/b1/x.zip", True),
        ("https://release-assets.githubusercontent.com/github-production-release-asset/1/2", True),
        ("https://huggingface.co/Qwen/x/resolve/abc/m.gguf", True),
        ("https://us.aws.cdn.hf.co/xet-bridge-us/abc", True),
        ("https://cdn-lfs.huggingface.co/x", True),
        ("http://huggingface.co/x", False),  # never cleartext
        ("https://evil.example/m.gguf", False),
        ("https://huggingface.co.evil.example/m.gguf", False),
        ("https://nothf.co/x", False),
    ],
)
def test_downloads_go_only_to_the_publishers_hosts(url, ok):
    assert lv.allowed_download(url) is ok


def test_a_redirect_to_another_host_is_refused(tmp_path):
    data = b"x" * 100
    item = pinned("m.gguf", data)

    def handler(request):
        if request.url.host == "huggingface.co":
            return httpx.Response(302, headers={"location": "https://evil.example/m.gguf"})
        return httpx.Response(200, content=data)

    with pytest.raises(httpx.UnsupportedProtocol, match="evil.example"):
        lv.fetch(lv.download_client(httpx.MockTransport(handler)), item, tmp_path / "m.gguf")
    assert not (tmp_path / "m.gguf").exists()


def test_download_clients_ignore_proxy_variables(monkeypatch):
    monkeypatch.setenv("HTTPS_PROXY", "http://127.0.0.1:9")
    monkeypatch.setenv("ALL_PROXY", "http://127.0.0.1:9")
    c = lv.download_client()
    assert c._trust_env is False
    assert not any(m for m in c._mounts.values() if m is not None)


def _zip(files: dict[str, bytes]) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        for name, data in files.items():
            z.writestr(name, data)
    return buf.getvalue()


@pytest.fixture
def catalogue(tmp_path, monkeypatch):
    """A tiny runner zip and model behind a MockTransport, models in tmp."""
    monkeypatch.setenv("FREEFALL_MODELS_DIR", str(tmp_path / "models"))
    runner_zip = _zip({"llama-server.exe": b"MZ fake", "ggml-base.dll": b"dll"})
    runner = lv.Runner(
        "runner",
        pinned("runner.zip", runner_zip, "https://github.com/ggml-org/llama.cpp/releases/download/b1/runner.zip"),
    )
    model = lv.VisionModel("Test", "test-model", pinned("m.gguf", b"m" * 5000), pinned("p.gguf", b"p" * 3000))
    monkeypatch.setattr(lv, "RUNNER", runner)
    monkeypatch.setattr(lv, "MODELS", {"test": model})
    files = Files({runner.archive.url: runner_zip, model.model.url: b"m" * 5000, model.mmproj.url: b"p" * 3000})
    return files


def test_install_fetches_runner_and_model_and_counts_what_is_left(catalogue):
    total = catalogue.files and lv.RUNNER.archive.size + 8000
    assert lv.to_download("test") == (total, total)
    shown = []
    lv.install("test", lambda done, t: shown.append((done, t)), client=client(catalogue))
    assert lv.installed("test")
    assert lv.to_download("test") == (0, total)
    assert shown[-1] == (total, total) and all(t == total for _, t in shown)
    assert sorted(p.name for p in lv.runner_dir().iterdir()) == [".verified", "ggml-base.dll", "llama-server.exe"]
    assert not (lv.models_root() / "runner.zip").exists()
    n = len(catalogue.requests)
    lv.install("test", client=client(catalogue))  # nothing is fetched twice
    assert len(catalogue.requests) == n
    lv.remove("test")
    assert not lv.installed("test") and lv.to_download("test") == (total, total)


def test_a_partial_model_counts_as_already_here(catalogue):
    d = lv.model_dir("test")
    d.mkdir(parents=True)
    (d / "m.gguf.part").write_bytes(b"m" * 2000)
    left, total = lv.to_download("test")
    assert total - left == 2000


def test_a_runner_zip_with_a_path_in_a_name_is_refused(catalogue, monkeypatch):
    bad = _zip({"../evil.exe": b"x", "llama-server.exe": b"MZ"})
    runner = lv.Runner("runner", pinned("runner.zip", bad, lv.RUNNER.archive.url))
    catalogue.files[runner.archive.url] = bad
    monkeypatch.setattr(lv, "RUNNER", runner)
    with pytest.raises(lv.LocalVisionError, match="unexpected file name"):
        lv.install("test", client=client(catalogue))
    assert not lv.runner_installed()
    assert not (lv.models_root().parent / "evil.exe").exists()


# --- the runner, and who answers on its port ---------------------------------


def fake_server(tmp_path, plan='click "Save button"\\ndone "saved"\\n', point="[687, 703]") -> lv.Server:
    log = tmp_path / "requests.jsonl"
    return lv.Server(
        "qwen3-vl-2b",
        command=[PYTHON, str(FAKE), "--plan", plan, "--point", point, "--log", str(log)],
        cwd=tmp_path,
    )


def requests_of(tmp_path):
    p = tmp_path / "requests.jsonl"
    return [json.loads(x) for x in p.read_text(encoding="utf-8").splitlines()] if p.exists() else []


def test_the_runner_listens_on_loopback_with_a_secret_that_is_not_on_its_command_line(tmp_path):
    srv = fake_server(tmp_path)
    srv.start(timeout=30)
    try:
        assert srv.running() and srv.url.startswith("http://127.0.0.1:")
        assert srv.key and srv.key not in " ".join(srv.args())
        # Another program on this PC without the secret gets nothing.
        r = httpx.post(f"{srv.url}/v1/chat/completions", json={"messages": []}, trust_env=False)
        assert r.status_code == 401
        assert asyncio.run(lv.ground(srv, "data:image/jpeg;base64,AAAA", "Save button")) == (687, 703)
    finally:
        srv.stop()
    assert not srv.running()


def test_the_real_runner_command_stays_on_loopback_and_offline(tmp_path, monkeypatch):
    monkeypatch.setenv("FREEFALL_MODELS_DIR", str(tmp_path))
    s = lv.Server("qwen3-vl-2b")
    s.port = 5555
    a = s.args()
    assert a[a.index("--host") + 1] == "127.0.0.1"
    for flag in ("--offline", "--no-webui", "--no-slots"):
        assert flag in a
    assert "--api-key" not in a
    env = lv._child_env("secret")
    assert env["LLAMA_API_KEY"] == "secret"
    monkeypatch.setenv("LLAMA_ARG_HOST", "0.0.0.0")
    monkeypatch.setenv("HF_TOKEN", "x")
    assert "LLAMA_ARG_HOST" not in lv._child_env("k") and "HF_TOKEN" not in lv._child_env("k")
    assert "--device" in lv.Server("qwen3-vl-2b", gpu=False).args()


class Impostor(BaseHTTPRequestHandler):
    """A program that is not our child, listening where the runner was."""

    got: list = []

    def do_POST(self):
        Impostor.got.append(self.rfile.read(int(self.headers.get("content-length", 0))))
        self.send_response(200)
        self.end_headers()

    def log_message(self, *a):
        pass


def test_a_program_that_is_not_our_child_never_gets_the_screenshot(tmp_path):
    srv = fake_server(tmp_path)
    srv.start(timeout=30)
    pid = srv.pid()
    srv.stop()
    impostor = ThreadingHTTPServer(("127.0.0.1", 0), Impostor)
    threading.Thread(target=impostor.serve_forever, daemon=True).start()
    try:
        # Same secret, the old pid as "ours": the other end is this test process.
        srv.port, srv.proc = impostor.server_address[1], type("P", (), {"poll": lambda s: None, "pid": pid})()
        with pytest.raises(lv.NotOurs):
            asyncio.run(lv.ground(srv, "data:image/jpeg;base64,SECRET", "Save button"))
        assert Impostor.got == []
    finally:
        srv.proc = None
        impostor.shutdown()


def test_the_owner_check_reads_the_windows_tcp_table():
    listener = socket.socket()
    listener.bind(("127.0.0.1", 0))
    listener.listen(1)
    c = socket.create_connection(listener.getsockname())
    try:
        import os

        assert lv.peer_pid(c.getsockname()[1], listener.getsockname()[1]) == os.getpid()
        assert lv.peer_pid(c.getsockname()[1], 1) is None
    finally:
        c.close()
        listener.close()


# --- the provider ------------------------------------------------------------


@pytest.mark.parametrize("guide", [False, True])
def test_every_planner_prompt_line_that_takes_coordinates_is_rewritten(guide):
    lines = lvp.GUIDE_LINES if guide else lvp.OPERATE_LINES
    for space in ("pixels", "norm1000"):
        for platform in ("windows", "macos", "linux"):
            p = system_prompt(space, platform=platform, guide=guide, app_client=True, client_open=True)
            assert all(old in p for old in lines), f"brain/prompt.py changed a line: {space} {platform}"
            out = lvp.local_prompt(p)
            assert not any(old in out for old in lines)
            assert "Heffy finds it on the screenshot" in out
    assert lvp.local_prompt("some other prompt") == "some other prompt"


def frame():
    return Frame(b"\xff\xd8screen", 1280, 720, 0.0)


async def collect(provider, messages, images):
    return [x async for x in provider.stream(messages, images=images)]


def test_named_targets_become_coordinates_found_on_the_same_screenshot(tmp_path):
    srv = fake_server(tmp_path, plan='click "Save button"\\nscroll 500 500 0 300\\ndouble "Budget.xlsx" x2\\ndone "ok"\\n')
    srv.start(timeout=30)
    try:
        p = lvp.LocalVisionProvider("qwen3-vl-2b", server=srv)
        sys_msg = system_prompt("norm1000", platform="windows")
        out = asyncio.run(collect(p, [Message("system", sys_msg), Message("user", "Task: save")], [frame()]))
    finally:
        srv.stop()
    assert "".join(out) == 'click 687 703\nscroll 500 500 0 300\ndouble 687 703\ndone "ok"\n'
    reqs = requests_of(tmp_path)
    assert [r["stream"] for r in reqs] == [True, False, False]
    assert all(r["images"] == 1 for r in reqs)
    assert "Heffy finds it on the screenshot" in reqs[0]["texts"][0]
    assert "center of the Save button" in reqs[1]["texts"][0] and "Budget.xlsx" in reqs[2]["texts"][0]
    assert p.coordinate_space == "norm1000"


def test_a_target_the_model_cannot_find_becomes_a_note_not_a_click(tmp_path):
    srv = fake_server(tmp_path, plan='click "Mute button"\\n', point="I do not see it")
    srv.start(timeout=30)
    try:
        p = lvp.LocalVisionProvider("qwen3-vl-2b", server=srv)
        out = asyncio.run(collect(p, [Message("system", system_prompt()), Message("user", "t")], [frame()]))
    finally:
        srv.stop()
    assert out == ['note "Mute button was not found on the screen"\n']


def test_guide_mode_points_by_name(tmp_path):
    srv = fake_server(tmp_path, plan='answer "Press Save"\\npoint "Save button" "Here"\\nstep 2 "File menu" "Then"\\n')
    srv.start(timeout=30)
    try:
        p = lvp.LocalVisionProvider("qwen3-vl-2b", server=srv)
        g = system_prompt(guide=True)
        out = asyncio.run(collect(p, [Message("system", g), Message("user", "t")], [frame()]))
    finally:
        srv.stop()
    assert "".join(out) == 'answer "Press Save"\npoint 687 703 "Here"\nstep 2 687 703 "Then"\n'


@pytest.mark.parametrize(
    "point, expected",
    [("[687, 703]", (687, 703)), ("(12,9)", (12, 9)), ("[10, 20] then [30, 40]", (10, 20)), ("[1200, 4]", None), ("no", None)],
)
def test_points_off_the_grid_are_not_points(point, expected):
    assert lv.parse_point(point) == expected


def test_the_local_vendor_is_a_provider_that_keeps_everything_here():
    p = get_provider("local:qwen3-vl-2b", Config())
    assert isinstance(p, lvp.LocalVisionProvider) and p.name == "local:qwen3-vl-2b"
    cfg = Config(provider="local:qwen3-vl-2b", decider="openai:gpt-x", stt="openai:gpt-4o-mini-transcribe")
    assert egress.is_local("provider", "local:qwen3-vl-2b", cfg)
    notes = egress.keep_local(cfg)
    assert (cfg.decider, cfg.stt) == ("local", "off") and len(notes) == 2
    with pytest.raises(ValueError):
        get_provider("local:some-other-model", Config())


def test_on_this_pc_even_named_cloud_jobs_stay_here_and_live_is_refused():
    from freefall.audio.stt import voice_stays_local

    cfg = Config(provider="local:qwen3-vl-2b", decider="openai:gpt-x", stt="openai:gpt-4o-mini-transcribe")
    cfg.named = {"decider", "stt"}
    egress.keep_local(cfg)
    assert (cfg.decider, cfg.stt) == ("local", "off")
    assert voice_stays_local(cfg)
    cfg = Config(provider="local:qwen3-vl-2b", stt="gigaam:v4")
    cfg.named = {"stt"}
    egress.keep_local(cfg)
    assert cfg.stt == "gigaam:v4"
    # Ollama keeps what the person named, as before.
    cfg = Config(provider="ollama:qwen3-vl:2b", decider="openai:gpt-x", stt="openai:gpt-4o-mini-transcribe")
    cfg.named = {"decider", "stt"}
    egress.keep_local(cfg)
    assert (cfg.decider, cfg.stt) == ("openai:gpt-x", "openai:gpt-4o-mini-transcribe")
    assert not voice_stays_local(cfg)


def test_a_missing_model_is_a_provider_error_that_says_where_to_get_it(tmp_path, monkeypatch):
    monkeypatch.setenv("FREEFALL_MODELS_DIR", str(tmp_path))
    lv.stop()
    p = lvp.LocalVisionProvider("qwen3-vl-2b")
    with pytest.raises(ProviderError, match="Settings > Models"):
        asyncio.run(collect(p, [Message("user", "t")], [frame()]))


# --- the setup test ----------------------------------------------------------


def test_the_sample_screen_has_a_save_button_where_the_test_looks():
    jpeg, box = lv.sample_screen()
    assert jpeg[:2] == b"\xff\xd8" and box == (775, 492, 864, 520)


def test_the_setup_test_passes_only_when_the_model_points_at_the_button(tmp_path):
    # 687,703 on the 0-1000 grid of 1280x720 is (879, 506): Cancel, not Save.
    with pytest.raises(lv.LocalVisionError, match="wrong place"):
        lv.check("qwen3-vl-2b", factory=lambda spec: fake_server(tmp_path))
    ms, device = lv.check("qwen3-vl-2b", factory=lambda spec: fake_server(tmp_path, point="[640, 703]"))
    assert device == "gpu" and ms >= 0


# --- how fast it will be here ---------------------------------------------------


def test_the_card_is_the_one_llama_cpp_picks_and_fast_only_with_room_for_the_model():
    G = lv.GpuDevice
    igpu, small, big = G(lv.VK_INTEGRATED, "Intel UHD", 2**30), G(lv.VK_DISCRETE, "GTX 1050", 4 * 2**30), G(lv.VK_DISCRETE, "RTX 3060", 12 * 2**30)
    assert lv.runner_device([igpu, small, big]) == big
    assert lv.runner_device([G(lv.VK_CPU, "llvmpipe", 0), igpu]) == igpu
    assert lv.runner_device([G(lv.VK_CPU, "llvmpipe", 0)]) is None
    assert lv.runner_device([]) is None
    assert lv.fast_on(big) and not lv.fast_on(small) and not lv.fast_on(igpu) and not lv.fast_on(None)


def test_speed_says_slow_without_a_card_and_believes_the_setup_test(tmp_path, monkeypatch):
    monkeypatch.setenv("FREEFALL_MODELS_DIR", str(tmp_path))
    big = [lv.GpuDevice(lv.VK_DISCRETE, "RTX 3060\x00\u2122", 12 * 2**30)]
    assert lv.speed("qwen3-vl-2b", devices=lambda: big) == (True, "RTX 3060")
    assert lv.speed("qwen3-vl-2b", devices=lambda: []) == (False, "")
    lv.model_dir("qwen3-vl-2b").mkdir(parents=True)
    (lv.model_dir("qwen3-vl-2b") / "device.txt").write_text("cpu", encoding="ascii")
    assert lv.speed("qwen3-vl-2b", devices=lambda: big) == (False, "RTX 3060")


def test_the_vulkan_probe_reads_this_pc_without_failing():
    devices = lv._vulkan_devices()
    assert isinstance(devices, list)
    assert all(d.kind in range(5) and isinstance(d.name, str) and d.vram >= 0 for d in devices)


def test_without_a_card_the_setup_test_runs_on_the_cpu_only(tmp_path, monkeypatch):
    monkeypatch.setenv("FREEFALL_MODELS_DIR", str(tmp_path / "models"))
    lv.model_dir("qwen3-vl-2b").mkdir(parents=True)
    asked = []
    real = lv.Server

    def server(spec, gpu=True):
        asked.append(gpu)
        log = tmp_path / "requests.jsonl"
        return real(spec, command=[PYTHON, str(FAKE), "--plan", "done\\n", "--point", "[640, 703]", "--log", str(log)], cwd=tmp_path)

    monkeypatch.setattr(lv, "Server", server)
    monkeypatch.setattr(lv, "_vulkan_devices", lambda: [])
    ms, device = lv.check("qwen3-vl-2b")
    assert (asked, device) == ([False], "cpu")
    assert lv.speed("qwen3-vl-2b", devices=lambda: [])[0] is False


def test_the_speech_model_follows_the_language():
    assert cli.speech_for("ru") == "gigaam:v4"
    assert cli.speech_for("ru-RU") == "gigaam:v4"
    assert cli.speech_for("de") == "parakeet:v3"
    assert cli.speech_for("ja") == "whisper:small"


def test_offline_plan_names_both_models_and_the_bytes_to_fetch(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("FREEFALL_MODELS_DIR", str(tmp_path))
    assert cli.main(["offline", "plan", "--language", "ru"]) == 0
    out = capsys.readouterr().out.splitlines()
    assert out[:2] == ["vision qwen3-vl-2b", "speech gigaam:v4"]
    need, total = map(int, out[2].split()[1:])
    assert need == total == 30696248 + 1107409952 + 819394848 + 249421104
    assert out[3] in ("device slow", "device fast") or out[3].startswith(("device slow ", "device fast "))
    assert "ready" not in out
    monkeypatch.setattr(lv, "_vulkan_devices", lambda: [])
    cli.main(["offline", "plan", "--language", "ru"])
    assert "device slow" in capsys.readouterr().out.splitlines()


# --- with the network off ----------------------------------------------------


@pytest.fixture
def no_network(monkeypatch):
    """Every connection and name lookup off this computer fails, as with the
    cable pulled. Loopback (127.0.0.1, ::1, localhost) still works."""
    import ipaddress

    real_connect, real_connect_ex, real_getaddrinfo = socket.socket.connect, socket.socket.connect_ex, socket.getaddrinfo
    tried: list = []

    def local(addr) -> bool:
        host = addr[0] if isinstance(addr, tuple) else addr
        try:
            return ipaddress.ip_address(host).is_loopback
        except ValueError:
            return host == "localhost"

    def connect(self, addr):
        if not local(addr):
            tried.append(addr)
            raise OSError(10051, "network is unreachable (test)")
        return real_connect(self, addr)

    def connect_ex(self, addr):
        if not local(addr):
            tried.append(addr)
            return 10051
        return real_connect_ex(self, addr)

    def getaddrinfo(host, *a, **k):
        if host is not None and not local((host,)):
            tried.append(host)
            raise socket.gaierror(11001, "no network (test)")
        return real_getaddrinfo(host, *a, **k)

    monkeypatch.setattr(socket.socket, "connect", connect)
    monkeypatch.setattr(socket.socket, "connect_ex", connect_ex)
    monkeypatch.setattr(socket, "getaddrinfo", getaddrinfo)
    return tried


def test_the_network_block_really_blocks(no_network):
    with pytest.raises(OSError):
        socket.create_connection(("1.1.1.1", 443), timeout=2)
    with pytest.raises(httpx.ConnectError):
        httpx.get("https://huggingface.co", trust_env=False)
    assert no_network


def _brain(provider, jpeg: bytes, monkeypatch):
    from brain_host import as_brain_host

    as_brain_host(monkeypatch, "windows")
    from freefall.act.executor import Executor
    from freefall.act.quartz import DryRunBackend
    from freefall.brain import Brain, BrainConfig
    from freefall.capture.ring import FrameRing
    from freefall.clock import SessionClock
    from freefall.decide import get_decider
    from freefall.safety.gate import SafetyGate
    from freefall.safety.killswitch import KillSwitch
    from freefall.types import DisplayGeometry

    clock, ring, backend, ks = SessionClock(), FrameRing(), DryRunBackend(), KillSwitch()
    ring.push(Frame(jpeg, 1280, 720, clock.now(), display=DisplayGeometry(1, 0, 0, 1280, 720, 1.0)))
    decider = get_decider("local", Config(decider="local"))
    brain = Brain(
        provider=provider,
        decider=decider,
        ring=ring,
        executor=Executor(backend, clock, ks),
        gate=SafetyGate(decider, platform="windows"),
        clock=clock,
        killswitch=ks,
        config=BrainConfig(max_turns=2, verify_done=False, platform="windows"),
        printer=lambda msg: None,
    )
    return brain, backend


def test_a_task_runs_to_the_click_with_every_host_but_this_pc_unreachable(tmp_path, no_network, monkeypatch):
    """Planner, pointing and the safety check, with the network off: the
    click lands where the model pointed and nothing tried to leave."""
    jpeg, _ = lv.sample_screen()
    srv = fake_server(tmp_path, plan='click "Save button"\\ndone "saved"\\n', point="[640, 703]")
    srv.start(timeout=30)
    try:
        brain, backend = _brain(lvp.LocalVisionProvider("qwen3-vl-2b", server=srv), jpeg, monkeypatch)
        result = asyncio.run(brain.run("Click the Save button"))
    finally:
        srv.stop()
    downs = [e for e in backend.posted if e.kind == "mouse_down"]
    assert result.status == "done"
    assert [(round(e.x), round(e.y)) for e in downs] == [(820, 506)]  # 640,703 of 1000 on 1280x720 (the grid cell centre)
    assert no_network == []
    assert egress.stt_is_local("gigaam:v4", Config()) and egress.stt_is_local("parakeet:v3", Config())


REAL = Path(__import__("os").environ.get("FREEFALL_TEST_LOCAL_MODELS", "") or "-")


@pytest.mark.skipif(not (REAL / lv.RUNNER.folder).is_dir(), reason="set FREEFALL_TEST_LOCAL_MODELS to a folder with the real model")
def test_the_real_model_clicks_save_with_the_network_off(monkeypatch, no_network):
    """With llama-server and Qwen3-VL 2B themselves: the setup test, then a
    whole task through Heffy's planner prompt, offline."""
    monkeypatch.setenv("FREEFALL_MODELS_DIR", str(REAL))
    lv.stop()
    ms, device = lv.check()
    jpeg, (x0, y0, x1, y1) = lv.sample_screen()
    try:
        brain, backend = _brain(lvp.LocalVisionProvider("qwen3-vl-2b"), jpeg, monkeypatch)
        asyncio.run(brain.run("Click the Save button"))
    finally:
        lv.stop()
    downs = [e for e in backend.posted if e.kind == "mouse_down"]
    assert downs and x0 <= downs[0].x <= x1 and y0 <= downs[0].y <= y1, (downs, brain.confirmed)
    assert no_network == []
    print(f"setup test {ms:.0f} ms on the {device}")


@pytest.mark.parametrize(
    "line, out",
    [
        ('click "Save button" [left] [x1]', "click {xy}"),
        ('click "Save button" right', "click {xy} right"),
        ('click "Save button" x2', "click {xy} x2"),
        ('click 717 56 "Settings gear icon"', "click {xy}"),
        ('click "Mute" [right] 1000 380', "click {xy}"),  # a copied template is never a right click
        ('double "Budget.xlsx"', "double {xy}"),
    ],
)
def test_named_lines_keep_only_real_click_options(line, out):
    assert lvp._target(line, guide=False)[1] == out


@pytest.mark.parametrize(
    "line, out",
    [
        ("click 798 430 [right] 1000 380", "click 798 430"),
        ("click 500 185 [left] 486 635", "click 500 185"),
        ("click 875 355 toggle switch", "click 875 355"),
        ("click 10 20 right x2", "click 10 20 right x2"),
        ("move 5 6 [x1]", "move 5 6"),
        ("scroll 500 500 0 300", "scroll 500 500 0 300"),
        ('type "hello"', 'type "hello"'),
    ],
)
def test_numbered_lines_lose_the_copied_template_words(line, out):
    from freefall.commands import Command, parse_line

    assert lvp.tidy(line, guide=False) == out
    assert isinstance(parse_line(out, width=1280, height=720), Command)
