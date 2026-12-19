"""026-B5: in Drive the model acts through the acting tools, a question back
keeps the person in the same task, and a plain answer is the answer card.

Every network peer here is a fake HTTP server on 127.0.0.1 returning recorded
provider-format responses (tests/fixtures/providers). No real key is used and
any other connection fails the test.
"""

from __future__ import annotations

import asyncio
import json
import socket
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest

from brain_host import as_brain_host
from test_server import ack, client, frame, send, until

from heffy.act.executor import Executor
from heffy.act.quartz import DryRunBackend
from heffy.brain import Brain, BrainConfig
from heffy.capture.ring import FrameRing
from heffy.clock import SessionClock
from heffy.config import Config
from heffy.decide.acting_tools import acting_tools, looks_like_question
from heffy.decide.fake import FakeDecider
from heffy.providers import get_provider
from heffy.providers._tools import tool_call_line
from heffy.safety.gate import SafetyGate
from heffy.safety.killswitch import KillSwitch
from heffy.types import DisplayGeometry, Frame

FIXTURES = Path(__file__).parent / "fixtures" / "providers"
DISPLAY = DisplayGeometry(1, 0, 0, 1280, 831, 1.0)
QUESTION = "Слушаю. Что сделать?"
ANSWER = "The capital of France is Paris."
FOLLOW_UP = "напиши hello в блокноте"
ORIGINAL = "сделай запись в блокноте"


def fixture(name: str) -> bytes:
    return (FIXTURES / name).read_text(encoding="utf-8").encode("utf-8")


def _loopback(address) -> bool:
    host = address[0] if isinstance(address, tuple) else address
    return host in ("127.0.0.1", "::1", "localhost")


@pytest.fixture
def offline(monkeypatch):
    """Block every connection and name lookup that is not loopback."""
    real_connect, real_gai = socket.socket.connect, socket.getaddrinfo
    blocked: list = []

    def connect(self, address):
        if not _loopback(address):
            blocked.append(address)
            raise OSError(f"network blocked in test: {address}")
        return real_connect(self, address)

    def getaddrinfo(host, *a, **kw):
        h = host.decode() if isinstance(host, bytes) else host
        if h is not None and not _loopback((h,)):
            blocked.append(h)
            raise socket.gaierror(f"name lookup blocked in test: {h}")
        return real_gai(host, *a, **kw)

    monkeypatch.setattr(socket.socket, "connect", connect)
    monkeypatch.setattr(socket, "getaddrinfo", getaddrinfo)
    return blocked


class FakeProviderServer:
    """Loopback HTTP server that answers each POST with the next recorded SSE
    response and records every request body."""

    def __init__(self):
        self.requests: list[dict] = []
        self.replies: list[bytes] = []
        outer = self

        class Handler(BaseHTTPRequestHandler):
            def do_POST(self):
                n = int(self.headers.get("content-length") or 0)
                raw = self.rfile.read(n) if n else b""
                body = json.loads(raw) if raw else None
                outer.requests.append({"path": self.path, "headers": dict(self.headers), "body": body})
                data = outer.replies.pop(0) if len(outer.replies) > 1 else outer.replies[0]
                self.send_response(200)
                self.send_header("content-type", "text/event-stream")
                self.send_header("content-length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, *a):
                pass

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.httpd.server_address[1]}"
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def close(self):
        self.httpd.shutdown()
        self.httpd.server_close()


@pytest.fixture
def server():
    s = FakeProviderServer()
    yield s
    s.close()


PROVIDERS = {
    "anthropic": {
        "spec": "anthropic:claude-haiku-5-5",
        "env": {"ANTHROPIC_API_KEY": "test-anthropic-key-not-real"},
        "base_env": "HEFFY_ANTHROPIC_BASE_URL",
        "prefix": "",
        "tool_names": ("click", "type", "done", "ask_user", "act"),
    },
    "openai": {
        "spec": "openai:gpt-6-luna",
        "env": {"OPENAI_API_KEY": "test-openai-key-not-real"},
        "base_env": "HEFFY_OPENAI_BASE_URL",
        "prefix": "/v1",
        "tool_names": ("click", "type", "done", "ask_user", "act"),
    },
    "gemini": {
        "spec": "gemini:gemini-3.1-flash-lite",
        "env": {"GEMINI_API_KEY": "test-gemini-key-not-real"},
        "base_env": "HEFFY_GEMINI_BASE_URL",
        "prefix": "/v1beta",
        "tool_names": ("click", "type", "done", "ask_user", "act"),
    },
}


