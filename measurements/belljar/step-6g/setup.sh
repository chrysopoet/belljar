#!/bin/sh
# belljar ADR 0060: builds belljar (release, the checkout) and signs it once with the hypervisor
# entitlement; makes the root from potion's packs if it is missing (make-root.sh, which needs
# potion's step 4b); puts the three projects where the host builds them (step-6b's copies).
set -e
C=.
A=$C/repos/belljar/src
sh "$C/measurements/potion/step-4b/setup.sh"
test -f /tmp/belljar-6g/root.img || sh "$C/measurements/belljar/step-6g/make-root.sh" >/dev/null
(cd "$A" && cargo build --release --quiet -p belljar-cli)
codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$A/target/release/belljar" 2>/dev/null
rm -rf /tmp/belljar-0046 && mkdir -p /tmp/belljar-0046
cp -R /tmp/belljar-gate/root/work/fsworkload /tmp/belljar-gate/root/work/prmerge /tmp/belljar-gate/root/work/carboy /tmp/belljar-0046/
