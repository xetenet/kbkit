# Cutting a release

Three artifacts, one downloads page, every file hashed. The source-manifest hash printed by `kb manifest source --dir <checkout>` is the identity of the code that built them; the release manifest records it.

## Windows and Linux, from the Windows build machine

```
sh packaging/release.sh
```

Builds the Windows binary with the pinned toolchain, builds the Linux binary inside WSL from a clean copy of the tree (`packaging/release-linux.sh`), zips and tars them with the README and license, writes `SHA256SUMS`, `RELEASE-MANIFEST.json`, and `downloads.html` under `packaging/dist/<version>/`. The downloads page lists the macOS dmg as not built until the step below runs.

## macOS, on a Mac with the Xcode command-line tools

One-time: store the notary credential, `xcrun notarytool store-credentials <profile> --apple-id <id> --team-id <team> --password <app-specific-password>`, and confirm the Developer ID Application certificate is in the login keychain with `security find-identity -v -p codesigning`.

Then, from a checkout at the release commit:

```
SIGN_IDENTITY="Developer ID Application: <name> (<TEAMID>)" NOTARY_PROFILE=<profile> sh packaging/release-macos.sh
```

The script builds with the pinned toolchain, signs the binary with the hardened runtime and a timestamp, verifies the signature, builds the dmg with an `install.sh`, signs the dmg, submits it for notarization and waits, staples the ticket, validates the staple, runs Gatekeeper's assessment, appends the dmg hash to `SHA256SUMS`, and regenerates the downloads page. Nothing else is done by hand.

Copy `packaging/dist/<version>/` to wherever the downloads page is served; the page links each artifact by name in the same directory.

## What must be true before cutting

- `cargo clippy --all-targets` clean, `cargo test` green, `kb selftest` PASS, and the composed golden's last run recorded in the README.
- The version in `Cargo.toml` is the version being cut and the commit is tagged.
- The source-manifest hash in `RELEASE-MANIFEST.json` equals `kb manifest source` over the tagged checkout.
