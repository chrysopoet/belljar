#!/bin/sh
# belljar ADR 0075: the counts build of the checkout (`--features counts`), in its own target
# directory, so the normal build in the checkout's target is left as it is. Signed once, at
# /tmp/belljar-prof/target/release/belljar. Makes step-6b's root if it is missing.
set -e
C=.
A=$C/repos/belljar/src
test -f /tmp/belljar-gate/root.img || sh "$C/measurements/belljar/step-6b/make-root.sh" >/dev/null
(cd "$A" && cargo build --release --quiet -p belljar-cli --features counts --target-dir /tmp/belljar-prof/target)
codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" /tmp/belljar-prof/target/release/belljar 2>/dev/null
