#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
: "${SIGN_IDENTITY:?set SIGN_IDENTITY to the Developer ID Application identity, e.g. 'Developer ID Application: XETENET LLC (TEAMID)'}"
: "${NOTARY_PROFILE:?set NOTARY_PROFILE to the notarytool keychain profile created with: xcrun notarytool store-credentials}"
git rev-parse --git-dir >/dev/null 2>&1 || { echo "not a git checkout; release from a clone that carries the tag" >&2; exit 1; }
if [ -n "$(git status --porcelain)" ]; then
  echo "working tree is dirty; check out the release commit cleanly first" >&2
  exit 1
fi
ARCH=$(uname -m)
if [ "$ARCH" != "arm64" ]; then
  echo "this release targets arm64 Macs; build on Apple silicon" >&2
  exit 1
fi
VERSION=$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/')
TAG=$(git describe --tags --exact-match 2>/dev/null || echo "untagged-$(git rev-parse --short HEAD)")
OUT="packaging/dist/$VERSION"
if [ ! -f "$OUT/SHA256SUMS" ]; then
  echo "$OUT/SHA256SUMS is missing: copy packaging/dist/$VERSION/ from the Windows build machine first (see RELEASE.md)" >&2
  exit 1
fi
RECORDED_TAG=$(python3 -c "import json;print(json.load(open('$OUT/RELEASE-MANIFEST.json'))['tag'])")
[ "$RECORDED_TAG" = "$TAG" ] || { echo "this checkout is $TAG but the Windows build recorded $RECORDED_TAG; clone from a bundle that carries the tag" >&2; exit 1; }
(cd "$OUT" && grep -E "kbkit-$VERSION-(windows|linux)-" SHA256SUMS | shasum -a 256 -c -) || { echo "the copied Windows or Linux artifact does not match SHA256SUMS; copy packaging/dist/$VERSION/ again" >&2; exit 1; }
STAGE="$OUT/macos-stage"
DMG="$OUT/kbkit-$VERSION-macos-arm64.dmg"
PIN=$(grep -m1 'channel' rust-toolchain.toml | sed -E 's/.*"([^"]+)".*/\1/')
ACTUAL=$(rustc --version | awk '{print $2}')
[ "$ACTUAL" = "$PIN" ] || { echo "rustc $ACTUAL is not the pinned $PIN" >&2; exit 1; }
mkdir -p "$STAGE"
cargo build --release --locked
SRC_HASH=$(./target/release/kb manifest source --dir . 2>&1 >/dev/null | awk '{print $4}')
[ "${#SRC_HASH}" -eq 64 ] || { echo "could not compute the source manifest hash" >&2; exit 1; }
RECORDED=$(python3 -c "import json;print(json.load(open('$OUT/RELEASE-MANIFEST.json'))['source_manifest_sha256'])")
[ "$RECORDED" = "$SRC_HASH" ] || { echo "source manifest hash $SRC_HASH differs from the Windows build's $RECORDED; not the same commit" >&2; exit 1; }
cp target/release/kb "$STAGE/kb"
cp README.md LICENSE "$STAGE/"
printf '%s\n' '#!/bin/sh' 'set -eu' 'DEST="${1:-/usr/local/bin}"' 'if [ ! -w "$DEST" ] && [ ! -w "$(dirname "$DEST")" ]; then echo "$DEST is not writable; run with sudo or pass a writable directory, e.g. ./install.sh ~/bin" >&2; exit 1; fi' 'mkdir -p "$DEST"' 'cp "$(dirname "$0")/kb" "$DEST/kb"' 'chmod 755 "$DEST/kb"' 'echo "installed $DEST/kb"' > "$STAGE/install.sh"
chmod 755 "$STAGE/install.sh"
codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$STAGE/kb"
codesign --verify --strict --verbose=2 "$STAGE/kb"
rm -f "$DMG"
hdiutil create -volname "kbkit $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
codesign --force --timestamp --sign "$SIGN_IDENTITY" "$DMG"
xcrun notarytool submit "$DMG" --keychain-profile "$NOTARY_PROFILE" --wait
xcrun stapler staple "$DMG"
xcrun stapler validate "$DMG"
spctl --assess --type open --context context:primary-signature --verbose=2 "$DMG"
rm -rf "$STAGE"
cd "$OUT"
NAME=$(basename "$DMG")
grep -v " \*\{0,1\}$NAME\$" SHA256SUMS > SHA256SUMS.new || true
shasum -a 256 "$NAME" >> SHA256SUMS.new
mv SHA256SUMS.new SHA256SUMS
KB_RELEASE_TAG="$TAG" python3 ../../downloads.py "$VERSION" "$SRC_HASH" > /dev/null
echo "dmg signed, notarized, stapled: $DMG"
