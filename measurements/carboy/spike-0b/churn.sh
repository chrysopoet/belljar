#!/bin/sh
# Makes the snapshots of the build-churn measurements, once, in /tmp/carboy-spike-0b/churn: a copy of ledgerbook
# and the two products it depends on by path, in a git repository, snapshotted (fsworkload snapshot) before its
# first build (snap-00), after it (snap-01), after each of ten rebuilds that follow a one-line edit (snap-02 to
# snap-11), and after a git commit of the edits (snap-git). REPOS is the folder that holds the repositories.
set -eu
W=/tmp/carboy-spike-0b/churn
[ -f "$W/.made" ] && exit 0
TOOL="$(cd "$(dirname "$0")/../../../tools/fsworkload" && pwd)"
cargo build --release --quiet --manifest-path "$TOOL/Cargo.toml"
BIN="$TOOL/target/release/fsworkload"
REPOS=${REPOS:-$(cd "$(dirname "$0")/../../../repos" && pwd)}
rm -rf "$W"
for p in ledgerbook workroom sequester; do
    mkdir -p "$W/repos/$p"
    rsync -a --exclude target --exclude .git "$REPOS/$p/src/" "$W/repos/$p/src/"
done
cd "$W/repos/ledgerbook/src"
git init -q && git add -A && git -c user.email=t@t -c user.name=t commit -qm base
"$BIN" snapshot "$W/repos" > "$W/snap-00.txt"
cargo build --offline -q
"$BIN" snapshot "$W/repos" > "$W/snap-01.txt"
for i in 02 03 04 05 06 07 08 09 10 11; do
    echo "// churn $i" >> crates/ledgerbook/src/lib.rs
    cargo build --offline -q
    "$BIN" snapshot "$W/repos" > "$W/snap-$i.txt"
done
git -c user.email=t@t -c user.name=t commit -qam churn
"$BIN" snapshot "$W/repos" > "$W/snap-git.txt"
touch "$W/.made"
