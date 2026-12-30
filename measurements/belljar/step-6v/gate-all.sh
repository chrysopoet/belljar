#!/bin/sh
# Run from repos/belljar/src. Ledgerbook checks the same status on both paths.
set -eu
where=$1
project=$2
case "$project" in fsworkload|prmerge|carboy) ;; *) exit 2 ;; esac
work=${GATE_WORK:-/tmp/belljar-0046}
root=${GATE_ROOT:-/tmp/belljar-gate}
case "$where" in
    host)
        cd "$work/$project"
        status=0
        CARGO_TARGET_DIR="$work/host-target-$project" cargo build --release --offline --quiet >&2 || status=$?
        printf '{"status":%d}\n' "$status"
        exit 0
        ;;
    before) bin=../src-before/target/release/belljar ;;
    after) bin=target/release/belljar ;;
    *) exit 2 ;;
esac
exec "$bin" run --json --image "$root/root.img" --layer "$work/world.layer" -- \
    "$root/root/usr/bin/dash" -ec "
    export HOME=/root PATH=/usr/local/rustup/toolchains/1.100.1-aarch64-unknown-linux-gnu/bin:/usr/local/bin:/usr/bin:/bin
    export CARGO_HOME=/usr/local/cargo CARGO_TARGET_DIR=/tmp/target
    cd /work/$project
    exec cargo build --release --offline --quiet"
