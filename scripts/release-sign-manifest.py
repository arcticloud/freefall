"""Make and sign heffy-update.json, the file built-in updates trust. Stdlib plus `cryptography`.

    python scripts/release-sign-manifest.py keygen --private %USERPROFILE%/heffy-keys/update-key.pem --id 2026-12
    python scripts/release-sign-manifest.py sign --version 0.3.0 --windows Heffy-windows-x64.msi \
        --publisher "CN=..." --key %USERPROFILE%/heffy-keys/update-key.pem --out signed/

`keygen` runs once. It writes the private key, encrypted with a passphrase
(scrypt, then AES-256-GCM), to a file outside this repository that only this
account can open, in a folder nobody else can change, and prints the public
key entry for src/freefall/update_keys.json. `rekey` re-encrypts a key made
by an older version of this script the same way, keeping the key itself.

`sign` refuses a Windows installer whose own ProductVersion is not --version,
and one that is not Authenticode-signed with a valid, timestamped signature
by --publisher (the certificate's subject, its CN or its thumbprint), unless
--allow-unsigned is given (no certificate yet). It hashes the installers of
one release, writes heffy-update.json and heffy-update.json.sig into --out,
and reads both back through freefall.update exactly as an installed Heffy
would before it says done. It refuses a key that update_keys.json does not
list, unless --allow-unlisted-key is given (a test release).

The passphrase comes from the prompt, or from HEFFY_UPDATE_KEY_PASSPHRASE in
the environment. It is never an argument, so it cannot end up in a shell
history, a process list or a log. Nothing here uploads anything; the steps
are in docs/releasing-updates.md.
"""

from __future__ import annotations

import argparse
import base64
import getpass
import hashlib
import json
import os
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))

from freefall import update  # noqa: E402

PASSPHRASE_ENV = "HEFFY_UPDATE_KEY_PASSPHRASE"
# The installer names a release carries (scripts/ci/release_files.py), by platform.
NAMES = {
    "windows-x64": "Heffy-windows-x64.msi",
    "macos-arm64": "Freefall-macOS.dmg",
    "linux-x86_64": "Freefall-linux-x86_64.AppImage",
}
MIN_PASSPHRASE = 16

# The key file: scrypt (memory-hard: 256 MiB and about a second per guess on
# a desktop) turns the passphrase into an AES-256-GCM key for the 32-byte
# Ed25519 private key. Everything but the ciphertext is authenticated too.
KEY_FORMAT = "heffy-update-key-1"
SCRYPT_N, SCRYPT_R, SCRYPT_P = 2**18, 8, 1
ARMOR = ("-----BEGIN HEFFY UPDATE KEY-----", "-----END HEFFY UPDATE KEY-----")


class Refused(Exception):
    """A plain sentence for the person running the release."""


def outside_repo(path: Path, what: str) -> Path:
    p = path.expanduser().resolve()
    if p == ROOT or ROOT in p.parents:
        raise Refused(f"The {what} must live outside the repository ({ROOT}), so it can never be committed.")
    return p


def passphrase(confirm: bool) -> bytes:
    env = os.environ.get(PASSPHRASE_ENV)
    if env is not None:
        text = env
    else:
        if not sys.stdin.isatty():
            raise Refused(f"No passphrase: run this in a terminal, or set {PASSPHRASE_ENV}.")
        text = getpass.getpass("Passphrase for the update key: ")
        if confirm and getpass.getpass("The same passphrase again: ") != text:
            raise Refused("The two passphrases differ.")
    if len(text) < MIN_PASSPHRASE:
        raise Refused(f"The passphrase must be at least {MIN_PASSPHRASE} characters long.")
    return text.encode("utf-8")


def public_entry(key_id: str, public_raw: bytes) -> dict:
    return {"id": key_id, "ed25519": base64.b64encode(public_raw).decode("ascii")}


# ------------------------------------------------------------------ the key file
def _b64(b: bytes) -> str:
    return base64.b64encode(b).decode("ascii")


def _kdf(secret: bytes, salt: bytes, n: int, r: int, p: int) -> bytes:
    from cryptography.hazmat.primitives.kdf.scrypt import Scrypt

    return Scrypt(salt=salt, length=32, n=n, r=r, p=p).derive(secret)


