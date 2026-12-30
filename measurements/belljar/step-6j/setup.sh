#!/bin/sh
# belljar ADR 0063: builds the before (78965d3, ADR 0062, a worktree at /tmp/belljar-6j/b/src) and
# the after (the checkout), each with the release and debug commands and the test programs; uses
# step 6h's Node root and images, and ws-100000 of the walk, making them if they are missing.
set -e
C=.
B=/tmp/belljar-6j/b/src
A=$C/repos/belljar/src
mkdir -p /tmp/belljar-6j/b
ln -sfn $C/repos/carboy /tmp/belljar-6j/carboy
test -d $B || git -C $A worktree add --detach $B 78965d3 >/dev/null 2>&1
for d in $B $A; do
  (cd $d && cargo build --release --quiet -p belljar-cli && cargo build --quiet -p belljar-cli)
done
(cd $B && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-6j/before-programs)
(cd $A && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-6j/after-programs)
test -f /tmp/belljar-4a/ws-100000.img && test -f /tmp/belljar-6h/node.img || sh $C/measurements/belljar/step-6h/setup.sh
# Signed once here, so no run pays the signature check (step 6d).
for b in $B/target/release/belljar $B/target/debug/belljar $A/target/release/belljar $A/target/debug/belljar; do
  codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$b" 2>/dev/null
done
test -f /tmp/belljar-6h/pipes.img || sh $C/measurements/belljar/step-6h/setup.sh
