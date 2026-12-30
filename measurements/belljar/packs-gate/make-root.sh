#!/bin/sh
# belljar ADR zyq4, decision 9: the build gate's root, made of potion's packs alone, with no guest
# image, on potion step 4b's case-sensitive volume (/tmp/potion-cs-mnt; the userland holds names
# that differ only in case):
#   /           the userland pack, potion-apk 2026.12.15 (gcc and ld among it), digest b5c1afc2...d6fb
#   /usr/local  the Rust pack, potion-rust 1.100.1 (cargo/ and rustup/), digest b1bc621b...27d7
#   /work       the three projects of step 6b's root (fsworkload, prmerge, carboy with its crates vendored)
# Each pack is kept in potion's store first, and its digest must be the pinned one. Packed by carboy.
#   sh make-root.sh   -> /tmp/potion-cs-mnt/root-packs-gate/ and /tmp/belljar-packs/root.img
set -eu
C=.
P=/tmp/potion-step-4b/prog-target/release/userland-docker
V=/tmp/potion-cs-mnt
S=/tmp/potion-step-4b/store
sh "$C/measurements/potion/step-4b/setup.sh"
cargo build --release --quiet --manifest-path "$C/measurements/potion/step-4b/prog/Cargo.toml" --target-dir /tmp/potion-step-4b/prog-target
test -d "$V/userland" || "$P" first --store "$S" --scratch "$V/tmp" --keep-folder "$V/userland" >/dev/null
test -d "$V/rust" || "$P" first --kind rust --version 1.100.1 --store "$S" --scratch "$V/tmp" --keep-folder "$V/rust" >/dev/null
for pack in "userland b5c1afc2273f734a1e0b0d67114d502242608203ff561dd6fcc0772f1e10d6fb" \
            "rust b1bc621bec9bfb86becde15dfa89cfff400c33f6cca7e552c7f3fe84c1bf27d7"; do
  set -- $pack
  got=$("$P" keep --store "$S" --folder "$V/$1")
  case $got in *"\"digest\":\"$2\""*) ;; *) echo "make-root: the $1 pack is not $2: $got" >&2; exit 1 ;; esac
done
test -d /tmp/belljar-gate/root/work/carboy || sh "$C/measurements/belljar/step-6b/make-root.sh" >/dev/null
R=$V/root-packs-gate
rm -rf "$R" && mkdir -p /tmp/belljar-packs
cp -cR "$V/userland" "$R"
mkdir -p "$R/usr/local" "$R/tmp" "$R/root" "$R/work"
cp -cR "$V/rust/cargo" "$V/rust/rustup" "$R/usr/local/"
cp -R /tmp/belljar-gate/root/work/fsworkload /tmp/belljar-gate/root/work/prmerge /tmp/belljar-gate/root/work/carboy "$R/work/"
cd "$C/repos/carboy/src"
cargo build --release --quiet --example measure
target/release/examples/measure pack "$R" /tmp/belljar-packs/root.img
