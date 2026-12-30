#!/bin/sh
# belljar ADR 5gzn, claim c3: builds and signs the release belljar the world cells run, once, so no
# run pays for it. The Node root is step 6h's (make-root.sh); the harness is belljar's test file.
set -e
A=./repos/belljar/src
cd "$A"
cargo build --release --quiet -p belljar-cli
codesign -s - -f --entitlements "$A/.cargo/hypervisor.entitlements" "$A/target/release/belljar" 2>/dev/null
