"""scripts/release-sign-manifest.py: the key is made once outside the repo, the
manifest it signs is the one an installed Heffy accepts, and nothing it
refuses gets written. Every key here is a throwaway made by the test."""

from __future__ import annotations

import base64
import hashlib
import importlib.util
import json
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "release-sign-manifest.py"
sys.path.insert(0, str(Path(__file__).parent))

from fake_github import FakeGitHub, write_release  # noqa: E402
from freefall import update  # noqa: E402
from freefall.update import Feed, UpdateError  # noqa: E402

spec = importlib.util.spec_from_file_location("release_sign_manifest", SCRIPT)
rsm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rsm)

PASS = "correct horse battery staple"
MSI = b"fake msi bytes " * 4000


@pytest.fixture
def secret(monkeypatch):
    monkeypatch.setenv(rsm.PASSPHRASE_ENV, PASS)


@pytest.fixture
def made(tmp_path, secret, capsys):
    """A throwaway key pair, a key list with it, and a fake MSI."""
    private = tmp_path / "keys" / "update-key.pem"
    assert rsm.main(["keygen", "--private", str(private), "--id", "test-1"]) == 0
    out = capsys.readouterr().out
    entry = json.loads(out[out.index("{") :])
    keys = tmp_path / "update_keys.json"
    keys.write_text(json.dumps({"schema": 1, "keys": [entry]}))
    msi = tmp_path / "build" / "Heffy-windows-x64.msi"
    msi.parent.mkdir()
    msi.write_bytes(MSI)
    return private, keys, msi, entry


def sign(private, keys, msi, out, *extra) -> int:
    args = ["sign", "--version", "0.3.0", "--windows", str(msi), "--key", str(private)]
    args += ["--keys", str(keys), "--out", str(out), "--published", "2026-12-20T10:00:00Z", *extra]
    return rsm.main(args)


def test_keygen_writes_an_encrypted_key_and_prints_the_public_entry(made):
    private, _, _, entry = made
    pem = private.read_bytes()
    assert pem.startswith(b"-----BEGIN ENCRYPTED PRIVATE KEY-----")
    assert PASS.encode() not in pem
    assert entry["id"] == "test-1" and len(base64.b64decode(entry["ed25519"], validate=True)) == 32
    if sys.platform != "win32":
        assert oct(private.stat().st_mode & 0o777) == "0o600"


def test_keygen_never_overwrites_and_never_writes_into_the_repo(made, tmp_path, capsys):
    private = made[0]
    before = private.read_bytes()
    assert rsm.main(["keygen", "--private", str(private), "--id", "again"]) == 1
    assert "never overwrites" in capsys.readouterr().err
    assert private.read_bytes() == before
    inside = ROOT / "update-key.pem"
    assert rsm.main(["keygen", "--private", str(inside), "--id", "x"]) == 1
    assert "outside the repository" in capsys.readouterr().err
    assert not inside.exists()


