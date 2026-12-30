#!/bin/sh
# belljar ADR 0071, the open-and-close defect after ADRs 0068 and 0069: builds the before (6017c0b,
# before ADR 0068, a worktree at /tmp/belljar-6q/b/src), main (941de94, after ADR 0070, at
# /tmp/belljar-6q/m/src) and the fix (the checkout), each with the debug and release commands and
# the test programs; makes ws-100000 of the walk if it is missing.
set -e
C=.
B=/tmp/belljar-6q/b/src
M=/tmp/belljar-6q/m/src
A=$C/repos/belljar/src
mkdir -p /tmp/belljar-6q/b /tmp/belljar-6q/m /tmp/belljar-4a
ln -sfn $C/repos/carboy /tmp/belljar-6q/carboy
test -d $B || git -C $A worktree add --detach $B 6017c0b >/dev/null 2>&1
test -d $M || git -C $A worktree add --detach $M 941de94 >/dev/null 2>&1
for d in $B $M $A; do
  (cd $d && cargo build --quiet -p belljar-cli && cargo build --release --quiet -p belljar-cli)
done
(cd $B && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-6q/before-programs)
(cd $A && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-6q/after-programs)
if ! test -f /tmp/belljar-4a/ws-100000.img; then
  cargo build --release --quiet --example measure --manifest-path $C/repos/carboy/src/Cargo.toml
  $C/measurements/ampoule/adr-0056/make-trees.sh >/dev/null
  $C/repos/carboy/src/target/release/examples/measure pack /tmp/ampoule-0056/ws-100000 /tmp/belljar-4a/ws-100000.img >/dev/null
fi
# Signed once here, so no run pays the signature check (step 6d).
for b in $B/target/debug/belljar $M/target/debug/belljar $A/target/debug/belljar \
  $B/target/release/belljar $M/target/release/belljar $A/target/release/belljar; do
  codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$b" 2>/dev/null
done