def seal(private_raw: bytes, public_raw: bytes, secret: bytes, n: int | None = None) -> bytes:
    """The key file's bytes for one Ed25519 key."""
    from cryptography.hazmat.primitives.ciphers.aead import AESGCM

    n = n or SCRYPT_N

    salt, nonce = os.urandom(16), os.urandom(12)
    params = {
        "format": KEY_FORMAT,
        "kdf": "scrypt",
        "n": n,
        "r": SCRYPT_R,
        "p": SCRYPT_P,
        "salt": _b64(salt),
        "cipher": "AES-256-GCM",
        "nonce": _b64(nonce),
        "public": _b64(public_raw),
    }
    aad = json.dumps(params, sort_keys=True).encode("utf-8")
    ct = AESGCM(_kdf(secret, salt, n, SCRYPT_R, SCRYPT_P)).encrypt(nonce, private_raw, aad)
    body = base64.b64encode(json.dumps({**params, "ciphertext": _b64(ct)}, sort_keys=True).encode("utf-8"))
    lines = [body[i : i + 64].decode("ascii") for i in range(0, len(body), 64)]
    return ("\n".join([ARMOR[0], *lines, ARMOR[1]]) + "\n").encode("ascii")


def unseal(data: bytes, secret: bytes):
    """The Ed25519 private key in a key file `seal` wrote."""
    from cryptography.exceptions import InvalidTag
    from cryptography.hazmat.primitives import serialization
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    from cryptography.hazmat.primitives.ciphers.aead import AESGCM

    bad = Refused("The file is not an update key made by this script.")
    text = data.decode("ascii", "replace").strip().splitlines()
    if len(text) < 3 or text[0] != ARMOR[0] or text[-1] != ARMOR[1]:
        raise bad
    try:
        doc = json.loads(base64.b64decode("".join(text[1:-1]), validate=True))
        params = {k: doc[k] for k in ("format", "kdf", "n", "r", "p", "salt", "cipher", "nonce", "public")}
        salt, nonce, public, ct = (
            base64.b64decode(doc[k], validate=True) for k in ("salt", "nonce", "public", "ciphertext")
        )
    except (ValueError, KeyError, TypeError):
        raise bad from None
    sane = (
        params["format"] == KEY_FORMAT
        and params["kdf"] == "scrypt"
        and params["cipher"] == "AES-256-GCM"
        and isinstance(params["n"], int)
        and 2**14 <= params["n"] <= 2**20
        and params["n"] & (params["n"] - 1) == 0
        and (params["r"], params["p"]) == (SCRYPT_R, SCRYPT_P)
        and len(salt) == 16
        and len(nonce) == 12
        and len(public) == 32
    )
    if not sane:
        raise bad
    aad = json.dumps(params, sort_keys=True).encode("utf-8")
    try:
        raw = AESGCM(_kdf(secret, salt, params["n"], SCRYPT_R, SCRYPT_P)).decrypt(nonce, ct, aad)
    except InvalidTag:
        raise Refused("The passphrase is wrong, or the file is not an encrypted update key.") from None
    key = Ed25519PrivateKey.from_private_bytes(raw)
    if key.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw) != public:
        raise bad
    return key


# ------------------------------------------------- a file only this account opens
def _owner_only(folder: bool):
    """SECURITY_ATTRIBUTES whose DACL names this account only, protected
    from inheritance (Windows), and the buffer that must outlive it."""
    import ctypes
    from ctypes import wintypes

    from freefall import _win32

    me = _win32.current_user_sid()
    if not me:
        raise Refused("Could not read this account's id.")
    sddl = f"D:P(A;{'OICI;' if folder else ';'}FA;;;{me})"
    advapi32 = ctypes.WinDLL("advapi32", use_last_error=True)
    sd = ctypes.c_void_p()
    advapi32.ConvertStringSecurityDescriptorToSecurityDescriptorW.argtypes = [
        wintypes.LPCWSTR,
        wintypes.DWORD,
        ctypes.POINTER(ctypes.c_void_p),
        ctypes.c_void_p,
    ]
    if not advapi32.ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl, 1, ctypes.byref(sd), None):
        raise Refused("Could not describe the key file's permissions.")

    class SA(ctypes.Structure):
        _fields_ = [
            ("nLength", wintypes.DWORD),
            ("lpSecurityDescriptor", ctypes.c_void_p),
            ("bInheritHandle", wintypes.BOOL),
        ]

    return SA(ctypes.sizeof(SA), sd, False), sd


