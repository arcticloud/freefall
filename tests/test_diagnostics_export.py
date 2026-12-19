"""Diagnostics export: offline zip with redacted settings, doctor and logs."""

from __future__ import annotations

import json
import os
import socket
import time
import zipfile
from pathlib import Path

import pytest

from heffy import __version__, cli, diagnostics_export
from heffy.config import Config
from heffy.diagnostics_export import export_bundle

FAKE_OPENAI = "s" + "k-" + "Ab1Cd2Ef3Gh4Ij5Kl6Mn7"
FAKE_ANTHROPIC = "s" + "k-" + "ant-api03-" + "Zx9Yw8Vu7Ts6Rq5Po4Nm3"
FAKE_GOOGLE = "AIza" + "Sy0123456789abcdefghijklmnopqrstu"
FAKE_BEARER = "tok" + "en1234567890abcdefABCDEF"
FAKE_PASSWORD = "S3cr3tPassw0rd"
FAKE_CARD = "4111111111111111"
FAKE_CARD_GROUPED = "4111 1111 1111 1111"


@pytest.fixture
def fake_home(tmp_path, monkeypatch):
    home = tmp_path / "home"
    local = tmp_path / "local"
    (local / "Heffy" / "logs").mkdir(parents=True)
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("USERPROFILE", str(home))
    monkeypatch.setenv("LOCALAPPDATA", str(local))
    monkeypatch.setenv("XDG_DATA_HOME", str(tmp_path / "xdg"))
    monkeypatch.setenv("HEFFY_DATA_DIR", str(home / ".heffy"))
    for name in list(os.environ):
        if name.startswith("HEFFY_") and name != "HEFFY_DATA_DIR":
            monkeypatch.delenv(name, raising=False)
    return local / "Heffy", tmp_path


def block_network(monkeypatch):
    def refuse(*args, **kwargs):
        raise OSError("network blocked in test")

    monkeypatch.setattr(socket, "socket", refuse)
    monkeypatch.setattr(socket, "create_connection", refuse)


def zip_text(path: Path) -> dict[str, str]:
    with zipfile.ZipFile(path) as z:
        return {name: z.read(name).decode("utf-8", errors="replace") for name in z.namelist()}


def test_export_bundle_writes_facts_settings_doctor_and_logs(fake_home, monkeypatch):
    local, tmp = fake_home
    block_network(monkeypatch)
    (local / "logs" / "app.log").write_text("app started\nhello world\n", encoding="utf-8")
    (local / "logs" / "brain.log").write_text("brain listening\n", encoding="utf-8")
    (local / "updates").mkdir()
    (local / "updates" / "update.log").write_text("update checked\n", encoding="utf-8")
    cfg = Config(provider="fake:demo", decider="local", stt="off", data_dir=str(tmp / "home" / ".heffy"))

    out = export_bundle(tmp / "bundle.zip", {"app_build": "test-build", "install_mode": "installer"}, cfg=cfg)

    assert out == tmp / "bundle.zip" and out.is_file()
    files = zip_text(out)
    assert {"facts.json", "settings-redacted.json", "doctor.txt"} <= set(files)
    assert {"logs/app.txt", "logs/brain.txt", "logs/update.txt"} <= set(files)
    facts = json.loads(files["facts.json"])
    assert facts["app_version"] == __version__
    assert facts["os"] and facts["arch"] and facts["install_mode"] == "installer"
    assert facts["app_build"] == "test-build"
    settings = json.loads(files["settings-redacted.json"])
    assert settings["provider"] == "fake:demo" and settings["stt"] == "off"
    assert "schema" in json.loads(files["doctor.txt"])
    assert "hello world" in files["logs/app.txt"]
    assert "brain listening" in files["logs/brain.txt"]
    assert "update checked" in files["logs/update.txt"]


