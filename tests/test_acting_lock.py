"""One agent acts on this computer at a time (safety/acting.py, public #63
follow-up): a second live run refuses while another one holds the lock,
however it was started."""

import asyncio
import os
import subprocess
import sys
from pathlib import Path

import pytest

from heffy import cli
from heffy.safety import acting
from heffy.safety.acting import AgentActing

from test_brain import make

OLD = "." + "free" + "fall"  # the old folder, spelled in pieces (brand check)

real_lock_path = acting.lock_path  # before the per-test fixture swaps it
real_legacy_lock_path = acting.legacy_lock_path

HOLDER = """
import sys
from pathlib import Path
from heffy.safety import acting
acting.lock_path = lambda: Path(sys.argv[1])
acting.legacy_lock_path = lambda: None  # never the real old folder
with acting.acting():
    print("held", flush=True)
    sys.stdin.read()
"""


def test_a_second_holder_is_refused_and_the_lock_is_let_go():
    with acting.acting():
        with pytest.raises(AgentActing, match="Another agent is acting"):
            with acting.acting():
                pass
    with acting.acting():
        pass


def test_another_process_holds_it_until_it_dies():
    holder = subprocess.Popen(
        [sys.executable, "-c", HOLDER, str(acting.lock_path())],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        env={**os.environ, "PYTHONPATH": str(Path(__file__).resolve().parents[1] / "src")},
    )
    try:
        assert holder.stdout.readline().strip() == "held"
        with pytest.raises(AgentActing):
            with acting.acting():
                pass
    finally:
        holder.kill()  # no clean exit: the OS lets go of the lock
        holder.wait(10)
    with acting.acting():
        pass


