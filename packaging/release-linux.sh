#!/bin/bash
set -eu
V="$1"
export PATH="$HOME/.cargo/bin:$PATH"
SRC="$(cd "$(dirname "$0")/.." && pwd)"
BUILD="$HOME/kbkit-build"
rm -rf "$BUILD"
mkdir -p "$BUILD"
cp -r "$SRC/Cargo.toml" "$SRC/Cargo.lock" "$SRC/rust-toolchain.toml" "$SRC/LICENSE" "$SRC/README.md" "$SRC/src" "$SRC/templates" "$SRC/tests" "$BUILD/"
cd "$BUILD"
PIN=$(grep -m1 'channel' rust-toolchain.toml | sed -E 's/.*"([^"]+)".*/\1/')
ACTUAL=$(rustc --version | awk '{print $2}')
if [ "$ACTUAL" != "$PIN" ]; then
  echo "rustc $ACTUAL is not the pinned $PIN; is rustup on PATH ahead of a distro cargo?" >&2
  exit 1
fi
cargo build --release --locked
OUT="$SRC/packaging/dist/$V/linux"
mkdir -p "$OUT"
cp target/release/kb README.md LICENSE "$OUT/"
cd "$OUT"
tar czf "../kbkit-$V-linux-x86_64.tar.gz" kb README.md LICENSE
echo "linux build done with rustc $ACTUAL: $OUT/../kbkit-$V-linux-x86_64.tar.gz"