def _free(sd) -> None:
    import ctypes

    kernel32 = ctypes.WinDLL("kernel32")
    kernel32.LocalFree.argtypes = [ctypes.c_void_p]
    kernel32.LocalFree(sd)


def private_folder(path: Path) -> None:
    """`path` exists, and nobody but this account (and the system) can add,
    rename or delete what is in it. A new folder gets a DACL for this account
    only; an existing one that others can change is refused."""
    if sys.platform != "win32":
        if not path.exists():
            path.mkdir(parents=True, mode=0o700)
        if path.stat().st_mode & 0o022:
            raise Refused(f"Other accounts can change {path}. Use a folder only you can change.")
        return
    import ctypes
    from ctypes import wintypes

    from freefall import _win32

    if not path.exists():
        path.parent.mkdir(parents=True, exist_ok=True)
        sa, sd = _owner_only(folder=True)
        try:
            kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
            kernel32.CreateDirectoryW.argtypes = [wintypes.LPCWSTR, ctypes.c_void_p]
            if not kernel32.CreateDirectoryW(str(path), ctypes.byref(sa)):
                raise Refused(f"Could not make {path} (error {ctypes.get_last_error()}).")
        finally:
            _free(sd)
    if not _win32.only_trusted_can_write(str(path)):
        raise Refused(
            f"Other accounts can change {path}, so the key could be swapped or deleted there. "
            "Use a folder only you can change (a new folder this script makes is), on an NTFS drive."
        )


def write_private(path: Path, data: bytes) -> None:
    """A new file that only this account can open (no inherited permissions)."""
    if sys.platform != "win32":
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, "wb") as f:
            f.write(data)
        return
    import ctypes
    import msvcrt
    from ctypes import wintypes

    sa, sd = _owner_only(folder=False)
    try:
        kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel32.CreateFileW.argtypes = [
            wintypes.LPCWSTR,
            wintypes.DWORD,
            wintypes.DWORD,
            ctypes.c_void_p,
            wintypes.DWORD,
            wintypes.DWORD,
            wintypes.HANDLE,
        ]
        kernel32.CreateFileW.restype = wintypes.HANDLE
        # GENERIC_WRITE, no sharing, CREATE_NEW, FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT
        h = kernel32.CreateFileW(str(path), 0x40000000, 0, ctypes.byref(sa), 1, 0x80 | 0x00200000, None)
        if h in (None, wintypes.HANDLE(-1).value):
            raise Refused(f"Could not create {path} (error {ctypes.get_last_error()}).")
    finally:
        _free(sd)
    fd = msvcrt.open_osfhandle(h, os.O_WRONLY | getattr(os, "O_BINARY", 0))
    with os.fdopen(fd, "wb") as f:
        f.write(data)


def keygen(private: Path, key_id: str) -> dict:
    from cryptography.hazmat.primitives import serialization
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

    path = outside_repo(private, "private key")
    if path.exists():
        raise Refused(f"{path} already exists. Heffy never overwrites an update key.")
    private_folder(path.parent)
    secret = passphrase(confirm=True)
    key = Ed25519PrivateKey.generate()
    raw = key.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    priv = key.private_bytes(serialization.Encoding.Raw, serialization.PrivateFormat.Raw, serialization.NoEncryption())
    write_private(path, seal(priv, raw, secret))
    return public_entry(key_id, raw)


