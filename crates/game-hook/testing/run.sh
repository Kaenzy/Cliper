#!/bin/sh
# Builds both kinds of the DLL and runs the tests against the stand-in, one after the other. Nothing
# becomes visible or audible. Usage: testing/run.sh [name of a test], or testing/run.sh bench
set -e
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
export CLIPER_HOOK_DLLS="$CARGO_TARGET_DIR/dlls"
mkdir -p "$CLIPER_HOOK_DLLS/release" "$CLIPER_HOOK_DLLS/test"
cargo build -q --release -p cliper-hook-dll
cp "$CARGO_TARGET_DIR/release/cliper_game_hook.dll" "$CLIPER_HOOK_DLLS/release/"
cargo build -q --release -p cliper-hook-dll --features testing
cp "$CARGO_TARGET_DIR/release/cliper_game_hook.dll" "$CLIPER_HOOK_DLLS/test/"
cargo build -q --release -p cliper-hook-testing --bins
if [ "$1" = bench ]; then
    shift
    exec "$CARGO_TARGET_DIR/release/hook-bench" "$@"
fi
cargo test -q --release -p cliper-hook-link -p cliper-hook-dll -p cliper-game-hook
cargo test --release -p cliper-hook-testing -- --test-threads=1 --nocapture "$@"
