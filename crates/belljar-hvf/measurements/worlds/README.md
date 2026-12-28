# Worlds

## Clock calls and the dispatch lock

Ledgerbook batch `20261227T231454-c0ff` completed all 25 interleaved
runs on one Apple silicon Mac. Medians of five runs per row follow.
The share counts clock_gettime, gettimeofday, gettid, getpid and getppid
at syscall entry, once per call, including signal returns in the
denominator and excluding interrupts and internal retries. The last
column counts dispatch acquisitions for the two clocks alone.

| Workload | Entries | Five calls | Clock locks |
|---|---:|---:|---:|
| Python imports | 2680 | 33.05% | 0 |
| asyncio queue with 1000 deadlines per side | 12714 | 70.00% | 0 |
| SQLite with 1000 timestamped transactions | 3684 | 51.22% | 0 |
| Go concurrent ticker stress | 5298 | 80.01% | 4211 |
| gofmt on the time package | 2821 | 40.09% | 1047 |

Use the Go cases for lock changes. The stress case exercises timers
deliberately. Formatting is the ordinary workload. Python took no locks
in these cases. Keep imports in the comparison since startup accounts
for 882 clock_gettime calls by itself. Each column has its own median.
Instrumentation adds work and the shares give no elapsed-time saving.

Use private scratch as V and TMPDIR, ROOT_PACK for the userland and
RUST_PACK for the Go image (the reset helper's second mount). Check both
identities against [clock-work.toml](clock-work.toml). From the root
with Go 1.27.4 and jq available run

```sh
cargo test --locked --offline -p belljar-hvf --features counts --test replay
cargo build --locked --offline --release -p belljar-hvf --example reset -p belljar-cli --bin belljar --features counts
target/release/examples/reset prepare
cp target/release/belljar "$V/belljar"
codesign -s - -f --entitlements .cargo/hypervisor.entitlements "$V/belljar"
GOCACHE="$V/gocache" GOARCH=arm64 GOOS=linux CGO_ENABLED=0 go test -tags=timetzdata -trimpath -c -o "$V/timers" time
w=crates/belljar-hvf/measurements/worlds
if sh "$w/clock-work.sh" unknown; then exit 1; fi
sh "$w/clock-work.sh" import
ledgerbook spec check "$w/clock-work.toml"
ledgerbook spec run "$w/clock-work.toml"
ledgerbook summary --measurement belljar-clock-work --batch last --require-completed
```

### Timing protected clock reads

Use the same packs, world and timer test. Build the baseline at
`bcfed92` and the candidate separately with
`cargo build --offline --locked --release -p belljar-cli` without counts.
Copy each binary as above to `$V/base` and `$V/work` respectively and
sign both with the hypervisor entitlements. On a 24 MHz host run

```sh
if sh "$w/clock-work.sh" unknown work; then exit 1; fi
sh "$w/clock-work.sh" monotonic work
sh "$w/clock-work.sh" go-timers base
ledgerbook spec check "$w/clock-time.toml"
ledgerbook spec run "$w/clock-time.toml"
ledgerbook summary --measurement belljar-clock-time --batch last --require-completed
```

Batch `20261228T000440-7319` completed 15 interleaved pairs per program.
Median guest ticks for 250,000 Python monotonic reads including startup
fell from 1,408,947 to 1,383,032. The Go timer test went from 66,097
to 63,057 and gofmt from 254,835 to 250,242. All ranges overlapped.
The timer median moved the other way in pilot `20261228T000411-7c14`.
These runs establish no general Go speedup. Clock writes still need
the lock in multithreaded guests.

## Charges after a block is released

On Apple silicon with macOS 27.2.1, batch `20261227T224908-5609` touched
32 private 2 MiB blocks, released each and rewrote every page or one page
in four. All five runs per group verified the rewritten bytes and page
residency with `mincore`. The two footprint readings came from task VM
information and process resource usage. They agreed, but can share the
same underlying accounting. The byte and residency checks are independent.

| Policy | Before rewrite | After full rewrite | After sparse rewrite |
|---|---:|---:|---:|
| Reusable advice alone | 0.03 MiB | 0.03 MiB | 0.03 MiB |
| Explicit reuse after advice | 64.03 MiB | 64.03 MiB | 64.03 MiB |
| Fresh anonymous replacement | 0 MiB | 64.03 MiB | 16.03 MiB |

These are median deltas from the initial mapping before its first touch.
With advice alone, 64 MiB still counted as reusable after either rewrite.
Explicit reuse charged even the untouched pages before writing. Replacement
charged the pages written. This host control uses ordinary mappings without
a VM. It cannot measure guest peak memory, reclamation under pressure or
the behavior of other kernels.

From the Belljar checkout, export a private scratch directory as `V` and run

```sh
w=crates/belljar-hvf/measurements/worlds
clang -O2 -Wall -Wextra -Werror "$w/page-charge.c" -o "$V/page-charge"
"$V/page-charge" control
ledgerbook spec check "$w/page-charge.toml"
ledgerbook spec run "$w/page-charge.toml"
bash "$w/check-charge.sh" "$BATCH" replace
```

Set `BATCH` to the new ID before the last command. Select `replace` for
fresh mapping, `release` for advice alone or `reuse` for explicit reuse.
Both readings must cover the touched bytes within a 1 MiB allowance for
process noise. This is a lower bound. Overcharging can still pass. The
archived compact build uses replacement. For a different build, check its
actual policy before comparing peaks. The release control here exits 3.

## Replay archived gates

Run the archived checks from the Belljar checkout with Bash, jq and
Ledgerbook. The ten older checks in ADRs x397, zyq4, z6eg, a9w2 and 77cj
use [archive.sh](archive.sh). They read Belljar's local store. Keep the
original group, batch and condition selectors on both the listing and the
summary. All selected rows must carry a true completion flag, including
the older spelling `passed`. The current `--require-completed` alone
accepts rows without a `completed` observation. Empty or truncated lists
fail. Ledgerbook still evaluates the original median bounds.

## Fork capacity during local decoding

Use Apple silicon with normal memory pressure and budget ten minutes,
10 GiB of resident memory and a private scratch directory exported as
`V`. Use Python 3, the release clone example and the leased versions
in [fork-frontier.toml](fork-frontier.toml). The experiment needs no
server. Use a fresh directory for each snapshot and keep it immutable
while the readers run. From the repository root in a shell with the
Ledgerbook store selected, run

```sh
set -eu
export TMPDIR="$V"
d=crates/belljar-hvf/measurements/worlds
cargo build -q --release --offline --locked -p belljar-hvf --example clone
bin=target/release/examples/clone
codesign -s - -f --entitlements .cargo/hypervisor.entitlements "$bin"
CHECKED=$("$bin" seed --image "$V/base.img" --snapshot "$V/parent")
export CHECKED
ledgerbook spec run "$d/fork-control.toml"
```

Check all eight [model-free controls](fork-control.toml) for 80 correct
replies each. Override the driver's checksum with zero in a disposable
test process and require it to reject the first reply. Run the
[pilot](fork-pilot.toml) with the leases below. Check that the four
workers finish during the 64-token decode with normal pressure. Only
then repeat the command with `fork-frontier.toml`.

```sh
cr8st --workspace cr8ops asset run llama-b13580 -- sh -ec '
    export RT="$CR8ST_ASSET"
    exec cr8st --workspace cr8ops asset run ornith-1-0-9b-q6_k -- "$@"
' bench ledgerbook spec run "$d/fork-pilot.toml"
```

Each process warms one platform from the same 64 MiB snapshot.
[The driver](frontier.py) waits for an eight-token decode, then issues
20 waves of four requests. Each request dirties 1 or 8 MiB and checks
one word on every 4 KiB page. The serial worker handles all four in
order. Two workers take two rounds and four workers take one. Prepared
uses four workers with prepared clone mappings. The first response is
the lower median of 20 first verified replies. The 95th percentile is
the 76th of all 80 replies, timed from the start of their wave including
queueing. Charge sums the processes sampled at first guest output in
each round and takes the maximum. These samples need not be simultaneous.
They exclude the model, coordinator and snapshot file.

For each write size report the largest tested width meeting all limits
in five interleaved runs. Require every run to complete, all replies
correct, pressure level 1 at the checks, per-run p95 at most 20 ms,
worker charge at most 512 MiB and median 64-token decode time within
5% of the model alone or faster. Missing or timed-out replies fail the
run. Include incomplete trials in the decision. A short overlapping
burst cannot establish sustained throughput or a safe production limit.

Grade a single batch with [frontier.jq](frontier.jq). A missing or
incomplete cell invalidates the comparison. Inspect each group's
`passed` value to distinguish rejected widths from a failed comparison.

```sh
ledgerbook summary --measurement belljar-fork-frontier --batch "$BATCH" --json |
    jq -f "$d/frontier.jq"
```

## Reader, exit and memory controls

Use one idle Apple silicon Mac, one VM at a time and 4 GiB available.
Budget twelve minutes for the five specs. Export `V` as a fresh scratch
directory. From the Belljar root, prepare the same image and guests for
both builds. The checksum covers 128 files, each 65536 copies of byte 120.

```sh
export TMPDIR="$V"
mkdir "$V/files"
for i in $(seq 1 128); do
    dd if=/dev/zero bs=65536 count=1 2>/dev/null | tr '\000' x > "$V/files/f$i"
done
../../carboy/src/target/release/examples/measure pack "$V/files" "$V/ws.img"
cargo run -q --offline -p belljar-testkit --example programs -- "$V/programs"
cargo build --locked --offline --release -p belljar-cli -p belljar-hvf --bin belljar --example start --example ring
for f in target/release/belljar target/release/examples/start target/release/examples/ring; do
    codesign -s - -f --entitlements .cargo/hypervisor.entitlements "$f"
    cp "$f" "$V/$(basename "$f")"
done
cargo build --locked --offline --release -p belljar-cli --features counts --bin belljar
codesign -s - -f --entitlements .cargo/hypervisor.entitlements target/release/belljar
cp target/release/belljar "$V/counts"
d=crates/belljar-hvf/measurements/worlds
sh "$d/gate.sh" readers belljar read serial
if sh "$d/gate.sh" readers belljar read bad; then exit 1; fi
```

Run each spec with `ledgerbook spec run`. Keep the plain and counted
builds separate. Both reader schedules fork once and each process scans
twice. The serial parent waits before scanning. The parallel parent waits
after scanning. Each child reports first and the grader checks both lines.

- [Readers](gate-readers.toml) compares guest elapsed ticks across the
  whole job. First and warm ticks describe the parent only.
- [Contention](gate-contention.toml) records cumulative wait and hold
  ticks across workers. They overlap. Image mappings count mappings of
  file data. Page remap ticks count translation changes on page copies.
- [Exits](gate-exits.toml) checks every output byte for 100000 eight-byte
  writes with direct exits, the ring and the ring without output remaps.
- [Zero fill](gate-zero.toml) touches one byte per page, remaps and
  checks the same bytes for zero. [Reuse](gate-reuse.toml) repeats that
  job on one platform or runs a minimal exit guest at size zero. Compare
  the first run with the median of the next ten. A repeated run can wait
  for the previous clear.

## Debug walk and call cost

Export `V` as a fresh scratch directory. Use the 100000 case of the project
script `measurements/ampoule/adr-0056/make-trees.sh` under that directory,
including the empty `.made` file. Pack it once with Carboy's `measure pack
"$V/ws-100000" "$V/ws.img"`. Keep that image and the same guest programs
for both revisions. From the Belljar root run

```sh
cargo run -q --offline -p belljar-testkit --example programs -- "$V/programs"
```

In the baseline checkout (7a3942bb, label `head`) and the checkout under
test (label `final`), set `label` and run

```sh
cargo build --locked --offline -p belljar-cli -p belljar-hvf --bin belljar --example profile
for f in target/debug/belljar target/debug/examples/profile; do
    codesign -s - -f --entitlements .cargo/hypervisor.entitlements "$f"
    cp "$f" "$V/$label-$(basename "$f")"
done
```

On a quiet machine run [walk-tree.toml](walk-tree.toml) and
[walk-calls.toml](walk-calls.toml) with `ledgerbook spec run`. The tree
check requires all 6400000 bytes and their checksum. Its counter includes
guest startup and printing. The null call is 100000 closes of an invalid
descriptor. Compare the medians of `walk` and `null_call` separately.
[walk-profile.toml](walk-profile.toml) samples ten baseline walks in one
process. Read the result with `pcprofile report "$V/head-profile-dir"`.
Keep profiling separate from the timed trials.

## Lock callers and file pages

Use the cold build setup below with `prepare-build`. Build the CLI and
the `profile` example in release mode with `--features counts`, then sign
both binaries. Run [lock-counts.toml](lock-counts.toml) and
[lock-callers.toml](lock-callers.toml) with `ledgerbook spec run`.
For each callers directory in `$V`, use `pcprofile report DIR` and
`pcprofile report DIR --addresses sentry_svc`. The sampler filters to the
acquire leaf and records the branch four bytes before the return address.
Samples include successful acquisitions. Counter reads add overhead.

For [lock-split.toml](lock-split.toml), copy the signed CLI as `$V/work-belljar`.
Build the same instrumented source with the synchronous default of
`Memory::defer_child_tid` in place of the guest override for `$V/head-belljar`.
Compare lock waits, hold ticks and wall time separately. The `locked_copy_*`
counts cover synchronous block copies, including single-threaded calls that
need no lock. A retry or a write outside initial dispatch counts as other.

## Clearing small dirty sets

Use the same pack variables and scratch directory as the reset comparison.
Build `belljar-cli` and the `start` example in release mode at `62ad9cd` and
with ADR bc8e. Sign each binary with the hypervisor entitlement. Place them
in `$V` as `head-belljar`, `head-start`, `work-belljar` and `work-start`.

Pack 1,000 folders named `d0000` to `d0999`, each with `f000.txt` to
`f099.txt` containing 64 lowercase x bytes, and an empty root `.made` file
into `$V/ws.img`. Pack the vendored Carboy tree below into `$V/host.img`
with Carboy's `measure pack`. Check the digests against [start-split.toml](start-split.toml)
and [clear.toml](clear.toml). Use the same signed reset example with
`prepare-build` in place of `prepare`. Check that both policies pass
`clear-build.sh` with status zero. Run both specs with `ledgerbook spec run`.
The shared read-only project and packs keep the fixtures small. Each cold
build gets a new writable layer. Compare wall time for builds and the median
of 101 starts for startup. Allow 4 GiB resident and five minutes.

## Compilation across resets

On Apple silicon, export `V` as a fresh scratch directory and set
`ROOT_PACK` and `RUST_PACK` to the verified read-only pack images with
the identities in [reset.toml](reset.toml). Allow 3 GiB resident, 3 minutes
and space for sparse layers. From the repository root run

```sh
cargo build --offline --locked --release -p belljar-hvf --example reset
codesign -s - -f --entitlements .cargo/hypervisor.entitlements target/release/examples/reset
target/release/examples/reset prepare
target/release/examples/reset control
target/release/examples/reset stale
```

The control must pass. The stale case must fail at byte one of the source
comparison. Then run `ledgerbook spec run crates/belljar-hvf/measurements/worlds/reset.toml`.
Release scratch after every reader exits.

Each process keeps one platform with normal block return. Each seed builds
Rust metadata, grades an invalid source, cancels after a guest write and
verifies the saved source and metadata in a resumed layer. The prototype
clears and refills one input buffer between runs. It cannot lend memory to
outputs or layers. The allocation counts and cumulative reserved bytes cover
only input storage. Elapsed time spans eight runs through buffer release.
Peak RSS covers the process lifetime. Retained RSS includes the kept platform
after layer cleanup. The last asynchronous pool clear may still be running.
Neither reading isolates the guest heap or establishes steady-state pressure.

## Waiting process

### Faults over the first vCPU run

Use the prepared worker with one 64 MiB snapshot and four input bytes
after 20 ms idle. Modes 3, 4 and 5 write 0, 1 and 64 MiB respectively,
one word per 4 KiB, before the first output. The guest then reads
the whole pattern. The worker checks the resulting checksum and input
length after timing the run. The example test rejects replies from
either other mode, including a stale snapshot with no writes.

Run on Apple silicon from the checkout root with TMPDIR set to private
scratch. Allow three minutes and 1 GiB for one worker at a time.

```sh
cargo test --locked --offline -p belljar-hvf --example clone
spec=crates/belljar-hvf/measurements/worlds/pool-faults.toml
ledgerbook spec check "$spec"
ledgerbook spec run "$spec"
ledgerbook summary --measurement belljar-pool-faults --batch last --require-completed
```

The worker samples its own getrusage minor and major fault counters
just before the entry timestamp and just after the first exit timestamp.
The interval can include other threads in the process. It cannot
locate a particular guest instruction or count translations handled
privately by the hypervisor. The first exit can precede the first
output. Keep these measurements separate from the one-byte trials.

On one Apple silicon Mac, batch `20261227T233410-7c34` found 25 minor
faults before the first exit in all 45 trials. Batch `20261227T233445-9f8f`
also sampled immediately after the first output timestamp. All 45
checksums passed. There were no major faults. Each mode had 15 runs.

| Written MiB | Minor faults to exit | Additional minor faults to output | Median run to exit µs | Median request to output µs |
|---:|---:|---:|---:|---:|
| 0 | 25 | 2 | 48.458 | 66.875 |
| 1 | 25 | 66 | 49.333 | 191.084 |
| 64 | 25 | 4098 | 49.333 | 7481.917 |

The additional faults equal two plus one per 16 KiB host page written.
Moving the writes out of a request could reduce time to output. It
would leave the first exit to explain. In the separate one-byte batch
`20261227T233510-8a8c` all 45 passed. The prepared worker's median
request to output was 79.959 µs with 1.954 MiB idle. It still missed
10 µs. The variation across dates prevents attributing a speedup to
the probe.

### One-byte trials

Run `ledgerbook spec run crates/belljar-hvf/measurements/worlds/pool.toml` from
the repository root. Each trial starts a fresh process with a platform and
a checked snapshot of a 64 MiB world. After the worker announces readiness
the parent waits 20 ms, samples its footprint and sends one byte by pipe.
With preparation the child maps the snapshot and restores the reader before
waiting. Without preparation it runs an ordinary clone after reading the byte.
Mode 2 first runs an independent exit-only guest on the same platform. The
child checks its status and reports its cost as `prime_us`. Its asynchronous
clear can overlap the subsequent validation and region acquisition.

The child times `first_us` from receiving the byte to the first guest output
copied by the host. `total_us` ends at return. The parent's `round_trip_us`
includes the pipe and the worker's report. `vm_us` covers platform creation.
`validation_us` includes region acquisition, and the prepared case includes
world setup. `restore_us` excludes the request wait. `setup_us` covers the
time between the restored input and entering the reader loop. `run_us`
ends at the first return from the hypervisor. `output_us` covers subsequent
execution and output copying until the first guest write. Every run checks output
and status. The older `fork-memory.toml` times the complete first run.

Measure virtual machine setup and execution. Follow the platform, signing and input requirements in each spec. Compare only runs with matching guest inputs and successful exits.

From the package root, check the Rust targets with `cargo check --offline --example base_images --example clear_release --example clone --example deterministic --example footprint --example host_read --example host_spawn --example layer_cost --example memory --example priority --example profile --example remap --example ring --example second_world --example shared_images --example start --example start_parts --example thread_starts --example world_peak --example world_read --example zero_cost`.

From the repository root validate each spec, starting with `ledgerbook spec check crates/belljar-hvf/measurements/worlds/base-start.toml`. Review inputs and limits before running. Keep run data in Ledgerbook.

## Carboy cold builds

For the repeated-miss check use the root from Carboy’s
`crates/carboy-fs/measurements/layers/misses.toml`, prepared as below
with host Cargo 1.100.0. Export `V` and build and sign the release CLI.
Run `ledgerbook spec run crates/belljar-hvf/measurements/worlds/rebuild.toml`
from the Belljar repository root. Allow five fresh guests, 60 seconds each.
The script requires jq and rejects an incomplete result, a guest error
or a workload that no longer crosses the old capacity. The reported count
includes every repeat. The earlier Carboy comparison counted occupied slots.

With the same image, signed release binary and environment, run
`sh crates/belljar-hvf/measurements/worlds/incremental.sh`. This enables
incremental compilation, builds the test workspace, edits one test in
the private layer and checks that Cargo discovers and runs it. Before the
descriptor fix Rust 1.100.1 reported ENOENT on dep-graph.part.bin while
dep-graph.bin already existed. A smaller regression writes through an open
descriptor after rename and after the original name is reused. The earlier
silent failure on edit alone was not independently reproduced.

Use an empty case-sensitive scratch volume `V` with at least 8 GiB available.
The `origins.toml` and `build-matched.toml` specifications use the same
source and packs. Run them separately from the repository root.

1. Export Carboy revision `182da393b4982ac13b14f204e6fc1f28c12e04f2`
   (`Cargo.toml`, `Cargo.lock` and `crates`) to `$V/host`. Use
   `cargo vendor --locked --offline vendor` there and put its source
   replacement in `.cargo/config.toml`.
2. Verify and extract the arm64 Potion packs. Use the Ampoule userland
   2026.12.22 disk (tree `c09669a4e0e6af223ee626c54379cd312101737f298469b46b6945f0b578961f`)
   at `$V/root`. Copy the Rust 1.100.1 pack's `cargo` and `rustup` folders
   beneath `$V/root/usr/local`. Include empty `tmp` and `root` folders.
   Copy the vendored host project to `$V/root/work/carboy`. Pack `$V/root`
   with Carboy's `measure pack` and check its tree digest against the spec.
3. Build the release `belljar-cli` twice, once normally for `$V/base`
   and once with `--features counts` for `$V/counts`. Sign both with
   `.cargo/hypervisor.entitlements`. Select the host Rust 1.100.1 bin
   directory on PATH. Export `V` before invoking Ledgerbook.
4. Run `ledgerbook spec run crates/belljar-hvf/measurements/worlds/origins.toml`
   and `ledgerbook spec run crates/belljar-hvf/measurements/worlds/build-matched.toml`.
   Compare `wall_time` and `tree_peak_footprint` only for uninstrumented builds.
   The earlier `build-settings.toml` screen used host Rust 1.100.0.

The settings script checks all seven release libraries exist and are nonempty.
This does not prove behavioral equivalence between Linux and macOS binaries.
Each build starts with an empty target directory. Wall time includes cleanup.
The first live block peak excludes free warm blocks. A span can contain several
adjacent mappings, and a 2 MiB block can contain untouched pages.

## Small build comparison

Follow steps 1–3 above with the root digest in `compact.toml`. Copy the
signed uninstrumented binary to `$V/profile`. Run
`ledgerbook spec run crates/belljar-hvf/measurements/worlds/compact.toml`.
Allow 45 seconds per run, 128 builds including warmups, with no competing builds.
First check that `sh crates/belljar-hvf/measurements/worlds/compact.sh host bad`
fails and that the host and compact consumer controls both pass.

Compare host-build and compact-build for elapsed time and peak footprint of
the whole process tree. Single-process RSS excludes host compiler children.
The host uses macOS defaults. The Linux guest uses the allocator settings in
`compact.sh` and a new compact layer. Both use the same Cargo defaults.
The consumer groups compile a test against the freshly built libraries and
exercise packing, reading and tracking a read. They check observable behavior
on the two native targets. They cannot establish binary identity or cover
every API.

On Apple silicon at `620db95`, batch `20261227T035123-9ca2` completed all
124 runs. Median elapsed time went from 1901.744 to 1808.153 ms. Median
process tree peak went from 397.694 to 378.972 MiB. Both comparisons passed
Ledgerbook's rank test. Guest and host ranges overlap. The largest guest
peak reached 410.113 MiB against 407.084 on the host. Single-process peak
RSS went from 255.609 to 598.328 MiB. The guest hosts a whole VM in one
process while Cargo runs compiler children on the host.

This result covers one machine, source revision and pair of native targets.
The 2 MiB alignment threshold in `20261227T034643-25ac` saved time but its
memory difference was within noise. The 1 MiB threshold leaves smaller
allocations packed together. Alignment gaps and reduced layer limits can
exhaust space earlier. The allocator settings apply to this benchmark only.
