#!/bin/sh
# belljar ADR 0065: builds the before (2c0144b, after ADR 0064, a worktree at /tmp/belljar-6l/b/src)
# and the after (the checkout), each with the release and debug commands, the start example and the
# test programs; uses step 6h's Node root and images, and ws-100000 of the walk, making them if they
# are missing.
set -e
C=.
B=/tmp/belljar-6l/b/src
A=$C/repos/belljar/src
mkdir -p /tmp/belljar-6l/b
ln -sfn $C/repos/carboy /tmp/belljar-6l/carboy
test -d $B || git -C $A worktree add --detach $B 2c0144b >/dev/null 2>&1
for d in $B $A; do
  (cd $d && cargo build --release --quiet -p belljar-cli && cargo build --quiet -p belljar-cli \
    && cargo build --release --quiet -p belljar-hvf --example start)
done
(cd $B && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-6l/before-programs)
(cd $A && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-6l/after-programs)
test -f /tmp/belljar-4a/ws-100000.img && test -f /tmp/belljar-6h/node.img || sh $C/measurements/belljar/step-6h/setup.sh
# Signed once here, so no run pays the signature check (step 6d).
for b in $B/target/release/belljar $B/target/debug/belljar $A/target/release/belljar $A/target/debug/belljar \
  $B/target/release/examples/start $A/target/release/examples/start; do
  codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$b" 2>/dev/null
done
