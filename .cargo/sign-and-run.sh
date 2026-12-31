#!/bin/sh
# Runs a poet-vm binary after signing it with the hypervisor entitlement, which the framework needs.
# Set as the runner for macOS in .cargo/config.toml, so `cargo run` and `cargo test` sign first.
set -e
dir=$(cd "$(dirname "$0")" && pwd)
codesign -s - -f --entitlements "$dir/hypervisor.entitlements" "$1" >/dev/null 2>&1
exec "$@"