def test_no_fake_secret_of_any_provider_format_appears_in_the_zip(fake_home, monkeypatch):
    local, tmp = fake_home
    block_network(monkeypatch)
    monkeypatch.setenv("OPENAI_API_KEY", FAKE_OPENAI)
    monkeypatch.setenv("ANTHROPIC_API_KEY", FAKE_ANTHROPIC)
    monkeypatch.setenv("GEMINI_API_KEY", FAKE_GOOGLE)
    log_text = "\n".join(
        [
            "app started",
            f"openai key {FAKE_OPENAI}",
            f"anthropic key {FAKE_ANTHROPIC}",
            f"google key {FAKE_GOOGLE}",
            f"Authorization: Bearer {FAKE_BEARER}",
            f"login password{chr(61)}{FAKE_PASSWORD}",
            f"paid with card {FAKE_CARD}",
            f"grouped card {FAKE_CARD_GROUPED}",
            "",
        ]
    )
    (local / "logs" / "app.log").write_text(log_text, encoding="utf-8")
    (local / "logs" / "brain.log").write_text(log_text, encoding="utf-8")
    (local / "updates").mkdir()
    (local / "updates" / "update.log").write_text(log_text, encoding="utf-8")
    (local / "update-result.json").write_text(
        json.dumps({"status": "ok", "note": f"Bearer {FAKE_BEARER}", "password": FAKE_PASSWORD}),
        encoding="utf-8",
    )
    cfg = Config(
        provider="fake:demo",
        decider="local",
        stt="off",
        proxy=f"http://user:{FAKE_PASSWORD}@127.0.0.1:3128",
        base_urls={"openai": f"https://api.example/v1?key={FAKE_OPENAI}"},
        data_dir=str(tmp / "home" / ".heffy"),
    )

    out = export_bundle(tmp / "secrets.zip", {"note": f"Bearer {FAKE_BEARER}"}, cfg=cfg)

    files = zip_text(out)
    secrets = [
        FAKE_OPENAI,
        FAKE_ANTHROPIC,
        FAKE_GOOGLE,
        FAKE_BEARER,
        FAKE_PASSWORD,
        FAKE_CARD,
        FAKE_CARD_GROUPED,
        FAKE_CARD_GROUPED.replace(" ", "-"),
    ]
    for name, content in files.items():
        for secret in secrets:
            assert secret not in content, f"{secret} leaked into {name}"
    assert "[redacted]" in files["logs/app.txt"]
    assert "app started" in files["logs/app.txt"]
    json.loads(files["settings-redacted.json"])
    json.loads(files["facts.json"])


def test_settings_mask_secret_fields_even_without_a_known_shape():
    redacted = diagnostics_export.redact_settings(
        {
            "provider": "fake:demo",
            "api_key": "plain-value-without-a-known-shape",
            "token": "opaque-token",
            "password": "hunter",
            "card_number": "1234",
            "paid": int(FAKE_CARD),
            "nested": {"refresh_token": "abc", "max_tokens": 600},
            FAKE_OPENAI: "value under a secret-shaped key",
        }
    )
    assert redacted["provider"] == "fake:demo"
    assert redacted["api_key"] == "[redacted]"
    assert redacted["token"] == "[redacted]"
    assert redacted["password"] == "[redacted]"
    assert redacted["card_number"] == "[redacted]"
    assert redacted["paid"] == "[redacted]"
    assert redacted["nested"]["refresh_token"] == "[redacted]"
    assert redacted["nested"]["max_tokens"] == 600
    assert "[redacted]" in redacted
    assert FAKE_OPENAI not in json.dumps(redacted)


def test_missing_logs_folder_and_missing_update_result_still_work(tmp_path, monkeypatch):
    block_network(monkeypatch)
    monkeypatch.setenv("LOCALAPPDATA", str(tmp_path / "local"))
    monkeypatch.setenv("HEFFY_DATA_DIR", str(tmp_path / "home" / ".heffy"))
    cfg = Config(provider="fake:demo", decider="local", stt="off", data_dir=str(tmp_path / "home" / ".heffy"))

    out = export_bundle(tmp_path / "empty.zip", {}, cfg=cfg)

    files = zip_text(out)
    assert {"facts.json", "settings-redacted.json", "doctor.txt"} <= set(files)
    assert not any(name.startswith("logs/") for name in files)
    assert "update-result.json" not in files


