# Cutting a release

Three artifacts, one downloads page, every file hashed. The source-manifest hash printed by `kb manifest source --dir <checkout>` is the identity of the code that built them, and it now covers these scripts; the release manifest records it together with the git tag.

## Before cutting

- `cargo clippy --all-targets` clean, `cargo test` green, `kb selftest` PASS on Windows and on the Linux artifact.
- The version in `Cargo.toml` is the version being cut, the working tree is clean, and HEAD carries the tag `v<version>`. Both scripts refuse a dirty tree, a checkout that is not a git repository, and a compiler other than the pinned one, before building. An untagged HEAD is recorded as `untagged-<hash>` in the manifest rather than refused; the macOS script then refuses to run unless its checkout carries the same tag the Windows build recorded.

## Windows and Linux, from the Windows build machine

```
sh packaging/release.sh
```

Builds the Windows binary with the pinned toolchain, builds the Linux binary inside WSL from a copy of the tree (`packaging/release-linux.sh`), zips and tars them with the README and license, writes `SHA256SUMS` over exactly those two files, `RELEASE-MANIFEST.json`, and `downloads.html` under `packaging/dist/<version>/`. The page lists the macOS dmg as not built until the step below runs. Re-running this script discards any dmg already in that directory, so the macOS step is repeated after it. `packaging/dist/` is ignored by git; it is the thing to publish, not to commit.

## macOS, on an Apple silicon Mac with the Xcode command-line tools

One-time: store the notary credential, `xcrun notarytool store-credentials <profile> --apple-id <id> --team-id <team> --password <app-specific-password>`, and confirm the Developer ID Application certificate is in the login keychain with `security find-identity -v -p codesigning`. An Apple Development certificate is not enough; notarization requires Developer ID. Run the release in a Terminal at the Mac, not over ssh: the login keychain is locked in an ssh session and both codesign and notarytool need it open.

Then:

1. Check out the same release commit, clean, with the tag present. When the Mac has no access to the repository, carry it over as a bundle: `git bundle create kbkit.bundle v<version>` on the build machine includes the tag, and `git clone kbkit.bundle` on the Mac keeps it.
2. Copy `packaging/dist/<version>/` from the Windows build machine into the checkout. The script refuses to run without its `SHA256SUMS`, verifies the copied Windows and Linux artifacts against it, and checks that the Windows build's tag and source-manifest hash equal the ones computed on the Mac, which proves both machines built the same commit.
3. Run:

```
SIGN_IDENTITY="Developer ID Application: <name> (<TEAMID>)" NOTARY_PROFILE=<profile> sh packaging/release-macos.sh
```

The script builds with the pinned toolchain, signs the binary with the hardened runtime and a timestamp, verifies the signature, builds the dmg with an `install.sh` that refuses an unwritable destination instead of failing on a permission error, signs the dmg, submits it for notarization and waits, staples the ticket, validates the staple, runs Gatekeeper's assessment, replaces the dmg's line in `SHA256SUMS`, and regenerates the downloads page with all three artifacts. Nothing else is done by hand.

4. Copy the merged `packaging/dist/<version>/` to wherever the downloads page is served; the page links each artifact by name in the same directory.

## Notes

- The Linux binary is linked against the glibc of the WSL Ubuntu that built it; it runs on distributions with that glibc or newer. A static musl build is a possible later target.
- `downloads.py` refuses to write a page while the Windows or Linux artifact is missing unless `ALLOW_PARTIAL=1` is set.
