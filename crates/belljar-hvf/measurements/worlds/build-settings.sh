#!/bin/sh
# One cold build, on disposable storage prepared as in README.md.
set -eu
: "${V:?set V to the scratch volume}"
work=$(mktemp -d "$V/build.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
build='set -eu
cargo build --offline --locked --release --quiet
for name in carboy carboy_consumer carboy_erofs carboy_fs carboy_fsevents carboy_testkit carboy_walk; do
    test -s "$CARGO_TARGET_DIR/release/lib$name.rlib"
done'
case "$1" in
    host)
        cd "$V/host"
        CARGO_TARGET_DIR="$work/target" sh -c "$build"
        ;;
    *)
        case "$1" in
            default) options='' ;;
            pair) options='export CARGO_BUILD_JOBS=2' ;;
            arenas|four|compact|three|pair-arenas)
                options='export MALLOC_ARENA_MAX=1 MALLOC_CONF=narenas:1,dirty_decay_ms:0,muzzy_decay_ms:0,retain:false'
                case "$1" in
                    four) options="$options CARGO_BUILD_JOBS=4" ;;
                    three) options="$options CARGO_BUILD_JOBS=3" ;;
                    pair-arenas) options="$options CARGO_BUILD_JOBS=2" ;;
                    compact) options="$options,tcache:false,metadata_thp:disabled" ;;
                esac
                ;;
            *) exit 2 ;;
        esac
        out=$("$V/base" run --json --image "$V/root.img" --layer "$work/build.layer" -- \
            "$V/root/usr/bin/dash" -c "
            set -eu
            export HOME=/root PATH=/usr/local/rustup/toolchains/1.100.1-aarch64-unknown-linux-gnu/bin:/usr/local/cargo/bin:/usr/bin:/bin
            export CARGO_HOME=/usr/local/cargo CARGO_TARGET_DIR=/tmp/target
            $options
            cd /work/carboy
            $build")
        case "$out" in
            *'"status":0,'*) ;;
            *) echo "$out" >&2; exit 1 ;;
        esac
        ;;
esac
echo '{"artifacts":7}'
