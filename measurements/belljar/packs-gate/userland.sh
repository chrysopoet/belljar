#!/bin/sh
# belljar ADR zyq4, decision 10: in the build gate's world (make-root.sh), `sh -c`, `ls` and
# `git status` from potion's userland pack run, with no guest image. git status runs on a
# repository made in the world's layer. Exits 0 only when every answer is the expected one.
set -eu
L=$(mktemp -d /tmp/belljar-packs-userland.XXXXXX)
out=$(target/release/belljar run \
  --image /tmp/belljar-packs/root.img --layer "$L/world.layer" -- \
  /tmp/potion-cs-mnt/root-packs-gate/usr/bin/dash -c '
export HOME=/root PATH=/usr/bin:/bin
sh -c "echo sh ok"
ls /work
mkdir /tmp/repo && cd /tmp/repo && git init -q -b main && echo one > README
git status --porcelain=v1 --branch' 2>/dev/null) || true
rm -f "$L/world.layer" && rmdir "$L"
want='sh ok
carboy
fsworkload
prmerge
## No commits yet on main
?? README'
[ "$out" = "$want" ] || { printf 'got:\n%s\nwant:\n%s\n' "$out" "$want" >&2; exit 1; }
