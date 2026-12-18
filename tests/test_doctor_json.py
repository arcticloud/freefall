"""`doctor --json`: the schema skills/heffy/SKILL.md documents, built from
the running brain's read-only health answer. No network, no real brain."""

from __future__ import annotations

import json

import pytest

from freefall import __version__, cli, doctor_report
from freefall.config import Config

CHECKS = ["brain", "app", "model", "speech", "permissions", "safety"]
FIELDS = {"ok", "required", "status", "detail", "fix"}


def health(**over):
    value = {
        "version": __version__,
        "provider": "openrouter:google/gemini-3.1-flash-lite",
        "provider_key": "present",
        "speech": {"stt": "parakeet:v3", "where": "device", "ready": True, "problem": None},
        "mode": "background",
        "modes": ["background", "dry-run", "guide"],
        "confirmations": True,
        "drive_consent": False,
    }
    value.update(over)
    return {"value": value}


def build(answer, **kw):
    kw.setdefault("port_open", lambda _p: False)
    kw.setdefault("microphone", lambda: "allowed")
    kw.setdefault("elevated", lambda: False)
    kw.setdefault("local_up", lambda _cfg: set())
    kw.setdefault("plan", lambda _cfg: False)
    return doctor_report.report(Config(), 8765, ask=lambda _port: answer, **kw)


def test_the_schema_is_stable():
    r = build(health())
    assert set(r) == {"schema", "name", "version", "ok", "checks", "fixes"}
    assert r["schema"] == 1 and r["name"] == "heffy" and r["version"] == __version__
    assert list(r["checks"]) == CHECKS
    for name, c in r["checks"].items():
        assert set(c) == FIELDS, name
        assert isinstance(c["ok"], bool) and isinstance(c["required"], bool)
        assert c["status"].replace("_", "").isalpha() and c["detail"].endswith(".")
    assert [n for n, c in r["checks"].items() if c["required"]] == ["brain", "app", "model"]
    json.dumps(r)  # plain JSON


def test_a_ready_app_is_ok_with_nothing_to_fix():
    r = build(health())
    assert r["ok"] is True and r["fixes"] == []
    assert {n: c["status"] for n, c in r["checks"].items()} == {
        "brain": "running",
        "app": "connected",
        "model": "ready",
        "speech": "ready",
        "permissions": "ok",
        "safety": "confirmations_on",
    }
    assert "never leaves" in r["checks"]["speech"]["detail"]


def test_no_brain_says_start_the_app_once():
    r = build(None)
    assert r["ok"] is False
    assert r["checks"]["brain"]["status"] == "not_running"
    assert r["checks"]["app"]["status"] == "not_connected"
    assert r["checks"]["model"]["status"] == "unknown"
    assert r["fixes"] == [doctor_report.START_APP]  # one fix, not one per check


def test_another_program_on_the_port_is_named():
    r = build(None, port_open=lambda _p: True)
    assert r["checks"]["brain"]["status"] == "not_heffy"
    assert "port 8765" in r["checks"]["brain"]["fix"]


@pytest.mark.parametrize(
    "answer, brain, app",
    [
        ({"error": "unauthorized"}, "stale", "not_connected"),
        ({"offline": True}, "running", "not_connected"),
        ({"error": "connect only one app for MCP control"}, "running", "several"),
        ({"error": "unknown operation"}, "running", "connected"),  # an older brain
    ],
)
def test_what_the_brain_answers(answer, brain, app):
    r = build(answer)
    assert r["checks"]["brain"]["status"] == brain
    assert r["checks"]["app"]["status"] == app
    assert r["ok"] is False


def test_a_missing_key_points_to_the_api_keys_page():
    r = build(health(provider_key="missing"))
    model = r["checks"]["model"]
    assert model["status"] == "key_missing" and not model["ok"]
    assert "Settings > API keys" in model["fix"]
    assert r["ok"] is False


def test_a_local_model_needs_its_server():
    r = build(health(provider="ollama:qwen3-vl", provider_key="not_needed"))
    assert r["checks"]["model"]["status"] == "server_down"
    up = build(health(provider="ollama:qwen3-vl", provider_key="not_needed"), local_up=lambda _c: {"ollama"})
    assert up["checks"]["model"]["status"] == "ready"


def test_the_chatgpt_plan_needs_a_signed_in_codex():
    r = build(health(provider="chatgpt:gpt-6.2-sol", provider_key="not_needed"))
    assert r["checks"]["model"]["status"] == "not_signed_in"
    ok = build(health(provider="chatgpt:gpt-6.2-sol", provider_key="not_needed"), plan=lambda _c: True)
    assert ok["checks"]["model"]["ok"]


def test_speech_is_optional():
    off = build(health(speech={"stt": "off", "where": "off", "ready": False, "problem": None}))
    assert off["checks"]["speech"]["status"] == "off" and off["ok"] is True
    assert "Settings > Voice" in off["checks"]["speech"]["fix"]
    missing = {"stt": "parakeet:v3", "where": "device", "ready": False, "problem": "Download it in Settings > Voice."}
    r = build(health(speech=missing))
    assert r["checks"]["speech"]["status"] == "not_ready" and r["checks"]["speech"]["fix"] == missing["problem"]
    assert r["ok"] is True


def test_a_blocked_microphone_and_confirmations_off(monkeypatch):
    monkeypatch.setattr(doctor_report.sys, "platform", "win32")
    r = build(health(confirmations=False), microphone=lambda: "blocked")
    assert r["checks"]["permissions"]["status"] == "microphone_blocked"
    assert "Privacy & security > Microphone" in r["checks"]["permissions"]["fix"]
    assert "administrator" in r["checks"]["permissions"]["detail"]
    assert r["checks"]["safety"]["status"] == "confirmations_off" and r["checks"]["safety"]["ok"]
    assert r["ok"] is True


def test_cli_prints_json_and_exits_1_when_not_ready(monkeypatch, capsys):
    monkeypatch.setattr(doctor_report, "ask_brain", lambda _port: None)
    monkeypatch.setattr(doctor_report, "_port_open", lambda _port: False)
    monkeypatch.setattr(doctor_report, "_windows_microphone", lambda: "allowed")
    monkeypatch.setattr(doctor_report, "_perm_checks", lambda: [], raising=False)
    monkeypatch.setattr(cli, "_perm_checks", lambda: [])
    assert cli.main(["doctor", "--json", "--port", "8799"]) == 1
    out = json.loads(capsys.readouterr().out)
    assert out["checks"]["brain"]["detail"] == "No brain is running on 127.0.0.1:8799."
    monkeypatch.setattr(doctor_report, "ask_brain", lambda _port: health())
    assert cli.main(["doctor", "--json"]) == 0
    assert json.loads(capsys.readouterr().out)["ok"] is True
    assert cli.main(["doctor", "--json", "--port", "70000"]) == 2
