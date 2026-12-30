#!/bin/sh
# belljar ADR 0074: builds the profile binary. Copies belljar at ADR 0074's commit beside a link to
# carboy (so its path dependencies resolve), applies profile.patch, builds release, and signs the
# command once at /tmp/belljar-prof/belljar. Makes step-6b's root if it is missing.
set -e
C=.
A=$C/repos/belljar/src
T=/tmp/belljar-6t-prof
test -f /tmp/belljar-gate/root.img || sh "$C/measurements/belljar/step-6b/make-root.sh" >/dev/null
rm -rf "$T" && mkdir -p "$T/belljar/src" /tmp/belljar-prof
ln -s "$C/repos/carboy" "$T/carboy"
git -C "$A" archive 86ff8dc | tar -x -C "$T/belljar/src"
(cd "$T/belljar/src" && patch -s -p1 < "$C/measurements/belljar/step-6t/profile.patch" && cargo build --release --quiet -p belljar-cli)
cp "$T/belljar/src/target/release/belljar" /tmp/belljar-prof/belljar
codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" /tmp/belljar-prof/belljar 2>/dev/null
mkdir -p /tmp/belljar-0046
test -d /tmp/belljar-0046/carboy || cp -R /tmp/belljar-gate/root/work/carboy /tmp/belljar-0046/
