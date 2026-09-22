#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
VERSION=$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/')
OUT="packaging/dist/$VERSION"
mkdir -p "$OUT"
cargo build --release --locked
SRC_HASH=$(./target/release/kb.exe manifest source --dir . 2>&1 >/dev/null | awk '{print $4}')
cp target/release/kb.exe "$OUT/kb.exe"
cp README.md LICENSE "$OUT/"
(cd "$OUT" && rm -f "kbkit-$VERSION-windows-x86_64.zip" && powershell.exe -NoProfile -Command "Compress-Archive -Path kb.exe,README.md,LICENSE -DestinationPath kbkit-$VERSION-windows-x86_64.zip -Force")
if command -v wsl.exe >/dev/null 2>&1; then
  wsl.exe -d Ubuntu -- bash packaging/release-linux.sh "$VERSION"
fi
cd "$OUT"
rm -rf linux kb.exe README.md LICENSE
sha256sum kbkit-* > SHA256SUMS
python ../../downloads.py "$VERSION" "$SRC_HASH" > /dev/null
echo "release $VERSION in $OUT"
cat SHA256SUMS
