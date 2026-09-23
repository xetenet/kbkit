# Cutting a release

Three artifacts, one downloads page, every file hashed. The source-manifest hash printed by `kb manifest source --dir <checkout>` is the identity of the code that built them, and it now covers these scripts; the release manifest records it together with the git tag.

## Before cutting

- `cargo clippy --all-targets` clean, `cargo test` green, `cargo audit` reporting no advisories, `kb selftest` PASS on Windows and on the Linux artifact.
- The version in `Cargo.toml` is the version being cut, the working tree is clean, and HEAD carries the tag `v<version>`. `release.sh` and `release-macos.sh` refuse a dirty tree, a checkout that is not a git repository, and a compiler other than the pinned one, before building; `release-linux.sh` is run by `release.sh` and checks only the compiler. The Windows script also refuses a non-MSVC host toolchain. Each build maps the build user's home directory out of the binary and refuses to package a binary that still names that user. An untagged HEAD is recorded as `untagged-<hash>` in the manifest rather than refused; the macOS script then refuses to run unless its checkout carries the same tag the Windows build recorded.

## Windows and Linux, from the Windows build machine

```
sh packaging/release.sh
```

Builds the Windows binary with the pinned toolchain, builds the Linux binary inside WSL from a copy of the tree (`packaging/release-linux.sh`), zips and tars them with the README and license, writes `SHA256SUMS` over exactly those two files, `RELEASE-MANIFEST.json`, and `downloads.html` under `packaging/dist/<version>/`. The page lists the macOS dmg as not built until the step below runs. Re-running this script discards any dmg already in that directory, so the macOS step is repeated after it. `packaging/dist/` is ignored by git; it is the thing to publish, not to commit.

## macOS, on an Apple silicon Mac with the Xcode command-line tools

One-time: a Developer ID Application certificate and a Developer ID Installer certificate (an Apple Development certificate signs nothing that leaves the machine; the installer certificate signs the package inside the dmg) and a notary credential, either a notarytool keychain profile from `xcrun notarytool store-credentials <profile> --apple-id <id> --team-id <team> --password <app-specific-password>`, or an App Store Connect API key, which the script takes as `NOTARY_KEY` (the `.p8` path), `NOTARY_KEY_ID`, and `NOTARY_ISSUER`.

Over ssh the login keychain is locked and `security find-identity` shows only what needs no window server, so the Developer ID certificate is invisible there even when it is installed. Either run in a Terminal at the Mac, or keep the certificate in a dedicated build keychain and pass it as `SIGN_KEYCHAIN`, with its password in a file named by `SIGN_KEYCHAIN_PASSWORD_FILE`; the script unlocks it, puts it on the search list for the run, and restores the list on exit. The script refuses to start unless the identity is visible.

Then:

1. Check out the same release commit, clean, with the tag present. When the Mac has no access to the repository, carry it over as a bundle: `git bundle create kbkit.bundle <branch> v<version>` on the build machine carries the branch and the tag, and `git clone -b <branch> kbkit.bundle` followed by `git checkout v<version>` on the Mac gives the tagged commit.
2. Copy `packaging/dist/<version>/` from the Windows build machine into the checkout. A user must be logged in at the Mac, because Finder lays out the dmg window; the script refuses to run without Finder. The script refuses to run without its `SHA256SUMS`, verifies the copied Windows and Linux artifacts against it, and checks that the Windows build's tag and source-manifest hash equal the ones computed on the Mac, which shows both machines built the same source under the same tag.
3. Run:

```
SIGN_IDENTITY="Developer ID Application: <name> (<TEAMID>)" NOTARY_PROFILE=<profile> sh packaging/release-macos.sh
```

or, with a build keychain and an API key:

```
SIGN_IDENTITY="Developer ID Application: <name> (<TEAMID>)" SIGN_KEYCHAIN=<path to the build keychain> SIGN_KEYCHAIN_PASSWORD_FILE=<path to its password file> NOTARY_KEY=~/.appstoreconnect/private_keys/AuthKey_<KEYID>.p8 NOTARY_KEY_ID=<KEYID> NOTARY_ISSUER=<issuer-uuid> sh packaging/release-macos.sh
```

Notarization uploads the dmg to Apple and leaves a submission against the account; everything before it is local.

The script builds with the pinned toolchain, signs the binary with the hardened runtime and a timestamp, builds `Install kbkit.pkg` from it with `pkgbuild` (identifier `com.xetenet.kbkit`, installs `/opt/kbkit/bin/kb`, `/opt/kbkit/share/doc/`, and `/etc/paths.d/kbkit`, which puts `kb` on the PATH of every new terminal; the package touches no directory a user might own, such as `/usr/local/bin`, because Installer applies the package's recorded ownership to existing directories), rewrites the package archive's own owner records to root and wheel with `packaging/pkg_owner.py`, since `pkgbuild` records the builder's login name there, signs it with `productsign` and the installer identity (`INSTALLER_IDENTITY`, derived from `SIGN_IDENTITY` when unset), refuses it if any other owner remains, notarizes and staples the package, lays the dmg window out through Finder (600 by 400, the package pinned under the arrow, `packaging/dmg/dmg-background.png` behind it), compresses the image, signs the dmg, notarizes and staples it, runs Gatekeeper's assessment on both, replaces the dmg's line in `SHA256SUMS`, and regenerates the downloads page with all three artifacts. Two notarization submissions per release: the package, so it verifies when copied out of the image, and the dmg. Nothing else is done by hand.

To change the window picture, edit `packaging/dmg/make_background.swift` and run `swift packaging/dmg/make_background.swift packaging/dmg/dmg-background.png <fonts-dir>` on a Mac, where the fonts directory holds `SourceSerif4-Variable.ttf` and `Inter-Variable.ttf`. The picture is 1200 by 800 at 144 dpi, which Finder places as the 600 by 400 window.

4. Copy the merged `packaging/dist/<version>/` back to the Windows build machine, including `kb-macos-arm64`, the signed binary the script leaves beside the dmg.
5. Build the PyPI wheels there with `python packaging/wheels.py <version>`. It writes one wheel per platform under `packaging/dist/<version>/wheels/`, each carrying the release binary under the commands `kb` and `xete-kbkit`; the Linux tag names the newest glibc symbol the binary needs. Check each with `uv tool install <wheel>` on its platform, then upload with `twine upload packaging/dist/<version>/wheels/*`. The package is named `xete-kbkit` on PyPI.
6. Attach the three artifacts, `SHA256SUMS`, and `RELEASE-MANIFEST.json` to the GitHub release for the tag.

## Notes

- The Linux binary is linked against the glibc of the WSL Ubuntu that built it; it runs on distributions with that glibc or newer. A static musl build is the planned fix, so the Linux wheel can carry an older manylinux tag.
- `downloads.py` refuses to write a page while the Windows or Linux artifact is missing unless `ALLOW_PARTIAL=1` is set.
- Uninstall on macOS: `sudo rm -r /opt/kbkit /etc/paths.d/kbkit`, then `sudo pkgutil --forget com.xetenet.kbkit`.
- The Linux tarball records its files as owned by root with fixed modes and a zero timestamp, so nothing about the build machine's accounts travels with it.
