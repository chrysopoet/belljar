#!/bin/sh
# belljar ADR 0048: builds the before (the merge of ADR 0047, in a copy beside the checkout, so its
# path dependencies resolve) and the after (the checkout), both release. The image of the fork
# measurement is the one of step-5i (/tmp/belljar-0038/fork.img, made by its setup.sh).
set -e
C=.
A=$C/repos/belljar/src
B=$C/repos/belljar/src-before
test -f /tmp/belljar-0038/fork.img
rm -rf $B
mkdir $B
git -C $A archive HEAD | tar -x -C $B
for d in $B $A; do
  (cd $d && cargo build --release --quiet -p belljar-cli)
done
