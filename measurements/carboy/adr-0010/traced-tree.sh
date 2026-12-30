#!/bin/sh
# carboy ADR 0010, criterion of decision 6: one traced workload of the misses measurement (spike-0b's
# workloads.sh, in the carboy-trace:1 image), with the workspace listed before and after it. Writes
# /out/NAME.before, /out/NAME.after and /out/NAME.trace; the host replays the trace in a layer over the
# listing before and compares the tree with the listing after (measure replay-trace).
set -eu
W=/work/repos/ledgerbook/src
list() { find "$W" -mindepth 1 -printf '%y\t%P\t%l\n' | sort > "$1"; }
list "/out/$1.before"
sh /m/workloads.sh "$1"
list "/out/$1.after"
