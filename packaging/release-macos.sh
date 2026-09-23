#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
REPO=$(pwd)
: "${SIGN_IDENTITY:?set SIGN_IDENTITY to the Developer ID Application identity, e.g. 'Developer ID Application: <org> (<TEAMID>)'}"
INSTALLER_IDENTITY="${INSTALLER_IDENTITY:-$(printf '%s' "$SIGN_IDENTITY" | sed 's/Developer ID Application/Developer ID Installer/')}"
if [ -z "${NOTARY_PROFILE:-}" ] && { [ -z "${NOTARY_KEY:-}" ] || [ -z "${NOTARY_KEY_ID:-}" ] || [ -z "${NOTARY_ISSUER:-}" ]; }; then
  echo "set NOTARY_PROFILE (a notarytool keychain profile) or all of NOTARY_KEY (App Store Connect API .p8 path), NOTARY_KEY_ID, NOTARY_ISSUER" >&2
  exit 1
fi
KEYCHAIN_ARG=""
RESTORE_KEYCHAINS=""
STAGE=""
VOLUME=""
cleanup() {
  cd "$REPO"
  if [ -n "$VOLUME" ]; then
    hdiutil detach "$VOLUME" -force >/dev/null 2>&1 || true
  fi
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
  RESTORE_KEYCHAINS=$(security list-keychains -d user | sed -e 's/^[[:space:]]*//' -e 's/"//g' | tr '\n' ' ')
  security list-keychains -d user -s "$SIGN_KEYCHAIN" $RESTORE_KEYCHAINS
  KEYCHAIN_ARG="--keychain $SIGN_KEYCHAIN"
fi
IDENTITIES=$(security find-identity -v ${SIGN_KEYCHAIN:-} 2>/dev/null)
printf '%s' "$IDENTITIES" | grep -Fq "$SIGN_IDENTITY" || { echo "identity '$SIGN_IDENTITY' is not visible; over ssh the login keychain is locked, so point SIGN_KEYCHAIN at a dedicated build keychain that holds it" >&2; exit 1; }
printf '%s' "$IDENTITIES" | grep -Fq "$INSTALLER_IDENTITY" || { echo "installer identity '$INSTALLER_IDENTITY' is not visible; the package needs a Developer ID Installer certificate in the same keychain, or set INSTALLER_IDENTITY" >&2; exit 1; }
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
pgrep -xq Finder || { echo "Finder is not running; the dmg window is laid out by Finder, so a user must be logged in at this Mac" >&2; exit 1; }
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
STAGE="$REPO/$OUT/macos-stage"
DMG="$OUT/kbkit-$VERSION-macos-arm64.dmg"
VOLNAME="kbkit $VERSION"
PIN=$(grep -m1 'channel' rust-toolchain.toml | sed -E 's/.*"([^"]+)".*/\1/')
ACTUAL=$(rustc --version | awk '{print $2}')
[ "$ACTUAL" = "$PIN" ] || { echo "rustc $ACTUAL is not the pinned $PIN" >&2; exit 1; }
rm -rf "$STAGE"
mkdir -p "$STAGE"
export RUSTFLAGS="--remap-path-prefix=$HOME=~"
cargo build --release --locked
if grep -qF "$(basename "$HOME")" target/release/kb; then
  echo "the macOS binary still names the build user; path remapping failed" >&2
  exit 1
fi
SRC_HASH=$(./target/release/kb manifest source --dir . 2>&1 >/dev/null | awk '{print $4}')
[ "${#SRC_HASH}" -eq 64 ] || { echo "could not compute the source manifest hash" >&2; exit 1; }
RECORDED=$(python3 -c "import json;print(json.load(open('$OUT/RELEASE-MANIFEST.json'))['source_manifest_sha256'])")
[ "$RECORDED" = "$SRC_HASH" ] || { echo "source manifest hash $SRC_HASH differs from the Windows build's $RECORDED; not the same commit" >&2; exit 1; }

notarize() {
  if [ -n "${NOTARY_PROFILE:-}" ]; then
    xcrun notarytool submit "$1" --keychain-profile "$NOTARY_PROFILE" --wait
  else
    xcrun notarytool submit "$1" --key "$NOTARY_KEY" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER" --wait
  fi
  xcrun stapler staple "$1"
  xcrun stapler validate "$1"
}

PKGROOT="$STAGE/pkgroot"
mkdir -p "$PKGROOT/opt/kbkit/bin" "$PKGROOT/opt/kbkit/share/doc" "$PKGROOT/private/etc/paths.d"
cp target/release/kb "$PKGROOT/opt/kbkit/bin/kb"
chmod 755 "$PKGROOT/opt/kbkit/bin/kb"
cp README.md LICENSE "$PKGROOT/opt/kbkit/share/doc/"
printf '%s\n' /opt/kbkit/bin > "$PKGROOT/private/etc/paths.d/kbkit"
find "$PKGROOT" -type d -exec chmod 755 {} +
chmod 644 "$PKGROOT/opt/kbkit/share/doc/README.md" "$PKGROOT/opt/kbkit/share/doc/LICENSE" "$PKGROOT/private/etc/paths.d/kbkit"
codesign --force --options runtime --timestamp $KEYCHAIN_ARG --sign "$SIGN_IDENTITY" "$PKGROOT/opt/kbkit/bin/kb"
codesign --verify --strict --verbose=2 "$PKGROOT/opt/kbkit/bin/kb"
cp "$PKGROOT/opt/kbkit/bin/kb" "$REPO/$OUT/kb-macos-arm64"
PKG="$STAGE/dmg/Install kbkit.pkg"
mkdir -p "$STAGE/dmg/.background"
pkgbuild --root "$PKGROOT" --identifier com.xetenet.kbkit --version "$VERSION" --install-location / --ownership recommended "$STAGE/unsigned.pkg"
python3 packaging/pkg_owner.py "$STAGE/unsigned.pkg" "$STAGE/normalized.pkg"
productsign $KEYCHAIN_ARG --sign "$INSTALLER_IDENTITY" "$STAGE/normalized.pkg" "$PKG"
xar -t --dump-toc="$STAGE/toc.xml" -f "$PKG" >/dev/null
if grep -oE "<user>[^<]*</user>" "$STAGE/toc.xml" | grep -qv "<user>root</user>"; then
  echo "the package archive records an owner other than root" >&2
  exit 1
fi
pkgutil --check-signature "$PKG"
notarize "$PKG"
spctl --assess --type install --verbose=2 "$PKG"

cp packaging/dmg/dmg-background.png "$STAGE/dmg/.background/background.png"
for STALE in $(hdiutil info 2>/dev/null | awk -v v="/Volumes/$VOLNAME" '/^\/dev\/disk/ && index($0, v) {print $1}'); do
  hdiutil detach "$STALE" -force >/dev/null 2>&1 || true
done
RW="$STAGE/rw.dmg"
hdiutil create -volname "$VOLNAME" -srcfolder "$STAGE/dmg" -ov -format UDRW "$RW" >/dev/null
VOLUME=$(hdiutil attach "$RW" -nobrowse | grep -o "/Volumes/.*")
osascript <<OSA
tell application "Finder"
  tell disk "$VOLNAME"
    open
    set current view of container window to icon view
    set toolbar visible of container window to false
    set statusbar visible of container window to false
    set the bounds of container window to {200, 140, 800, 540}
    set viewOpts to the icon view options of container window
    set arrangement of viewOpts to not arranged
    set icon size of viewOpts to 104
    set background picture of viewOpts to file ".background:background.png"
    set position of item "Install kbkit.pkg" of container window to {460, 150}
    close
    open
    delay 1
    close
  end tell
end tell
OSA
sync
hdiutil detach "$VOLUME" >/dev/null
VOLUME=""
rm -f "$DMG"
hdiutil convert "$RW" -format UDZO -o "$DMG" >/dev/null
codesign --force --timestamp $KEYCHAIN_ARG --sign "$SIGN_IDENTITY" "$DMG"
notarize "$DMG"
spctl --assess --type open --context context:primary-signature --verbose=2 "$DMG"
cd "$OUT"
NAME=$(basename "$DMG")
grep -v " \*\{0,1\}$NAME\$" SHA256SUMS > SHA256SUMS.new || true
shasum -a 256 "$NAME" >> SHA256SUMS.new
mv SHA256SUMS.new SHA256SUMS
KB_RELEASE_TAG="$TAG" python3 ../../downloads.py "$VERSION" "$SRC_HASH" > /dev/null
echo "dmg signed, notarized, stapled: $DMG"
