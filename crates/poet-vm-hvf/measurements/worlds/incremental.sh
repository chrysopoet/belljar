#!/bin/sh
# A fresh layer keeps the guest edit and all build output private.
set -eu
work=$(mktemp -d "$V/incremental.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
result=$(target/release/belljar run --json --image "$V/root.img" --layer "$work/build.layer" -- \
    "$V/root/usr/bin/dash" -ec '
    export HOME=/root PATH=/usr/local/rustup/toolchains/1.100.1-aarch64-unknown-linux-gnu/bin:/usr/local/cargo/bin:/usr/bin:/bin
    export CARGO_HOME=/usr/local/cargo CARGO_TARGET_DIR=/tmp/target CARGO_INCREMENTAL=1
    cd /work/carboy
    cargo test --no-run --offline --locked --quiet
    test -d /tmp/target/debug/incremental
    echo "#[test] fn rebuild_probe(){assert_eq!(1,1);}" >> crates/carboy-consumer/tests/consumer.rs
    cargo test --offline --locked -p carboy-consumer --test consumer rebuild_probe -- --exact')
printf '%s\n' "$result" | jq -r '.output'
printf '%s\n' "$result" | jq -e '.status == 0 and (.output | contains("test rebuild_probe ... ok"))'
