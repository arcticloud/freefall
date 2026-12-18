"""scripts/release-sign-manifest.py: the key is made once outside the repo, in
a file only this account opens, the manifest it signs is the one an installed
Heffy accepts, and only for an installer that is the named version and
signed by the named publisher. Nothing it refuses gets written. Every key
here is a throwaway made by the test."""

from __future__ import annotations

import base64
import hashlib
import importlib.util
import json
import os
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
windows = pytest.mark.skipif(sys.platform != "win32", reason="Windows Installer and Authenticode are Windows'")


def make_msi(path: Path, version: str) -> bytes:
    """A real Windows Installer database with only a Property table."""
    import ctypes
    from ctypes import wintypes

    msi = ctypes.WinDLL("msi")
    msi.MsiOpenDatabaseW.argtypes = [wintypes.LPCWSTR, ctypes.c_void_p, ctypes.POINTER(wintypes.DWORD)]
    msi.MsiDatabaseOpenViewW.argtypes = [wintypes.DWORD, wintypes.LPCWSTR, ctypes.POINTER(wintypes.DWORD)]
    db = wintypes.DWORD()
    assert msi.MsiOpenDatabaseW(str(path), ctypes.c_void_p(3), ctypes.byref(db)) == 0
    for q in (
        "CREATE TABLE `Property` (`Property` CHAR(72) NOT NULL, `Value` LONGCHAR NOT NULL LOCALIZABLE PRIMARY KEY `Property`)",
        f"INSERT INTO `Property` (`Property`, `Value`) VALUES ('ProductVersion', '{version}')",
    ):
        view = wintypes.DWORD()
        assert msi.MsiDatabaseOpenViewW(db, q, ctypes.byref(view)) == 0
        assert msi.MsiViewExecute(view, 0) == 0
        msi.MsiCloseHandle(view)
    assert msi.MsiDatabaseCommit(db) == 0
    msi.MsiCloseHandle(db)
    return path.read_bytes()


@pytest.fixture
def secret(monkeypatch):
    monkeypatch.setenv(rsm.PASSPHRASE_ENV, PASS)
    # The real cost is checked once below; a cheaper one keeps the rest fast.
    monkeypatch.setattr(rsm, "SCRYPT_N", 2**14)


@pytest.fixture
def made(tmp_path, secret, capsys):
    """A throwaway key pair, a key list with it, and a Windows Installer package of 0.3.0."""
    private = tmp_path / "keys" / "update-key.pem"
    assert rsm.main(["keygen", "--private", str(private), "--id", "test-1"]) == 0
    out = capsys.readouterr().out
    entry = json.loads(out[out.index("{") :])
    keys = tmp_path / "update_keys.json"
    keys.write_text(json.dumps({"schema": 1, "keys": [entry]}))
    msi = tmp_path / "build" / "Heffy-windows-x64.msi"
    msi.parent.mkdir()
    if sys.platform == "win32":
        make_msi(msi, "0.3.0")
    else:
        msi.write_bytes(b"not an msi")
    return private, keys, msi, entry


def sign(private, keys, msi, out, *extra) -> int:
    args = ["sign", "--version", "0.3.0", "--windows", str(msi), "--key", str(private)]
    args += ["--keys", str(keys), "--out", str(out), "--published", "2026-12-20T10:00:00Z", *extra]
    return rsm.main(args)


def acl(path: Path) -> tuple[bool, list[str]]:
    """Whether the DACL is protected from inheritance, and the SIDs it names."""
    ps = (
        "$a = Get-Acl -LiteralPath $env:P; $a.AreAccessRulesProtected; "
        "$a.Access | ForEach-Object { $_.IdentityReference.Translate([System.Security.Principal.SecurityIdentifier]).Value }"
    )
    out = subprocess.run(
        ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", ps],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        env={**{k: v for k, v in os.environ.items() if k.upper() != "PSMODULEPATH"}, "P": str(path)},
        check=True,
    ).stdout.split()
    return out[0] == "True", sorted(set(out[1:]))


def test_keygen_writes_an_encrypted_key_and_prints_the_public_entry(made):
    private, _, _, entry = made
    pem = private.read_bytes()
    assert pem.startswith(b"-----BEGIN HEFFY UPDATE KEY-----")
    assert PASS.encode() not in pem
    assert entry["id"] == "test-1" and len(base64.b64decode(entry["ed25519"], validate=True)) == 32
    key = rsm.unseal(pem, PASS.encode())
    from cryptography.hazmat.primitives import serialization

    raw = key.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    assert base64.b64encode(raw).decode() == entry["ed25519"]
    if sys.platform != "win32":
        assert oct(private.stat().st_mode & 0o777) == "0o600"


def test_the_real_key_cost_is_scrypt_at_two_to_the_eighteen(monkeypatch):
    """The default, which a real keygen uses: 256 MiB and about a second per guess."""
    assert rsm.SCRYPT_N == 2**18
    sealed = rsm.seal(b"\x01" * 32, b"\x02" * 32, PASS.encode())
    doc = json.loads(base64.b64decode("".join(sealed.decode().splitlines()[1:-1])))
    assert (doc["kdf"], doc["n"], doc["r"], doc["p"], doc["cipher"]) == ("scrypt", 2**18, 8, 1, "AES-256-GCM")


