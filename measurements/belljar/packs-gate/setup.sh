#!/bin/sh
# belljar ADR zyq4, the build gate from packs: makes the root of potion's packs if it is missing,
# builds the checkout's release belljar and signs it once with the hypervisor entitlement, and puts
# the three projects where the host builds them, the same trees as the root's /work.
# Run it once before the specs too: a spec's digest of the image is read before its setup runs.
set -e
C=.
A=$C/repos/belljar/src
test -f /tmp/belljar-packs/root.img || sh measurements/belljar/packs-gate/make-root.sh >/dev/null
(cd "$A" && cargo build --release --quiet -p belljar-cli)
codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$A/target/release/belljar" 2>/dev/null
rm -rf /tmp/belljar-packs/host && mkdir -p /tmp/belljar-packs/host
cp -R /tmp/potion-cs-mnt/root-packs-gate/work/fsworkload /tmp/potion-cs-mnt/root-packs-gate/work/prmerge /tmp/potion-cs-mnt/root-packs-gate/work/carboy /tmp/belljar-packs/host/
