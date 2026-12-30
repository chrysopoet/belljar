#!/bin/sh
# belljar ADR 0074: what the change costs where nothing is file-mapped. Builds main (in a copy
# beside the checkout, as step-6d's setup does, unless it is there) and the change, both release,
# signs each once, and packs the testkit's heap_loop into an image. The walk reads step-4a's
# ws-100000 image, made by step-6q's setup when it is missing.
set -e
C=.
A=$C/repos/belljar/src
B=$C/repos/belljar/src-before
W=/tmp/belljar-6t
if ! test -d "$B"; then
  mkdir -p "$B"
  git -C "$A" archive main | tar -x -C "$B"
fi
for d in "$B" "$A"; do
  (cd "$d" && cargo build --release --quiet -p belljar-cli)
  codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$d/target/release/belljar" 2>/dev/null
done
rm -rf "$W" && mkdir -p "$W/root/bin"
(cd "$A" && cargo run --quiet -p belljar-testkit --example programs -- "$W/programs")
cp "$W/programs/heap_loop.elf" "$W/root/bin/heap_loop"
chmod 755 "$W/root/bin/heap_loop"
cargo build --release --quiet --example measure --manifest-path "$C/repos/carboy/src/Cargo.toml"
"$C/repos/carboy/src/target/release/examples/measure" pack "$W/root" "$W/heap.img" >/dev/null
test -f /tmp/belljar-4a/ws-100000.img
