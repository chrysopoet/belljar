#!/bin/sh
# Makes what the specs of carboy's open questions read, once; what is already there is kept.
#   /tmp/carboy-oq/ws-N: N files of 64 bytes, 100 to a folder, for N of 200,000 and 400,000;
#   /tmp/carboy-oq/img/*.img: carboy images of those trees, and of spike 0b's ws-4k and ws-flat;
#   /tmp/carboy-oq/cold.sparseimage: an APFS disk image holding a copy of ws-100000 and its image,
#   so a run can detach and attach the volume and find its metadata cold too.
# Needs the trees of ampoule ADR 0056 and of carboy spike 0b, and carboy's measure program built.
set -eu
M=target/release/examples/measure
mkdir -p /tmp/carboy-oq/img
for n in 200000 400000; do
    ws=/tmp/carboy-oq/ws-$n
    [ -f "$ws/.made" ] && continue
    rm -rf "$ws"
    python3 -I -c '
import os, sys
root, n = sys.argv[1], int(sys.argv[2])
for i in range(n):
    d = os.path.join(root, "d%04d" % (i // 100))
    if i % 100 == 0:
        os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, "f%03d.txt" % (i % 100)), "w") as f:
        f.write("x" * 64)
' "$ws" "$n"
    touch "$ws/.made"
done
for t in /tmp/ampoule-0056/ws-100000 /tmp/carboy-oq/ws-200000 /tmp/carboy-oq/ws-400000 /tmp/ampoule-0056/ws-1000000 /tmp/carboy-spike-0b/ws-4k; do
    i=/tmp/carboy-oq/img/$(basename "$t").img
    [ -f "$i" ] || "$M" pack "$t" "$i" >/dev/null
done
if [ ! -f /tmp/carboy-oq/cold.sparseimage ]; then
    hdiutil create -quiet -size 2g -fs APFS -type SPARSE -volname carboy-cold /tmp/carboy-oq/cold.sparseimage
    hdiutil attach -quiet -nobrowse -mountpoint /tmp/carboy-oq/cold /tmp/carboy-oq/cold.sparseimage
    cp -R /tmp/ampoule-0056/ws-100000 /tmp/carboy-oq/cold/ws-100000
    "$M" pack /tmp/carboy-oq/cold/ws-100000 /tmp/carboy-oq/cold/ws-100000.img >/dev/null
    "$M" refresh /tmp/carboy-oq/cold/ws-100000 /tmp/carboy-oq/cold/line >/dev/null
    hdiutil detach -quiet /tmp/carboy-oq/cold
fi
