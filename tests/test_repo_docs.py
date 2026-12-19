"""Checks for the contributor docs, roadmap and GitHub issue templates."""

from __future__ import annotations

import json
import re
from pathlib import Path
from urllib.parse import unquote

import pytest

ROOT = Path(__file__).resolve().parents[1]
TEMPLATE_DIR = ROOT / ".github" / "ISSUE_TEMPLATE"
MARKDOWN_LINK = re.compile(r"!?\[[^\]]*\]\(([^)]+)\)")
KEY_LINE = re.compile(r"^([A-Za-z0-9_.-]+):(?:\s+(.*))?$")


def _scalar(raw: str):
    value = raw.strip()
    if not value:
        return None
    if value.startswith('"') and value.endswith('"'):
        return json.loads(value)
    if value.startswith("'") and value.endswith("'"):
        return value[1:-1].replace("''", "'")
    lowered = value.lower()
    if lowered in {"true", "false"}:
        return lowered == "true"
    if value in {"null", "~"}:
        return None
    if re.fullmatch(r"-?\d+", value):
        return int(value)
    return value


def _yaml_lines(text: str) -> list[tuple[int, str]]:
    lines: list[tuple[int, str]] = []
    for raw in text.splitlines():
        stripped = raw.strip()
        if not stripped or stripped.startswith("#") or stripped == "---":
            continue
        indent = len(raw) - len(raw.lstrip(" "))
        if "\t" in raw[:indent]:
            raise ValueError("tabs in YAML indentation")
        lines.append((indent, stripped))
    return lines


def _split_key(text: str) -> tuple[str, str] | None:
    match = KEY_LINE.match(text)
    if not match:
        return None
    return match.group(1), match.group(2) or ""


def _parse_block(lines: list[tuple[int, str]], index: int, indent: int):
    if lines[index][1].startswith("-"):
        return _parse_sequence(lines, index, indent)
    return _parse_mapping(lines, index, indent)


def _parse_mapping(lines: list[tuple[int, str]], index: int, indent: int):
    result: dict[str, object] = {}
    while index < len(lines):
        line_indent, content = lines[index]
        if line_indent < indent:
            break
        if line_indent > indent:
            raise ValueError(f"unexpected indentation near {content!r}")
        if content.startswith("-"):
            break
        split = _split_key(content)
        if split is None:
            raise ValueError(f"not a mapping line: {content!r}")
        key, raw_value = split
        if raw_value:
            result[key] = _scalar(raw_value)
            index += 1
            continue
        index += 1
        if index < len(lines) and lines[index][0] > indent:
            result[key], index = _parse_block(lines, index, lines[index][0])
        else:
            result[key] = None
    return result, index


def _parse_sequence(lines: list[tuple[int, str]], index: int, indent: int):
    result: list[object] = []
    while index < len(lines):
        line_indent, content = lines[index]
        if line_indent < indent:
            break
        if line_indent > indent:
            raise ValueError(f"unexpected indentation near {content!r}")
        if not content.startswith("-"):
            break
        rest = content[1:].strip()
        if not rest:
            index += 1
            if index < len(lines) and lines[index][0] > indent:
                item, index = _parse_block(lines, index, lines[index][0])
            else:
                item = None
            result.append(item)
            continue
        split = _split_key(rest)
        if split is None:
            result.append(_scalar(rest))
            index += 1
            continue
        key, raw_value = split
        item_map: dict[str, object] = {}
        if raw_value:
            item_map[key] = _scalar(raw_value)
            index += 1
        else:
            index += 1
            if index < len(lines) and lines[index][0] > indent:
                item_map[key], index = _parse_block(lines, index, lines[index][0])
            else:
                item_map[key] = None
        while index < len(lines) and lines[index][0] > indent:
            child_indent, child_content = lines[index]
            if child_content.startswith("-"):
                raise ValueError(f"unexpected sequence item near {child_content!r}")
            child_split = _split_key(child_content)
            if child_split is None:
                raise ValueError(f"not a mapping line: {child_content!r}")
            child_key, child_value = child_split
            if child_value:
                item_map[child_key] = _scalar(child_value)
                index += 1
            else:
                index += 1
                if index < len(lines) and lines[index][0] > child_indent:
                    item_map[child_key], index = _parse_block(lines, index, lines[index][0])
                else:
                    item_map[child_key] = None
        result.append(item_map)
    return result, index


