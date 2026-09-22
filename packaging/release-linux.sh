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
cargo build --release --locked
OUT="$SRC/packaging/dist/$V/linux"
mkdir -p "$OUT"
cp target/release/kb README.md LICENSE "$OUT/"
cd "$OUT"
tar czf "../kbkit-$V-linux-x86_64.tar.gz" kb README.md LICENSE
echo "linux build done: $OUT/../kbkit-$V-linux-x86_64.tar.gz"
