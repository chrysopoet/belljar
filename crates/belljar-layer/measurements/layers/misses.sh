#!/bin/sh
# Compare the same workspace and guest programs with a fresh layer per trial.
set -eu
case "$1" in ordered|distinct|larger) ;; *) exit 2 ;; esac
work=$(mktemp -d "$V/misses.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
"$D/$1" run --json --image "$V/root.img" --layer "$work/build.layer" -- \
    "$V/root/usr/bin/dash" -ec '
    export HOME=/root PATH=/usr/local/rustup/toolchains/1.100.1-aarch64-unknown-linux-gnu/bin:/usr/local/cargo/bin:/usr/bin:/bin
    export CARGO_HOME=/usr/local/cargo CARGO_TARGET_DIR=/tmp/target CARGO_INCREMENTAL=0
    cd /work/carboy
    cargo test --no-run --offline --locked --quiet
    test -d /tmp/target/debug
    cargo test --no-run --offline --locked --quiet'
