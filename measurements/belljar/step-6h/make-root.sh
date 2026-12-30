#!/bin/sh
# belljar ADR 0061, organisation ADR 0003 phase 3, step 6: a root that holds Node, for the Node
# harness. Wolfi's packages of packages.txt (potion's userland set 2026.12.10 and nodejs-26
# 26.15.0, with what it needs), installed by apk as potion's userland installer does, into a folder
# of the case-sensitive volume of potion's step 4b, then packed by carboy:
#   sh make-root.sh   -> /tmp/potion-cs-mnt/node-root-6h/ and /tmp/belljar-6h/node.img
# It prints the image's digest, which the opt-in test of belljar-hvf (tests/node.rs) pins.
set -eu
C=.
H=$C/measurements/belljar/step-6h
sh "$C/measurements/potion/step-4b/setup.sh"
R=/tmp/potion-cs-mnt/node-root-6h
rm -rf "$R" && mkdir -p "$R" /tmp/belljar-6h
docker run --rm -v /tmp/potion-cs-mnt:/m -v "$H":/h:ro potion-docker-world:2026-12-11 sh -euc '
  r=/m/node-root-6h
  apk add --root "$r" --initdb --no-cache --no-scripts --keys-dir /etc/apk/keys \
    --repository https://packages.wolfi.dev/os $(cat /h/packages.txt) >&2
  awk "/^P:/{p=substr(\$0,3)} /^V:/{print p\"=\"substr(\$0,3)}" "$r/lib/apk/db/installed" | sort > /tmp/got
  cmp -s /tmp/got /h/packages.txt || { echo "apk installed another set than packages.txt" >&2; exit 1; }
  find "$r" -type d ! -perm -0500 -exec chmod u+rx {} \;
  find "$r" ! -type l ! -perm -0400 -exec chmod u+r {} +
'
cd "$C/repos/carboy/src"
cargo build --release --quiet --example measure
target/release/examples/measure pack "$R" /tmp/belljar-6h/node.img
