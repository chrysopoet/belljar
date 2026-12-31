#!/bin/bash
# Older spec runs stored completion as "passed". The current summary
# accepts a run without "completed", so validate the selected rows first.
set -euo pipefail
selection=()
summary=("$@")
while (( $# )); do
    case "$1" in
        --measurement|--batch|--condition|--group)
            selection+=("$1" "$2")
            shift 2 ;;
        --observation|--require-median-at-most) shift 2 ;;
        *) echo "Unexpected archive selector $1" >&2; exit 2 ;;
    esac
done
ledgerbook list --all --json "${selection[@]}" |
    jq -e '
        .truncated == false and (.runs | length > 0) and
        all(.runs[];
            [.observations[] | select(.name == "passed" or .name == "completed")]
            | length > 0 and all(.[]; .kind == "flag" and .value == true)
        )
    ' >/dev/null || { echo "Missing, incomplete or failed archive" >&2; exit 3; }
ledgerbook summary "${summary[@]}" --require-completed