def configure(monkeypatch, server, name: str) -> None:
    p = PROVIDERS[name]
    for k, v in p["env"].items():
        monkeypatch.setenv(k, v)
    monkeypatch.setenv(p["base_env"], server.url + p["prefix"])


def make_brain(monkeypatch, server, name: str):
    configure(monkeypatch, server, name)
    as_brain_host(monkeypatch, "windows")
    clock = SessionClock()
    ring = FrameRing()
    ring.push(Frame(b"\xff\xd8jpeg", 1280, 831, clock.now(), display=DISPLAY))
    backend = DryRunBackend()
    ks = KillSwitch()
    decider = FakeDecider({"risk": 0, "step_done": 0.9})
    provider = get_provider(PROVIDERS[name]["spec"], Config())
    brain = Brain(
        provider=provider,
        decider=decider,
        ring=ring,
        executor=Executor(backend, clock, ks),
        gate=SafetyGate(decider, platform="windows"),
        clock=clock,
        killswitch=ks,
        config=BrainConfig(
            dry_run=False,
            max_turns=4,
            platform="windows",
            app_response_timeout_s=0.02,
            early_done_threshold=None,
        ),
        printer=lambda _msg: None,
    )
    run = brain.executor.execute

    async def execute(cmd, fr):
        res = await run(cmd, fr)
        if cmd.verb not in ("say", "done", "note", "task", "wait"):
            brain.ring.push(
                Frame(
                    b"\xff\xd8moved" + bytes([brain.ring.seq % 250]), 1280, 831, brain.ring.newest().t, display=DISPLAY
                )
            )
        return res

    brain.executor.execute = execute
    return brain, backend


def body_text(request: dict) -> str:
    return json.dumps(request["body"], ensure_ascii=False)


def tool_names(request: dict, name: str) -> list[str]:
    body = request["body"]
    if name == "anthropic":
        return [t["name"] for t in body.get("tools") or []]
    if name == "openai":
        return [t["name"] for t in body.get("tools") or []]
    decls = []
    for group in body.get("tools") or []:
        decls.extend(d.get("name") for d in group.get("functionDeclarations") or [])
    return decls


# ------------------------------------------------------------------ unit checks
def test_acting_tools_cover_click_type_done_and_ask_user():
    names = {t.name for t in acting_tools()}
    assert {"click", "type", "press", "open", "done", "ask_user", "act"} <= names
    assert looks_like_question("Слушаю. Что сделать?") and looks_like_question("Which one?")
    assert not looks_like_question("The capital of France is Paris.")
    assert tool_call_line("ask_user", '{"question": "Which file?"}') == 'say "Which file?"'
    assert tool_call_line("ask_user", {"question": "Which file"}, []) == 'say "Which file?"'
    assert tool_call_line("press", '{"keys": "ctrl+l"}') == "press ctrl+l"
    assert tool_call_line("act", '{"lines": ["click 1 2", "wait 50"]}') == "click 1 2\nwait 50"


# ---------------------------------------------------- tool_use acts, no answer
@pytest.mark.parametrize("name", ["anthropic", "openai", "gemini"])
def test_tool_use_dispatches_actions_and_no_answer_text(offline, server, monkeypatch, name):
    server.replies = [fixture(f"{name}_tool_use.sse")]
    brain, backend = make_brain(monkeypatch, server, name)
    result = asyncio.run(brain.run("open Notepad and type hello"))
    assert result.status == "done", result.error
    assert result.summary == "Clicked and typed hello"
    assert brain.said == [], "an acting reply is not an answer card"
    assert "".join(e.text or "" for e in backend.posted if e.kind == "unicode") == "hello"
    assert sum(e.kind == "mouse_down" for e in backend.posted) == 1
    commands = [t.command for t in result.timings]
    click_line = "click 76 33 left" if name == "gemini" else "click 60 40"
    assert commands == [click_line, 'type "hello"', 'done "Clicked and typed hello"']
    # The request carried the acting tools and the acting-first instruction.
    (request,) = server.requests
    assert set(PROVIDERS[name]["tool_names"]) <= set(tool_names(request, name))
    assert "Acting tools" in body_text(request) and "Do the task with the tools now" in body_text(request)
    if name == "anthropic":
        assert request["body"]["tool_choice"] == {"type": "auto"}
    if name == "gemini":
        assert request["body"]["toolConfig"] == {"functionCallingConfig": {"mode": "AUTO"}}
    assert offline == []


