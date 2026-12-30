#!/bin/sh
# belljar loop of 2026-12-12f (ADRs 0082 on): builds belljar at its last commit (HEAD, in a copy
# beside the checkout, so its path dependencies resolve) and the checkout's change, each as a
# normal release build and as a counts build (`--features counts`, ADR 0075), each in its own target
# directory under /tmp/belljar-6w, and signs each once. Puts the three projects of step-6b's root
# where the host builds them.  setup.sh [REF]   (REF is what "head" is built from, HEAD by default)
set -e
C=.
A=$C/repos/belljar/src
H=$C/repos/belljar/src-head
T=/tmp/belljar-6w
test -f /tmp/belljar-gate/root.img || sh "$C/measurements/belljar/step-6b/make-root.sh" >/dev/null
rm -rf "$H" && mkdir -p "$H" "$T"
git -C "$A" archive "${1:-HEAD}" | tar -x -C "$H"
for pair in "$H:head" "$A:work"; do
  d=${pair%%:*}
  n=${pair#*:}
  (cd "$d" && cargo build --release --quiet -p belljar-cli --target-dir "$T/$n" &&
    cargo build --release --quiet -p belljar-cli --features counts --target-dir "$T/$n-counts")
  for b in "$T/$n/release/belljar" "$T/$n-counts/release/belljar"; do
    codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$b" 2>/dev/null
  done
done
rm -rf /tmp/belljar-0046 && mkdir -p /tmp/belljar-0046
cp -R /tmp/belljar-gate/root/work/fsworkload /tmp/belljar-gate/root/work/prmerge /tmp/belljar-gate/root/work/carboy /tmp/belljar-0046/
