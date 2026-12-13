+++
id = "v64m"
title = "A world's program counters sampled for a profile"
date = 2026-12-12
needs = ["srkc", "8h9x", "dpzs", "pdjd"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "Only a vCPU that is in a run is asked for a sample, and only a stop that was asked for is counted as one"
check = "test crates/belljar-hvf/src/sample.rs::only_a_vcpu_in_a_run_is_asked_and_only_an_asked_stop_is_a_sample"

[[claims]]
id = "c2"
text = "A vCPU that has left its run is never asked for a sample"
check = "test crates/belljar-hvf/src/sample.rs::a_vcpu_out_of_its_run_is_not_asked"

[[claims]]
id = "c3"
text = "A profile counts each program counter with its exception level, and an ended sampler takes no further round"
check = "test crates/belljar-hvf/src/sample.rs::the_profile_counts_each_place_and_ends_when_told"

[[claims]]
id = "c4"
text = "A sampled world's profile counts both program and sentry places, and the sentry's link map names its functions"
check = "test crates/belljar-hvf/tests/samples.rs::the_sampler_sees_the_program_and_the_sentry_in_its_functions"

[[claims]]
id = "c5"
text = "A world run without a sampler gives no profile"
check = "test crates/belljar-hvf/tests/samples.rs::without_a_sampler_there_is_no_profile"
+++
# ADR v64m: A world's program counters sampled for a profile

## Context

[ADR dpzs](../3-interfaces/dpzs-1024-descriptions-in-the-table-apart-from-the-sentry.md) and [ADR pdjd](../3-interfaces/pdjd-511-pipes-in-the-table-apart-from-the-sentry.md) made an open and a close slower in a world, but not on the host. Ten probes measured with ledgerbook did not find the cause, because nothing showed where the sentry spends its time in a world. On 2026-12-12 the owner decided to build a profiler, with the naming of functions in a tool of the organisation.

Facts, read from the code and checked on 2026-12-12:

- Only the host thread that runs a vCPU may read its registers, and only while the vCPU is stopped. `hv_vcpus_exit` may be called from any thread: the run it stops returns with `EXIT_CANCELED`. A world's end and a cancel already stop vCPUs that way ([ADR srkc](../2-design/srkc-threads-each-on-a-vcpu-of-its-own.md), [ADR 8h9x](../3-interfaces/8h9x-a-run-can-be-cancelled-ctrl-c-is-exit-130-and-leaves-no-layer.md)).
- The sentry is linked by `ld.lld` as a flat binary, with no symbols. `ld.lld -Map` writes a map of each function's address and size (demangled) and leaves the binary as it is: the sentry built with the map was byte for byte the one built without it.
- The host does not see the program's or the sentry's code from the outside: a host profiler sees the vCPU's thread waiting in `hv_vcpu_run`.

## Decision

1. **The sentry's build writes its link map.** `build.rs` builds the sentry with `cargo rustc … -- -Clink-arg=-Map=OUT_DIR/sentry.map`, and `belljar_hvf::SENTRY_MAP` holds the map's text. A binary that does not use the constant does not carry it.
2. **A platform may sample its worlds:** `HvfPlatform::with_samples(every)`. A host thread of the world wakes every `every` and stops each vCPU that is in a run then, with `hv_vcpus_exit`. The vCPU's own thread reads its program counter and its exception level, records them, and runs on. A stop the sampler did not ask for (the world's end, a cancel) is not a sample. Off by default; a world without it pays nothing but a test of an `Option`.
3. **The samples are counted by place:** `HvfPlatform::last_profile()` gives the interval, the sampler's rounds and each program counter with its exception level and count (`sample::Profile`). The logic is in `sample.rs`, with no hypervisor, and is tested on every system.
4. **The example `profile` writes a profile as a folder:** `samples.json` and `sentry.map`. The organisation's `pcprofile` tool names the function of each sample from the map and compares two profiles.

### Results

Checked on 2026-12-12 on the Apple M5 Pro, `bench_calls` on `ws-100000`, sampled every 20 µs. The before is `6017c0b` with this ADR's change to `belljar-hvf` applied in a worktree; the after is `main` after ADR pdjd. Three runs each, compared with `pcprofile compare`:

| | Before | After |
|---|---|---|
| Samples of the sentry (of about 7,800 each run) | 1,430, 1,462, 1,524 | 1,618, 1,679, 1,638 |
| `Sentry::lookup`, share of the sentry's samples | 15.4%, 16.2%, 15.0% | 18.3%, 19.4%, 19.8% |
| `wake_waiters`, the same | 0.9%, 1.1%, 1.0% | 3.7%, 2.9%, 3.4% |
| `Sentry::openat`, the same | 4.8%, 3.4%, 4.7% | 6.3%, 4.9%, 6.3% |

- Most of the sentry's added samples are in these three functions. `wake_waiters` runs after every call. Since ADR he3x the `wake_due` it calls scans eight words of bits, where before it tested one `u128`. This is the lead for the next step, which is not taken here.
- About a third of the sentry's samples are at the start of its vectors, `0x40000400`, the entry of a call from the program. A stop asked for while the program runs is often taken there, as the call enters the sentry. The tool counts them under the label `vectors`.

Not measured: what a sample costs the world. Each one is an exit and a return, so a profile's own times are not compared with a run without it.

### Tests

- `sample.rs`, on every system: only a vCPU in a run is asked to stop, only a stop that was asked for is a sample, the profile counts each place, and the sampler ends when told.
- `tests/samples.rs`, on the hypervisor: a world of `bench_calls` sampled every 100 µs has samples of the program and of the sentry, every sample of the sentry lies in its `.text`, and at least half lie in a function of the map with a size; a platform without a sampler gives no profile. Ran six times on 2026-12-12: passed each time.

Not verified: Linux's and Windows' behaviour. The sampler is part of the macOS platform only.

## Consequences

- A world's time can be read by function: in the sentry by name, in the program by address.
- The sentry's build writes a map of about 270 KB next to its binary. The binary is unchanged.
- **Breaking:** none.

## Alternatives considered

- **Count in the sentry,** reading its counter at each function's entry and exit. That changes the code being measured, and names only the functions instrumented. Rejected.
- **Read the vCPU's registers from the sampler's thread.** Hypervisor.framework allows it only on the vCPU's own thread. Not possible.
- **A host profiler (Instruments, `sample`).** It sees the vCPU's thread in `hv_vcpu_run`, not the guest's code. Not possible.
- **Name the functions in belljar.** A map's format and a profile's comparison are the tool's job, and fit any program linked by `ld.lld`. The owner decided on a tool in the organisation. Rejected.
