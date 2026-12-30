#!/bin/sh
# belljar ADR 0084: builds the start and footprint examples of belljar's last commit (head, in a copy
# beside the checkout, as setup.sh makes) and of the checkout's change (work), each in its own target
# directory under /tmp/belljar-6w, and signs each once. Uses ws-100000 of the walk, making it if it
# is missing.  start-setup.sh [REF]   (REF is what "head" is built from, HEAD by default)
set -e
C=.
A=$C/repos/belljar/src
H=$C/repos/belljar/src-head
T=/tmp/belljar-6w
test -f /tmp/belljar-4a/ws-100000.img || sh "$C/measurements/belljar/step-6h/setup.sh"
rm -rf "$H" && mkdir -p "$H" "$T"
git -C "$A" archive "${1:-HEAD}" | tar -x -C "$H"
for pair in "$H:head" "$A:work"; do
  d=${pair%%:*}
  n=${pair#*:}
  (cd "$d" && cargo build --release --quiet -p belljar-hvf --example start --example footprint --target-dir "$T/$n-ex")
  for e in start footprint; do
    codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$T/$n-ex/release/examples/$e" 2>/dev/null
  done
done
