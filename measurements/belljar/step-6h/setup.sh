#!/bin/sh
# belljar ADR 0061: builds the before (b64aeff, the merge of ADRs 0059 and 0060, a worktree at
# /tmp/belljar-6h/b/src) and the after (the checkout), each with the release and debug commands
# and the test programs; packs the image of the pipe measurements and, if missing, ws-100000 of
# the walk; makes the Node root (make-root.sh) if it is missing.
set -e
C=.
B=/tmp/belljar-6h/b/src
A=$C/repos/belljar/src
mkdir -p /tmp/belljar-6h/b /tmp/belljar-6h/root/bin /tmp/belljar-4a
ln -sfn $C/repos/carboy /tmp/belljar-6h/carboy
test -d $B || git -C $A worktree add --detach $B b64aeff >/dev/null 2>&1
for d in $B $A; do
  (cd $d && cargo build --release --quiet -p belljar-cli && cargo build --quiet -p belljar-cli)
done
(cd $B && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-6h/before-programs)
(cd $A && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-6h/after-programs)
cargo build --release --quiet --example measure --manifest-path $C/repos/carboy/src/Cargo.toml
M=$C/repos/carboy/src/target/release/examples/measure
test -f /tmp/belljar-6h/pipes.img || { printf 'x\n' > /tmp/belljar-6h/root/README; $M pack /tmp/belljar-6h/root /tmp/belljar-6h/pipes.img >/dev/null; }
if ! test -f /tmp/belljar-4a/ws-100000.img; then
  $C/measurements/ampoule/adr-0056/make-trees.sh >/dev/null
  $M pack /tmp/ampoule-0056/ws-100000 /tmp/belljar-4a/ws-100000.img >/dev/null
fi
test -f /tmp/belljar-6h/node.img || sh $C/measurements/belljar/step-6h/make-root.sh >/dev/null
# Signed once here, so no run pays the signature check (step 6d).
for b in $B/target/release/belljar $B/target/debug/belljar $A/target/release/belljar $A/target/debug/belljar; do
  codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$b" 2>/dev/null
done
# The reference: the same root as a Docker image, built once.
docker image inspect belljar-node-6h:52d5ebba >/dev/null 2>&1 || \
  (cd /tmp/potion-cs-mnt/node-root-6h && printf 'FROM scratch\nCOPY . /\n' | docker build -q -t belljar-node-6h:52d5ebba -f - . >/dev/null)
