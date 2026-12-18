"""The brain's folder in the user's home.

On Windows it is `%USERPROFILE%\\.heffy`: the folder a person sees in their
profile carries the product's name. Builds before the rename used
`%USERPROFILE%\\.freefall`; `migrate_legacy` moves what is in it into the
new folder once, when the app starts its brain. On macOS and Linux the folder
stays `~/.freefall`, which the macOS app also reads.

The acting lock (safety/acting.py), the control endpoint (server), the data
folder (config.data_dir) and the speech and wake models live here. The
Windows app guards the folder (clients/windows/src/datadir.rs) and finds the
models in it (clients/windows-app/src/controller/speech.rs).
"""

from __future__ import annotations

import os
import sys
from pathlib import Path

NAME = ".heffy" if sys.platform == "win32" else ".freefall"
LEGACY_NAME = ".freefall"


def home_dir() -> Path:
    """`~/.heffy` on Windows, `~/.freefall` elsewhere. Never creates it."""
    return Path.home() / NAME


def legacy_dir() -> Path | None:
    """The folder an older build on this computer used, when it is not the
    current one and exists (Windows only)."""
    if NAME == LEGACY_NAME:
        return None
    old = Path.home() / LEGACY_NAME
    return old if old.is_dir() and not old.is_symlink() and not _is_junction(old) else None


def migrate_legacy(home: Path | None = None) -> list[str]:
    """Windows: move what an older build kept in `~/.freefall` into
    `~/.heffy` (`_migrate`). A no-op elsewhere. Returns the names moved."""
    if NAME == LEGACY_NAME:
        return []
    return _migrate(Path.home() if home is None else home, LEGACY_NAME, NAME)


def moved_note(moved: list[str]) -> str:
    """The brain's log line after `migrate_legacy` moved something. It does not
    spell out the old folder's name, which carries the name of the project
    Heffy started from: the person sees only where things are now."""
    return f"moved {', '.join(moved)} from the folder an older version used to ~/{NAME}"


def _migrate(base: Path, old_name: str, new_name: str) -> list[str]:
    """Move each entry of `base/old_name` that `base/new_name` does not have
    yet into it, then remove the old folder when nothing is left in it. A
    name both folders hold stays where it is (the new one wins), and so does
    anything Windows will not move (a file an older brain still has open):
    the next start tries again. An old folder that is a link or a junction
    is left alone."""
    old, new = base / old_name, base / new_name
    try:
        if not old.is_dir() or old.is_symlink() or _is_junction(old):
            return []
        new.mkdir(mode=0o700, exist_ok=True)
        moved = []
        for entry in sorted(old.iterdir()):
            target = new / entry.name
            if target.exists() or target.is_symlink():
                continue
            try:
                os.rename(entry, target)
                moved.append(entry.name)
            except OSError:
                continue
        try:
            old.rmdir()  # only when empty
        except OSError:
            pass
        return moved
    except OSError:
        return []


def _is_junction(p: Path) -> bool:
    is_junction = getattr(p, "is_junction", None)
    return bool(is_junction and is_junction())
