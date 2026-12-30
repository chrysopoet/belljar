#!/bin/sh
# belljar ADR 0073, pselect6: builds the before (d7c2b3d, ADR 0072, a worktree at
# /tmp/belljar-6s/b/src) and the after (the checkout), release commands, and the after's test
# programs, which both run; ws-100000 of the walk is step 4a's, made by step 6r's setup.
set -e
C=.
B=/tmp/belljar-6s/b/src
A=$C/repos/belljar/src
mkdir -p /tmp/belljar-6s/b
ln -sfn $C/repos/carboy /tmp/belljar-6s/carboy
test -d $B || git -C $A worktree add --detach $B d7c2b3d >/dev/null 2>&1
for d in $B $A; do
  (cd $d && cargo build --release --quiet -p belljar-cli)
done
(cd $A && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-6s/programs)
test -f /tmp/belljar-6s/small.img || {
  mkdir -p /tmp/belljar-6s/root && printf 'x\n' > /tmp/belljar-6s/root/README
  cargo build --release --quiet --example measure --manifest-path $C/repos/carboy/src/Cargo.toml
  $C/repos/carboy/src/target/release/examples/measure pack /tmp/belljar-6s/root /tmp/belljar-6s/small.img >/dev/null
}
test -f /tmp/belljar-4a/ws-100000.img || { echo "no /tmp/belljar-4a/ws-100000.img: run step-6r/setup.sh" >&2; exit 1; }
# Signed once here, so no run pays the signature check (step 6d).
for b in $B/target/release/belljar $A/target/release/belljar; do
  codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$b" 2>/dev/null
done
