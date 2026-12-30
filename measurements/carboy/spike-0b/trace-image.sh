#!/bin/sh
# Builds the container image of the misses measurement, once: the Rust image crosscheck uses, with strace, and a
# copy of ledgerbook with the two products it depends on by path, built, its dependencies fetched, in a git
# repository. Run from anywhere; REPOS is the folder that holds the product repositories.
set -eu
IMAGE=carboy-trace:1
docker image inspect "$IMAGE" >/dev/null 2>&1 && exit 0
REPOS=${REPOS:-$(cd "$(dirname "$0")/../../../repos" && pwd)}
CTX=$(mktemp -d /tmp/carboy-trace-ctx.XXXXXX)
trap 'rm -rf "$CTX"' EXIT
for p in ledgerbook workroom sequester; do
    mkdir -p "$CTX/repos/$p"
    rsync -a --exclude target --exclude .git "$REPOS/$p/src/" "$CTX/repos/$p/src/"
done
cat > "$CTX/Dockerfile" <<'DOCKERFILE'
FROM crosscheck-rust:2
RUN apt-get update -qq && apt-get install -y -qq strace >/dev/null && rm -rf /var/lib/apt/lists/*
COPY repos /work/repos
WORKDIR /work/repos/ledgerbook/src
RUN cargo fetch -q && cargo build -q \
 && git init -q && git add -A && git -c user.email=t@t -c user.name=t commit -qm base
RUN mkdir -p /work/c/inc1 /work/c/inc2 /work/c/inc3 && printf '%s\n' \
    '#include <stdio.h>' '#include <stdlib.h>' '#include <string.h>' '#include <math.h>' '#include <errno.h>' \
    '#include <stdint.h>' '#include <stdbool.h>' '#include <time.h>' '#include <unistd.h>' '#include <fcntl.h>' \
    '#include <pthread.h>' '#include <signal.h>' '#include <sys/stat.h>' '#include <sys/types.h>' '#include <assert.h>' \
    'int main(void) { return 0; }' > /work/c/main.c
DOCKERFILE
docker build -q -t "$IMAGE" "$CTX" >/dev/null
