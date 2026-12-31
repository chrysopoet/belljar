#!/bin/sh
# Preserve the checksum as text. It exceeds the exact integer range of a double.
set -eu
export TMPDIR="$V"
case "$1" in
    reuse)
        shift
        if [ "$1" = 0 ]; then
            exec "$V/start" --worlds 11 --image "$V/ws.img"
        fi
        exec "$V/start" --worlds 11 --image "$V/ws.img" --touch-mib "$1"
        ;;
    readers)
        result=$("$V/$2" run --json --image "$V/ws.img" -- "$V/programs/map_files.elf" "$3" "$4")
        printf '%s' "$result" | jq -ec --arg mode "$3" '
            (.output | split("\n") | map(select(length > 0))) as $lines |
            select(.status == 0 and ($lines|length) == 2 and
                all($lines[]; contains("\"sum\":3186396439785766912,") and
                    (fromjson | .files == 128 and .bytes == 8388608 and .mode == $mode))) |
            . + {first: ($lines[1]|fromjson|.first_ticks), warm: ($lines[1]|fromjson|.warm_ticks)}'
        ;;
    zero)
        exec "$V/counts" run --json --image "$V/ws.img" -- "$V/programs/touch_big.elf" "$2"
        ;;
    *) exit 2 ;;
esac
