"""One agent acts on this computer at a time.

A run that moves the pointer or types (CLI `run --live`, and any app or
`connect` session outside Dry-run and Guide) holds an exclusive lock on a
file at a fixed path in the user's home, whatever `data_dir` says. Another
run that would act while it is held refuses to start: two agents typing into
the same screen fight over it, and a model that types a Freefall command into
a terminal (public #63) cannot start a second agent behind the first one's
back, however the command was typed (in pieces, from shell history, through
an alias).

The lock is flock on macOS and Linux and msvcrt.locking on Windows. Both
belong to the open file, so a run that crashes or is killed lets go, and two
sessions in one brain exclude each other like two processes do. Windows
releases a killed process's byte-range locks a moment after the process is
gone (about 20 ms measured, longer on a busy machine), so there a held lock
is tried again for up to WINDOWS_RELEASE_S before the run refuses.
"""

from __future__ import annotations

import asyncio
import os
import time
from contextlib import asynccontextmanager, contextmanager
from pathlib import Path
from typing import AsyncIterator, Iterator

from ..product import name as product_name

try:
    import fcntl
except ImportError:  # Windows: msvcrt.locking below instead
    fcntl = None
try:
    import msvcrt
except ImportError:  # macOS and Linux: fcntl.flock above
    msvcrt = None

FILE_NAME = "acting.lock"
# Windows: how long a held lock is retried, for a holder that was just killed.
WINDOWS_RELEASE_S = 0.5
WINDOWS_RETRY_S = 0.01
MESSAGE = (
    "Another Freefall agent is acting on this computer. Stop it first (Esc twice, or Stop in the app), then try again."
)


class AgentActing(ValueError):
    """Another run holds the acting lock. A ValueError, so the control
    endpoint and MCP callers get its message, not "control request failed"."""

    def __init__(self, message: str = MESSAGE):
        super().__init__(message)


class LockUnavailable(AgentActing):
    """The lock file cannot be created or opened (a read-only home folder):
    the run refuses, since it could not tell whether another one acts."""

    def __init__(self, exc: OSError):
        why = exc.strerror or type(exc).__name__
        super().__init__(
            f"{product_name()} cannot create its acting lock ({why}), so it will not act. "
            "Check that your home folder is writable, then try again."
        )


def lock_path() -> Path:
    """Fixed per user: a run cannot pick another lock with --data-dir."""
    return Path.home() / ".freefall" / FILE_NAME


def _try_once(fd: int) -> bool:
    """One non-blocking try. Never sleeps."""
    if fcntl is not None:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return False
        return True
    if msvcrt is not None:
        os.lseek(fd, 0, os.SEEK_SET)
        try:
            msvcrt.locking(fd, msvcrt.LK_NBLCK, 1)
        except OSError:
            return False
        return True
    return True  # no lock call on this system


def _try_lock(fd: int) -> bool:
    """Blocking form, for threads with no event loop (the CLI)."""
    if msvcrt is None or fcntl is not None:
        return _try_once(fd)
    deadline = time.monotonic() + WINDOWS_RELEASE_S
    while not _try_once(fd):
        if time.monotonic() >= deadline:
            return False
        time.sleep(WINDOWS_RETRY_S)
    return True


async def _try_lock_async(fd: int) -> bool:
    """The Windows retry without blocking the brain's event loop: a held
    lock (a holder just killed, or another process holding it on purpose)
    waits with asyncio.sleep, so every other session keeps running."""
    if msvcrt is None or fcntl is not None:
        return _try_once(fd)
    deadline = time.monotonic() + WINDOWS_RELEASE_S
    while not _try_once(fd):
        if time.monotonic() >= deadline:
            return False
        await asyncio.sleep(WINDOWS_RETRY_S)
    return True


def _open_lock() -> int:
    path = lock_path()
    try:
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        return os.open(path, os.O_CREAT | os.O_RDWR, 0o600)
    except OSError as exc:
        raise LockUnavailable(exc) from None


def _release(fd: int) -> None:
    try:
        if fcntl is None and msvcrt is not None:
            os.lseek(fd, 0, os.SEEK_SET)
            msvcrt.locking(fd, msvcrt.LK_UNLCK, 1)
    finally:
        os.close(fd)  # closing releases a flock


@contextmanager
def acting() -> Iterator[None]:
    """Hold the acting lock for the block; AgentActing at once if another run
    holds it, LockUnavailable if the lock file cannot be opened. Blocks up to
    WINDOWS_RELEASE_S on Windows: inside the brain's event loop use
    `acting_async`."""
    fd = _open_lock()
    try:
        if not _try_lock(fd):
            raise AgentActing()
    except BaseException:
        os.close(fd)
        raise
    try:
        yield
    finally:
        _release(fd)


@asynccontextmanager
async def acting_async() -> AsyncIterator[None]:
    """`acting` for coroutines: the same lock, retried without blocking."""
    fd = _open_lock()
    try:
        if not await _try_lock_async(fd):
            raise AgentActing()
    except BaseException:
        os.close(fd)
        raise
    try:
        yield
    finally:
        _release(fd)
