#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
git rev-parse --git-dir >/dev/null 2>&1 || { echo "not a git checkout; release from a clone that carries the tag" >&2; exit 1; }
if [ -n "$(git status --porcelain)" ]; then
  echo "working tree is dirty; commit or stash before cutting a release" >&2
  exit 1
fi
if ! command -v wsl.exe >/dev/null 2>&1; then
  echo "wsl.exe not found; the Linux artifact needs WSL Ubuntu with a Rust toolchain" >&2
  exit 1
fi
VERSION=$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/')
TAG=$(git describe --tags --exact-match 2>/dev/null || echo "untagged-$(git rev-parse --short HEAD)")
OUT="packaging/dist/$VERSION"
PIN=$(grep -m1 'channel' rust-toolchain.toml | sed -E 's/.*"([^"]+)".*/\1/')
ACTUAL=$(rustc --version | awk '{print $2}')
[ "$ACTUAL" = "$PIN" ] || { echo "rustc $ACTUAL is not the pinned $PIN" >&2; exit 1; }
HOST=$(rustc -vV | sed -n 's/^host: //p')
[ "$HOST" = "x86_64-pc-windows-msvc" ] || { echo "rustc host is $HOST; the Windows artifact is built with the MSVC toolchain (see README, Install)" >&2; exit 1; }
export RUSTFLAGS="--remap-path-prefix=$(cygpath -w "$HOME")=~"
mkdir -p "$OUT"
rm -f "$OUT/kbkit-$VERSION-macos-arm64.dmg"
cargo build --release --locked
SRC_HASH=$(./target/release/kb.exe manifest source --dir . 2>&1 >/dev/null | awk '{print $4}')
case "$SRC_HASH" in
  *[!0-9a-f]*|"") echo "could not compute the source manifest hash" >&2; exit 1 ;;
esac
[ "${#SRC_HASH}" -eq 64 ] || { echo "source manifest hash is not 64 hex characters" >&2; exit 1; }
python -c "import sys;d=open('target/release/kb.exe','rb').read();u=sys.argv[1].encode();sys.exit(1 if u and u in d else 0)" "$(basename "$HOME")" || { echo "the Windows binary still names the build user; path remapping failed" >&2; exit 1; }
cp target/release/kb.exe "$OUT/kb.exe"
cp README.md LICENSE "$OUT/"
(cd "$OUT" && rm -f "kbkit-$VERSION-windows-x86_64.zip" && powershell.exe -NoProfile -Command "Compress-Archive -Path kb.exe,README.md,LICENSE -DestinationPath kbkit-$VERSION-windows-x86_64.zip -Force")
wsl.exe -d Ubuntu -- bash packaging/release-linux.sh "$VERSION"
cd "$OUT"
rm -rf linux kb.exe README.md LICENSE
sha256sum "kbkit-$VERSION-windows-x86_64.zip" "kbkit-$VERSION-linux-x86_64.tar.gz" > SHA256SUMS
KB_RELEASE_TAG="$TAG" python ../../downloads.py "$VERSION" "$SRC_HASH" > /dev/null
echo "release $VERSION ($TAG) in $OUT"
cat SHA256SUMS
