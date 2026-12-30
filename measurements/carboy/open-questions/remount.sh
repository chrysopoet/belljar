#!/bin/sh
# Detaches the cold volume if it is attached, and attaches it again, so nothing of it is cached:
# neither its data nor its metadata. The prepare of the cold specs; not timed.
set -eu
if mount | grep -q " on /private/tmp/carboy-oq/cold \| on /tmp/carboy-oq/cold "; then
    hdiutil detach -quiet /tmp/carboy-oq/cold || hdiutil detach -quiet -force /tmp/carboy-oq/cold
fi
hdiutil attach -quiet -nobrowse -mountpoint /tmp/carboy-oq/cold /tmp/carboy-oq/cold.sparseimage
