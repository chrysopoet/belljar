#!/bin/sh
# belljar ADR 0046: builds the before (398fee7, the merge of ADR 0045, a worktree at /tmp/belljar-0046w/b/src) and the
# after (the checkout), each with the release and debug commands and the start example, and the
# test programs; packs the image of the fork and spawn measurements, and the ws-100000 image of
# the walk and the start.
set -e
C=.
B=/tmp/belljar-0046w/b/src
A=$C/repos/belljar/src
mkdir -p /tmp/belljar-0046w/b /tmp/belljar-0046w/root/bin /tmp/belljar-4a
ln -sfn $C/repos/carboy /tmp/belljar-0046w/carboy
test -d $B || git -C $A worktree add --detach $B 398fee7 >/dev/null 2>&1
for d in $B $A; do
  (cd $d && cargo build --release --quiet -p belljar-cli && cargo build --quiet -p belljar-cli \
    && cargo build --release --quiet -p belljar-hvf --example start)
done
(cd $B && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-0046w/before-programs)
(cd $A && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-0046w/after-programs)
cp /tmp/belljar-0046w/after-programs/spawn.elf /tmp/belljar-0046w/root/bin/spawn
cp /tmp/belljar-0046w/after-programs/fork.elf /tmp/belljar-0046w/root/bin/fork
chmod 755 /tmp/belljar-0046w/root/bin/spawn /tmp/belljar-0046w/root/bin/fork
cargo build --release --quiet --example measure --manifest-path $C/repos/carboy/src/Cargo.toml
M=$C/repos/carboy/src/target/release/examples/measure
rm -f /tmp/belljar-0046w/fork.img
$M pack /tmp/belljar-0046w/root /tmp/belljar-0046w/fork.img >/dev/null
if ! test -f /tmp/belljar-4a/ws-100000.img; then
  $C/measurements/ampoule/adr-0056/make-trees.sh >/dev/null
  $M pack /tmp/ampoule-0056/ws-100000 /tmp/belljar-4a/ws-100000.img >/dev/null
fi
