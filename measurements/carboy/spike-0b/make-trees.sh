#!/bin/sh
# Makes the generated trees of spike 0b, once, in /tmp/carboy-spike-0b/: ws-4k (100,000 files of 4 KiB, 100 to a
# folder), ws-64k (10,000 files of 64 KiB, 100 to a folder), ws-1m (1,000 files of 1 MiB, 100 to a folder) and
# ws-flat (100,000 files of 64 bytes in one folder), and ws-flood (below). A tree already there is kept. ws-100000 and ws-1000000 come
# from ../../ampoule/adr-0056/make-trees.sh.
set -eu
make() { # name count size per-folder
    root=/tmp/carboy-spike-0b/$1
    [ -f "$root/.made" ] && return
    rm -rf "$root"
    python3 -I -c '
import os, sys
root, n, size, per = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4])
body = b"x" * size
for i in range(n):
    d = os.path.join(root, "d%04d" % (i // per))
    if i % per == 0:
        os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, "f%06d.bin" % i), "wb") as f:
        f.write(body)
' "$root" "$2" "$3" "$4"
    touch "$root/.made"
}
mkdir -p /tmp/carboy-spike-0b
make ws-4k 100000 4096 100
make ws-64k 10000 65536 100
make ws-1m 1000 1048576 100
make ws-flat 100000 64 100000
# ws-flood: 100,000 files of 64 bytes, 10,000 of them in folder `flood` with names that FNV-1a sends to one slot
# of the image's path table; made by the program itself.
if [ ! -f /tmp/carboy-spike-0b/ws-flood.made ]; then
    rm -rf /tmp/carboy-spike-0b/ws-flood
    "$(dirname "$0")/target/release/spike-0b" flood --files 100000 --collide 10000 /tmp/carboy-spike-0b/ws-flood >/dev/null
    touch /tmp/carboy-spike-0b/ws-flood.made
fi
