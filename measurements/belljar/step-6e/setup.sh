#!/bin/sh
# belljar ADR 0055, item 3: the cost of belljar #46 (ADR 0047), which made the sentry wake waiters
# after `free_slots` as well as after each call. Builds the before (29bda0f, the merge of ADR 0046)
# and the after (0f06811, #46), each in a worktree, with the release and debug commands and the
# test programs; packs the image of the spawn measurement, and the ws-100000 image of the walk.
set -e
C=.
A=$C/repos/belljar/src
W=/tmp/belljar-0047w
mkdir -p $W/root/bin /tmp/belljar-4a
ln -sfn $C/repos/carboy $W/carboy
test -d $W/b/src || git -C $A worktree add --detach $W/b/src 29bda0f >/dev/null 2>&1
test -d $W/a/src || git -C $A worktree add --detach $W/a/src 0f06811 >/dev/null 2>&1
for d in $W/b/src $W/a/src; do
  (cd $d && cargo build --release --quiet -p belljar-cli && cargo build --quiet -p belljar-cli)
done
(cd $W/a/src && cargo run --quiet -p belljar-testkit --example programs -- $W/programs)
cp $W/programs/spawn.elf $W/root/bin/spawn
chmod 755 $W/root/bin/spawn
cargo build --release --quiet --example measure --manifest-path $C/repos/carboy/src/Cargo.toml
M=$C/repos/carboy/src/target/release/examples/measure
rm -f $W/spawn.img
$M pack $W/root $W/spawn.img >/dev/null
if ! test -f /tmp/belljar-4a/ws-100000.img; then
  $C/measurements/ampoule/adr-0056/make-trees.sh >/dev/null
  $M pack /tmp/ampoule-0056/ws-100000 /tmp/belljar-4a/ws-100000.img >/dev/null
fi
