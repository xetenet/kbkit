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
export RUSTFLAGS="--remap-path-prefix=$HOME=~"
cargo build --release --locked
if grep -qF "$(basename "$HOME")" target/release/kb; then
  echo "the Linux binary still names the build user; path remapping failed" >&2
  exit 1
fi
OUT="$SRC/packaging/dist/$V"
PACK="$BUILD/pack"
mkdir -p "$OUT" "$PACK"
cp target/release/kb README.md LICENSE "$PACK/"
cd "$PACK"
chmod 755 kb
chmod 644 README.md LICENSE
tar --owner=0 --group=0 --numeric-owner --mtime="@0" -czf "$OUT/kbkit-$V-linux-x86_64.tar.gz" kb README.md LICENSE
echo "linux build done with rustc $ACTUAL: $OUT/kbkit-$V-linux-x86_64.tar.gz"
