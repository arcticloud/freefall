"""The visual render script, its Make target and the docs CI job."""

from __future__ import annotations

import importlib.util
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "render_visuals.py"
CI = ROOT / ".github" / "workflows" / "ci.yml"

# The integration branch is missing two names that tests/conftest.py patches
# while the rename tasks are in flight. Add placeholders at import time so
# this file can run on its own on that baseline.
try:
    from heffy import home as _home
    from heffy.safety import acting as _acting
except Exception:  # pragma: no cover - the package is installed in normal runs
    _home = _acting = None
if _acting is not None and not hasattr(_acting, "legacy_lock_path"):
    _acting.legacy_lock_path = lambda: None
if _home is not None and not hasattr(_home, "migrate_legacy"):
    _home.migrate_legacy = lambda home=None: []


def load_script():
    spec = importlib.util.spec_from_file_location("render_visuals", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_every_diagram_maps_to_an_existing_asset_name():
    module = load_script()
    diagrams = sorted((ROOT / "docs" / "diagrams").glob("*.html"))
    assert diagrams, "expected at least one diagram source"
    targets = module.render_targets()
    assert [source for source, _asset in targets] == diagrams
    for source, asset in targets:
        assert asset == ROOT / "docs" / "assets" / f"heffy-{source.stem}.png"
        assert asset.is_file(), f"missing rendered asset {asset.name} for {source.name}"


def test_without_playwright_it_exits_2_with_install_instructions():
    # -S skips site-packages, so Playwright is absent even on a machine that
    # has the optional visuals extra installed.
    result = subprocess.run(
        [sys.executable, "-S", str(SCRIPT)],
        cwd=ROOT,
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert result.returncode == 2, (result.stdout, result.stderr)
    output = result.stdout + result.stderr
    assert "playwright" in output.lower()
    assert 'pip install -e ".[visuals]"' in output


# ----------------------------------------------------------- the workflow YAML


def _strip_comment(line: str) -> str:
    out: list[str] = []
    quote = None
    for index, char in enumerate(line):
        if quote is not None:
            out.append(char)
            if char == quote:
                quote = None
        elif char in "'\"":
            quote = char
            out.append(char)
        elif char == "#" and (index == 0 or line[index - 1].isspace()):
            break
        else:
            out.append(char)
    return "".join(out).rstrip()


def _split_key_value(text: str) -> tuple[str, str]:
    quote = None
    for index, char in enumerate(text):
        if quote is not None:
            if char == quote:
                quote = None
        elif char in "'\"":
            quote = char
        elif char == ":" and (index + 1 == len(text) or text[index + 1].isspace()):
            return _unquote(text[:index].strip()), text[index + 1 :].strip()
    raise ValueError(f"not a key/value line: {text!r}")


def _unquote(text: str) -> str:
    if len(text) >= 2 and text[0] == text[-1] and text[0] in "'\"":
        return text[1:-1]
    return text


def _split_flow(text: str) -> list[str]:
    parts: list[str] = []
    start = 0
    quote = None
    depth = 0
    for index, char in enumerate(text):
        if quote is not None:
            if char == quote:
                quote = None
        elif char in "'\"":
            quote = char
        elif char in "[{":
            depth += 1
        elif char in "]}":
            depth -= 1
        elif char == "," and depth == 0:
            parts.append(text[start:index].strip())
            start = index + 1
    parts.append(text[start:].strip())
    return parts


def _parse_scalar(value: str):
    value = value.strip()
    if value.startswith("{") and value.endswith("}"):
        inner = value[1:-1].strip()
        if not inner:
            return {}
        result = {}
        for part in _split_flow(inner):
            key, child = _split_key_value(part)
            result[key] = _parse_scalar(child)
        return result
    if value.startswith("[") and value.endswith("]"):
        inner = value[1:-1].strip()
        if not inner:
            return []
        return [_parse_scalar(part) for part in _split_flow(inner)]
    if value in ("true", "false"):
        return value == "true"
    if value in ("null", "~"):
        return None
    return _unquote(value)


class _MiniYaml:
    """Parses the small block-style YAML subset used by .github/workflows."""

    def __init__(self, text: str):
        self.lines = text.splitlines()
        self.index = 0

    def _peek(self):
        while self.index < len(self.lines):
            raw = self.lines[self.index]
            stripped = raw.strip()
            if stripped and not stripped.startswith("#"):
                return len(raw) - len(raw.lstrip(" ")), raw
            self.index += 1
        return None

    def parse(self):
        while self.index < len(self.lines):
            stripped = self.lines[self.index].strip()
            if not stripped or stripped.startswith("#") or stripped == "---":
                self.index += 1
            else:
                break
        if self.index >= len(self.lines):
            return {}
        next_line = self._peek()
        assert next_line is not None
        result = self._parse_node(next_line[0])
        assert self._peek() is None, f"unexpected leftover line: {self._peek()[1]!r}"
        return result

    def _parse_node(self, indent: int):
        next_line = self._peek()
        assert next_line is not None
        if next_line[0] != indent:
            indent = next_line[0]
        content = _strip_comment(next_line[1]).strip()
        if content == "-" or content.startswith("- "):
            return self._parse_sequence(indent)
        return self._parse_mapping(indent)

    def _parse_mapping(self, indent: int) -> dict:
        result = {}
        while True:
            next_line = self._peek()
            if next_line is None:
                break
            line_indent, raw = next_line
            if line_indent != indent:
                break
            content = _strip_comment(raw).strip()
            if content == "-" or content.startswith("- "):
                break
            key, value = _split_key_value(content)
            self.index += 1
            self._assign(result, key, value, indent)
        return result

    def _assign(self, mapping: dict, key: str, value: str, key_indent: int) -> None:
        if value in ("|", "|-", "|+", ">", ">-", ">+"):
            mapping[key] = self._block_scalar(key_indent)
        elif value == "":
            child = self._peek()
            if child is not None and child[0] > key_indent:
                mapping[key] = self._parse_node(child[0])
            else:
                mapping[key] = None
        else:
            mapping[key] = _parse_scalar(value)

    def _parse_sequence(self, indent: int) -> list:
        result = []
        while True:
            next_line = self._peek()
            if next_line is None:
                break
            line_indent, raw = next_line
            if line_indent != indent:
                break
            content = _strip_comment(raw).strip()
            if not (content == "-" or content.startswith("- ")):
                break
            self.index += 1
            item_text = content[1:].strip()
            if not item_text:
                child = self._peek()
                if child is not None and child[0] > indent:
                    result.append(self._parse_node(child[0]))
                else:
                    result.append(None)
                continue
            if item_text.startswith(("{", "[")):
                result.append(_parse_scalar(item_text))
                continue
            try:
                key, value = _split_key_value(item_text)
            except ValueError:
                result.append(_parse_scalar(item_text))
                continue
            leading = len(raw) - len(raw.lstrip(" "))
            after_dash = raw[leading + 1 :]
            spaces = len(after_dash) - len(after_dash.lstrip(" "))
            key_indent = leading + 1 + spaces
            item = {}
            self._assign(item, key, value, key_indent)
            following = self._peek()
            if following is not None and following[0] == key_indent:
                item.update(self._parse_mapping(key_indent))
            result.append(item)
        return result

    def _block_scalar(self, parent_indent: int) -> str:
        block: list[str] = []
        while self.index < len(self.lines):
            raw = self.lines[self.index]
            if not raw.strip():
                block.append("")
                self.index += 1
                continue
            indent = len(raw) - len(raw.lstrip(" "))
            if indent <= parent_indent:
                break
            block.append(raw)
            self.index += 1
        indents = [len(line) - len(line.lstrip(" ")) for line in block if line.strip()]
        cut = min(indents) if indents else parent_indent + 2
        lines = [line[cut:] if len(line) >= cut else "" for line in block]
        while lines and lines[-1] == "":
            lines.pop()
        return "\n".join(lines)


def load_yaml(text: str):
    try:
        import yaml  # type: ignore[import-not-found]
    except ImportError:
        return _MiniYaml(text).parse()
    return yaml.safe_load(text)


def test_ci_yaml_parses_and_keeps_every_job_plus_docs():
    data = load_yaml(CI.read_text(encoding="utf-8"))
    assert isinstance(data, dict)
    jobs = data["jobs"]
    before = {
        "lint",
        "schema",
        "python",
        "rust",
        "linux-e2e",
        "swift",
        "install",
        "gitleaks",
        "audit",
        "workflows",
        "leak-scan",
        "dependency-review",
        "msi",
    }
    assert set(jobs) == before | {"docs"}
    docs_run = "\n".join(step.get("run", "") for step in jobs["docs"]["steps"])
    assert "python site/build.py" in docs_run
    assert "python scripts/check_public_brand.py" in docs_run


def test_makefile_has_a_visuals_target():
    makefile = (ROOT / "Makefile").read_text(encoding="utf-8")
    assert "visuals:" in makefile
    assert "scripts/render_visuals.py" in makefile
