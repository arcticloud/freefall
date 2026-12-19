"""The installer/first-run preflight reason codes are one list in two languages.

`clients/windows-app/src/preflight.rs` is the app's copy and
`src/heffy/preflight_codes.py` is the doctor's copy. These tests parse the Rust
source (as the gate and line parity tests parse theirs) and check that the
codes, the plain sentences and the actions are identical, so the app and
`heffy-cli doctor` can never tell a person two different things about the same
problem. Offline integration tests also cover the injectable live probes, the
structured `doctor --json` report and the CLI entry point.
"""

from __future__ import annotations

import json
import re
import sys
import time
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace

import pytest

from heffy import __version__, cli, doctor_report
from heffy import preflight_codes as pc

ROOT = Path(__file__).resolve().parents[1]
RUST = ROOT / "clients/windows-app/src/preflight.rs"
MINIMUM = {
    "unsupported_windows",
    "unsupported_arch",
    "s_mode",
    "low_disk",
    "webview2_missing",
    "heffy_running_blocks_upgrade",
    "old_version_blocks_upgrade",
    "no_permission",
    "uac_declined",
}
JARGON = ("hresult", "0x", "msi", "stack trace", "exception", "traceback", "win32 error", "{", "}")


def _rust_source() -> str:
    assert RUST.is_file(), f"missing {RUST}"
    return RUST.read_text(encoding="utf-8")


def _rust_codes() -> tuple[list[str], dict[str, tuple[str, str]]]:
    src = _rust_source()
    # `Code::Variant => "code_name",` in `name()`, in declaration order.
    names = re.findall(r'Code::(\w+)\s*=>\s*"([a-z][a-z0-9_]*)"', src)
    assert names, "no reason code names found in preflight.rs"
    variants = [v for v, _ in names]
    codes = [c for _, c in names]
    # `Code::Variant => ("sentence", "action"),` in `message()`.
    messages = {v: (s, a) for v, s, a in re.findall(r'Code::(\w+)\s*=>\s*\(\s*"([^"]*)"\s*,\s*"([^"]*)"\s*\)', src)}
    assert set(messages) == set(variants), (set(variants) - set(messages), set(messages) - set(variants))
    assert re.findall(r'Code::(\w+)\s*=>\s*\(\s*"', src) == variants, "message() order differs"
    return codes, {c: messages[v] for v, c in names}


def test_the_python_and_rust_code_lists_are_identical():
    codes, by_code = _rust_codes()
    assert codes == list(pc.CODES), "the doctor's codes must be in the same order as the app's"
    assert set(pc.CODES) >= MINIMUM
    for code in codes:
        assert pc.message(code) == by_code[code], f"message differs for {code}"
        assert pc.CODES[code] == by_code[code]


@pytest.mark.parametrize("code", sorted(pc.CODES))
def test_every_message_is_one_plain_sentence_and_one_action(code):
    sentence, action = pc.message(code)
    for text in (sentence, action):
        assert text and text[0].isupper(), text
        assert text.endswith("."), text
        assert len(text) > 20, text
        low = text.lower()
        for word in JARGON:
            assert word not in low, f"{word!r} in {text!r}"
    assert sentence != action


CASES = [
    ({"windows_major": 6, "windows_build": 7601}, "unsupported_windows"),
    ({"windows_build": pc.MIN_WINDOWS_BUILD - 1}, "unsupported_windows"),
    ({"arch": "arm64"}, "unsupported_arch"),
    ({"arch": "x86"}, "unsupported_arch"),
    ({"s_mode": True}, "s_mode"),
    ({"free_disk_bytes": pc.MIN_FREE_DISK_BYTES - 1}, "low_disk"),
    ({"webview2_installed": False}, "webview2_missing"),
    ({"heffy_running": True}, "heffy_running_blocks_upgrade"),
    ({"old_version_blocks_upgrade": True}, "old_version_blocks_upgrade"),
    ({"can_write_data_dir": False}, "no_permission"),
    ({"uac_declined": True}, "uac_declined"),
]


@pytest.mark.parametrize("change, code", CASES)
def test_every_code_comes_from_a_fake_environment(change, code):
    facts = replace(pc.Facts(), **change)
    assert pc.blocker(facts) == code
    sentence, action = pc.message(code)
    lines = pc.doctor_lines(facts=facts)
    text = "\n".join(lines)
    assert code in text and sentence in text and action in text
    assert pc.doctor_fix(facts=facts) == action