def rekey(private: Path) -> dict:
    """A key from an older version of this script (PKCS8 with the library's
    default encryption) re-encrypted as `keygen` writes it now; the key
    itself, and so its entry in update_keys.json, stays the same."""
    from cryptography.hazmat.primitives import serialization
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

    path = outside_repo(private, "private key")
    try:
        data = path.read_bytes()
    except OSError as e:
        raise Refused(f"Could not read the private key at {path} ({e.strerror}).") from None
    if data.startswith(ARMOR[0].encode()):
        raise Refused(f"{path} is already in the current format.")
    private_folder(path.parent)
    secret = passphrase(confirm=False)
    try:
        key = serialization.load_pem_private_key(data, password=secret)
    except (ValueError, TypeError):
        raise Refused("The passphrase is wrong, or the file is not an encrypted update key.") from None
    if not isinstance(key, Ed25519PrivateKey):
        raise Refused("The key is not an Ed25519 key.")
    raw = key.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    priv = key.private_bytes(serialization.Encoding.Raw, serialization.PrivateFormat.Raw, serialization.NoEncryption())
    new = path.with_name(path.name + ".new")
    if new.exists():
        new.unlink()
    write_private(new, seal(priv, raw, secret))
    back = unseal(new.read_bytes(), secret)
    if back.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw) != raw:
        new.unlink()
        raise Refused("The re-encrypted key did not read back as the same key; nothing was changed.")
    os.replace(new, path)
    return public_entry("unchanged", raw)


def load_private(path: Path):
    path = outside_repo(path, "private key")
    try:
        data = path.read_bytes()
    except OSError as e:
        raise Refused(f"Could not read the private key at {path} ({e.strerror}).") from None
    if not data.startswith(ARMOR[0].encode()):
        raise Refused(
            f"{path} is not an update key in the current format. If an older version of this script made it, run rekey first."
        )
    return unseal(data, passphrase(confirm=False))


# ------------------------------------------------------------- the installers
def msi_product_version(path: Path) -> str | None:
    """The ProductVersion property inside a Windows Installer package, read
    with Windows' own msi.dll (System32), or None."""
    if sys.platform != "win32":
        return None
    import ctypes
    from ctypes import wintypes

    sysdir = ctypes.create_unicode_buffer(260)
    ctypes.WinDLL("kernel32").GetSystemDirectoryW(sysdir, 260)
    msi = ctypes.WinDLL(os.path.join(sysdir.value, "msi.dll"))
    msi.MsiOpenDatabaseW.argtypes = [wintypes.LPCWSTR, ctypes.c_void_p, ctypes.POINTER(wintypes.DWORD)]
    msi.MsiDatabaseOpenViewW.argtypes = [wintypes.DWORD, wintypes.LPCWSTR, ctypes.POINTER(wintypes.DWORD)]
    msi.MsiViewExecute.argtypes = [wintypes.DWORD, wintypes.DWORD]
    msi.MsiViewFetch.argtypes = [wintypes.DWORD, ctypes.POINTER(wintypes.DWORD)]
    msi.MsiRecordGetStringW.argtypes = [wintypes.DWORD, wintypes.UINT, wintypes.LPWSTR, ctypes.POINTER(wintypes.DWORD)]
    msi.MsiCloseHandle.argtypes = [wintypes.DWORD]
    db, view, rec = wintypes.DWORD(), wintypes.DWORD(), wintypes.DWORD()
    try:
        if msi.MsiOpenDatabaseW(str(path), None, ctypes.byref(db)) != 0:
            return None
        q = "SELECT `Value` FROM `Property` WHERE `Property`='ProductVersion'"
        if msi.MsiDatabaseOpenViewW(db, q, ctypes.byref(view)) != 0 or msi.MsiViewExecute(view, 0) != 0:
            return None
        if msi.MsiViewFetch(view, ctypes.byref(rec)) != 0:
            return None
        buf, n = ctypes.create_unicode_buffer(64), wintypes.DWORD(64)
        if msi.MsiRecordGetStringW(rec, 1, buf, ctypes.byref(n)) != 0:
            return None
        v = buf.value.strip()
    finally:
        for h in (rec, view, db):
            if h.value:
                msi.MsiCloseHandle(h)
    parts = v.split(".")
    if len(parts) == 4 and parts[3] == "0":
        v = ".".join(parts[:3])
    return v