def test_a_short_or_missing_passphrase_is_refused(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv(rsm.PASSPHRASE_ENV, "short")
    assert rsm.main(["keygen", "--private", str(tmp_path / "k.pem"), "--id", "x"]) == 1
    assert "at least 12" in capsys.readouterr().err
    monkeypatch.delenv(rsm.PASSPHRASE_ENV)
    monkeypatch.setattr(sys.stdin, "isatty", lambda: False, raising=False)
    assert rsm.main(["keygen", "--private", str(tmp_path / "k.pem"), "--id", "x"]) == 1
    assert "No passphrase" in capsys.readouterr().err
    assert not (tmp_path / "k.pem").exists()


def test_the_signed_manifest_is_what_an_installed_heffy_accepts(made, tmp_path):
    private, keys, msi, _ = made
    out = tmp_path / "signed"
    assert sign(private, keys, msi, out) == 0
    raw = (out / "heffy-update.json").read_bytes()
    sig = (out / "heffy-update.json.sig").read_bytes()
    update.verify_signature(raw, sig, update.load_keys(keys))
    m = update.parse_manifest(raw)
    a = m.assets["windows-x64"]
    assert (m.version, m.tag, m.notes_url) == (
        "0.3.0",
        "v0.3.0",
        "https://github.com/arcticloud/heffy/releases/tag/v0.3.0",
    )
    assert (a.name, a.sha256, a.size, a.publisher) == (
        "Heffy-windows-x64.msi",
        hashlib.sha256(MSI).hexdigest(),
        len(MSI),
        None,
    )
    assert sorted(p.name for p in out.iterdir()) == ["heffy-update.json", "heffy-update.json.sig"]


def test_the_publisher_is_carried_when_the_msi_is_signed(made, tmp_path):
    private, keys, msi, _ = made
    assert sign(private, keys, msi, tmp_path / "o", "--publisher", "Heffy Example") == 0
    m = update.parse_manifest((tmp_path / "o" / "heffy-update.json").read_bytes())
    assert m.assets["windows-x64"].publisher == "Heffy Example"


def test_end_to_end_the_windows_download_takes_the_signed_release(made, tmp_path):
    """The files the script wrote, served as a GitHub release, pass update.download."""
    private, keys, msi, _ = made
    out = tmp_path / "signed"
    assert sign(private, keys, msi, out) == 0
    feed_dir = tmp_path / "feed"
    write_release(
        feed_dir,
        "0.3.0",
        {"windows-x64": MSI},
        None,
        manifest=(out / "heffy-update.json").read_bytes(),
        signature=(out / "heffy-update.json.sig").read_bytes(),
    )
    with FakeGitHub(feed_dir) as gh:
        got = update.download("0.2.0", tmp_path / "dl", "windows-x64", Feed.loopback(gh.base, keys_file=keys))
    assert got["status"] == "downloaded"
    assert Path(got["path"]).read_bytes() == MSI


def test_a_key_the_build_does_not_list_is_refused_unless_asked(made, tmp_path, capsys):
    private, _, msi, _ = made
    shipped = ROOT / "src" / "freefall" / "update_keys.json"
    out = tmp_path / "o"
    assert sign(private, shipped, msi, out) == 1
    assert "not in" in capsys.readouterr().err and not out.exists()
    assert sign(private, shipped, msi, out, "--allow-unlisted-key") == 0
    with pytest.raises(UpdateError):  # and the shipped build still refuses it
        update.verify_signature(
            (out / "heffy-update.json").read_bytes(),
            (out / "heffy-update.json.sig").read_bytes(),
            update.load_keys(shipped),
        )


def test_a_wrong_passphrase_or_a_key_inside_the_repo_writes_nothing(made, tmp_path, monkeypatch, capsys):
    private, keys, msi, _ = made
    out = tmp_path / "o"
    monkeypatch.setenv(rsm.PASSPHRASE_ENV, "not the passphrase at all")
    assert sign(private, keys, msi, out) == 1
    assert "passphrase is wrong" in capsys.readouterr().err
    monkeypatch.setenv(rsm.PASSPHRASE_ENV, PASS)
    assert sign(ROOT / "README.md", keys, msi, out) == 1
    assert "outside the repository" in capsys.readouterr().err
    assert not out.exists()


def test_wrong_installer_name_bad_version_or_empty_file_is_refused(made, tmp_path, capsys):
    private, keys, msi, _ = made
    other = msi.with_name("Heffy-0.3.0-x64.msi")
    other.write_bytes(MSI)
    assert sign(private, keys, other, tmp_path / "o") == 1
    assert "must be named Heffy-windows-x64.msi" in capsys.readouterr().err
    assert (
        rsm.main(
            [
                "sign",
                "--version",
                "v0.3",
                "--windows",
                str(msi),
                "--key",
                str(private),
                "--keys",
                str(keys),
                "--out",
                str(tmp_path / "o"),
            ]
        )
        == 1
    )
    assert "not a version" in capsys.readouterr().err
    empty = tmp_path / "empty" / "Heffy-windows-x64.msi"
    empty.parent.mkdir()
    empty.write_bytes(b"")
    assert sign(private, keys, empty, tmp_path / "o") == 1
    assert not (tmp_path / "o").exists()


def test_the_passphrase_is_never_an_argument():
    """The passphrase comes from the prompt or the environment only."""
    src = SCRIPT.read_text(encoding="utf-8")
    assert "--passphrase" not in src and "--password" not in src
    run = subprocess.run([sys.executable, str(SCRIPT), "sign", "--help"], capture_output=True, text=True, check=True)
    assert "passphrase" not in run.stdout.lower()
