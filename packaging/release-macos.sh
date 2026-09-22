#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
: "${SIGN_IDENTITY:?set SIGN_IDENTITY to the Developer ID Application identity, e.g. 'Developer ID Application: XETENET LLC (TEAMID)'}"
: "${NOTARY_PROFILE:?set NOTARY_PROFILE to the notarytool keychain profile created with: xcrun notarytool store-credentials}"
VERSION=$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/')
ARCH=$(uname -m)
OUT="packaging/dist/$VERSION"
STAGE="$OUT/macos-stage"
DMG="$OUT/kbkit-$VERSION-macos-$ARCH.dmg"
mkdir -p "$STAGE"
cargo build --release --locked
cp target/release/kb "$STAGE/kb"
cp README.md LICENSE "$STAGE/"
printf '%s\n' '#!/bin/sh' 'set -eu' 'DEST="${1:-/usr/local/bin}"' 'mkdir -p "$DEST"' 'cp "$(dirname "$0")/kb" "$DEST/kb"' 'chmod 755 "$DEST/kb"' 'echo "installed $DEST/kb"' > "$STAGE/install.sh"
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
SRC_HASH=$(./target/release/kb manifest source --dir . 2>&1 >/dev/null | awk '{print $4}')
cd "$OUT"
shasum -a 256 "$(basename "$DMG")" >> SHA256SUMS
sort -u -k2 SHA256SUMS -o SHA256SUMS
python3 ../../downloads.py "$VERSION" "$SRC_HASH" > /dev/null
echo "dmg signed, notarized, stapled: $DMG"
