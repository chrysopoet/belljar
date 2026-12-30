#!/bin/sh
# belljar ADR x397, the Go criterion: mounts potion step 4b's case-sensitive volume, makes potion
# step 7's root of the userland and Go packs if it is missing, and builds and signs the release
# belljar (the checkout) once with the hypervisor entitlement, so no run pays for either. Run it
# once before the spec: the spec's digest of the image is read before its setup runs.
set -e
C=.
A=$C/repos/belljar/src
sh "$C/measurements/potion/step-4b/setup.sh"
test -f /tmp/potion-step-7/root.img || sh "$C/measurements/potion/step-7/make-root.sh" >/dev/null
(cd "$A" && cargo build --release --quiet -p belljar-cli)
codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$A/target/release/belljar" 2>/dev/null