@windows
def test_the_key_file_and_a_new_folder_are_this_account_only(made):
    from freefall import _win32

    private = made[0]
    me = _win32.current_user_sid()
    assert acl(private) == (True, [me]), "no inherited entries, nobody else"
    assert acl(private.parent) == (True, [me])


@windows
def test_a_folder_others_can_change_is_refused(tmp_path, secret, capsys):
    shared = tmp_path / "shared"
    shared.mkdir()
    subprocess.run(["icacls", str(shared), "/grant", "*S-1-5-11:(OI)(CI)M"], check=True, capture_output=True)
    assert rsm.main(["keygen", "--private", str(shared / "k.pem"), "--id", "x"]) == 1
    assert "Other accounts can change" in capsys.readouterr().err
    assert not (shared / "k.pem").exists()


def test_a_changed_key_file_or_a_wrong_passphrase_is_refused(made):
    pem = made[0].read_bytes()
    with pytest.raises(rsm.Refused, match="passphrase is wrong"):
        rsm.unseal(pem, b"not the passphrase at all")
    lines = pem.decode().splitlines()
    doc = json.loads(base64.b64decode("".join(lines[1:-1])))
    for change in ({"n": 2**10}, {"n": 2**30}, {"public": base64.b64encode(b"\x00" * 32).decode()}, {"format": "x"}):
        bad = base64.b64encode(json.dumps({**doc, **change}).encode()).decode()
        with pytest.raises(rsm.Refused):
            rsm.unseal(f"{lines[0]}\n{bad}\n{lines[-1]}\n".encode(), PASS.encode())


def test_rekey_keeps_the_key_and_writes_the_current_format(tmp_path, secret, capsys):
    from cryptography.hazmat.primitives import serialization
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

    key = Ed25519PrivateKey.generate()
    raw = key.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    folder = tmp_path / "old"
    rsm.private_folder(folder)
    old = folder / "update-key.pem"
    old.write_bytes(
        key.private_bytes(
            serialization.Encoding.PEM,
            serialization.PrivateFormat.PKCS8,
            serialization.BestAvailableEncryption(PASS.encode()),
        )
    )
    with pytest.raises(rsm.Refused, match="run rekey"):
        rsm.load_private(old)
    assert rsm.main(["rekey", "--private", str(old)]) == 0
    assert base64.b64encode(raw).decode() in capsys.readouterr().out
    back = rsm.load_private(old)
    assert back.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw) == raw
    assert not old.with_name("update-key.pem.new").exists()
    assert rsm.main(["rekey", "--private", str(old)]) == 1
    assert "already" in capsys.readouterr().err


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
    monkeypatch.setenv(rsm.PASSPHRASE_ENV, "fifteen chars!!")
    assert rsm.main(["keygen", "--private", str(tmp_path / "k.pem"), "--id", "x"]) == 1
    assert "at least 16" in capsys.readouterr().err
    monkeypatch.delenv(rsm.PASSPHRASE_ENV)
    monkeypatch.setattr(sys.stdin, "isatty", lambda: False, raising=False)
    assert rsm.main(["keygen", "--private", str(tmp_path / "k.pem"), "--id", "x"]) == 1
    assert "No passphrase" in capsys.readouterr().err
    assert not (tmp_path / "k.pem").exists()


@windows
def test_the_signed_manifest_is_what_an_installed_heffy_accepts(made, tmp_path):
    private, keys, msi, _ = made
    out = tmp_path / "signed"
    assert sign(private, keys, msi, out, "--allow-unsigned") == 0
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
    data = msi.read_bytes()
    assert (a.name, a.sha256, a.size, a.publisher) == (
        "Heffy-windows-x64.msi",
        hashlib.sha256(data).hexdigest(),
        len(data),
        None,
    )
    assert sorted(p.name for p in out.iterdir()) == ["heffy-update.json", "heffy-update.json.sig"]


@windows
def test_an_installer_of_another_version_is_refused(made, tmp_path, capsys):
    private, keys, msi, _ = made
    make_msi(msi.with_name("x.msi"), "0.2.9")
    msi.unlink()
    msi.with_name("x.msi").rename(msi)
    assert sign(private, keys, msi, tmp_path / "o", "--allow-unsigned") == 1
    assert "says it is version 0.2.9, not 0.3.0" in capsys.readouterr().err
    assert not (tmp_path / "o").exists()


@windows
def test_an_unsigned_installer_is_refused_unless_said_so(made, tmp_path, capsys):
    """Windows' own Get-AuthenticodeSignature reads the real file here."""
    private, keys, msi, _ = made
    assert sign(private, keys, msi, tmp_path / "o") == 1
    assert "--publisher" in capsys.readouterr().err
    assert sign(private, keys, msi, tmp_path / "o", "--publisher", "Heffy Example") == 1
    err = capsys.readouterr().err
    assert "no valid Authenticode signature" in err and "NotSigned" in err
    assert sign(private, keys, msi, tmp_path / "o", "--allow-unsigned", "--publisher", "Heffy Example") == 1
    assert "cannot go with --allow-unsigned" in capsys.readouterr().err
    assert not (tmp_path / "o").exists()


