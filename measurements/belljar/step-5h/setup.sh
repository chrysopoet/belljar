#!/bin/sh
# belljar ADR 0036: builds the before (83a645c, a worktree at /tmp/belljar-0036/b/src) and the
# after (the checkout), each with the release and debug commands, the thread_starts example (the
# same file in both: it uses only the public interface) and the test programs; packs the image of
# the spawn measurement, and the ws-100000 image of the walk.
set -e
C=.
B=/tmp/belljar-0036/b/src
A=$C/repos/belljar/src
mkdir -p /tmp/belljar-0036/b /tmp/belljar-0036/root/bin /tmp/belljar-4a
ln -sfn $C/repos/carboy /tmp/belljar-0036/carboy
test -d $B || git -C $A worktree add --detach $B 83a645c >/dev/null 2>&1
cp $A/crates/belljar-hvf/measurements/worlds/thread_starts.rs $B/crates/belljar-hvf/examples/
for d in $B $A; do
  (cd $d && cargo build --release --quiet -p belljar-cli && cargo build --quiet -p belljar-cli \
    && cargo build --release --quiet -p belljar-hvf --example thread_starts --example start)
done
(cd $B && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-0036/before-programs)
(cd $A && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-0036/after-programs)
cp /tmp/belljar-0036/after-programs/spawn.elf /tmp/belljar-0036/root/bin/spawn
chmod 755 /tmp/belljar-0036/root/bin/spawn
cargo build --release --quiet --example measure --manifest-path $C/repos/carboy/src/Cargo.toml
M=$C/repos/carboy/src/target/release/examples/measure
test -f /tmp/belljar-0036/spawn.img || $M pack /tmp/belljar-0036/root /tmp/belljar-0036/spawn.img >/dev/null
if ! test -f /tmp/belljar-4a/ws-100000.img; then
  $C/measurements/ampoule/adr-0056/make-trees.sh >/dev/null
  $M pack /tmp/ampoule-0056/ws-100000 /tmp/belljar-4a/ws-100000.img >/dev/null
fi