def test_the_happy_path_is_silent_and_needs_no_question_or_click():
    happy = pc.Facts()
    assert pc.blocker(happy) is None
    assert pc.doctor_fix(facts=happy) is None
    lines = pc.doctor_lines(facts=happy)
    assert len(lines) == 1 and "requirements" in lines[0]


def _fake_probes(**over):
    base = {
        "platform": "win32",
        "windows_version": lambda: (10, 22_631),
        "machine": lambda: "AMD64",
        "s_mode": lambda: False,
        "disk": lambda: (8 * 1024 * 1024 * 1024, True),
        "webview2": lambda: True,
        "writable": lambda: True,
        "first_run": lambda: True,
    }
    base.update(over)
    return SimpleNamespace(**base)


PROBE_CASES = [
    ({"windows_version": lambda: (6, 7601)}, "unsupported_windows"),
    ({"machine": lambda: "ARM64"}, "unsupported_arch"),
    ({"s_mode": lambda: True}, "s_mode"),
    ({"disk": lambda: (pc.MIN_FREE_DISK_BYTES - 1, True)}, "low_disk"),
    ({"webview2": lambda: False}, "webview2_missing"),
    ({"writable": lambda: False}, "no_permission"),
]


@pytest.mark.parametrize("change, code", PROBE_CASES)
def test_live_probe_adapter_path_returns_each_blocker_without_touching_this_pc(change, code):
    facts = pc.inspect(_fake_probes(**change))
    assert facts is not None
    assert pc.blocker(facts) == code
    sentence, action = pc.message(code)
    lines = pc.doctor_lines(facts=facts)
    assert lines[0].startswith(code + ":")
    assert sentence in lines[0] and action in lines[1]


def test_live_probe_adapter_happy_path_and_non_windows():
    facts = pc.inspect(_fake_probes())
    assert facts is not None and pc.blocker(facts) is None
    assert pc.inspect(_fake_probes(platform="linux")) is None
    assert pc.doctor_lines(facts=facts) == ["This PC meets Heffy's requirements."]


def test_low_disk_is_only_a_first_run_requirement_and_probe_failure_is_unknown():
    low = _fake_probes(disk=lambda: (pc.MIN_FREE_DISK_BYTES - 1, True))
    assert pc.blocker(pc.inspect(low)) == "low_disk"
    later = _fake_probes(disk=lambda: (pc.MIN_FREE_DISK_BYTES - 1, True), first_run=lambda: False)
    assert pc.blocker(pc.inspect(later)) is None
    failed_probe = _fake_probes(disk=lambda: (0, False))
    facts = pc.inspect(failed_probe)
    assert facts is not None and facts.free_disk_bytes == 0 and not facts.disk_space_known
    assert pc.blocker(facts) is None


def test_writable_folder_checks_directory_type_and_effective_permission(tmp_path):
    folder = tmp_path / "Heffy"
    folder.mkdir()
    assert pc._writable_folder(folder, probe=lambda _p: True)
    blocker_file = tmp_path / "HeffyFile"
    blocker_file.write_text("x", encoding="utf-8")
    assert not pc._writable_folder(blocker_file, probe=lambda _p: True), "a regular file is not a folder"
    missing_under_file = blocker_file / "child"
    assert not pc._writable_folder(missing_under_file, probe=lambda _p: True)
    missing = tmp_path / "new" / "Heffy"
    seen: list[Path] = []
    assert pc._writable_folder(missing, probe=lambda p: seen.append(p) or True)
    assert seen == [tmp_path], "a missing folder is checked on its existing parent"
    assert not pc._writable_folder(folder, probe=lambda _p: False)
    if sys.platform == "win32":
        assert pc._win_dir_writable(folder)
        assert not pc._win_dir_writable(blocker_file)


def test_disk_probe_uses_real_destination_volumes_and_distinguishes_failure(tmp_path):
    data = tmp_path / "roaming" / "Heffy"
    local = tmp_path / "local" / "Heffy"
    install = tmp_path / "apps" / "Heffy" / "bin"
    for d in (data, local, install):
        d.mkdir(parents=True)
    dests = pc.disk_destinations(data=data, local=local, exe_dir=install)
    assert dests == [data, local, install]
    sizes = {data: 9 * 1024**3, local: 100, install: 8 * 1024**3}
    assert pc._disk_space(dests, probe=lambda p: sizes[p]) == (100, True)
    one_failed = {local: 8 * 1024**3, install: 8 * 1024**3}
    assert pc._disk_space(dests, probe=lambda p: one_failed.get(p)) == (8 * 1024**3, True)

    def all_fail(_p):
        raise OSError("probe failed")

    assert pc._disk_space(dests, probe=all_fail) == (0, False)


