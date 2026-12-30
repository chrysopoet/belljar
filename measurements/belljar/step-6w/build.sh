#!/bin/sh
# belljar loop of 2026-12-12f: one cold `cargo build --release --offline` of a project, on the host
# or in a world of belljar's last commit (head) or of the checkout's change (work), with the
# binaries setup.sh built and signed.  build.sh host|head|work PROJECT
set -eu
where=$1
project=$2
case $where in
host) exec measurements/belljar/step-6b/build.sh host "$project" ;;
head | work) bin=/tmp/belljar-6w/$where/release/belljar ;;
*) echo "build.sh: host, head or work, not $where" >&2; exit 2 ;;
esac
# belljar exits 0 when the run completed, whatever the program's status: the build must end 0.
out=$("$bin" run --json --image /tmp/belljar-gate/root.img --layer /tmp/belljar-0046/world.layer -- \
  /tmp/belljar-gate/root/usr/bin/dash -c "export HOME=/root PATH=/usr/local/rustup/toolchains/1.100.1-aarch64-unknown-linux-gnu/bin:/usr/local/bin:/usr/bin:/bin CARGO_HOME=/usr/local/cargo CARGO_TARGET_DIR=/tmp/target; cd /work/$project; exec cargo build --release --offline --quiet")
case $out in
*'"status":0'*) ;;
*) echo "$out" >&2; exit 1 ;;
esac
