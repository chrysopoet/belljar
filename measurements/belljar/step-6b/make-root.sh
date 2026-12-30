#!/bin/sh
# belljar ADRs 0044 and 0046: a root that holds the Rust toolchain, a C linker and a shell, copied from the
# crosscheck Linux image (Debian 13 arm64, Rust 1.100.1), with the projects tools/fsworkload and tools/prmerge (dev-dependencies left out)
# in /work/fsworkload and /work/prmerge, and carboy (its crates vendored, 8 MB) in /work/carboy, packed as a carboy image. A stand-in for potion's packs, which do not yet hold a
# linker (potion ADR 0002); the gate itself is for packs.
#   sh make-root.sh   -> /tmp/belljar-gate/root/ and /tmp/belljar-gate/root.img
set -eu
C=.
out=/tmp/belljar-gate
rm -rf "$out/root" "$out/carboy" && mkdir -p "$out/root" "$out/carboy"
# carboy's workspace with its dependencies vendored from the host's cache, so an offline build has them.
(cd "$C/repos/carboy/src" && tar --exclude=target --exclude=.git --exclude=docs -cf - .) | tar -C "$out/carboy" -xf -
(cd "$out/carboy" && cargo vendor --offline --locked vendor >/dev/null 2>&1 && mkdir -p .cargo \
  && printf '[source.crates-io]\nreplace-with = "vendored-sources"\n[source.vendored-sources]\ndirectory = "vendor"\n' > .cargo/config.toml)
docker run --rm --network none -v "$out/root:/out" -v "$C/tools/fsworkload:/project:ro" -v "$C/tools/prmerge:/project2:ro" -v "$out/carboy:/project3:ro" crosscheck-rust:3 sh -c '
set -eu
T=/usr/local/rustup/toolchains/1.100.1-aarch64-unknown-linux-gnu
E=${T#/}
tar -C / --one-file-system \
  --exclude=./proc --exclude=./sys --exclude=./dev --exclude=./out --exclude=./project --exclude=./project2 --exclude=./project3 --exclude=./run \
  --exclude=./var --exclude=./usr/share --exclude=./usr/include --exclude=./usr/src \
  --exclude=./usr/local/rustup/downloads --exclude=./usr/local/rustup/tmp \
  --exclude=./usr/local/cargo/registry --exclude=./usr/local/cargo/git \
  --exclude=./$E/share --exclude=./$E/lib/rustlib/x86_64-pc-windows-gnu --exclude=./$E/lib/rustlib/aarch64-unknown-none \
  --exclude=./$E/lib/rustlib/aarch64-unknown-none-softfloat --exclude=./$E/lib/rustlib/aarch64-unknown-linux-musl \
  --exclude=./$E/bin/rustdoc --exclude=./$E/bin/clippy-driver --exclude=./$E/bin/cargo-clippy \
  --exclude=./usr/lib/gcc/x86_64-w64-mingw32 --exclude=./usr/lib/gcc-cross --exclude=./usr/x86_64-w64-mingw32 \
  --exclude=./usr/bin/x86_64-w64-mingw32-* --exclude='./usr/bin/*lto-dump*' --exclude=./usr/bin/sq \
  --exclude=./usr/libexec/gcc/x86_64-w64-mingw32 --exclude='./usr/libexec/gcc/aarch64-linux-gnu/*/cc1*' \
  --exclude='./usr/libexec/gcc/aarch64-linux-gnu/*/lto1' --exclude='./usr/lib/gcc/aarch64-linux-gnu/*/cc1*' \
  --exclude=./usr/lib/llvm-19 --exclude='./usr/lib/python3*' --exclude=./usr/lib/git-core \
  --exclude='./usr/lib/aarch64-linux-gnu/libLLVM*' --exclude='./usr/lib/aarch64-linux-gnu/libclang*' \
  --exclude='./usr/lib/aarch64-linux-gnu/libz3*' --exclude='./usr/lib/aarch64-linux-gnu/libicudata*' \
  --exclude='./usr/lib/aarch64-linux-gnu/libasan*' --exclude='./usr/lib/aarch64-linux-gnu/ImageMagick*' \
  --exclude=./usr/lib/aarch64-linux-gnu/perl --exclude=./usr/lib/aarch64-linux-gnu/gconv \
  --exclude='./usr/lib/aarch64-linux-gnu/*.a.keep' \
  -cf - . | tar -C /out -xf -
mkdir -p /out/work/fsworkload /out/work/prmerge /out/work/carboy /out/tmp /out/root
cd /project
cp -a Cargo.toml src /out/work/fsworkload/
# The project has no dependency that a build needs: the dev-dependencies (for tests) are left out, so
# an offline build has no registry to ask.
sed -i "/^\[dev-dependencies\]/,\$d" /out/work/fsworkload/Cargo.toml
cd /project2
cp -a Cargo.toml src /out/work/prmerge/
sed -i "/^\[dev-dependencies\]/,\$d" /out/work/prmerge/Cargo.toml
cp -a /project3/. /out/work/carboy/
chown -R 0:0 /out
'
cd "$C/repos/carboy/src"
cargo build --release --quiet --example measure
target/release/examples/measure pack "$out/root" "$out/root.img"