def test_each_log_keeps_only_its_last_2000_redacted_lines(fake_home, monkeypatch):
    local, tmp = fake_home
    block_network(monkeypatch)
    lines = [f"line {i:04d} {FAKE_OPENAI if i == 2504 else 'plain'}" for i in range(2505)]
    (local / "logs" / "app.log").write_text("\n".join(lines) + "\n", encoding="utf-8")
    cfg = Config(provider="fake:demo", decider="local", stt="off", data_dir=str(tmp / "home" / ".heffy"))

    out = export_bundle(tmp / "tail.zip", {}, cfg=cfg)
    content = zip_text(out)["logs/app.txt"]
    kept = content.splitlines()
    assert len(kept) == 2000
    assert kept[0].startswith("line 0505 ")
    assert kept[-1].startswith("line 2504 ")
    assert FAKE_OPENAI not in content


def test_total_size_is_capped_and_keeps_the_newest_log_lines(fake_home, monkeypatch):
    local, tmp = fake_home
    block_network(monkeypatch)
    monkeypatch.setattr(diagnostics_export, "MAX_TOTAL_BYTES", 20_000)
    # Several logs, each larger than the whole budget together.
    for name in ("app", "brain", "update"):
        path = local / ("updates" if name == "update" else "logs") / f"{name}.log"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("".join(f"{name} line {i:04d} " + "x" * 80 + "\n" for i in range(100)), encoding="utf-8")
    cfg = Config(provider="fake:demo", decider="local", stt="off", data_dir=str(tmp / "home" / ".heffy"))

    out = export_bundle(tmp / "capped.zip", {}, cfg=cfg)

    assert out.stat().st_size <= 20_000
    with zipfile.ZipFile(out) as z:
        total = sum(info.file_size for info in z.infolist())
        assert total <= 20_000
        assert "brain line 0099" in z.read("logs/brain.txt").decode("utf-8")


def test_a_symlink_pointing_outside_the_data_folder_is_skipped(fake_home, monkeypatch):
    local, tmp = fake_home
    block_network(monkeypatch)
    outside = tmp / "outside.txt"
    outside.write_text("OUTSIDE-SECRET-LINE " + FAKE_OPENAI + "\n", encoding="utf-8")
    (local / "logs" / "brain.log").write_text("inside line\n", encoding="utf-8")
    try:
        (local / "logs" / "app.log").symlink_to(outside)
        (local / "update-result.json").symlink_to(outside)
    except OSError:
        pytest.skip("symlinks are not available to this user")
    cfg = Config(provider="fake:demo", decider="local", stt="off", data_dir=str(tmp / "home" / ".heffy"))

    out = export_bundle(tmp / "symlink.zip", {}, cfg=cfg)

    files = zip_text(out)
    assert "inside line" in files["logs/brain.txt"]
    assert "update-result.json" not in files
    for name, content in files.items():
        assert "OUTSIDE-SECRET-LINE" not in content, name
        assert FAKE_OPENAI not in content, name


def test_doctor_does_not_refresh_the_model_check_even_with_a_live_brain(fake_home, monkeypatch):
    local, tmp = fake_home
    from heffy import doctor_report

    health = {
        "value": {
            "version": __version__,
            "provider": "openrouter:google/gemini-3.1-flash-lite",
            "provider_key": "present",
            "speech": {"stt": "parakeet:v3", "where": "device", "ready": True, "problem": None},
            "mode": "background",
            "modes": ["background"],
            "confirmations": True,
            "drive_consent": False,
            "screen": {"frames": True, "held": None},
            "model_check": {
                "spec": "openrouter:google/gemini-3.1-flash-lite",
                "checked": True,
                "ok": True,
                "listed": True,
                "at": time.time() - 100000,
            },
        }
    }
    monkeypatch.setattr(diagnostics_export, "_sockets_available", lambda: True)
    monkeypatch.setattr(doctor_report, "ask_brain", lambda _port: health)

    def refreshed(_port):
        raise AssertionError("diagnostics export refreshed the model check with the provider")

    monkeypatch.setattr(doctor_report, "ask_model_check", refreshed)
    cfg = Config(
        provider="openrouter:google/gemini-3.1-flash-lite",
        decider="local",
        stt="off",
        data_dir=str(tmp / "home" / ".heffy"),
    )

    out = export_bundle(tmp / "live.zip", {}, cfg=cfg)

    doctor = json.loads(zip_text(out)["doctor.txt"])
    assert doctor["checks"]["brain"]["status"] == "running"
    assert doctor["checks"]["model"]["status"] == "ready"


