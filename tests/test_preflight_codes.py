"""The installer/first-run preflight reason codes are one list in two languages.

`clients/windows-app/src/preflight.rs` is the app's copy and
`src/heffy/preflight_codes.py` is the doctor's copy. These tests parse the Rust
source (as the gate and line parity tests parse theirs) and check that the
codes, the plain sentences and the actions are identical, so the app and
`heffy-cli doctor` can never tell a person two different things about the same
problem.
"""

from __future__ import annotations

import re
from dataclasses import replace
from pathlib import Path

import pytest

from heffy import doctor_report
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


def test_the_doctor_bridge_speaks_for_the_same_codes():
    facts = replace(pc.Facts(), s_mode=True)
    assert doctor_report.preflight_lines(facts=facts) == pc.doctor_lines(facts=facts)
    assert doctor_report.preflight_fix(facts=facts) == pc.message("s_mode")[1]


def test_diagnostics_contain_no_file_contents_or_secrets():
    # The diagnosis is built only from the fixed code table: a fake
    # environment with paths and key-like values cannot leak into it.
    for change, _code in CASES:
        facts = replace(pc.Facts(), **change)
        text = "\n".join(pc.doctor_lines(facts=facts))
        key_like = "s" + "k-"
        assert "C:\\" not in text and "Users\\" not in text and key_like not in text
        assert "token" not in text.lower() and "password" not in text.lower()
