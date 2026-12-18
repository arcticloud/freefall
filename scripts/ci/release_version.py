"""One version for a release. Stdlib only.

    python scripts/ci/release_version.py [v0.3.0]

heffy.exe takes its version from the Cargo workspace (clients/Cargo.toml) and
compares updates against it; the brain's is in pyproject.toml and
src/freefall/__init__.py; the MSI's ProductVersion comes from the tag. All of
them must be the same, or an installed 0.3.0 that calls itself 0.2.0 would
download and offer 0.3.0 again every day. Prints the version, or says what
differs and fails. build-msi.ps1 makes the same check before it builds.
"""

from __future__ import annotations

import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SEMVER = re.compile(r"(0|[1-9]\d{0,5})\.(0|[1-9]\d{0,5})\.(0|[1-9]\d{0,5})")


def tree_versions(root: Path = ROOT) -> dict[str, str]:
    cargo = tomllib.loads((root / "clients" / "Cargo.toml").read_text(encoding="utf-8"))
    project = tomllib.loads((root / "pyproject.toml").read_text(encoding="utf-8"))
    init = (root / "src" / "freefall" / "__init__.py").read_text(encoding="utf-8")
    m = re.search(r'^__version__\s*=\s*"([^"]+)"', init, re.M)
    return {
        "clients/Cargo.toml": str(cargo.get("workspace", {}).get("package", {}).get("version", "")),
        "pyproject.toml": str(project.get("project", {}).get("version", "")),
        "src/freefall/__init__.py": m.group(1) if m else "",
    }


def problems(tag: str | None, root: Path = ROOT) -> list[str]:
    found = tree_versions(root)
    out = []
    if len(set(found.values())) != 1:
        out.append("the versions differ: " + ", ".join(f"{k} {v or 'none'}" for k, v in found.items()))
    version = next(iter(found.values()))
    if not SEMVER.fullmatch(version):
        out.append(f"{version!r} is not MAJOR.MINOR.PATCH")
    if tag is not None and tag.removeprefix("v") != version:
        out.append(
            f"the tag {tag} is not the version in the tree ({version}): "
            "raise clients/Cargo.toml, pyproject.toml and src/freefall/__init__.py together"
        )
    return out


def main(argv: list[str]) -> int:
    tag = argv[0] if argv else None
    bad = problems(tag)
    if bad:
        for b in bad:
            print(f"release_version: {b}", file=sys.stderr)
        return 1
    print(next(iter(tree_versions().values())))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
