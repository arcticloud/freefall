"""Built-in updates on the Windows path: the brain command the Windows app runs.

The app (clients/windows-app/src/update/mod.rs) runs the installed brain as
`python -I -B -u -X utf8 -m freefall.cli update check|download --json
[--progress] --current X --platform windows-x64 [--to DIR]` with the helper
environment, and reads one JSON object. These tests run exactly that command
against a fake GitHub on 127.0.0.1 (tests/fake_github.py) and prove each
trust rule of update.py on that path: a signed manifest, no downgrade, the
SHA-256, the size cap, GitHub hosts only, and no proxy from the
environment. The answers are kept in tests/fixtures/update-windows/, which
the app's own tests parse (update/tests.rs, `the_brains_real_answers_parse`), so
both sides read the same words.

Set HEFFY_WRITE_UPDATE_FIXTURES=1 to write the fixtures again.
"""

from __future__ import annotations

import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).parent))

from fake_github import NAMES, FakeGitHub, keygen, keys_json, manifest_for, sign, write_release  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "tests/fixtures/update-windows"
MSI = b"fake msi bytes " * 4000
NAME = NAMES["windows-x64"]
# A port nothing listens on: a client that used these would fail to connect.
DEAD_PROXY = "http://127.0.0.1:9"


@pytest.fixture
def key(tmp_path):
    priv, pub = keygen()
    keys = tmp_path / "keys.json"
    keys.write_text(keys_json(pub))
    return priv, keys


@pytest.fixture
def feed_dir(tmp_path):
    d = tmp_path / "feed"
    d.mkdir()
    return d


@pytest.fixture
def gh(feed_dir):
    with FakeGitHub(feed_dir) as fake:
        yield fake


