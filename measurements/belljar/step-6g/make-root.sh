#!/bin/sh
# belljar ADR 0060, organisation ADR 0003 phase 3: the build gate's root from potion's packs, in
# place of step-6b's root copied from a Linux container. On the case-sensitive volume of potion's
# step 4b (/tmp/potion-cs-mnt, its setup.sh mounts it):
#   /              the userland pack, potion-apk 2026.12.11 (gcc among it), digest dfe1e28c...71b4,
#                  kept in /tmp/potion-cs-mnt/userland by measurements/potion/step-4b
#   /usr/local     the Rust pack, potion-rust 1.100.1 (cargo/ and rustup/), digest b1bc621b...27d7
#                  (potion ADR 0003), in /tmp/potion-cs-mnt/rust
#   /work          the three projects of step-6b's root (the same bytes the host builds), and
#                  /work/repo, a git repository of one commit, for potion's step-4 criterion
# Each pack is checked against its digest by keeping it in potion's store first. Packed by carboy.
#   sh make-root.sh   -> /tmp/potion-cs-mnt/gate-root/ and /tmp/belljar-6g/root.img
set -eu
C=.
P=/tmp/potion-step-4b/prog-target/release/userland-docker
V=/tmp/potion-cs-mnt
for pack in "userland dfe1e28c6e6d7c3444f547df455cc1b98e6e716c83d6f608c99c122850e571b4" \
            "rust b1bc621bec9bfb86becde15dfa89cfff400c33f6cca7e552c7f3fe84c1bf27d7"; do
  set -- $pack
  got=$("$P" keep --store /tmp/potion-step-4b/store --folder "$V/$1")
  case $got in *"\"digest\":\"$2\""*) ;; *) echo "make-root: the $1 pack is not $2: $got" >&2; exit 1 ;; esac
done
test -d /tmp/belljar-gate/root/work/carboy || sh "$C/measurements/belljar/step-6b/make-root.sh" >/dev/null
rm -rf /tmp/potion-cs-mnt/gate-root && mkdir -p /tmp/belljar-6g
cp -cR "$V/userland" "$V/gate-root"
mkdir -p "$V/gate-root/usr/local" "$V/gate-root/tmp" "$V/gate-root/root"
cp -cR "$V/rust/cargo" "$V/rust/rustup" "$V/gate-root/usr/local/"
cp -R /tmp/belljar-gate/root/work "$V/gate-root/work"
mkdir -p "$V/gate-root/work/repo" && printf 'one file\n' > "$V/gate-root/work/repo/README"
(cd "$V/gate-root/work/repo" && git init -q -b main && git add README \
  && GIT_AUTHOR_DATE=2026-12-11T00:00:00Z GIT_COMMITTER_DATE=2026-12-11T00:00:00Z \
     git -c user.name=gate -c user.email=gate@example.invalid commit -q -m one)
cd "$C/repos/carboy/src"
cargo build --release --quiet --example measure
target/release/examples/measure pack "$V/gate-root" /tmp/belljar-6g/root.img
