"""The brain's folder in the user's home.

On Windows it is `%USERPROFILE%\\.heffy`; on macOS and Linux it is
`~/.free` + `fall` (the project Heffy started from), which the macOS app also reads. The folder a person sees in
their profile carries the product's name. Builds before the Heffy rename on
Windows kept their files in the folder of the project Heffy started from; `migrate_legacy`
moves what is in it into the new folder once, when the app starts its brain.

The acting lock (safety/acting.py), the control endpoint (server), the data
folder (config.data_dir) and the speech and wake models live here. The
Windows app guards the folder (clients/windows/src/datadir.rs) and finds the
models in it (clients/windows-app/src/controller/speech.rs).
"""

from __future__ import annotations

import os
import stat
import sys
import tempfile
from pathlib import Path

NAME = ".heffy" if sys.platform == "win32" else "." + "free" + "fall"
LEGACY_NAME = "." + "free" + "fall"  # what a Windows build from before the rename used
HOME_ACCESS_EXIT = 73  # brainhost.rs
HOME_ERROR_EXIT = 74
# The command line and the brain never act with administrator rights: a
# start refused for elevation exits with this code, distinct from the usage
# and configuration code 2.
ELEVATED_EXIT = 77


class ElevatedProcessError(OSError):
    pass


class HomeWriteError(OSError):
    def __init__(self, directory: Path, cause: OSError):
        self.repairable = isinstance(cause, PermissionError) or getattr(cause, "winerror", None) == 5
        super().__init__(f'Heffy could not write to its data folder at "{directory}". {cause}')


def require_normal_user() -> None:
    if sys.platform != "win32":
        return
    from ._win32 import process_elevated

    try:
        elevated = process_elevated()
    except OSError as exc:
        raise ElevatedProcessError(f"Heffy could not check its Windows permissions. {exc}") from exc
    if elevated:
        raise ElevatedProcessError("Heffy is running as administrator. Open Heffy from the Start menu with your usual permissions.")


def home_dir() -> Path:
    """`~/.heffy` in the user's home. Never creates it."""
    return Path.home() / NAME


def ensure_home(directory: Path | None = None) -> Path:
    directory = home_dir() if directory is None else directory
    if sys.platform != "win32":
        directory.mkdir(mode=0o700, exist_ok=True)
        return directory

    from ._win32 import create_private_directory, home_directory_problem

    require_normal_user()
    try:
        create_private_directory(str(directory))
    except FileExistsError:
        info = directory.lstat()
        reparse = getattr(info, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400)
        if not stat.S_ISDIR(info.st_mode) or reparse:
            raise OSError("The path must be a folder in your profile, with no link or junction.") from None
        # A folder made by an older build (or by hand) may exist with a broad
        # ACL. Writing to it can succeed while anyone else can read its
        # control token, so check privacy too and make the failure repairable.
        if problem := home_directory_problem(str(directory)):
            raise PermissionError(
                f'Heffy could not verify that its data folder at "{directory}" is private: {problem} '
                "Heffy can repair its folder permissions."
            ) from None
    return directory


def mkdir_private(directory: Path, *, mode: int = 0o700) -> None:
    """Use the private Windows home ACL even when a nested folder is made first."""
    if sys.platform == "win32":
        root = home_dir()
        if directory.is_relative_to(root):
            ensure_home(root)
            if directory != root:
                directory.mkdir(parents=True, exist_ok=True)
            return
    directory.mkdir(mode=mode, parents=True, exist_ok=True)


def check_writable() -> None:
    """Probe the same directory and file operations the control endpoint needs."""
    directory = home_dir()
    try:
        ensure_home(directory)
        with tempfile.NamedTemporaryFile(dir=directory, prefix=".heffy-write-") as probe:
            probe.write(b"\0")
    except ElevatedProcessError:
        raise
    except OSError as exc:
        raise HomeWriteError(directory, exc) from exc


def legacy_dir() -> Path | None:
    """The folder an older build on this computer used, when it is not the
    current one and exists (Windows only)."""
    if NAME == LEGACY_NAME:
        return None
    old = Path.home() / LEGACY_NAME
    return old if old.is_dir() and not old.is_symlink() and not _is_junction(old) else None


def migrate_legacy(home: Path | None = None) -> list[str]:
    """Windows: move what an older build kept in the folder of the project
    Heffy started from into `~/.heffy` (`_migrate`). A no-op elsewhere.
    Returns the names moved."""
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
        ensure_home(new)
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