# ------------------------------------------ question back keeps listening, no answer
@pytest.mark.parametrize("name", ["anthropic", "openai", "gemini"])
def test_question_back_is_spoken_as_a_question_not_an_answer(offline, server, monkeypatch, name):
    server.replies = [fixture(f"{name}_question.sse")]
    brain, backend = make_brain(monkeypatch, server, name)
    result = asyncio.run(brain.run("open Notepad and write hello"))
    assert result.status == "asked", result.error
    assert result.summary == QUESTION
    assert result.turns == 1
    assert backend.posted == [], "a question back is not an action"
    assert brain.said == [QUESTION]
    assert [t.command for t in result.timings] == [f'say "{QUESTION}"']
    # The tools went with this request too (the model chose plain text).
    (request,) = server.requests
    assert set(PROVIDERS[name]["tool_names"]) <= set(tool_names(request, name))
    assert offline == []


# ------------------------------------------------- answer to a question is an answer
@pytest.mark.parametrize("name", ["anthropic", "openai", "gemini"])
def test_factual_answer_to_a_question_is_shown_as_the_answer(offline, server, monkeypatch, name):
    server.replies = [fixture(f"{name}_answer.sse")]
    brain, backend = make_brain(monkeypatch, server, name)
    result = asyncio.run(brain.run("what is the capital of France"))
    assert result.status == "done", result.error
    assert result.summary == ANSWER
    assert brain.said == [ANSWER]
    assert backend.posted == []
    assert [t.command for t in result.timings] == [f'say "{ANSWER}"']
    assert offline == []


def test_ask_user_tool_becomes_a_question_line_with_a_question_mark(offline, server, monkeypatch):
    server.replies = [
        (
            "event: content_block_start\n"
            'data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_ask",'
            '"name":"ask_user","input":{"question":"Which file should I open"}}}\n\n'
            "event: content_block_stop\n"
            'data: {"type":"content_block_stop","index":0}\n\n'
            "event: message_stop\n"
            'data: {"type":"message_stop"}\n\n'
        ).encode()
    ]
    brain, backend = make_brain(monkeypatch, server, "anthropic")
    result = asyncio.run(brain.run("continue"))
    assert result.status == "asked" and result.summary == "Which file should I open?"
    assert brain.said == ["Which file should I open?"]
    assert backend.posted == []
    assert looks_like_question(result.summary)


# ---------------------------------------- follow-up answer continues the same task
def test_follow_up_answer_continues_the_same_task_in_the_session(offline, server, monkeypatch):
    configure(monkeypatch, server, "anthropic")
    as_brain_host(monkeypatch, "windows")
    server.replies = [fixture("anthropic_question.sse"), fixture("anthropic_tool_use.sse")]

    async def run():
        async with client("drive", platform="windows", drive_consent=True) as (ws, s):
            s.cfg.provider = "anthropic:claude-haiku-5-5"
            s.cfg.app_response_timeout_s = 0.02
            await send(ws, "input.text.append", text=ORIGINAL)
            said = await until(ws, "say")
            assert said["text"] == QUESTION
            say_cmd = (await until(ws, "computer.commands"))["cmds"][0]
            assert say_cmd["line"] == f'say "{QUESTION}"'
            await ack(ws, say_cmd)
            # A question back does not fail and does not act.
            await until(ws, "task.updated", state="done")
            # The person answers; the next task is the same conversation.
            await send(ws, "input.text.append", text=FOLLOW_UP)
            seq = 18
            for _ in range(3):
                c = (await until(ws, "computer.commands"))["cmds"][0]
                await ack(ws, c)
                await ws.send(frame(seq, "red" if seq % 2 else "blue"))
                await send(ws, "media.frame.meta", seq=seq, display=7)
                seq += 1
            await until(ws, "task.updated", state="done", title=FOLLOW_UP)

    asyncio.run(run())
    assert len(server.requests) == 2
    second = server.requests[1]
    context = body_text(second)
    assert "continues the same task" in context
    assert ORIGINAL in context and QUESTION in context and FOLLOW_UP in context
    assert offline == []
