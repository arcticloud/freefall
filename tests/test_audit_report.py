"""The dependency and supply-chain audit report for Heffy 0.2.6 exists and is complete.

The report is a plain Markdown file a person reads before a release. These
checks keep its findings table and its required audit steps from going stale.
"""

from __future__ import annotations

import re
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
REPORT = ROOT / "docs" / "security" / "audit-0.2.6.md"

REQUIRED_COLUMNS = (
    "Severity",
    "Affected version",
    "Fixed version",
    "Reached by Heffy",
    "Recommended action",
)
SEVERITIES = {"Critical", "High", "Medium", "Low", "Info"}


@pytest.fixture(autouse=True)
def _test_clients_send_one_frame() -> object:
    """Report checks do not start a client or a brain."""
    yield


@pytest.fixture(autouse=True)
def _acting_lock_per_test() -> object:
    """These report checks do not start a brain, so they do not need the acting lock fixture."""
    yield


@pytest.fixture(autouse=True)
def _real_home_folder_never_moves() -> object:
    """These report checks do not move or read the real home folder."""
    yield


@pytest.fixture(autouse=True)
def _tests_do_not_depend_on_the_host() -> object:
    """These report checks do not build a safety gate."""
    yield


def _report_text() -> str:
    assert REPORT.is_file(), f"missing audit report: {REPORT}"
    return REPORT.read_text(encoding="utf-8")


def _split_row(line: str) -> list[str]:
    return [cell.strip() for cell in line.strip().strip("|").split("|")]


def _findings_table() -> tuple[list[str], list[list[str]]]:
    """Return the header and data rows of the findings table in the report."""
    lines = _report_text().splitlines()
    for i, line in enumerate(lines):
        if not line.lstrip().startswith("|"):
            continue
        header = _split_row(line)
        if not all(column in header for column in REQUIRED_COLUMNS):
            continue
        assert i + 1 < len(lines), "findings table has no separator row"
        separator = _split_row(lines[i + 1])
        assert len(separator) == len(header) and all(re.fullmatch(r":?-{3,}:?", cell) for cell in separator), (
            f"bad Markdown table separator: {lines[i + 1]!r}"
        )
        rows: list[list[str]] = []
        for row_line in lines[i + 2 :]:
            if not row_line.lstrip().startswith("|"):
                break
            rows.append(_split_row(row_line))
        return header, rows
    pytest.fail("audit report has no findings table with the required columns")


def test_findings_table_has_the_required_columns_and_complete_rows() -> None:
    header, rows = _findings_table()
    assert len(rows) >= 3, "expected every advisory finding in the table"
    for row in rows:
        assert len(row) == len(header), f"row has {len(row)} cells, expected {len(header)}: {row}"
        assert all(cell and cell not in {"TODO", "TBD", "?"} for cell in row), f"incomplete finding: {row}"
        severity = row[header.index("Severity")].split()[0]
        assert severity in SEVERITIES, f"unknown severity {severity!r} in {row}"


def test_findings_table_lists_the_three_unmaintained_rust_crates() -> None:
    _, rows = _findings_table()
    text = "\n".join(" | ".join(row) for row in rows)
    for advisory in ("RUSTSEC-2026-0370", "RUSTSEC-2026-0371", "RUSTSEC-2026-0372"):
        assert advisory in text, f"{advisory} is missing from the findings table"
    for crate in ("zvariant", "zbus_names", "zvariant_derive"):
        assert crate in text, f"{crate} is missing from the findings table"
    assert "zbus" in text and "clients/linux" in text


def test_report_covers_every_audited_input_and_checked_workflow_rule() -> None:
    text = _report_text()
    for path in (
        "pyproject.toml",
        "scripts/brain-lock.txt",
        "scripts/brain-lock-windows.txt",
        "scripts/ci/requirements-tools.txt",
        "clients/Cargo.lock",
        ".github/workflows",
        ".github/dependabot.yml",
        "SECURITY.md",
    ):
        assert path in text, f"report does not mention {path}"
    for tool in ("pip-audit", "cargo-audit"):
        assert tool in text, f"report does not mention {tool} run"
    for rule in ("commit SHA", "permissions", "contents: read"):
        assert rule.lower() in text.lower(), f"report does not state the workflow check: {rule}"


def test_report_has_no_unfinished_placeholders() -> None:
    text = _report_text()
    assert "TODO" not in text and "TBD" not in text
