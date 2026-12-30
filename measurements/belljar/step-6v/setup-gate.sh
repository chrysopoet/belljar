#!/bin/sh
# belljar loop of 2026-12-12d: builds the before (b1baa24, the commit the loop started from, in a copy
# beside the checkout, so its path dependencies resolve) and the after (the checkout), both release,
# and signs each once with the hypervisor entitlement, so no run pays the check of a new signature.
# Puts the three projects of the root where the host builds them (step-6b's root; make-root.sh makes it).
set -e
C=.
A=$C/repos/belljar/src
B=$C/repos/belljar/src-before
test -f /tmp/belljar-gate/root.img || sh "$C/measurements/belljar/step-6b/make-root.sh" >/dev/null
rm -rf "$B"
mkdir -p "$B"
git -C "$A" archive b1baa24 | tar -x -C "$B"
for d in "$B" "$A"; do
  (cd "$d" && cargo build --release --quiet -p belljar-cli)
  codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$d/target/release/belljar" 2>/dev/null
done
rm -rf /tmp/belljar-0046 && mkdir -p /tmp/belljar-0046
cp -R /tmp/belljar-gate/root/work/fsworkload /tmp/belljar-gate/root/work/prmerge /tmp/belljar-gate/root/work/carboy /tmp/belljar-0046/
