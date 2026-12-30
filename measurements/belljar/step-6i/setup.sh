#!/bin/sh
# belljar ADR 0062: builds the before (01076fd, ADR 0061, a worktree at /tmp/belljar-6i/b/src) and
# the after (the checkout), each with the release and debug commands and the test programs; uses
# step 6h's Node root and image, and ws-100000 of the walk, making them if they are missing.
set -e
C=.
B=/tmp/belljar-6i/b/src
A=$C/repos/belljar/src
mkdir -p /tmp/belljar-6i/b
ln -sfn $C/repos/carboy /tmp/belljar-6i/carboy
test -d $B || git -C $A worktree add --detach $B 01076fd >/dev/null 2>&1
for d in $B $A; do
  (cd $d && cargo build --release --quiet -p belljar-cli && cargo build --quiet -p belljar-cli)
done
(cd $B && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-6i/before-programs)
(cd $A && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-6i/after-programs)
test -f /tmp/belljar-4a/ws-100000.img && test -f /tmp/belljar-6h/node.img || sh $C/measurements/belljar/step-6h/setup.sh
# Signed once here, so no run pays the signature check (step 6d).
for b in $B/target/release/belljar $B/target/debug/belljar $A/target/release/belljar $A/target/debug/belljar; do
  codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$b" 2>/dev/null
done
