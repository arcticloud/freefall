"""Cargo's two bin artifacts and app resources for offline staging tests."""

import json
import shutil
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
# build-msi.ps1 reads the release version from these before it builds.
VERSION_FILES = ("clients/Cargo.toml", "pyproject.toml", "src/freefall/__init__.py")


def cargo_messages(root: Path) -> Path:
    """Also copies the files that carry the version into the checkout `root`."""
    for name in VERSION_FILES:
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(REPO / name, root / name)
    out = root / "clients/target/release"
    out.mkdir(parents=True)
    messages = []
    for name in ("freefall-windows", "heffy"):
        exe = out / f"{name}.exe"
        exe.write_bytes(b"fixture")
        messages.append(
            {
                "reason": "compiler-artifact",
                "target": {"name": name, "kind": ["bin"]},
                "executable": str(exe),
                "package_id": name,
            }
        )
    for name in ("freefall.ico", "freefall-app.res"):
        (out / name).write_bytes(b"fixture")
    messages.append({"reason": "build-script-executed", "package_id": "heffy", "out_dir": str(out)})
    log = root / "cargo.jsonl"
    log.write_text("".join(json.dumps(m) + "\n" for m in messages), encoding="ascii")
    return log
