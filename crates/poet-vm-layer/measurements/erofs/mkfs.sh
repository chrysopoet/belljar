#!/bin/sh
# Runs in a Linux container: copies a tree into the container (not timed), then times mkfs.erofs
# making its own uncompressed image of it into /out. Prints {"mkfs_ms": ..., "bytes": ...}.
set -eu
tree=$1
rm -rf /tmp/src
cp -a "/trees/$tree/." /tmp/src
out="/out/$tree.mkfs.erofs"
start=$(date +%s%N)
mkfs.erofs --quiet "$out.partial" /tmp/src >&2
end=$(date +%s%N)
mv "$out.partial" "$out"
printf '{"mkfs_ms":%s,"bytes":%s}\n' "$(((end - start) / 1000))e-3" "$(stat -c %s "$out")"
