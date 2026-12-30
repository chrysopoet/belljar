#!/bin/sh
# One workload of belljar ADR 0004's last open questions, in the image of this folder's Dockerfile.
#   run.sh WORKLOAD MODE
# WORKLOAD: read (find | xargs cat over 100,000 files), git (git status), rg (rg over a source tree), build (cargo build
# of a crate with no dependencies). MODE: calls or memory (traced with strace, the log read by fsworkload, which prints
# one JSON object), or time (untraced, prints {"program_ms": N}). The preparation in the container is not timed.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
work=${2:?mode}
out=/tmp/belljar-workloads
mkdir -p "$out"
case "$1" in
  read)  prep='cd /ws';                                   cmd='find . -type f | xargs cat > /dev/null' ;;
  git)   prep='git clone -q /repo /tmp/r && cd /tmp/r';   cmd='git status > /dev/null' ;;
  rg)    prep='git clone -q /repo /tmp/r && cd /tmp/r';   cmd='rg -c fn . > /dev/null' ;;
  # The crate's test-only dependency is left out, so the build needs no registry.
  build) prep="mkdir /tmp/b && cp -r /fsw/src /tmp/b && sed -n '/dev-dependencies/q;p' /fsw/Cargo.toml > /tmp/b/Cargo.toml && cd /tmp/b"
         cmd='cargo build --release --offline -q' ;;
  *) echo "run.sh: no workload named $1" >&2; exit 2 ;;
esac
log=/out/$1-$$.log
trap 'rm -f "$out/$1-$$.log"' EXIT
case "$work" in
  calls|memory) run="strace -f -y -ttt -o $log -- sh -c '$cmd'" ;;
  time) run="t0=\$(date +%s%N) && sh -c '$cmd' && t1=\$(date +%s%N) && echo \"{\\\"program_ms\\\": \$(( (t1 - t0) / 1000000 ))}\"" ;;
  *) echo "run.sh: no mode named $work" >&2; exit 2 ;;
esac
docker run --rm --cap-add=SYS_PTRACE --security-opt seccomp=unconfined \
  -v /tmp/belljar-gvx/ws100k:/ws:ro -v "$root/repos/ledgerbook/src":/repo:ro \
  -v "$root/tools/fsworkload":/fsw:ro -v "$out":/out belljar-workloads sh -c "$prep && $run"
if [ "$work" != time ]; then
  "$root/tools/fsworkload/target/release/fsworkload" "$work" "$out/$1-$$.log"
fi
