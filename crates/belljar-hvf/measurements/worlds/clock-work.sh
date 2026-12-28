#!/bin/sh
set -eu
expected=ok
binary=${2:-belljar}
case "$binary" in belljar|base|work) ;; *) exit 2 ;; esac
case "$1" in
    go-timers)
        expected=PASS
        set -- "$V/timers" '-test.run=^TestTickerConcurrentStress$'
        ;;
    gofmt)
        set -- "$V/dash" -ec 'export GOMAXPROCS=4; /tools/go/bin/gofmt /tools/go/src/time/*.go >/dev/null; echo ok'
        ;;
    import|asyncio|sqlite|monotonic)
        set -- "$V/dash" -ec 'exec /usr/bin/python3 -B -c "$1" "$2"' sh '
import asyncio, sqlite3, sys

async def deliver(queue):
    for i in range(1000):
        async with asyncio.timeout(30):
            await queue.put(i)

async def consume():
    queue = asyncio.Queue(maxsize=1)
    producer = asyncio.create_task(deliver(queue))
    for i in range(1000):
        async with asyncio.timeout(30):
            assert await queue.get() == i
    await producer

if sys.argv[1] == "monotonic":
    from time import monotonic_ns
    last = monotonic_ns()
    for _ in range(250000):
        now = monotonic_ns()
        assert now >= last
        last = now
elif sys.argv[1] == "asyncio":
    asyncio.run(consume())
elif sys.argv[1] == "sqlite":
    db = sqlite3.connect(":memory:")
    db.execute("create table events(id integer primary key, created text default current_timestamp)")
    for i in range(1000):
        with db:
            db.execute("insert into events(id) values (?)", (i,))
    assert db.execute("select count(created), sum(id) from events").fetchone() == (1000, 499500)
print("ok")
' "$1"
        ;;
    *) exit 2 ;;
esac
result=$("$V/$binary" run --json --image "$V/world.img" --shared "$ROOT_PACK" --shared "$RUST_PACK" -- "$@")
if [ "$binary" != belljar ]; then
    printf '%s\n' "$result" | jq -e --arg expected "$expected" '
        if .status == 0 and .output == ($expected + "\n") and .elapsed_ticks > 0 and .frequency_hz == 24000000
        then {ticks: .elapsed_ticks} else error("invalid clock trial") end'
    exit
fi
printf '%s\n' "$result" | jq -e --arg expected "$expected" '
    if .status != 0 or .output != ($expected + "\n") then error(.output) else .counts end |
    (.svc_clock_gettime + .svc_gettimeofday + .svc_gettid + .svc_getpid + .svc_getppid) as $calls |
    if .svc_entries > 0 and $calls <= .svc_entries then
        . + {candidate_bp: (10000 * $calls / .svc_entries | floor)}
    else error("invalid call totals") end'
