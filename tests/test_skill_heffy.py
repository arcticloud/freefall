"""skills/heffy/SKILL.md, the instructions a coding agent follows to add Heffy
to its MCP config, against what Heffy needs (Sol review 6, 7)."""

from __future__ import annotations

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SKILL = ROOT / "skills" / "heffy" / "SKILL.md"


def paragraphs() -> list[str]:
    """Paragraphs and list items, each as one line of text."""
    text = SKILL.read_text(encoding="utf-8")
    parts = re.split(r"\n\s*\n|\n(?=- )", text)
    return [" ".join(p.split()) for p in parts if p.strip()]


def test_every_codex_instruction_keeps_the_startup_timeout():
    """Heffy's first start can take longer than Codex's default 10 seconds,
    so every way the skill gives to add Heffy to Codex sets
    startup_timeout_sec = 30. `codex mcp add` cannot, so it is not offered."""
    codex = [p for p in paragraphs() if re.search(r"\bIn Codex\b|mcp_servers\.heffy|codex mcp add", p)]
    assert codex, "the skill says how to add Heffy to Codex"
    for p in codex:
        assert "startup_timeout_sec = 30" in p, p
        assert not re.search(r"\brun `codex mcp add", p), p


def test_opencode_form_is_picked_by_its_version():
    """OpenCode 2 reads servers under mcp.servers, OpenCode 1 directly under
    mcp; a V1 config with mcp.servers is invalid there. So the skill asks the
    version first and names both places (Opus re-review 2)."""
    opencode = [p for p in paragraphs() if "In OpenCode" in p]
    assert len(opencode) == 1
    (p,) = opencode
    assert "`opencode --version`" in p, p
    assert re.search(r"1\.x[^.]*`mcp\.heffy`", p), p
    assert re.search(r"2\.x[^.]*`mcp\.servers\.heffy`", p), p
    assert "already" not in p, "existing entries say nothing about the version"
