#!/bin/sh
# belljar ADR 0074: one cold build of carboy in a world of the profile build (belljar with ADR 0074
# and profile.patch, a temporary patch that counts the sentry's lock, faults, zeroing and file
# mappings and prints them at the end), as main maps files (main, every mapping a copy where ADR 0074 names pages) or as ADR 0074 does (after).
# Prints the counts as one ledgerbook run.  profile.sh main|after
set -eu
case $1 in
main) export BELLJAR_PROFILE_MAIN=1 ;;
after) ;;
*) echo "profile.sh: main or after, not $1" >&2; exit 2 ;;
esac
sh measurements/belljar/step-6b/prepare.sh carboy
err=$(mktemp)
BELLJAR_PROFILE=1 /tmp/belljar-prof/belljar run --json --image /tmp/belljar-gate/root.img --layer /tmp/belljar-0046/world.layer -- \
  /tmp/belljar-gate/root/usr/bin/dash -c "export HOME=/root PATH=/usr/local/rustup/toolchains/1.100.1-aarch64-unknown-linux-gnu/bin:/usr/local/bin:/usr/bin:/bin CARGO_HOME=/usr/local/cargo CARGO_TARGET_DIR=/tmp/target; cd /work/carboy; exec cargo build --release --offline --quiet" >/dev/null 2>"$err"
sed -n 's/^PROFILE //p' "$err"
rm -f "$err"
