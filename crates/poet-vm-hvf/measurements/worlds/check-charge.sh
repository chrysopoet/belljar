#!/bin/bash
# Require five complete full and sparse rewrites under the selected policy.
set -euo pipefail
case "${2-}" in release|reuse|replace) ;; *) exit 2 ;; esac
ledgerbook list --all --json --measurement belljar-page-charge --batch "$1" |
    jq -e --arg policy "$2" '
        def covered($kind; $bytes):
            [.runs[] | select(.group == ($policy + "-" + $kind))] |
            length == 5 and all(.[];
                (.observations | map({key: .name, value: .value}) | from_entries) |
                .completed == true and .charged == true and .live == $bytes and
                (.task | type) == "number" and (.usage | type) == "number" and
                .task >= ($bytes - 1048576) and .usage >= ($bytes - 1048576));
        .truncated == false and covered("full"; 67108864) and covered("sparse"; 16777216)
    ' >/dev/null || { echo "Insufficient live page accounting for $2" >&2; exit 3; }
