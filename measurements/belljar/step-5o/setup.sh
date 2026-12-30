#!/bin/sh
# belljar ADR 0044: builds the before (47aa70d, the merge of ADR 0043, a worktree at /tmp/belljar-0044/b/src) and the
# after (the checkout), each with the release and debug commands and the start example, and the
# test programs; packs the image of the fork and spawn measurements, and the ws-100000 image of
# the walk and the start.
set -e
C=.
B=/tmp/belljar-0044/b/src
A=$C/repos/belljar/src
mkdir -p /tmp/belljar-0044/b /tmp/belljar-0044/root/bin /tmp/belljar-4a
ln -sfn $C/repos/carboy /tmp/belljar-0044/carboy
test -d $B || git -C $A worktree add --detach $B 47aa70d >/dev/null 2>&1
for d in $B $A; do
  (cd $d && cargo build --release --quiet -p belljar-cli && cargo build --quiet -p belljar-cli \
    && cargo build --release --quiet -p belljar-hvf --example start)
done
(cd $B && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-0044/before-programs)
(cd $A && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-0044/after-programs)
cp /tmp/belljar-0044/after-programs/spawn.elf /tmp/belljar-0044/root/bin/spawn
cp /tmp/belljar-0044/after-programs/fork.elf /tmp/belljar-0044/root/bin/fork
chmod 755 /tmp/belljar-0044/root/bin/spawn /tmp/belljar-0044/root/bin/fork
cargo build --release --quiet --example measure --manifest-path $C/repos/carboy/src/Cargo.toml
M=$C/repos/carboy/src/target/release/examples/measure
rm -f /tmp/belljar-0044/fork.img
$M pack /tmp/belljar-0044/root /tmp/belljar-0044/fork.img >/dev/null
if ! test -f /tmp/belljar-4a/ws-100000.img; then
  $C/measurements/ampoule/adr-0056/make-trees.sh >/dev/null
  $M pack /tmp/ampoule-0056/ws-100000 /tmp/belljar-4a/ws-100000.img >/dev/null
fi
