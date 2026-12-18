# Releasing an update Heffy can install by itself

An installed Heffy updates only from a release that carries `heffy-update.json`
and `heffy-update.json.sig`. The `.sig` is an Ed25519 signature made with the
update key, and every Heffy build carries the public half of that key in
`src/freefall/update_keys.json`. The manifest names each installer with its
SHA-256 and size. Heffy refuses a manifest that does not verify, a version
that is not newer than the one running, and an installer whose bytes differ
from the manifest by even one bit.

The private key never goes to GitHub, not even as a CI secret. Someone who
takes over the GitHub account can then publish a release, but no installed
Heffy will take it.

The current key is `2026-12`, made in December 2026. A build with no key in
`update_keys.json` refuses every update.

## Once: make the update key

You need the development environment from CONTRIBUTING.md and about ten
minutes.

1. Pick where the private key will live. Use a folder outside this repository
   on a drive you control, ideally an encrypted USB stick that stays
   unplugged between releases. The script refuses any path inside the
   repository.
2. Make the key. The script asks for a passphrase twice (at least 12
   characters). Store the passphrase in your password manager.

   ```
   python scripts/release-sign-manifest.py keygen --private E:/heffy-keys/update-key.pem --id 2026-12
   ```

   It writes the private key encrypted with that passphrase and prints an
   entry like `{"id": "2026-12", "ed25519": "..."}`.
3. Back up the `.pem` file to a second place, for example a second USB stick
   in a drawer. If you lose the key, the installed copies cannot take an
   update until each person installs a new MSI by hand.
4. Paste the printed entry into the `keys` list of
   `src/freefall/update_keys.json`, commit it and ship that in the next
   release. From that release on, every build accepts updates signed with
   this key.

To replace the key later, add the new entry next to the old one, ship a
release with both, sign later releases with the new key, and remove the old
entry once nobody runs a build older than that.

## Every release: sign the manifest

The release workflow builds the installers into a draft release. Sign after
the installers are final, because Authenticode signing changes the MSI's bytes
and with them its SHA-256.

1. Download the MSI from the draft and check it against the draft's
   `SHA256SUMS`:

   ```
   gh release download v0.3.0 --pattern Heffy-windows-x64.msi --pattern SHA256SUMS --dir release-0.3.0
   ```

2. Plug in the key and sign. The passphrase is asked for at the prompt; it
   can also come from `HEFFY_UPDATE_KEY_PASSPHRASE`, but never from an
   argument.

   ```
   python scripts/release-sign-manifest.py sign --version 0.3.0 \
       --windows release-0.3.0/Heffy-windows-x64.msi \
       --key E:/heffy-keys/update-key.pem --out release-0.3.0/signed
   ```

   Add `--publisher "<the certificate's subject>"` when the MSI is
   Authenticode-signed, `--macos` and `--team-id` for the DMG, and `--linux`
   for the AppImage. The script reads both files back the way an installed
   Heffy does. It refuses a key that `update_keys.json` does not list, so a
   release can't go out signed with a key no build trusts.
3. Unplug the key, upload the two files to the draft and publish it:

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
