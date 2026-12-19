"""Checks for the crash report server schema and the privacy page."""

from __future__ import annotations

import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCHEMA = ROOT / "server" / "crash-reports" / "schema.sql"
PRIVACY = ROOT / "site" / "src" / "privacy.html"
INDEX = ROOT / "site" / "index.html"

EXPECTED_COLUMNS = {
    "id",
    "report_id",
    "app_version",
    "os_build",
    "arch",
    "error_code",
    "stack",
    "received_at",
}


def crash_columns() -> list[str]:
    conn = sqlite3.connect(":memory:")
    try:
        conn.executescript(SCHEMA.read_text(encoding="utf-8"))
        return [row[1] for row in conn.execute("PRAGMA table_info(crash)")]
    finally:
        conn.close()


def test_schema_has_expected_columns_and_no_identifying_columns() -> None:
    columns = crash_columns()
    assert set(columns) == EXPECTED_COLUMNS
    for column in columns:
        lower = column.lower()
        assert lower not in {"ip", "email", "name"}
        assert "ip" not in lower
        assert "email" not in lower
        assert "name" not in lower


def test_schema_accepts_a_valid_row() -> None:
    conn = sqlite3.connect(":memory:")
    try:
        conn.executescript(SCHEMA.read_text(encoding="utf-8"))
        conn.execute(
            "INSERT INTO crash (report_id, app_version, os_build, arch, error_code, stack) "
            "VALUES (?, ?, ?, ?, ?, ?)",
            ("11111111-1111-4111-8111-111111111111", "0.2.4", "Windows 11", "x86_64", "code", "stack"),
        )
        row = conn.execute("SELECT report_id, received_at FROM crash").fetchone()
        assert row[0] == "11111111-1111-4111-8111-111111111111"
        assert row[1]
    finally:
        conn.close()


def test_privacy_page_exists_and_is_linked_from_the_footer_only() -> None:
    assert PRIVACY.is_file()
    page = PRIVACY.read_text(encoding="utf-8").lower()
    for phrase in (
        "setup checkbox",
        "during setup",
        "in the heffy version that includes crash reports",
        "settings > privacy",
        "what is sent",
        "what is never sent",
        "how to turn it off",
        "how long it is kept",
        "api keys",
        "screen",
        "microphone",
        "text that you type",
        "contents of your files",
        "ip address",
        "transport metadata",
        "does not store it in the crash table",
        "90 days",
        "up to about a day later",
        "cloudflare d1 recovery",
        "row id",
        "time the server received it",
    ):
        assert phrase in page, phrase
    assert "clears any report" not in page
    assert "cannot be tied" not in page

    index = INDEX.read_text(encoding="utf-8")
    footer_start = index.rindex("<footer")
    footer_end = index.index("</footer>", footer_start)
    footer = index[footer_start:footer_end]
    assert "src/privacy.html" in footer
    assert "privacy.html" not in index[:footer_start]
