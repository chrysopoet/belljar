#!/bin/sh
# belljar ADR 0050: builds the before (main, in a copy beside the checkout, so its path
# dependencies resolve) and the after (the checkout), both release, and packs an image holding the
# testkit's heap_loop as bin/heap_loop.
set -e
C=.
A=$C/repos/belljar/src
B=$C/repos/belljar/src-before
W=/tmp/belljar-0050
rm -rf $B $W
mkdir -p $B $W/root/bin
git -C $A archive main | tar -x -C $B
for d in $B $A; do
  (cd $d && cargo build --release --quiet -p belljar-cli)
done
(cd $A && cargo run --quiet -p belljar-testkit --example programs -- $W/programs)
cp $W/programs/heap_loop.elf $W/root/bin/heap_loop
chmod 755 $W/root/bin/heap_loop
cargo build --release --quiet --example measure --manifest-path $C/repos/carboy/src/Cargo.toml
$C/repos/carboy/src/target/release/examples/measure pack $W/root $W/heap.img >/dev/null
