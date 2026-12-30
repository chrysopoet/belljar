# belljar tuning 1

Probes that choose the speed and memory improvements after spike 1 ([belljar ADR x397](../../../docs/adr/2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md)); the choices are [ADR zyq4](../../../docs/adr/2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md). Like spike 1, it is a program of measurements, not a crate of belljar, and it is thrown away when step 4 starts the real crates. It uses spike 1's loader and page tables (a path dependency on [`spike-1`](../spike-1/README.md)), and adds its own sentry and guest.

## The program

| Part | Is |
|---|---|
| `guest/sentry.S` | Spike 1's sentry, with more ways to reach the host: arguments through a mailbox in memory (`hvc #3`), a null `hvc #4`, a ring that a host thread polls (no exit, or `hvc #5` when the thread has parked), and the floor (call 999, answered with `eret` at the vector) |
| `guest/program.c` | The guest: reads its mode and arguments from a control block at `0x403C0000`, writes its results there, and calls the checkpoint (1003) between phases so the host can act |
| `guest/noop.c` | A C `main` that returns: the floor of a process's start and memory |
| `src/hv.rs` | Hypervisor.framework and the Mach calls (`task_info` for `phys_footprint`, `mach_vm_remap`, `madvise`, `mlock`), the run loop, and the ring's poller, which spins or parks after a spin time |
| `src/main.rs` | The probes; `tuning-1 --help` lists them |

Build and sign as spike 1 is signed: `cargo build --release && codesign -s - -f --entitlements entitlements.plist target/release/tuning-1`. The specs' setup does this.

Each run checks its own result: the image's checksum (`sum_ok`), the host seeing what the guest wrote (`host_sees_writes`, `clone_sees_writes`), a clone's source left unchanged (`source_unchanged`), zeroed pages reading as zero (`nonzero_after`), and the ring's answers (`ring_wrong`).

## Test

`cargo test`, in a few seconds (the first run writes a 1000 MiB image file), on the developer's Mac (the local 5-minute group). macOS on Apple silicon only:

| File | Checks |
|---|---|
| `tests/parts.rs` | `phys_footprint` from `task_info` agrees with the kernel's `proc_pid_rusage`; the extra regions are mapped where they should be, read-only where asked, never executable, and the sentry stays out of the program's reach; a `mach_vm_remap` copy written by the host alone is charged for what is written (so the clone probe's small figure comes from the VM, not the probe) |
| `tests/probes.rs` | Every probe runs once under the hypervisor (the binary is copied and signed). The calls make exactly the expected exits, the ring answers every call, no SMCCC-like `hvc` is taken by Hypervisor.framework, and the guest's ticks agree with the host's time. Memory the VM maps is freed only by taking it out, and `replace` gives zeroed pages. A file image is charged nothing, a copy twice and once after the self-remap, and a shared file mapping is refused. Every clone keeps its source. The floor makes no exit; the ring answers every call whether its thread spins or parks; zeroed pages read as zero; the host's touch of guest pages is charged twice until the range is remapped; the files of the 1000 MiB image give the same sum read or mapped, in the guest and on the host |

The footprint tests run one at a time: the footprint is the whole process's.

## The specs

| Spec | Measurement | Cells |
|---|---|---|
| `start-spec.toml` | `belljar-tuning-1-start` | `true`, `c-noop`, `c-noop-entitled`, `c-noop-hvf`, `rust-noop`, `vm`, `exit`: what a world's start and memory are made of |
| `reuse-spec.toml` | `belljar-tuning-1-reuse` | A kept process: the first VM, a new VM for each world, or one VM reset |
| `calls-spec.toml` | `belljar-tuning-1-calls` | `getpid`, an `hvc` with `hv_vcpu_get_reg`, with a mailbox, a null `hvc`, the ring; an SMCCC-like `x0` |
| `touch-spec.toml` | `belljar-tuning-1-touch` | `backing` (anon, prefault, wired, and host: the host process on its own memory, with no VM) by `free` (none, reusable, dontneed, free, replace, unmap-reusable) |
| `read-spec.toml` | `belljar-tuning-1-read` | A 64 MiB image: `file-private`, `anon-copy`, `file-shared` (refused by `hv_vm_map`), and `host` (the host process reads its own private mapping) |
| `clone-spec.toml` | `belljar-tuning-1-clone` | A 64 MiB clone, 16 MiB written: `remap`, `copy`, `file-private` |
| `floor-spec.toml` | `belljar-tuning-1-floor` | An `svc` answered at the vector, against no call and `getpid` in the same run |
| `ring-spec.toml` | `belljar-tuning-1-ring` | The ring with guest work between calls: `spin` (always, or parks after 0, 5, 50, 200 µs) by `gap_us` (0 to 1,000) by `answer` (`wake`, `inline`, `lazy`) |
| `free-spec.toml` | `belljar-tuning-1-free` | Handing freed memory out again: `free` (`none`, `unmap-reusable`, `replace`) by `after` (`zero` with `dc zva`, `write`) |
| `charge-spec.toml` | `belljar-tuning-1-charge` | The host reads, writes or `pread`s into guest pages the guest already wrote, with and without the remap onto itself |
| `files-spec.toml` | `belljar-tuning-1-files` | 1,000 files of 1 MiB read whole: `read` or `map` in the guest, `host-read` or `host-map` |
| `part-spec.toml` | `belljar-tuning-1-part` | The same files, only the first `part` KiB of each (16, 64, 256, 1024), by `mode` |
| `reserve-spec.toml` | `belljar-tuning-1-reserve` | A guest that frees and allocates 64 MiB in a loop, the host giving back what is above `reserve` MiB (0 to 64) |
| `pool-spec.toml` | `belljar-tuning-1-pool` | `processes` (1, 4, 16) started with their VMs, then 200 worlds through them in turn |
| `share-spec.toml` | `belljar-tuning-1-share` | `processes` (1, 4, 8), each a VM, reading one 64 MiB image: `file-private`, or an `anon-copy` each as the control |

These four are ADR 0004's [third sitting](../../../docs/adr/2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md).

How to run a spec is in [the folder's README](../README.md). The image files are made once in `/tmp/belljar-tuning-1`.
