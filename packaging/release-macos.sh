#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
REPO=$(pwd)
: "${SIGN_IDENTITY:?set SIGN_IDENTITY to the Developer ID Application identity, e.g. 'Developer ID Application: <org> (<TEAMID>)'}"
if [ -z "${NOTARY_PROFILE:-}" ] && { [ -z "${NOTARY_KEY:-}" ] || [ -z "${NOTARY_KEY_ID:-}" ] || [ -z "${NOTARY_ISSUER:-}" ]; }; then
  echo "set NOTARY_PROFILE (a notarytool keychain profile) or all of NOTARY_KEY (App Store Connect API .p8 path), NOTARY_KEY_ID, NOTARY_ISSUER" >&2
  exit 1
fi
KEYCHAIN_ARG=""
RESTORE_KEYCHAINS=""
STAGE=""
cleanup() {
  cd "$REPO"
  [ -n "$STAGE" ] && rm -rf "$STAGE"
  if [ -n "$RESTORE_KEYCHAINS" ]; then
    security list-keychains -d user -s $RESTORE_KEYCHAINS 2>/dev/null || true
  fi
}
trap cleanup EXIT
if [ -n "${SIGN_KEYCHAIN:-}" ]; then
  [ -f "$SIGN_KEYCHAIN" ] || { echo "SIGN_KEYCHAIN $SIGN_KEYCHAIN does not exist" >&2; exit 1; }
  if [ -n "${SIGN_KEYCHAIN_PASSWORD_FILE:-}" ]; then
    security unlock-keychain -p "$(cat "$SIGN_KEYCHAIN_PASSWORD_FILE")" "$SIGN_KEYCHAIN"
  else
    security unlock-keychain "$SIGN_KEYCHAIN"
  fi
  RESTORE_KEYCHAINS=$(security list-keychains -d user | sed -e 's/^[[:space:]]*//' -e 's/"//g' | tr '
' ' ')
  security list-keychains -d user -s "$SIGN_KEYCHAIN" $RESTORE_KEYCHAINS
  KEYCHAIN_ARG="--keychain $SIGN_KEYCHAIN"
fi
security find-identity -v -p codesigning ${SIGN_KEYCHAIN:-} 2>/dev/null | grep -Fq "$SIGN_IDENTITY" || { echo "identity '$SIGN_IDENTITY' is not visible; over ssh the login keychain is locked, so point SIGN_KEYCHAIN at a dedicated build keychain that holds it" >&2; exit 1; }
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
codesign --force --options runtime --timestamp $KEYCHAIN_ARG --sign "$SIGN_IDENTITY" "$STAGE/kb"
codesign --verify --strict --verbose=2 "$STAGE/kb"
rm -f "$DMG"
hdiutil create -volname "kbkit $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
codesign --force --timestamp $KEYCHAIN_ARG --sign "$SIGN_IDENTITY" "$DMG"
if [ -n "${NOTARY_PROFILE:-}" ]; then
  xcrun notarytool submit "$DMG" --keychain-profile "$NOTARY_PROFILE" --wait
else
  xcrun notarytool submit "$DMG" --key "$NOTARY_KEY" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER" --wait
fi
xcrun stapler staple "$DMG"
xcrun stapler validate "$DMG"
spctl --assess --type open --context context:primary-signature --verbose=2 "$DMG"
cd "$OUT"
NAME=$(basename "$DMG")
grep -v " \*\{0,1\}$NAME\$" SHA256SUMS > SHA256SUMS.new || true
shasum -a 256 "$NAME" >> SHA256SUMS.new
mv SHA256SUMS.new SHA256SUMS
KB_RELEASE_TAG="$TAG" python3 ../../downloads.py "$VERSION" "$SRC_HASH" > /dev/null
echo "dmg signed, notarized, stapled: $DMG"