def test_webview2_registry_versions_must_be_well_formed_and_real():
    for good in ("120.0.2210.91", "1.2.3", "131.0.2903.112"):
        assert pc._valid_webview2_version(good), good
    for bad in ("", "0.0.0.0", "0.0.1.0", "garbage", "120", "120.0", "120.x.0.0", "1.2.3.4.5", None, 120):
        assert not pc._valid_webview2_version(bad), bad
    assert not pc._webview2_installed(lambda: ["junk", "0.0.0.0", "120.0"])
    assert pc._webview2_installed(lambda: ["junk", "131.0.2903.112"])


def test_preflight_check_ready_blocked_and_not_applicable():
    ready = doctor_report.preflight_check(_fake_probes())
    assert ready == {
        "ok": True,
        "required": True,
        "status": "ready",
        "detail": "This PC meets Heffy's requirements.",
        "fix": None,
    }
    blocked = doctor_report.preflight_check(_fake_probes(s_mode=lambda: True))
    assert not blocked["ok"] and blocked["status"] == "blocked"
    assert "s_mode" in blocked["detail"] and blocked["fix"] == pc.message("s_mode")[1]
    other = doctor_report.preflight_check(_fake_probes(platform="linux"))
    assert other["ok"] and other["status"] == "not_applicable" and not other["required"]
    assert other["fix"] is None


def _healthy_answer():
    return {
        "value": {
            "version": __version__,
            "provider": "openrouter:google/gemini-3.1-flash-lite",
            "provider_key": "present",
            "speech": {"stt": "parakeet:v3", "where": "device", "ready": True, "problem": None},
            "mode": "background",
            "modes": ["background", "dry-run", "guide"],
            "confirmations": True,
            "drive_consent": False,
            "screen": {"frames": True, "held": None},
            "model_check": None,
        }
    }


def _fake_brain(monkeypatch):
    from heffy import home

    monkeypatch.setattr(home, "require_normal_user", lambda: None)
    monkeypatch.setattr(doctor_report, "ask_brain", lambda _port: _healthy_answer())
    monkeypatch.setattr(
        doctor_report,
        "ask_model_check",
        lambda _port: {
            "value": {
                "spec": "openrouter:google/gemini-3.1-flash-lite",
                "checked": True,
                "ok": True,
                "problem": None,
                "listed": True,
                "at": time.time(),
            }
        },
    )
    monkeypatch.setattr(doctor_report, "_port_open", lambda _port: False)
    monkeypatch.setattr(doctor_report, "_windows_microphone", lambda: "allowed")
    monkeypatch.setattr(doctor_report, "_perm_checks", lambda: [], raising=False)
    monkeypatch.setattr(cli, "_perm_checks", lambda: [])


def test_installed_cli_json_report_carries_compatibility_and_never_leaks_secrets(monkeypatch, capsys):
    sentinel = "sentinel-secret-value-9f3a7c"
    monkeypatch.setenv("HEFFY_PREFLIGHT_TEST_SECRET", sentinel)
    monkeypatch.setenv("HEFFY_OWNER_TOKEN", sentinel)
    _fake_brain(monkeypatch)
    monkeypatch.setattr(pc, "live_probes", lambda: _fake_probes(s_mode=lambda: True))
    assert cli.main(["doctor", "--json", "--port", "8799"]) == 1
    text = capsys.readouterr().out
    assert sentinel not in text
    report = json.loads(text)
    check = report["checks"]["compatibility"]
    assert not check["ok"] and check["status"] == "blocked"
    assert "s_mode" in check["detail"] and check["fix"] == pc.message("s_mode")[1]
    assert check["fix"] in report["fixes"] and report["ok"] is False

    monkeypatch.setattr(pc, "live_probes", lambda: _fake_probes())
    assert cli.main(["doctor", "--json", "--port", "8799"]) == 0
    text = capsys.readouterr().out
    assert sentinel not in text
    report = json.loads(text)
    assert report["ok"] is True
    assert report["checks"]["compatibility"]["status"] == "ready"
    assert report["checks"]["compatibility"]["fix"] is None


def test_diagnostics_contain_no_file_contents_or_secrets():
    # The diagnosis is built only from the fixed code table: a fake
    # environment with paths and key-like values cannot leak into it.
    for change, _code in CASES:
        facts = replace(pc.Facts(), **change)
        text = "\n".join(pc.doctor_lines(facts=facts))
        key_like = "s" + "k-"
        assert "C:\\" not in text and "Users\\" not in text and key_like not in text
        assert "token" not in text.lower() and "password" not in text.lower()
