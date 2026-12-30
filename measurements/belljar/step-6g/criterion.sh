#!/bin/sh
# potion ADR 0001 step 4's criterion, in a belljar world whose root is potion's packs: `sh -c`, `ls`
# and `git status` from the userland pack, with no guest image. Passes when every answer is right.
set -eu
out=$(target/release/belljar run \
  --image /tmp/belljar-6g/root.img -- /tmp/potion-cs-mnt/gate-root/usr/bin/dash -c \
  'export PATH=/usr/bin:/bin HOME=/root; sh -c "echo sh ok"; ls /work; cd /work/repo && git status --porcelain=v1 --branch && git log --oneline' 2>/dev/null)
want='sh ok
carboy
fsworkload
prmerge
repo
## main
b404d8a one'
[ "$out" = "$want" ] || { printf 'got:\n%s\n' "$out" >&2; exit 1; }
