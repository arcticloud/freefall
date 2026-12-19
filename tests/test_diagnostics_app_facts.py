"""The desktop app's facts in the diagnostics bundle (026-L6): the app adds
its version, the Windows build, the architecture and the install mode
through one environment entry, and the CLI redacts them like every setting.

The Rust side of this is `clients/windows-app/src/diag_export.rs`; its own
tests run the same fake keys through the finished zip.
"""

from __future__ import annotations

import json

import pytest

from heffy import cli

from test_diagnostics_export import FAKE_OPENAI, block_network, zip_text

# `fake_home` is a pytest fixture this module's tests use; importing it
# puts it where the collector looks it up.
from test_diagnostics_export import fake_home  # noqa: F401

APP_FACTS = {
    "app": {
        "version": "0.2.6",
        "windows_build": "10.0.26100.4652",
        "arch": "x86_64",
        "install_mode": "installed",
        "update": {"message": "Heffy is up to date.", "last_check": 1766000000.0, "phase": "idle", "version": ""},
    }
}


@pytest.fixture
def app_facts_env(monkeypatch):
    monkeypatch.setenv("HEFFY_APP_FACTS", json.dumps(APP_FACTS))


def test_the_apps_facts_reach_facts_json(fake_home, monkeypatch, app_facts_env, capsys):  # noqa: F811
    local, tmp = fake_home
    block_network(monkeypatch)
    (local / "logs" / "app.log").write_text("app started\n", encoding="utf-8")
    out = tmp / "with-app.zip"

    assert cli.main(["diagnostics", "export", "--out", str(out)]) == 0

    facts = json.loads(zip_text(out)["facts.json"])
    app = facts["app"]
    assert app["version"] == "0.2.6"
    assert app["windows_build"] == "10.0.26100.4652"
    assert app["arch"] == "x86_64"
    assert app["install_mode"] == "installed"
    assert app["update"]["message"] == "Heffy is up to date."


def test_a_fake_key_in_the_apps_facts_is_masked(fake_home, monkeypatch, capsys):  # noqa: F811
    local, tmp = fake_home
    block_network(monkeypatch)
    facts = json.loads(json.dumps(APP_FACTS))
    facts["app"]["note"] = f"debug key {FAKE_OPENAI}"
    facts["app"]["token"] = FAKE_OPENAI
    monkeypatch.setenv("HEFFY_APP_FACTS", json.dumps(facts))
    out = tmp / "redacted-app.zip"

    assert cli.main(["diagnostics", "export", "--out", str(out)]) == 0

    text = "\n".join(zip_text(out).values())
    assert FAKE_OPENAI not in text
    assert "debug key" in text and "[redacted]" in text
    assert json.loads(zip_text(out)["facts.json"])["app"]["token"] == "[redacted]"


def test_broken_or_oversized_app_facts_are_dropped_not_fatal(fake_home, monkeypatch, capsys):  # noqa: F811
    local, tmp = fake_home
    block_network(monkeypatch)
    (local / "logs" / "app.log").write_text("app started\n", encoding="utf-8")
    for raw in ["{not json", "a plain string", json.dumps(APP_FACTS)[:-1], "x" * 9000, "[]"]:
        monkeypatch.setenv("HEFFY_APP_FACTS", raw)
        out = tmp / "plain.zip"
        assert cli.main(["diagnostics", "export", "--out", str(out)]) == 0
        facts = json.loads(zip_text(out)["facts.json"])
        assert "app" not in facts, raw[:20]
        out.unlink()
    # Nothing set at all: the brain's facts only, as before 026-L6.
    monkeypatch.delenv("HEFFY_APP_FACTS", raising=False)
    out = tmp / "no-app.zip"
    assert cli.main(["diagnostics", "export", "--out", str(out)]) == 0
    assert "app" not in json.loads(zip_text(out)["facts.json"])
