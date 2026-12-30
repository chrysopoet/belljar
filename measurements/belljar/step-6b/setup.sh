#!/bin/sh
# belljar ADR 0046: builds belljar (release), and puts the three projects of the root where the host
# builds them: the same bytes as /work/<project> in the world's image (make-root.sh makes it).
set -eu
C=.
test -f /tmp/belljar-gate/root.img || sh "$C/measurements/belljar/step-6b/make-root.sh" >/dev/null
(cd "$C/repos/belljar/src" && cargo build --release --quiet -p belljar-cli)
rm -rf /tmp/belljar-0046 && mkdir -p /tmp/belljar-0046
cp -R /tmp/belljar-gate/root/work/fsworkload /tmp/belljar-gate/root/work/prmerge /tmp/belljar-gate/root/work/carboy /tmp/belljar-0046/