@windows
def test_the_publisher_must_be_who_signed_it(made, tmp_path, monkeypatch, capsys):
    private, keys, msi, _ = made
    signed = {
        "status": "Valid",
        "subject": "CN=Heffy Example, O=Heffy Example, C=BR",
        "thumbprint": "AB" * 20,
        "timestamped": True,
    }
    monkeypatch.setattr(rsm, "authenticode", lambda p: dict(signed))
    for who in ("Heffy Example", "CN=Heffy Example, O=Heffy Example, C=BR", "ab" * 20):
        assert sign(private, keys, msi, tmp_path / "o", "--publisher", who) == 0, who
        m = update.parse_manifest((tmp_path / "o" / "heffy-update.json").read_bytes())
        assert m.assets["windows-x64"].publisher == signed["subject"]
    assert sign(private, keys, msi, tmp_path / "p", "--publisher", "Someone Else") == 1
    assert "not by Someone Else" in capsys.readouterr().err
    monkeypatch.setattr(rsm, "authenticode", lambda p: {**signed, "timestamped": False})
    assert sign(private, keys, msi, tmp_path / "p", "--publisher", "Heffy Example") == 1
    assert "without a timestamp" in capsys.readouterr().err
    monkeypatch.setattr(rsm, "authenticode", lambda p: {**signed, "status": "HashMismatch"})
    assert sign(private, keys, msi, tmp_path / "p", "--publisher", "Heffy Example") == 1
    assert "HashMismatch" in capsys.readouterr().err
    assert not (tmp_path / "p").exists()


@windows
def test_end_to_end_the_windows_download_takes_the_signed_release(made, tmp_path):
    """The files the script wrote, served as a GitHub release, pass update.download."""
    private, keys, msi, _ = made
    out = tmp_path / "signed"
    assert sign(private, keys, msi, out, "--allow-unsigned") == 0
    data = msi.read_bytes()
    feed_dir = tmp_path / "feed"
    write_release(
        feed_dir,
        "0.3.0",
        {"windows-x64": data},
        None,
        manifest=(out / "heffy-update.json").read_bytes(),
        signature=(out / "heffy-update.json.sig").read_bytes(),
    )
    with FakeGitHub(feed_dir) as gh:
        got = update.download("0.2.0", tmp_path / "dl", "windows-x64", Feed.loopback(gh.base, keys_file=keys))
    assert got["status"] == "downloaded"
    assert Path(got["path"]).read_bytes() == data


@windows
def test_a_key_the_build_does_not_list_is_refused_unless_asked(made, tmp_path, capsys):
    private, _, msi, _ = made
    shipped = ROOT / "src" / "freefall" / "update_keys.json"
    out = tmp_path / "o"
    assert sign(private, shipped, msi, out, "--allow-unsigned") == 1
    assert "not in" in capsys.readouterr().err and not out.exists()
    assert sign(private, shipped, msi, out, "--allow-unsigned", "--allow-unlisted-key") == 0
    with pytest.raises(UpdateError):  # and the shipped build still refuses it
        update.verify_signature(
            (out / "heffy-update.json").read_bytes(),
            (out / "heffy-update.json.sig").read_bytes(),
            update.load_keys(shipped),
        )


@windows
def test_a_wrong_passphrase_or_a_key_inside_the_repo_writes_nothing(made, tmp_path, monkeypatch, capsys):
    private, keys, msi, _ = made
    out = tmp_path / "o"
    monkeypatch.setenv(rsm.PASSPHRASE_ENV, "not the passphrase at all")
    assert sign(private, keys, msi, out, "--allow-unsigned") == 1
    assert "passphrase is wrong" in capsys.readouterr().err
    monkeypatch.setenv(rsm.PASSPHRASE_ENV, PASS)
    assert sign(ROOT / "README.md", keys, msi, out, "--allow-unsigned") == 1
    assert "outside the repository" in capsys.readouterr().err
    assert not out.exists()


def test_wrong_installer_name_bad_version_or_empty_file_is_refused(made, tmp_path, capsys):
    private, keys, msi, _ = made
    other = msi.with_name("Heffy-0.3.0-x64.msi")
    other.write_bytes(msi.read_bytes())
    assert sign(private, keys, other, tmp_path / "o", "--allow-unsigned") == 1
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
    assert sign(private, keys, empty, tmp_path / "o", "--allow-unsigned") == 1
    assert not (tmp_path / "o").exists()


def test_the_passphrase_is_never_an_argument():
    """The passphrase comes from the prompt or the environment only."""
    src = SCRIPT.read_text(encoding="utf-8")
    assert "--passphrase" not in src and "--password" not in src
    run = subprocess.run([sys.executable, str(SCRIPT), "sign", "--help"], capture_output=True, text=True, check=True)
    assert "passphrase" not in run.stdout.lower()
