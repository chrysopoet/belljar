#!/bin/sh
# belljar ADR 0072, inotify: builds the before (dd0a0eb, ADR 0071, a worktree at
# /tmp/belljar-6r/b/src) and the after (the checkout), each with the debug and release commands,
# and the after's test programs, which both run; makes ws-100000 of the walk if it is missing.
set -e
C=.
B=/tmp/belljar-6r/b/src
A=$C/repos/belljar/src
mkdir -p /tmp/belljar-6r/b /tmp/belljar-4a
ln -sfn $C/repos/carboy /tmp/belljar-6r/carboy
test -d $B || git -C $A worktree add --detach $B dd0a0eb >/dev/null 2>&1
for d in $B $A; do
  (cd $d && cargo build --quiet -p belljar-cli && cargo build --release --quiet -p belljar-cli)
done
(cd $A && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-6r/programs)
printf 'x\n' > /tmp/belljar-6r/README
test -f /tmp/belljar-6r/small.img || {
  mkdir -p /tmp/belljar-6r/root && cp /tmp/belljar-6r/README /tmp/belljar-6r/root/
  cargo build --release --quiet --example measure --manifest-path $C/repos/carboy/src/Cargo.toml
  $C/repos/carboy/src/target/release/examples/measure pack /tmp/belljar-6r/root /tmp/belljar-6r/small.img >/dev/null
}
if ! test -f /tmp/belljar-4a/ws-100000.img; then
  cargo build --release --quiet --example measure --manifest-path $C/repos/carboy/src/Cargo.toml
  $C/measurements/ampoule/adr-0056/make-trees.sh >/dev/null
  $C/repos/carboy/src/target/release/examples/measure pack /tmp/ampoule-0056/ws-100000 /tmp/belljar-4a/ws-100000.img >/dev/null
fi
# Signed once here, so no run pays the signature check (step 6d).
for b in $B/target/debug/belljar $A/target/debug/belljar $B/target/release/belljar $A/target/release/belljar; do
  codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$b" 2>/dev/null
done
