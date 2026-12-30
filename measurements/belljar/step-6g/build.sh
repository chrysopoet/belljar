#!/bin/sh
# belljar ADR 0060: one cold `cargo build --release --offline` of a project, on the host (step-6b's
# script) or in a world whose root is potion's packs (make-root.sh). The binary is signed once by
# setup.sh.  build.sh host|packs PROJECT
set -eu
where=$1
project=$2
case $where in
host) exec measurements/belljar/step-6b/build.sh host "$project" ;;
packs) ;;
*) echo "build.sh: host or packs, not $where" >&2; exit 2 ;;
esac
# belljar exits 0 when the run completed, whatever the program's status: the build must end 0.
out=$(target/release/belljar run --json \
  --image /tmp/belljar-6g/root.img --layer /tmp/belljar-6g/world.layer -- \
  /tmp/potion-cs-mnt/gate-root/usr/bin/dash -c "export HOME=/root PATH=/usr/local/rustup/toolchains/1.100.1-aarch64-unknown-linux-gnu/bin:/usr/local/bin:/usr/bin:/bin CARGO_HOME=/usr/local/cargo CARGO_TARGET_DIR=/tmp/target; cd /work/$project; exec cargo build --release --offline --quiet")
case $out in
*'"status":0'*) ;;
*) echo "$out" >&2; exit 1 ;;
esac