def test_oversized_metadata_and_logs_stay_valid_and_within_the_cap(fake_home, monkeypatch):
    local, tmp = fake_home
    block_network(monkeypatch)
    from heffy import doctor_report

    monkeypatch.setattr(diagnostics_export, "MAX_TOTAL_BYTES", 12_000)
    monkeypatch.setattr(
        doctor_report,
        "report",
        lambda cfg, port=8765, **kw: {
            "schema": 1,
            "name": "heffy",
            "version": __version__,
            "ok": False,
            "checks": {},
            "fixes": ["x" * 50000],
        },
    )
    (local / "logs" / "app.log").write_text(
        "".join(f"app line {i:04d} " + "x" * 80 + "\n" for i in range(200)), encoding="utf-8"
    )
    (local / "update-result.json").write_text(
        json.dumps({"status": "ok", "password": FAKE_PASSWORD, "blob": "z" * 50_000}),
        encoding="utf-8",
    )
    cfg = Config(
        provider="fake:demo",
        decider="local",
        stt="off",
        base_urls={"openai": "https://api.example/v1/" + "y" * 50_000},
        data_dir=str(tmp / "home" / ".heffy"),
    )

    out = export_bundle(tmp / "oversized.zip", {"huge": "h" * 50_000, "paid": int(FAKE_CARD)}, cfg=cfg)

    assert out.stat().st_size <= 12_000
    with zipfile.ZipFile(out) as z:
        files = {name: z.read(name).decode("utf-8", errors="replace") for name in z.namelist()}
        assert sum(info.file_size for info in z.infolist()) <= 12_000
    for name in ("facts.json", "settings-redacted.json", "doctor.txt", "update-result.json"):
        parsed = json.loads(files[name])
        assert isinstance(parsed, dict), name
    assert json.loads(files["update-result.json"])["truncated"] is True
    for name, content in files.items():
        assert FAKE_CARD not in content, name
        assert FAKE_PASSWORD not in content, name


def test_structured_redaction_keeps_json_valid_and_masks_update_password(fake_home, monkeypatch):
    local, tmp = fake_home
    block_network(monkeypatch)
    update = {
        "status": "ok",
        "password": FAKE_PASSWORD,
        "card_number": int(FAKE_CARD),
        "nested": {"note": int(FAKE_CARD), "token": FAKE_BEARER},
    }
    (local / "update-result.json").write_text(json.dumps(update), encoding="utf-8")
    cfg = Config(provider="fake:demo", decider="local", stt="off", data_dir=str(tmp / "home" / ".heffy"))

    out = export_bundle(
        tmp / "structured.zip",
        {"paid": int(FAKE_CARD), FAKE_OPENAI: "value under a secret-shaped key"},
        cfg=cfg,
    )

    files = zip_text(out)
    for name in ("facts.json", "settings-redacted.json", "doctor.txt", "update-result.json"):
        json.loads(files[name])
    result = json.loads(files["update-result.json"])
    assert result["password"] == "[redacted]"
    assert result["card_number"] == "[redacted]"
    assert result["nested"]["note"] == "[redacted]"
    assert result["nested"]["token"] == "[redacted]"
    facts = json.loads(files["facts.json"])
    assert facts["paid"] == "[redacted]"


def test_oversized_update_result_above_the_total_cap_is_a_valid_stub(fake_home, monkeypatch):
    local, tmp = fake_home
    block_network(monkeypatch)
    monkeypatch.setattr(diagnostics_export, "MAX_TOTAL_BYTES", 8_000)
    (local / "update-result.json").write_text(
        json.dumps({"status": "ok", "password": FAKE_PASSWORD, "blob": "z" * 20_000}),
        encoding="utf-8",
    )
    cfg = Config(provider="fake:demo", decider="local", stt="off", data_dir=str(tmp / "home" / ".heffy"))

    out = export_bundle(tmp / "big-update.zip", {}, cfg=cfg)

    files = zip_text(out)
    result = json.loads(files["update-result.json"])
    assert result["truncated"] is True
    assert result["original_bytes"] > 20_000
    assert FAKE_PASSWORD not in files["update-result.json"]


