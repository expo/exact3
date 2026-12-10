#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

SIZE_PROFILE=(
  --profile release-size
  --config 'profile.release-size.inherits="release"'
  --config 'profile.release-size.opt-level="z"'
  --config 'profile.release-size.lto="fat"'
)

echo "Building exact-tui-stub (shipping crypto + exact-terminal, zero compiler, zero dev-reload)..."
cargo build -p exact-tui-stub "${SIZE_PROFILE[@]}" --no-default-features --features crypto --bin exact-tui-stub
cp target/release-size/exact-tui-stub target/release-size/exact-tui-stub.tmp
mv target/release-size/exact-tui-stub.tmp target/release-size/exact-tui-stub

echo "Building exact-tui-stub-net (shipping +net: tokio/hyper/rustls/WebSocket, zero dev-reload)..."
cargo build -p exact-tui-stub "${SIZE_PROFILE[@]}" --no-default-features --features net --bin exact-tui-stub
cp target/release-size/exact-tui-stub target/release-size/exact-tui-stub-net

echo "Building exact-tui-stub-dev (dev live-reload + crypto)..."
cargo build -p exact-tui-stub "${SIZE_PROFILE[@]}" --no-default-features --features dev-reload,crypto --bin exact-tui-stub
cp target/release-size/exact-tui-stub target/release-size/exact-tui-stub-dev

echo "Building exact-tui-stub-dev-net (dev live-reload + net)..."
cargo build -p exact-tui-stub "${SIZE_PROFILE[@]}" --no-default-features --features dev-reload,net --bin exact-tui-stub
cp target/release-size/exact-tui-stub target/release-size/exact-tui-stub-dev-net

# Restore shipping exact-tui-stub (without +net / +dev-reload) so all four coexist cleanly
cargo build -p exact-tui-stub "${SIZE_PROFILE[@]}" --no-default-features --features crypto --bin exact-tui-stub

echo "Building exact-tui-build (release)..."
cargo build -p exact-tui-stub --release --features builder --bin exact-tui-build
OUT_DIR="${CARGO_TARGET_DIR:-target}"

echo ""
echo "Built exact-tui-stub artifacts:"
ls -lh "$OUT_DIR/release-size/exact-tui-stub" \
       "$OUT_DIR/release-size/exact-tui-stub-net" \
       "$OUT_DIR/release-size/exact-tui-stub-dev" \
       "$OUT_DIR/release-size/exact-tui-stub-dev-net" \
       "$OUT_DIR/release/exact-tui-build"
