#!/bin/sh
# belljar step 5b: a small Debian 13 arm64 root with dynamically linked programs and the libraries
# they load, copied from the crosscheck Linux image, then packed as a carboy image.
#   sh make-root.sh            -> /tmp/belljar-5b/root/ and /tmp/belljar-5b/root.img
set -eu
out=/tmp/belljar-5b
rm -rf "$out/root" && mkdir -p "$out/root"
docker run --rm --network none -v "$out/root:/out" crosscheck-rust:3 sh -c '
set -eu
progs="/usr/bin/ls /usr/bin/cat /usr/bin/dash /usr/bin/git /usr/bin/true /usr/bin/env"
# A path is copied under its real folder (the links /lib and /bin stay links), then its target.
copy() { p="$(readlink -f "$(dirname "$1")")/$(basename "$1")"; cp -a --parents "$p" /out; t=$(readlink -f "$1"); [ "$t" = "$p" ] || cp -a --parents "$t" /out; }
# The merged /usr: /lib and /bin are links into /usr, as on the system.
cp -a /lib /bin /out/
for p in $progs; do
  copy "$p"
  for lib in $(ldd "$p" | sed -n "s/.*=> \(\/[^ ]*\).*/\1/p; s/^[[:space:]]*\(\/[^ ]*\) (.*/\1/p"); do copy "$lib"; done
done
copy /etc/ld.so.cache
mkdir -p /out/tmp /out/work
printf "hello\n" > /out/work/README.md
chown -R 0:0 /out
'
cd ./repos/carboy/src
cargo build --release --quiet --example measure
target/release/examples/measure pack "$out/root" "$out/root.img"
