# Releasing an update Heffy can install by itself

An installed Heffy updates only from a release that carries `heffy-update.json`
and `heffy-update.json.sig`. The `.sig` is an Ed25519 signature made with the
update key, and every Heffy build carries the public half of that key in
`src/freefall/update_keys.json`. The manifest names each installer with its
SHA-256 and size. Heffy refuses a manifest that does not verify, a version
that is not newer than the installed one, and an installer whose bytes differ
from the manifest by even one bit. It checks all of that again right before
it installs, and the installer's own ProductVersion has to be the signed
version.

The private key never goes to GitHub, not even as a CI secret. So someone who
takes over the GitHub account or the release workflow can publish a release,
but no installed Heffy takes it unless the key holder signs it. That only
helps if the key holder signs an installer the attacker could not have made.
The signing script therefore refuses a Windows installer that is not
Authenticode-signed by the publisher you name, so the protection is as strong
as that certificate. While there is no certificate yet, `--allow-unsigned`
signs an unsigned MSI, and then the protection is only as strong as where you
got the MSI from. In that case build it on your own PC from the release tag
(below) and never sign the file from the draft.

The current key is `2026-12`, made in December 2026. A build with no key in
`update_keys.json` refuses every update.

## Once: make the update key

You need the development environment from CONTRIBUTING.md and about ten
minutes.

1. Pick where the private key will live: a folder outside this repository on
   an NTFS drive that only you use. An encrypted USB stick (BitLocker To Go,
   formatted NTFS) that stays unplugged between releases is a good place. The
   script refuses a path inside the repository, and a folder other accounts
   can change. If the folder does not exist yet, the script makes it so that
   only your account can open it.
2. Make the key. The script asks for a passphrase twice (at least 16
   characters). Store the passphrase in your password manager or in Windows
   Credential Manager.

   ```
   python scripts/release-sign-manifest.py keygen --private F:/heffy-keys/update-key.pem --id 2026-12
   ```

   It writes the private key in a file only your account can open,
   encrypted with that passphrase (scrypt with 256 MiB of memory per guess,
   then AES-256-GCM), and prints an entry like
   `{"id": "2026-12", "ed25519": "..."}`.
3. Back up the `.pem` file to a second place, for example a second USB stick
   in a drawer. If you lose the key, the installed copies cannot take an
   update until each person installs a new MSI by hand.
4. Paste the printed entry into the `keys` list of
   `src/freefall/update_keys.json`, commit it and ship that in the next
   release. From that release on, every build accepts updates signed with
   this key.

A key made by an earlier version of the script (a PKCS8 file) still works
after one `rekey`, which keeps the same key and re-encrypts it the current
way:

```
python scripts/release-sign-manifest.py rekey --private F:/heffy-keys/update-key.pem
```

To replace the key later, add the new entry next to the old one, ship a
release with both, sign later releases with the new key, and remove the old
entry once nobody runs a build older than that.

## Every release: sign the manifest

The release version lives in three files that must agree: `clients/Cargo.toml`
(heffy.exe compares updates against it), `pyproject.toml` and
`src/freefall/__init__.py`. Raise all three together. The release workflow
and `build-msi.ps1` refuse a tag that is not that version
(`scripts/ci/release_version.py`).

Sign after the installer is final, because Authenticode signing changes the
MSI's bytes and with them its SHA-256.

1. Get an MSI you trust.

   With a certificate, take the MSI that was signed with it: build it on your
   PC with the certificate (see the next section), or download the draft's
   MSI and Authenticode-sign it yourself with `signtool`.

   Without a certificate, build it on your PC from the tag and replace the
   draft's MSI with yours:

   ```
   git checkout v0.3.0
   pwsh clients/windows/packaging/build-msi.ps1 -Version 0.3.0
   copy clients/windows/packaging/out/Heffy-0.3.0-x64.msi release-0.3.0/Heffy-windows-x64.msi
   ```

2. Plug in the key and sign. The passphrase is asked for at the prompt; it
   can also come from `HEFFY_UPDATE_KEY_PASSPHRASE`, but never from an
   argument.

   ```
   python scripts/release-sign-manifest.py sign --version 0.3.0 \
       --windows release-0.3.0/Heffy-windows-x64.msi --publisher "<the certificate's CN>" \
       --key F:/heffy-keys/update-key.pem --out release-0.3.0/signed
   ```

   The script asks Windows whether the MSI carries a valid, timestamped
   Authenticode signature by that publisher (`--publisher` takes the
   certificate's subject, its CN or its thumbprint), and reads the MSI's own
   ProductVersion, which must be `--version`. Without a certificate, use
   `--allow-unsigned` instead of `--publisher`. Add `--macos` and
   `--team-id` for the DMG and `--linux` for the AppImage. The script reads
   both files back the way an installed Heffy does, and refuses a key that
   `update_keys.json` does not list, so a release can't go out signed with a
   key no build trusts.
3. Unplug the key, upload the two files (and your MSI, if you built it) to
   the draft, update `SHA256SUMS` for the MSI you uploaded, and publish:

   ```
   gh release upload v0.3.0 release-0.3.0/signed/heffy-update.json release-0.3.0/signed/heffy-update.json.sig
   ```

## Signing the Windows binaries (Authenticode)

`clients/windows/packaging/build-msi.ps1` signs `heffy.exe`, `heffy-cli.exe`
and the MSI when it is given a certificate, and builds exactly as before when
it is not (it then says the output is unsigned). It uses SHA-256 file digests
and an RFC 3161 timestamp, and checks each file with `signtool verify /pa`.
No password or secret goes on a command line or into the build log.

A certificate in the Windows certificate store, for example one on a
hardware token:

```
pwsh clients/windows/packaging/build-msi.ps1 -Version 0.3.0 -SignCertThumbprint <40 hex characters>
```

Azure Artifact Signing (the signtool dlib and a metadata file; the Azure login
comes from the environment, as `DefaultAzureCredential` reads it):

```
pwsh clients/windows/packaging/build-msi.ps1 -Version 0.3.0 -SignAzureDlib <path>\x64\Azure.CodeSigning.Dlib.dll -SignAzureMetadata <path>\metadata.json
```

`-SignTool` picks a `signtool.exe` (the newest one in the Windows SDK by
default) and `-SignTimestampUrl` a timestamp server.
