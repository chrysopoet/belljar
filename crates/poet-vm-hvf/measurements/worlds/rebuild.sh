#!/bin/sh
set -eu
work=$(mktemp -d "$V/rebuild.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
result=$(target/release/belljar run --json --image "$V/root.img" --layer "$work/build.layer" -- \
    "$V/root/usr/bin/dash" -ec '
    export HOME=/root PATH=/usr/local/rustup/toolchains/1.100.1-aarch64-unknown-linux-gnu/bin:/usr/local/cargo/bin:/usr/bin:/bin
    export CARGO_HOME=/usr/local/cargo CARGO_TARGET_DIR=/tmp/target CARGO_INCREMENTAL=0
    cd /work/carboy
    cargo test --no-run --offline --locked --quiet
    test -d /tmp/target/debug
    cargo test --no-run --offline --locked --quiet')
printf '%s\n' "$result" | jq -e 'select(.status == 0 and .reads.incomplete == false and .reads.misses > 8192 and .reads.entries > 0)'