def authenticode(path: Path) -> dict:
    """Windows' own reading of the file's Authenticode signature: status
    ("Valid", "NotSigned", ...), the signer's subject and thumbprint, and
    whether it carries a timestamp."""
    if sys.platform != "win32":
        return {"status": "Unknown", "subject": "", "thumbprint": "", "timestamped": False}
    ps = (
        "[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false); "
        "$s = Get-AuthenticodeSignature -LiteralPath $env:HEFFY_SIGNED_FILE; "
        "[pscustomobject]@{status=[string]$s.Status; subject=[string]$s.SignerCertificate.Subject; "
        "thumbprint=[string]$s.SignerCertificate.Thumbprint; timestamped=[bool]$s.TimeStamperCertificate} "
        "| ConvertTo-Json -Compress"
    )
    sysroot = os.environ.get("SystemRoot", r"C:\Windows")
    exe = os.path.join(sysroot, "System32", "WindowsPowerShell", "v1.0", "powershell.exe")
    # Windows PowerShell builds its own module path; one inherited from
    # PowerShell 7 would stop it loading Get-AuthenticodeSignature.
    env = {k: v for k, v in os.environ.items() if k.upper() != "PSMODULEPATH"}
    env["HEFFY_SIGNED_FILE"] = str(path)
    run = subprocess.run(
        [exe, "-NoProfile", "-NonInteractive", "-Command", ps],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        env=env,
    )
    try:
        got = json.loads(run.stdout)
    except ValueError:
        raise Refused(f"Could not read the Authenticode signature of {path.name}.") from None
    return {
        k: got.get(k) or ("" if k != "timestamped" else False)
        for k in ("status", "subject", "thumbprint", "timestamped")
    }


def _cn(subject: str) -> str:
    for part in subject.split(","):
        k, _, v = part.strip().partition("=")
        if k.upper() == "CN":
            return v.strip().strip('"')
    return ""


def check_windows(path: Path, version: str, publisher: str | None, allow_unsigned: bool) -> str | None:
    """The Windows installer is this version and, unless `allow_unsigned`,
    signed by `publisher`. Returns the publisher to put in the manifest."""
    got = msi_product_version(path)
    if got != version:
        raise Refused(
            f"{path.name} says it is version {got or 'unknown'}, not {version}. Sign the manifest for the installer that release built."
        )
    if allow_unsigned:
        if publisher:
            raise Refused("--publisher names a signature, so it cannot go with --allow-unsigned.")
        return None
    if not publisher:
        raise Refused("Name the publisher the installer is signed by with --publisher, or pass --allow-unsigned.")
    sig = authenticode(path)
    if sig["status"] != "Valid":
        raise Refused(
            f"{path.name} has no valid Authenticode signature (Windows says {sig['status'] or 'nothing'}). "
            "Sign it first, or pass --allow-unsigned while there is no certificate."
        )
    if not sig["timestamped"]:
        raise Refused(f"{path.name} is signed without a timestamp, so the signature would expire with the certificate.")
    names = {sig["subject"].lower(), _cn(sig["subject"]).lower(), sig["thumbprint"].lower()} - {""}
    if publisher.strip().lower() not in names:
        raise Refused(f"{path.name} is signed by {sig['subject']}, not by {publisher}.")
    return sig["subject"]


def describe(platform: str, path: Path) -> dict:
    p = path.expanduser().resolve()
    if p.name != NAMES[platform]:
        raise Refused(f"The {platform} installer must be named {NAMES[platform]}, as in the release, not {p.name}.")
    h = hashlib.sha256()
    size = 0
    try:
        with p.open("rb") as f:
            for block in iter(lambda: f.read(1 << 20), b""):
                h.update(block)
                size += len(block)
    except OSError as e:
        raise Refused(f"Could not read {p} ({e.strerror}).") from None
    if not 0 < size <= update.MAX_ASSET_BYTES:
        raise Refused(f"{p.name} is {size} bytes; an update must be between 1 byte and 2 GiB.")
    return {"name": p.name, "sha256": h.hexdigest(), "size": size}


def build(
    version: str,
    files: dict[str, Path],
    publisher: str | None,
    team_id: str | None,
    published: str,
    allow_unsigned: bool = False,
) -> bytes:
    if not update.SEMVER.fullmatch(version):
        raise Refused(f"{version!r} is not a version like 0.3.0.")
    if not files:
        raise Refused("Name at least one installer (--windows, --macos or --linux).")
    assets = {}
    for plat, path in files.items():
        a = describe(plat, path)
        if plat == "windows-x64":
            a["publisher"] = check_windows(path, version, publisher, allow_unsigned)
        if plat == "macos-arm64":
            a["team_id"] = team_id
        assets[plat] = a
    manifest = {
        "schema": 1,
        "version": version,
        "tag": f"v{version}",
        "published": published,
        "notes_url": f"https://github.com/{update.FEED_REPO}/releases/tag/v{version}",
        "assets": assets,
    }
    return (json.dumps(manifest, indent=2, sort_keys=True) + "\n").encode("utf-8")


