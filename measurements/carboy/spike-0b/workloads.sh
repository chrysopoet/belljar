#!/bin/sh
# One workload of the misses measurement, run under strace inside the image carboy-trace:1 (trace-image.sh), with
# /out mounted from the host. Writes /out/NAME.trace. The workspace is /work.
set -eu
T="strace -f -y -qq -o /out/$1.trace -e trace=%file,write,pwrite64,writev,pwritev"
cd /work/repos/ledgerbook/src
case $1 in
cargo-rebuild) echo '// edit' >> crates/ledgerbook/src/lib.rs; $T cargo build --offline -q ;;
cargo-test-build) echo '// edit' >> crates/ledgerbook/src/lib.rs; $T cargo test --offline -q --no-run ;;
git-commit) echo edit >> README.md; $T sh -c 'git status --porcelain >/dev/null && git add -A && git -c user.email=t@t -c user.name=t commit -qm edit && git log --stat -5 >/dev/null' ;;
python-imports) $T python3 -c 'import asyncio, email.mime.multipart, http.server, json, unittest, xml.etree.ElementTree, decimal, argparse, logging, sqlite3, csv, zipfile, tarfile, urllib.request' ;;
c-compile) cd /work/c; $T gcc -I/work/c/inc1 -I/work/c/inc2 -I/work/c/inc3 -c main.c -o main.o ;;
shell-path) $T sh -c 'for i in $(seq 50); do ls >/dev/null; git --version >/dev/null; done' ;;
*) echo "unknown workload $1" >&2; exit 2 ;;
esac