def test_a_hardlink_alias_to_private_history_is_skipped(fake_home, monkeypatch):
    local, tmp = fake_home
    block_network(monkeypatch)
    history = local / "history.json"
    history.write_text('{"private": "HARDLINK-HISTORY"}', encoding="utf-8")
    try:
        os.link(history, local / "logs" / "app.log")
    except OSError:
        pytest.skip("hardlinks are not available on this filesystem")
    (local / "logs" / "brain.log").write_text("inside line\n", encoding="utf-8")
    cfg = Config(provider="fake:demo", decider="local", stt="off", data_dir=str(tmp / "home" / ".heffy"))

    out = export_bundle(tmp / "hardlink.zip", {}, cfg=cfg)

    files = zip_text(out)
    assert "inside line" in files["logs/brain.txt"]
    for name, content in files.items():
        assert "HARDLINK-HISTORY" not in content, name


def test_a_failed_write_preserves_the_existing_bundle_and_cleans_up(fake_home, monkeypatch):
    local, tmp = fake_home
    block_network(monkeypatch)
    dest = tmp / "existing.zip"
    dest.write_bytes(b"old bundle bytes")
    real_zip = zipfile.ZipFile

    class FailingZip:
        def __init__(self, *args, **kwargs):
            self.inner = real_zip(*args, **kwargs)

        def __enter__(self):
            return self

        def __exit__(self, *exc):
            self.inner.close()

        def writestr(self, name, data):
            if name == "doctor.txt":
                raise OSError("disk full")
            return self.inner.writestr(name, data)

    monkeypatch.setattr(diagnostics_export.zipfile, "ZipFile", FailingZip)
    cfg = Config(provider="fake:demo", decider="local", stt="off", data_dir=str(tmp / "home" / ".heffy"))

    with pytest.raises(OSError):
        export_bundle(dest, {}, cfg=cfg)

    assert dest.read_bytes() == b"old bundle bytes"
    assert [p for p in tmp.iterdir() if p.name.endswith(".tmp")] == []


def test_a_symlink_alias_to_private_history_inside_the_folder_is_skipped(fake_home, monkeypatch):
    local, tmp = fake_home
    block_network(monkeypatch)
    history = local / "history.json"
    history.write_text('{"private": "HISTORY-CONTENT"}', encoding="utf-8")
    (local / "logs" / "brain.log").write_text("inside line\n", encoding="utf-8")
    try:
        (local / "logs" / "app.log").symlink_to(history)
        (local / "update-result.json").symlink_to(history)
    except OSError:
        pytest.skip("symlinks are not available to this user")
    cfg = Config(provider="fake:demo", decider="local", stt="off", data_dir=str(tmp / "home" / ".heffy"))

    out = export_bundle(tmp / "alias.zip", {}, cfg=cfg)

    files = zip_text(out)
    assert "inside line" in files["logs/brain.txt"]
    assert "update-result.json" not in files
    for name, content in files.items():
        assert "HISTORY-CONTENT" not in content, name


def test_cli_diagnostics_export_prints_the_saved_path(fake_home, monkeypatch, capsys):
    local, tmp = fake_home
    block_network(monkeypatch)
    (local / "logs" / "app.log").write_text("app started\n", encoding="utf-8")
    out = tmp / "from-cli.zip"

    assert cli.main(["diagnostics", "export", "--out", str(out)]) == 0

    printed = capsys.readouterr().out.strip()
    assert Path(printed) == out
    assert out.is_file()
    assert "facts.json" in zip_text(out)


def test_export_with_default_config_and_no_provider_configured(fake_home, monkeypatch):
    local, tmp = fake_home
    block_network(monkeypatch)
    for name in list(os.environ):
        if name.endswith("_API_KEY"):
            monkeypatch.delenv(name, raising=False)
    out = export_bundle(tmp / "default.zip", {})

    files = zip_text(out)
    assert json.loads(files["facts.json"])["app_version"] == __version__
    assert json.loads(files["settings-redacted.json"])["provider"]
    assert files["doctor.txt"]
