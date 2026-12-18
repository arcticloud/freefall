"""Make and sign heffy-update.json, the file built-in updates trust. Stdlib plus `cryptography`.

    python scripts/release-sign-manifest.py keygen --private D:/heffy-update-key.pem --id 2026-12
    python scripts/release-sign-manifest.py sign --version 0.3.0 --windows Heffy-windows-x64.msi \
        --key D:/heffy-update-key.pem --out signed/

`keygen` runs once. It writes the private key, encrypted with a passphrase,
to a file outside this repository and prints the public key entry for
src/freefall/update_keys.json. `sign` hashes the installers of one release,
writes heffy-update.json and heffy-update.json.sig into --out, and reads both
back through freefall.update exactly as an installed Heffy would before it
says done. It refuses a key that update_keys.json does not list, unless
--allow-unlisted-key is given (a test release).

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
MIN_PASSPHRASE = 12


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


def keygen(private: Path, key_id: str) -> dict:
    from cryptography.hazmat.primitives import serialization
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

    path = outside_repo(private, "private key")
    if path.exists():
        raise Refused(f"{path} already exists. Heffy never overwrites an update key.")
    secret = passphrase(confirm=True)
    key = Ed25519PrivateKey.generate()
    pem = key.private_bytes(
        serialization.Encoding.PEM,
        serialization.PrivateFormat.PKCS8,
        serialization.BestAvailableEncryption(secret),
    )
    path.parent.mkdir(parents=True, exist_ok=True)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0), 0o600)
    with os.fdopen(fd, "wb") as f:
        f.write(pem)
    raw = key.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    return public_entry(key_id, raw)


def load_private(path: Path):
    from cryptography.hazmat.primitives import serialization
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

    path = outside_repo(path, "private key")
    try:
        pem = path.read_bytes()
    except OSError as e:
        raise Refused(f"Could not read the private key at {path} ({e.strerror}).") from None
    try:
        key = serialization.load_pem_private_key(pem, password=passphrase(confirm=False))
    except (ValueError, TypeError):
        raise Refused("The passphrase is wrong, or the file is not an encrypted update key.") from None
    if not isinstance(key, Ed25519PrivateKey):
        raise Refused("The key is not an Ed25519 key.")
    return key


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


def build(version: str, files: dict[str, Path], publisher: str | None, team_id: str | None, published: str) -> bytes:
    if not update.SEMVER.fullmatch(version):
        raise Refused(f"{version!r} is not a version like 0.3.0.")
    if not files:
        raise Refused("Name at least one installer (--windows, --macos or --linux).")
    assets = {}
    for plat, path in files.items():
        a = describe(plat, path)
        if plat == "windows-x64":
            a["publisher"] = publisher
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
    raw = build(args.version, files, args.publisher, args.team_id, published)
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
    s = sub.add_parser("sign", help="write and sign heffy-update.json for one release")
    s.add_argument("--version", required=True)
    s.add_argument("--windows", help="Heffy-windows-x64.msi of this release")
    s.add_argument("--macos", help="Freefall-macOS.dmg of this release")
    s.add_argument("--linux", help="Freefall-linux-x86_64.AppImage of this release")
    s.add_argument("--publisher", help="the Authenticode subject the MSI is signed with, when it is")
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