def _load_yaml(path: Path):
    text = path.read_text(encoding="utf-8")
    try:
        import yaml
    except ModuleNotFoundError:
        pass
    else:
        return yaml.safe_load(text)
    lines = _yaml_lines(text)
    assert lines, f"{path}: empty YAML file"
    data, index = _parse_block(lines, 0, lines[0][0])
    assert index == len(lines), f"{path}: left over YAML near {lines[index][1]!r}"
    return data


def _relative_link(raw: str) -> str | None:
    target = raw.strip()
    if target.startswith("<") and ">" in target:
        target = target[1 : target.index(">")]
    else:
        match = re.match(r"^(\S+)(?:\s+[\"'(].*[\"')])?$", target)
        if match:
            target = match.group(1)
    if target.startswith(("#", "http://", "https://", "mailto:", "tel:", "data:")):
        return None
    if re.match(r"^[A-Za-z][A-Za-z0-9+.-]*:", target):
        return None
    target = unquote(target.split("#", 1)[0].split("?", 1)[0])
    return target or None


@pytest.mark.parametrize("name", ["CONTRIBUTING.md", "ROADMAP.md"])
def test_relative_links_point_to_existing_files(name: str) -> None:
    path = ROOT / name
    assert path.is_file(), f"{name} is missing"
    text = path.read_text(encoding="utf-8")
    missing: list[str] = []
    checked = 0
    for match in MARKDOWN_LINK.finditer(text):
        target = _relative_link(match.group(1))
        if target is None:
            continue
        checked += 1
        if not (path.parent / target).exists():
            missing.append(target)
    assert checked > 0, f"{name} has no relative links to check"
    assert not missing, f"{name}: missing relative links: {missing}"


def test_issue_templates_are_valid_yaml_with_required_fields() -> None:
    forms = sorted(p for p in TEMPLATE_DIR.glob("*.yml") if p.name != "config.yml")
    names = {p.name for p in forms}
    assert {"bug_report.yml", "feature_request.yml"} <= names
    for path in forms:
        data = _load_yaml(path)
        assert isinstance(data, dict), f"{path.name}: top level must be a mapping"
        for key in ("name", "description", "body"):
            assert key in data, f"{path.name}: missing {key}"
        assert isinstance(data["name"], str) and data["name"].strip(), f"{path.name}: empty name"
        assert isinstance(data["description"], str) and data["description"].strip(), f"{path.name}: empty description"
        assert isinstance(data["body"], list) and data["body"], f"{path.name}: body must be a non-empty list"
        for entry in data["body"]:
            assert isinstance(entry, dict), f"{path.name}: body entry must be a mapping"
            assert isinstance(entry.get("type"), str) and entry["type"], f"{path.name}: body entry needs a type"
            assert isinstance(entry.get("attributes"), dict), f"{path.name}: body entry needs attributes"


def test_issue_template_config_is_valid_yaml() -> None:
    path = TEMPLATE_DIR / "config.yml"
    data = _load_yaml(path)
    assert isinstance(data, dict), "config.yml: top level must be a mapping"
    assert isinstance(data.get("blank_issues_enabled"), bool), "config.yml: blank_issues_enabled must be true or false"
    links = data.get("contact_links", [])
    assert isinstance(links, list), "config.yml: contact_links must be a list"
    for link in links:
        assert isinstance(link, dict), "config.yml: contact link must be a mapping"
        for key in ("name", "url", "about"):
            assert isinstance(link.get(key), str) and link[key].strip(), f"config.yml: contact link needs {key}"


def test_roadmap_has_priority_groups_and_issue_links() -> None:
    text = (ROOT / "ROADMAP.md").read_text(encoding="utf-8")
    for heading in ("## Now", "## Next", "## Later"):
        assert heading in text, f"ROADMAP.md: missing {heading}"
    links = re.findall(r"https://github\.com/arcticloud/heffy/issues/\d+", text)
    assert links, "ROADMAP.md: expected links to open issues"


def test_handoff_notes_live_under_docs_history() -> None:
    for name in ("HANDOFF-0.2.4-OPUS-REVIEW.md", "HANDOFF-0.2.4-TASKS.md"):
        assert (ROOT / "docs" / "history" / "0.2.4" / name).is_file(), f"{name} was not moved"
        assert not (ROOT / name).exists(), f"{name} still exists in the root"