def brain(
    gh, keys: Path, *args: str, current: str = "0.2.0", to: Path | None = None, at: Path | None = None
) -> tuple[int, dict, str]:
    """The app's command and environment (brainhost::helper_env: the system
    folders, no key, no owner token), plus a dead proxy in every proxy
    variable and the loopback test feed (honoured for 127.0.0.1 only).
    `to`: a download (the app keeps the signed manifest beside the file);
    `at`: the folder `update verify` checks."""
    cmd = [sys.executable, "-I", "-B", "-u", "-X", "utf8", "-m", "freefall.cli", "update", *args]
    cmd += ["--json", "--current", current, "--platform", "windows-x64"]
    if to is not None:
        cmd += ["--progress", "--keep-manifest", "--to", str(to)]
    if at is not None:
        cmd += ["--dir", str(at)]
    env = {
        k: v
        for k, v in os.environ.items()
        if k.upper()
        in ("SYSTEMROOT", "WINDIR", "PATH", "TEMP", "TMP", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "HOME")
    }
    for proxy in ("HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "https_proxy", "http_proxy", "all_proxy"):
        env[proxy] = DEAD_PROXY
    env.update(
        PYTHONUNBUFFERED="1",
        PYTHONUTF8="1",
        FREEFALL_UPDATE_TEST_FEED=gh.base,
        FREEFALL_UPDATE_TEST_KEYS=str(keys),
    )
    p = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", env=env, timeout=60)
    lines = [line for line in p.stdout.splitlines() if line.startswith("{")]
    assert len(lines) == 1, (p.stdout, p.stderr)
    return p.returncode, json.loads(lines[0]), p.stderr


def keep(name: str, answer: dict, gh, to: Path | None = None) -> None:
    """Writes or compares tests/fixtures/update-windows/<name>.json, with the
    fake GitHub's address, the machine's own folder and the hash replaced by
    the real ones' shape."""
    a = json.loads(json.dumps(answer).replace(gh.base, "https://github.com"))
    if "path" in a:
        assert to is not None and Path(a["path"]) == to / NAME
        a["path"] = "C:\\Users\\you\\AppData\\Local\\Heffy\\updates\\" + NAME
    if isinstance(a.get("asset"), dict):
        a["asset"]["sha256"] = "0" * 64
        a["asset"]["size"] = len(MSI)
    text = json.dumps(a, sort_keys=True) + "\n"
    f = FIXTURES / f"{name}.json"
    if os.environ.get("HEFFY_WRITE_UPDATE_FIXTURES") == "1":
        FIXTURES.mkdir(parents=True, exist_ok=True)
        f.write_text(text, encoding="utf-8", newline="\n")
    assert f.read_text(encoding="utf-8") == text, f"{f.name} differs from what the brain says now"


def test_a_signed_newer_release_is_offered_and_downloaded(gh, feed_dir, key, tmp_path):
    priv, keys = key
    write_release(feed_dir, "0.3.0", {"windows-x64": MSI}, priv)
    code, out, _ = brain(gh, keys, "check")
    assert code == 0 and out["status"] == "available" and out["platform"] == "windows-x64"
    assert out["asset"] == {
        "name": NAME,
        "size": len(MSI),
        "sha256": hashlib.sha256(MSI).hexdigest(),
        "publisher": None,
        "team_id": None,
    }
    keep("available", out, gh)
    to = tmp_path / "updates"
    code, out, err = brain(gh, keys, "download", to=to)
    assert code == 0 and out["status"] == "downloaded"
    assert (to / NAME).read_bytes() == MSI
    assert sorted(p.name for p in to.iterdir()) == sorted([NAME, "heffy-update.json", "heffy-update.json.sig"])
    # Progress for the panel, on stderr.
    assert any(json.loads(line).get("total") == len(MSI) for line in err.splitlines() if line.startswith("{"))
    keep("downloaded", out, gh, to)
    # Every request went to the fake GitHub, none to the dead proxy.
    assert gh.requests and all(r[1].startswith(("/api/", "/arcticloud/heffy/")) for r in gh.requests)


def test_a_manifest_not_signed_by_the_key_is_refused(gh, feed_dir, key, tmp_path):
    priv, keys = key
    other, _ = keygen()
    write_release(feed_dir, "0.3.0", {"windows-x64": MSI}, other)
    code, out, _ = brain(gh, keys, "check")
    assert code == 1 and out["status"] == "error" and "not signed by Heffy's update key" in out["error"]
    keep("error-signature", out, gh)
    to = tmp_path / "updates"
    code, out, _ = brain(gh, keys, "download", to=to)
    assert code == 1 and (not to.exists() or not any(to.iterdir()))


def test_a_changed_manifest_is_refused(gh, feed_dir, key):
    priv, keys = key
    d = write_release(feed_dir, "0.3.0", {"windows-x64": MSI}, priv)
    m = json.loads((d / "heffy-update.json").read_text())
    m["assets"]["windows-x64"]["sha256"] = hashlib.sha256(b"evil").hexdigest()
    (d / "heffy-update.json").write_text(json.dumps(m))
    code, out, _ = brain(gh, keys, "check")
    assert code == 1 and "not signed" in out["error"]


@pytest.mark.parametrize("current", ["0.3.0", "0.4.0"])
def test_never_a_downgrade_or_the_same_version(gh, feed_dir, key, current):
    priv, keys = key
    write_release(feed_dir, "0.3.0", {"windows-x64": MSI}, priv)
    code, out, _ = brain(gh, keys, "check", current=current)
    assert code == 0 and out["status"] == "up_to_date"
    if current == "0.3.0":
        keep("up_to_date", out, gh)


def test_a_signed_manifest_claiming_an_older_version_is_refused(gh, feed_dir, key):
    priv, keys = key
    # The release is tagged v0.3.0, its signed manifest says 0.1.0.
    manifest = (json.dumps(manifest_for("0.1.0", {"windows-x64": MSI})) + "\n").encode()
    write_release(feed_dir, "0.3.0", {"windows-x64": MSI}, priv, manifest=manifest, signature=sign(priv, manifest))
    code, out, _ = brain(gh, keys, "check")
    assert code == 1 and out["status"] == "error"


def test_an_installer_whose_hash_differs_is_refused_and_deleted(gh, feed_dir, key, tmp_path):
    priv, keys = key
    d = write_release(feed_dir, "0.3.0", {"windows-x64": MSI}, priv)
    (d / NAME).write_bytes(MSI[:-1] + b"X")  # same size, other bytes
    to = tmp_path / "updates"
    code, out, _ = brain(gh, keys, "download", to=to)
    assert code == 1 and "SHA-256" in out["error"]
    assert not any(to.iterdir())


def test_an_installer_larger_than_the_manifest_is_refused_and_deleted(gh, feed_dir, key, tmp_path):
    priv, keys = key
    d = write_release(feed_dir, "0.3.0", {"windows-x64": MSI}, priv)
    (d / NAME).write_bytes(MSI + b"more")
    to = tmp_path / "updates"
    code, out, _ = brain(gh, keys, "download", to=to)
    assert code == 1 and "larger than the signed manifest" in out["error"]
    assert not any(to.iterdir())


@pytest.mark.parametrize(
    "location", ["https://evil.example/Heffy.msi", "http://203.0.113.9/Heffy.msi", "file:///C:/Windows/notepad.exe"]
)
def test_a_redirect_away_from_github_is_refused(gh, feed_dir, key, tmp_path, location):
    priv, keys = key
    write_release(feed_dir, "0.3.0", {"windows-x64": MSI}, priv)
    gh.redirects[NAME] = location
    to = tmp_path / "updates"
    code, out, _ = brain(gh, keys, "download", to=to)
    assert code == 1 and "updates come only from GitHub" in out["error"]
    assert not any(to.iterdir())


def test_no_key_in_the_build_means_no_request(gh, feed_dir, key, tmp_path):
    priv, _ = key
    write_release(feed_dir, "0.3.0", {"windows-x64": MSI}, priv)
    empty = tmp_path / "none.json"
    empty.write_text(json.dumps({"schema": 1, "keys": []}))
    code, out, _ = brain(gh, empty, "check")
    assert code == 0 and out["status"] == "no_key" and gh.requests == []
    keep("no_key", out, gh)


def test_a_release_without_a_windows_build(gh, feed_dir, key):
    priv, keys = key
    write_release(feed_dir, "0.3.0", {"macos-arm64": MSI}, priv)
    code, out, _ = brain(gh, keys, "check")
    assert code == 0 and out["status"] == "no_build"


def test_the_app_runs_the_same_command():
    """The arguments in update/mod.rs are the ones these tests run."""
    src = "".join((ROOT / "clients/windows-app/src/update/mod.rs").read_text(encoding="utf-8").split())
    assert '["update","check","--json","--current",current,"--platform",PLATFORM,]' in src
    assert (
        '["update","download","--json","--progress","--keep-manifest","--current",current,"--platform",PLATFORM,]'
        in src
    )
    assert '["update","verify","--json","--current",current,"--platform",PLATFORM,]' in src
    assert 'pubconstPLATFORM:&str="windows-x64";' in src


# ------------------------------------------------- the check before installing
def downloaded(gh, feed_dir, key, tmp_path, version="0.3.0"):
    priv, keys = key
    write_release(feed_dir, version, {"windows-x64": MSI}, priv)
    to = tmp_path / "updates"
    code, out, _ = brain(gh, keys, "download", to=to)
    assert code == 0 and out["status"] == "downloaded", out
    return to, keys


def test_verify_accepts_the_kept_download_without_asking_github(gh, feed_dir, key, tmp_path):
    to, keys = downloaded(gh, feed_dir, key, tmp_path)
    before = len(gh.requests)
    code, out, _ = brain(gh, keys, "verify", at=to)
    assert code == 0 and out["status"] == "verified", out
    assert (out["version"], out["platform"], out["asset"]["name"]) == ("0.3.0", "windows-x64", NAME)
    assert out["asset"]["sha256"] == hashlib.sha256(MSI).hexdigest() and out["asset"]["size"] == len(MSI)
    assert out["path"] == str(to / NAME)
    assert len(gh.requests) == before, "verify reads the folder only"
    keep("verified", out, gh, to)


def _tamper_manifest(to, key):
    m = json.loads((to / "heffy-update.json").read_text())
    m["version"], m["tag"] = "9.9.9", "v9.9.9"
    (to / "heffy-update.json").write_text(json.dumps(m))


def _other_key(to, key):
    other, _ = keygen()
    (to / "heffy-update.json.sig").write_bytes(sign(other, (to / "heffy-update.json").read_bytes()))


def _swap_installer(to, key):
    (to / NAME).write_bytes(MSI[:-1] + b"X")


def _longer_installer(to, key):
    (to / NAME).write_bytes(MSI + b"X")


def _no_signature(to, key):
    (to / "heffy-update.json.sig").unlink()


def _planted_ready_file(to, key):
    """What a process of the same user can write: a ready.json and an MSI of
    its own, with a manifest it made up. Only the signature decides."""
    (to / NAME).write_bytes(b"another package")
    m = manifest_for("9.9.9", {"windows-x64": b"another package"})
    (to / "heffy-update.json").write_text(json.dumps(m))
    (to / "ready.json").write_text(json.dumps({"version": "9.9.9", "name": NAME, "sha256": "0" * 64, "size": 15}))


@pytest.mark.parametrize(
    "spoil, said",
    [
        (_tamper_manifest, "not signed by Heffy's update key"),
        (_other_key, "not signed by Heffy's update key"),
        (_swap_installer, "does not match the signed manifest"),
        (_longer_installer, "does not match the signed manifest"),
        (_no_signature, "signed manifest is missing"),
        (_planted_ready_file, "not signed by Heffy's update key"),
    ],
)
def test_verify_refuses_anything_the_key_did_not_sign(gh, feed_dir, key, tmp_path, spoil, said):
    to, keys = downloaded(gh, feed_dir, key, tmp_path)
    spoil(to, key)
    code, out, _ = brain(gh, keys, "verify", at=to)
    assert code == 1 and out["status"] == "error" and said in out["error"], out


def test_verify_refuses_a_version_that_is_not_newer_than_the_installed_one(gh, feed_dir, key, tmp_path):
    to, keys = downloaded(gh, feed_dir, key, tmp_path)
    for installed in ("0.3.0", "0.4.0"):
        code, out, _ = brain(gh, keys, "verify", at=to, current=installed)
        assert code == 1 and "not newer than the installed Heffy" in out["error"]


def test_verify_without_a_key_in_the_build_refuses(gh, feed_dir, key, tmp_path):
    to, _ = downloaded(gh, feed_dir, key, tmp_path)
    empty = tmp_path / "none.json"
    empty.write_text(json.dumps({"schema": 1, "keys": []}))
    code, out, _ = brain(gh, empty, "verify", at=to)
    assert code == 1 and "no update key" in out["error"]


# ------------------------------------------------------------------ the proxy
def test_https_to_github_never_goes_through_a_proxy(monkeypatch):
    """The real path to GitHub is HTTPS: with every proxy variable set,
    update._open still connects straight to the GitHub host, never through
    a tunnel (http.client's set_tunnel), and with Heffy's TLS context."""
    from freefall import update

    for proxy in ("HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "https_proxy", "http_proxy", "all_proxy"):
        monkeypatch.setenv(proxy, DEAD_PROXY)
    made = []

    class Conn:
        def __init__(self, host, port=None, timeout=None, context=None):
            made.append({"host": host, "port": port, "context": context, "tunnel": None})

        def set_tunnel(self, host, port=None, headers=None):
            made[-1]["tunnel"] = (host, port)

        def putrequest(self, *a, **k):
            raise OSError("stop here")

        def close(self):
            pass

    monkeypatch.setattr(update.http.client, "HTTPSConnection", Conn)
    monkeypatch.setattr(update.http.client, "HTTPConnection", Conn)
    with pytest.raises(update.UpdateError):
        update._open(update.Feed(), "https://api.github.com/repos/arcticloud/heffy/releases", "application/json", 5)
    assert made == [{"host": "api.github.com", "port": None, "context": made[0]["context"], "tunnel": None}]
    assert made[0]["context"] is not None


# R1-5: the three files are opened as themselves; a link in their place is refused, never followed.
def _link_in_place(to, name, target):
    (to / name).unlink()
    try:
        os.symlink(target, to / name)
    except OSError:
        pytest.skip("no right to make a symbolic link here")


@pytest.mark.parametrize("name", ["heffy-update.json", "heffy-update.json.sig", NAME])
@pytest.mark.parametrize("where", ["a real copy", "a network share"])
def test_r1_5_verify_never_follows_a_link_to_a_file_or_a_share(gh, feed_dir, key, tmp_path, name, where):
    import time

    to, keys = downloaded(gh, feed_dir, key, tmp_path)
    if where == "a real copy":
        elsewhere = tmp_path / "elsewhere"
        elsewhere.write_bytes((to / name).read_bytes())
        target = str(elsewhere)
    else:
        # A server Windows would try to sign in to: reaching it is the harm.
        target = "\\\\192.0.2.1\\heffy-update\\" + name
    _link_in_place(to, name, target)
    before = len(gh.requests)
    started = time.monotonic()
    code, out, _ = brain(gh, keys, "verify", at=to)
    assert code == 1 and out["status"] == "error" and "link" in out["error"], out
    assert time.monotonic() - started < 5, "nothing waited for a network share"
    assert len(gh.requests) == before


# G4: an installer that cannot be opened as a file (a folder in its place) is a
# JSON error from verify, never a traceback.
def test_g4_verify_names_an_installer_it_cannot_open(gh, feed_dir, key, tmp_path):
    to, keys = downloaded(gh, feed_dir, key, tmp_path)
    (to / NAME).unlink()
    (to / NAME).mkdir()
    code, out, err = brain(gh, keys, "verify", at=to)
    assert code == 1 and out["status"] == "error", (out, err)
    assert "Traceback" not in err