def sign(args) -> list[Path]:
    from cryptography.hazmat.primitives import serialization

    files = {
        p: Path(v)
        for p, v in (("windows-x64", args.windows), ("macos-arm64", args.macos), ("linux-x86_64", args.linux))
        if v
    }
    published = args.published or time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    raw = build(args.version, files, args.publisher, args.team_id, published, args.allow_unsigned)
    key = load_private(Path(args.key))
    public = key.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    signature = base64.b64encode(key.sign(raw)) + b"\n"

    # Read both back the way an installed Heffy does.
    keys_file = Path(args.keys) if args.keys else update.KEYS_FILE
    listed = update.load_keys(keys_file)
    if public not in listed:
        if not args.allow_unlisted_key:
            raise Refused(
                f"This key is not in {keys_file}, so no installed Heffy would accept the update. "
                "Add its entry there first, or pass --allow-unlisted-key for a test release."
            )
        listed = [public]
    try:
        update.verify_signature(raw, signature, listed)
        m = update.parse_manifest(raw)
    except update.UpdateError as e:
        raise Refused(str(e)) from None
    if m.version != args.version or set(m.assets) != set(files):
        raise Refused("The manifest did not read back as written.")

    out = Path(args.out).expanduser().resolve()
    out.mkdir(parents=True, exist_ok=True)
    written = []
    for name, data in ((update.MANIFEST_NAME, raw), (update.SIGNATURE_NAME, signature)):
        p = out / name
        p.write_bytes(data)
        written.append(p)
    return written


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="release-sign-manifest", description=__doc__.split("\n\n")[0])
    sub = p.add_subparsers(dest="cmd", required=True)
    k = sub.add_parser("keygen", help="make the update key pair, once")
    k.add_argument("--private", required=True, help="where to write the encrypted private key (outside the repo)")
    k.add_argument("--id", required=True, help="a name for the key in update_keys.json, e.g. 2026-12")
    r = sub.add_parser("rekey", help="re-encrypt a key an older version of this script made")
    r.add_argument("--private", required=True, help="the encrypted private key")
    s = sub.add_parser("sign", help="write and sign heffy-update.json for one release")
    s.add_argument("--version", required=True)
    s.add_argument("--windows", help="Heffy-windows-x64.msi of this release")
    s.add_argument("--macos", help="Freefall-macOS.dmg of this release")
    s.add_argument("--linux", help="Freefall-linux-x86_64.AppImage of this release")
    s.add_argument("--publisher", help="who signed the MSI (Authenticode): the subject, its CN or the thumbprint")
    s.add_argument(
        "--allow-unsigned", action="store_true", help="the MSI has no Authenticode signature (no certificate yet)"
    )
    s.add_argument("--team-id", help="the Apple Team ID the DMG is signed with")
    s.add_argument("--key", required=True, help="the encrypted private key from keygen")
    s.add_argument("--keys", help="the key list to check against (default: src/freefall/update_keys.json)")
    s.add_argument("--allow-unlisted-key", action="store_true", help="sign with a key the key list lacks (tests)")
    s.add_argument("--published", help="the release time, UTC, like 2026-12-20T10:00:00Z (default: now)")
    s.add_argument("--out", required=True, help="the folder for heffy-update.json and its .sig")
    args = p.parse_args(argv)
    try:
        if args.cmd == "keygen":
            entry = keygen(Path(args.private), args.id)
            print(f"Wrote the encrypted private key to {Path(args.private).expanduser().resolve()}.")
            print("Add this entry to the keys list in src/freefall/update_keys.json:")
            print(json.dumps(entry, indent=2))
        elif args.cmd == "rekey":
            entry = rekey(Path(args.private))
            print(f"Re-encrypted {Path(args.private).expanduser().resolve()}; its public key is {entry['ed25519']}.")
        else:
            for path in sign(args):
                print(f"wrote {path}")
            print("Both files read back as an installed Heffy reads them. Upload them to the draft release.")
    except Refused as e:
        print(f"release-sign-manifest: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
