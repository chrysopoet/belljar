#!/bin/sh
# belljar ADR x397, the Go criterion, in a belljar world whose root is potion step 7's image of the
# userland and Go packs alone, with a layer and no network: go builds a program with goroutines
# and crypto/sha256 (Go's programs are linked at 0x10000), and the program runs, with go's own parallelism, which
# follows the CPUs a world is told of (at most 4); GOTOOLCHAIN=local, as a world without network needs. Exits 0 only when
# the answers are the expected ones.
set -eu
B=target/release/belljar
L=$(mktemp -d /tmp/belljar-go-1.XXXXXX)
out=$("$B" run --image /tmp/potion-step-7/root.img --layer "$L/world.layer" -- \
  /tmp/potion-cs-mnt/root-7/usr/bin/dash -c '
export HOME=/root PATH=/usr/local/go/bin:/usr/bin:/bin GOTOOLCHAIN=local GOCACHE=/tmp/gocache GOPATH=/tmp/gopath CGO_ENABLED=0
cd /work
go version | cut -d" " -f1-3
go build -o /tmp/hello hello.go
/tmp/hello' 2>/dev/null) || true
rm -f "$L/world.layer" && rmdir "$L"
want="go version go1.27.4
go1.27.4 140 $(printf potion | shasum -a 256 | cut -c1-8)"
[ "$out" = "$want" ] || { printf 'got:\n%s\nwant:\n%s\n' "$out" "$want" >&2; exit 1; }
