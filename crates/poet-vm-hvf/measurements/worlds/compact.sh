#!/bin/sh
# One trial on the disposable Carboy volume described in README.md.
set -eu
: "${V:?set V to the scratch volume}"
work=$(mktemp -d "$V/build.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
build='set -eu
cargo build --offline --locked --release --quiet
out="$CARGO_TARGET_DIR/release"
for name in carboy carboy_consumer carboy_erofs carboy_fs carboy_fsevents carboy_testkit carboy_walk; do
    test -s "$out/lib$name.rlib"
done'
case "$2" in
    build) ;;
    consumer)
        build="$build"'
set --
for dep in "$out"/build/*/*/out; do set -- "$@" -L "dependency=$dep"; done
rustc "$@" --edition 2021 --test crates/carboy-consumer/tests/consumer.rs -L "dependency=$out/deps" \
    --extern carboy="$out/libcarboy.rlib" --extern carboy_fs="$out/libcarboy_fs.rlib" \
    --extern carboy_walk="$out/libcarboy_walk.rlib" --extern carboy_fsevents="$out/libcarboy_fsevents.rlib" \
    -o "$out/check"
"$out/check" --exact a_product_packs_a_project_reads_it_and_knows_what_it_read >"$out/result"
grep -q "1 passed; 0 failed" "$out/result"' ;;
    *) exit 2 ;;
esac
case "$1" in
    host)
        cd "$V/host"
        CARGO_TARGET_DIR="$work/target" sh -ec "$build"
        ;;
    guest|compact)
        layer=--layer
        if [ "$1" = compact ]; then layer=--compact-layer; fi
        result=$("$V/profile" run --json --image "$V/root.img" "$layer" "$work/build.layer" -- \
            "$V/root/usr/bin/dash" -c "
            set -eu
            export HOME=/root PATH=/usr/local/rustup/toolchains/1.100.1-aarch64-unknown-linux-gnu/bin:/usr/local/cargo/bin:/usr/bin:/bin
            export CARGO_HOME=/usr/local/cargo CARGO_TARGET_DIR=/tmp/target
            export MALLOC_ARENA_MAX=1 MALLOC_CONF=narenas:1,dirty_decay_ms:0,muzzy_decay_ms:0,retain:false,lg_tcache_max:10,oversize_threshold:0,lg_extent_max_active_fit:2
            cd /work/carboy
            $build") || { echo "$result" >&2; exit 1; }
        case "$result" in
            *'"status":0,'*) ;;
            *) echo "$result" >&2; exit 1 ;;
        esac
        ;;
    *) exit 2 ;;
esac
echo '{"artifacts":7}'
