#!/bin/zsh -f
# Run from the checkout root with a fresh private scratch directory.
set -euo pipefail
umask 077
if (( $# != 1 )) || [[ ! -d "$1" ]]; then
    print -u2 'usage: sandbox-reader.zsh SCRATCH'
    exit 2
fi
work=${1:A}/'reader & inputs'
mkdir "$work"
cargo build --offline --locked --release -p poet-vm-cli --bin poet-vm
cargo run -q --offline --locked -p poet-vm-testkit --example programs -- "$work/programs"
mkdir -p "$work/images" "$work/tree-whole" "$work/tree-base"
printf 'changed\n' > "$work/tree-whole/README.md"
printf 'base\n' > "$work/tree-base/README.md"
cargo run -q --offline --locked -p poet-vm-layer --example pack -- "$work/tree-whole" "$work/images/whole.img"
cargo run -q --offline --locked -p poet-vm-layer --example pack -- "$work/tree-base" "$work/images/base.img"
image="$work/images/whole.img"
guest="$work/programs/cat.elf"
app="$work/Reader.app"
before=$(shasum -a 256 target/release/poet-vm "$image" "$guest")
package=crates/poet-vm-cli/tools/sandbox-reader.zsh
reader=$(zsh -f "$package" "$image" "$guest" "$app")
if zsh -f "$package" "$image" "$guest" "$app" 2>/dev/null; then exit 1; fi
if zsh -f "$package" "$work/images" "$guest" "$work/Bad.app" 2>/dev/null; then exit 1; fi
[[ ! -e "$work/Bad.app" ]]
read_ok() {
    "$reader" run --json --image "$image" -- "$guest" /README.md |
        jq -e '.status == 0 and .output == "changed\n"' >/dev/null
}
deny() {
    local expected="$1" result
    shift
    if result=$("$reader" run --json "$@" 2>&1); then
        print -u2 "expected refusal: $expected"
        exit 1
    fi
    printf '%s' "$result" | jq -e --arg code "$expected" '.code == $code' >/dev/null
}
read_ok
deny image_unreadable --image "$work/images/base.img" -- "$guest" /README.md
deny program_unreadable --image "$image" -- "$work/programs/exit_status.elf"
deny layer_unwritable --image "$image" --layer "$work/world.layer" -- "$guest" /README.md
[[ ! -e "$work/world.layer" ]]
read_ok
[[ "$before" == "$(shasum -a 256 target/release/poet-vm "$image" "$guest")" ]]
