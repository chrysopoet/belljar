#!/bin/sh
set -eu
tmp=$(mktemp -d "$V/build.XXXXXXXX")
trap 'rm -f "$tmp/world.layer"; rmdir "$tmp"' EXIT
case "$1" in
    callers) set -- target/release/examples/profile --lock-callers yes --out "$(mktemp -d "$V/callers.XXXXXXXX")" ;;
    counts) set -- target/release/belljar run --json ;;
    head|work) set -- "$V/$1-belljar" run --json ;;
    *) exit 2 ;;
esac
"$@" --image "$V/world.img" --shared "$ROOT_PACK" --shared "$RUST_PACK" --shared "$V/host.img" --layer "$tmp/world.layer" -- "$V/dash" -ec 'export HOME=/root PATH=/tools/rustup/toolchains/1.100.1-aarch64-unknown-linux-gnu/bin:/usr/bin:/bin CARGO_HOME=/tmp/cargo CARGO_TARGET_DIR=/tmp/target; cd /carboy; cargo build --release --offline --locked --quiet; test -d /tmp/target/release'
