#!/bin/sh
# One operation per invocation. Use the private APFS fixture from README.md.
set -eu
d=${LARGE_CACHE:?set LARGE_CACHE}
measure=target/release/examples/measure
work=$(mktemp -d "$d/trial.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
case "$1" in
    pack)
        result=$("$measure" pack "$d/tree" "$work/image")
        ;;
    unchanged)
        cp -cpR "$d/line" "$work/line"
        result=$("$measure" refresh "$d/tree" "$work/line")
        ;;
    changed)
        cp -cpR "$d/seed" "$work/line"
        # Restore the last byte before the helper flips it. Keep all inodes.
        printf '\000' | dd of="$d/mutable/shard-001" bs=1 seek=67108863 conv=notrunc 2>/dev/null
        result=$("$measure" refresh "$d/mutable" "$work/line" --touch shard-001)
        ;;
    *) exit 2 ;;
esac
printf '%s\n' "$result" | jq -e --arg op "$1" --arg base "$BASE_TREE" --arg edited "$EDITED_TREE" '
    select(.entries == 129 and ($base != $edited) and
      (if $op == "changed" then .made == 1 and .files_read == 1 and .digest == $edited
       elif $op == "unchanged" then .made == 0 and .digest == $base
       else .digest == $base end))'