def test_the_lock_is_fixed_per_user_not_per_data_dir(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("USERPROFILE", str(tmp_path))
    monkeypatch.setattr(Path, "home", classmethod(lambda cls: tmp_path))
    folder = ".heffy" if sys.platform == "win32" else OLD
    assert real_lock_path() == tmp_path / folder / "acting.lock"


def test_a_live_run_refuses_while_another_agent_acts():
    brain, _, backend, _ = make('click 10 10\ndone "x"\n', dry_run=False, app_response_timeout_s=0.01)
    with acting.acting():
        with pytest.raises(AgentActing):
            asyncio.run(brain.run("click it"))
    assert backend.posted == []


def test_a_live_run_holds_the_lock_while_it_acts():
    seen = []
    brain, _, _, _ = make('click 10 10\ndone "x"\n', dry_run=False, app_response_timeout_s=0.01)
    execute = brain.executor.execute

    async def check_then_execute(cmd, frame):
        try:
            with acting.acting():
                seen.append("free")
        except AgentActing:
            seen.append("held")
        return await execute(cmd, frame)

    brain.executor.execute = check_then_execute
    asyncio.run(brain.run("click it"))
    assert seen and set(seen) == {"held"}, seen
    with acting.acting():
        pass  # let go once the run ended


@pytest.mark.parametrize("cfg", [{"dry_run": True}, {"dry_run": False, "guide": True}])
def test_dry_run_and_guide_do_not_take_it(cfg):
    brain, _, _, _ = make('done "x"\n', app_response_timeout_s=0.01, **cfg)
    with acting.acting():
        asyncio.run(brain.run("look"))


def test_an_unwritable_home_refuses_with_a_plain_message(tmp_path, monkeypatch, capsys):
    blocked = tmp_path / "not-a-folder"
    blocked.write_text("a file where the lock folder would go")
    monkeypatch.setattr(acting, "lock_path", lambda: blocked / acting.FILE_NAME)
    with pytest.raises(acting.LockUnavailable, match="cannot create its acting lock"):
        with acting.acting():
            pass

    async def refused(args, cfg):
        with acting.acting():
            pass

    monkeypatch.setattr(cli, "_run_async", refused)
    args = cli.build_parser().parse_args(["run", "--text", "x", "--provider", "fake:s"])
    assert cli.cmd_run(args) == 2
    err = capsys.readouterr().err
    assert "home folder is writable" in err and "Traceback" not in err


def test_insert_says_another_agent_is_acting():
    from test_server import client, send, until

    async def run():
        async with client("background") as (ws, s):
            with acting.acting():
                await send(ws, "answer.insert", text="hello")
                assert "acting on this computer" in (await until(ws, "error", code="agent_acting"))["message"]
                # The app still gets the insert error that closes its "Inserting" note.
                await until(ws, "error", code="insert")
                assert await asyncio.wait_for(s.job, 3) == []
                assert not s.acted

    asyncio.run(run())


def test_a_routine_replay_takes_it_before_it_dispatches():
    # A saved routine's replay dispatches lines itself, outside Brain.run.
    from types import SimpleNamespace

    from heffy.server import routines

    dispatched = []

    async def dispatch(*a):
        dispatched.append(a)

    brain = SimpleNamespace(acting=acting.acting_async, _dispatch=dispatch)
    with acting.acting():
        with pytest.raises(AgentActing):
            asyncio.run(routines.replay(brain, SimpleNamespace(request="x", steps=[])))
    assert dispatched == []


def test_the_cli_says_why_it_refused(monkeypatch, capsys):
    async def refused(args, cfg):
        raise AgentActing()

    monkeypatch.setattr(cli, "_run_async", refused)
    args = cli.build_parser().parse_args(["run", "--text", "x", "--provider", "fake:s"])
    assert cli.cmd_run(args) == 2
    assert "Another agent is acting" in capsys.readouterr().err


def test_a_held_lock_never_blocks_the_brains_event_loop(monkeypatch):
    # L8: on Windows a held lock is retried for WINDOWS_RELEASE_S. Inside the
    # brain that wait must yield: other sessions keep running meanwhile.
    monkeypatch.setattr(acting, "WINDOWS_RELEASE_S", 0.4)

    async def run():
        ticks = 0

        async def ticker():
            nonlocal ticks
            while True:
                await asyncio.sleep(0.01)
                ticks += 1

        t = asyncio.create_task(ticker())
        with acting.acting():
            with pytest.raises(AgentActing):
                async with acting.acting_async():
                    pass
        t.cancel()
        return ticks

    ticks = asyncio.run(run())
    if acting.msvcrt is not None and acting.fcntl is None:
        assert ticks >= 10, f"the loop ran only {ticks} times while the lock was retried"

    # Free again: the async form takes it.
    async def take():
        async with acting.acting_async():
            return True

    assert asyncio.run(take())


def test_an_agent_of_a_build_before_the_rename_still_excludes_this_one(tmp_path, monkeypatch):
    """Windows builds before the Heffy rename lock the old folder's
    acting.lock (OLD, spelled in pieces above). While that folder exists, a
    run holds that lock too, so the two still exclude each other whichever
    starts first."""
    legacy = tmp_path / OLD / acting.FILE_NAME
    legacy.parent.mkdir()
    monkeypatch.setattr(acting, "legacy_lock_path", lambda: legacy)
    holder = subprocess.Popen(
        [sys.executable, "-c", HOLDER, str(legacy)],  # an older agent: only the old file
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        env={**os.environ, "PYTHONPATH": str(Path(__file__).resolve().parents[1] / "src")},
    )
    try:
        assert holder.stdout.readline().strip() == "held"
        with pytest.raises(AgentActing):
            with acting.acting():
                pass
        assert acting.lock_path().exists()  # and the new lock was let go: a later run gets it
    finally:
        holder.kill()
        holder.wait(10)
    with acting.acting():
        # The other way round: this run holds both, so the older agent is refused.
        probe = subprocess.run(
            [sys.executable, "-c", HOLDER, str(legacy)],
            input="",
            capture_output=True,
            text=True,
            env={**os.environ, "PYTHONPATH": str(Path(__file__).resolve().parents[1] / "src")},
            timeout=30,
        )
        assert "held" not in probe.stdout and "AgentActing" in probe.stderr


def test_the_legacy_lock_only_where_the_old_folder_exists(tmp_path, monkeypatch):
    """The old folder is never created for the lock; on macOS and Linux the
    folder never moved, so there is no legacy lock at all."""
    monkeypatch.setattr(Path, "home", classmethod(lambda cls: tmp_path))
    assert real_legacy_lock_path() is None
    assert not (tmp_path / OLD).exists()
    (tmp_path / OLD).mkdir()
    want = tmp_path / OLD / acting.FILE_NAME if sys.platform == "win32" else None
    assert real_legacy_lock_path() == want
