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


def test_opencode_goes_under_mcp_servers_with_the_v1_form_named_as_older():
    opencode = [p for p in paragraphs() if "In OpenCode" in p]
    assert len(opencode) == 1
    (p,) = opencode
    assert "`mcp.servers.heffy`" in p
    assert "version 1" in p and "`mcp.heffy`" in p, p
