+++
id = "4bc4"
title = "belljar: a process VM with no guest kernel"
date = 2026-12-09
needs = []
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "A caller that uses only the library crates runs a program over a tree and reads back what it did"
check = "test crates/belljar-consumer/tests/consumer.rs::a_caller_runs_a_program_over_a_tree_and_reads_back_what_it_did"

[[claims]]
id = "c2"
text = "Each crate depends only on the crates its rule allows"
check = "test crates/belljar-consumer/tests/architecture.rs::every_crate_depends_only_on_its_allowed_crates"

[[claims]]
id = "c3"
text = "The consumer has no dependencies, and nothing depends on the command"
check = "test crates/belljar-consumer/tests/architecture.rs::nothing_depends_on_the_command_and_the_consumer_has_no_dependencies"

[[claims]]
id = "c4"
text = "A run prints the program's output and its status"
check = "test crates/belljar-cli/tests/cli.rs::a_program_runs_and_its_output_and_status_come_back"

[[claims]]
id = "c5"
text = "The JSON output of a run matches the schema the command names"
check = "test crates/belljar-cli/tests/cli.rs::json_output_matches_the_schema_it_names"

[[claims]]
id = "c6"
text = "The schema command prints JSON that describes the run output"
check = "test crates/belljar-cli/tests/cli.rs::schema_is_json_and_describes_the_run_output"

[[claims]]
id = "c7"
text = "A call that no part of belljar answers is refused by its number"
check = "test crates/belljar-hvf/tests/hypervisor.rs::the_platform_passes_the_contract"

[[claims]]
id = "c8"
text = "A write to the sentry's own memory ends the run as a fault"
check = "test crates/belljar-hvf/tests/hypervisor.rs::the_platform_passes_the_contract"

[[claims]]
id = "c9"
text = "A program's writes go to its layer, and the layer file holds them after the run"
check = "test crates/belljar-hvf/tests/layer.rs::a_program_writes_a_tree_and_the_layer_file_holds_it"

[[claims]]
id = "c10"
text = "Random system calls are answered with a result or an error and never panic"
check = "test crates/belljar-linux/tests/properties.rs::random_calls_are_answered_without_a_panic_and_with_valid_results"
+++
# ADR 4bc4: belljar: a process VM with no guest kernel

## Context

A program that is not trusted, such as code written by a model, a benchmark that runs generated code, or an agent's tools, needs a boundary that holds even when the program attacks it. Today that boundary is one of two kinds:

- **A VM with a guest kernel** (a microVM such as libkrun or Firecracker). The boundary is the hardware, but each VM boots a kernel, holds the kernel's memory and its page cache, and reaches the host's files through a file server, one request for each file call. ampoule's VM sandbox measured 100,000 small files read in 7.9 s against 3.2 s on the host, after seven ADRs of tuning (ampoule ADRs 0059 to 0065), and a guest that frees memory gives none of it back on macOS without a patch (ampoule ADRs 0070 and 0071).
- **The system's own sandbox** (App Sandbox, Landlock, AppContainer). Fast, but the boundary is the host kernel's whole system-call surface, and each system has its own rules, so a program behaves differently on each.

A third kind exists on Linux: **a process VM**. The program runs in a hardware-virtualised context with no guest kernel; a small program of the product's own, the **sentry**, runs in the same context at the guest's kernel privilege and answers the program's system calls. gVisor's KVM platform works this way. Nothing does it on macOS.

### The field

Read on 2026-12-09 from each project's documentation and repository, not run here.

| Alternative | Does well | Falls short for this use |
|---|---|---|
| [gVisor](https://gvisor.dev) (Go) | A mature Linux system-call interface in a sentry; a KVM platform; a large system-call test suite | Linux hosts only. Garbage-collected memory, so a world's memory is not what its programs use. Its file model was not designed for an immutable image, a read set or a changeset |
| [gvx](https://github.com/gfire-sigs/gvx) (Go) | gVisor on Hypervisor.framework: shows the approach runs on macOS | The same memory model; it confines itself with Seatbelt, which is deprecated and was ruled out for this family; an experiment, not a component |
| [LiteBox](https://github.com/microsoft/litebox) (MIT, Rust, 0.1) | A library OS in Rust with a platform interface | No macOS platform; experimental, with no published benchmarks; its interface was not designed for zones, a read set or cloning |
| libkrun, Firecracker (microVMs) | A real kernel, so every program runs; a strong boundary | A guest kernel in each world; a file server on every file call; Firecracker needs KVM, libkrun has no save or restore, so no clone of a running world |
| App Sandbox, Landlock, AppContainer | No VM, the host's own speed | The host kernel is the boundary; different rules and different behaviour on each system |

**The gap:** nothing runs a Linux program on macOS in a hardware-isolated process with no guest kernel, with memory that is exactly what the programs use, and with cloning of a running world. The same design runs on KVM and WHP, so one sentry gives one behaviour on all three systems.

**Not verified:** that a sentry at the guest's kernel privilege works on Hypervisor.framework on Apple silicon with its own vector table (spike 1 below); whether Hypervisor.framework limits the number of vCPUs a VM may have; whether it lets a guest use 4 KiB pages on Apple silicon; whether gVisor's system-call tests and the Linux Test Project can run against another sentry as they are. No comparison has been run.

### Why build, not adopt

Building is a choice for what it gives:

1. **Every property is designed in, not added on.** The read set, checkpoints, cloning, a deterministic scheduler and replay are the sentry's own data structures from the first line. In an adopted kernel each would be a patch against a file model built for something else.
2. **Memory is exactly what the programs use.** Rust, no garbage collector, no guest kernel, and the sentry as the allocator of the world's memory, so a freed page goes back to the host at once, with no balloon.
3. **macOS first.** The Hypervisor.framework platform is the first one, not a port.
4. **The smallest surface that does the job.** The sentry implements the system calls that real toolchains and harnesses make, found by tracing them, and refuses the rest with its own error.
5. **One core for every interface.** Linux first; another interface (Darwin) could sit on the same core later.
6. **A component for other products:** a permissive licence, few dependencies, and no kernel shipped.

Correctness is borrowed, not the code: gVisor's system-call tests and the Linux Test Project run against the sentry as conformance tests, with the real Linux kernel as the oracle.

## Decision

**Stage:** incubating, from the day this ADR is approved. Until then the product has not started.

### What it is

- **belljar runs an untrusted Linux program in a process VM:** a hardware-isolated process, no guest kernel, a sentry that answers its system calls, on macOS, Linux and Windows.
- **It decides no access.** Its files are the zones its caller gives it; every other crossing of the world's boundary (network, a host port or socket, a terminal, a program outside the world) goes to a port the caller implements. The default port refuses every crossing.
- **It owns** the platform adapters (Hypervisor.framework, KVM, WHP), the Linux system-call interface, the machine definition, the scheduler and cloning.
- **It depends on carboy** for the format of the zones it maps: a sealed image to read and a layer to write. It depends on no other product.
- **Its host process is confined by the system's own sandbox** (App Sandbox, Landlock, AppContainer). Three layers: the hardware boundary, the sentry, the system's sandbox.
- **It is not** a container runtime, an image format, a policy language or a VM with a real kernel. A program that needs a real kernel (a debugger, kernel modules, eBPF, Docker) is not for belljar.

### How a process runs

- **A system call is a privilege change inside the guest, not a VM exit.** The VM exits only for a boundary call and for the first touch of a host page.
- **Reads and writes stay inside the guest.** The sealed image is mapped from the host's page cache; a path lookup is a lookup in its in-memory index; a write goes to the layer, in memory, spilled to a file in large batches by carboy.
- **The sentry owns the scheduler.** It runs more threads than the VM has vCPUs. With a deterministic scheduler and a recorded log of boundary calls, a run replays exactly; that costs parallelism, so it is a mode, on demand.
- **An idle world costs nothing:** its vCPU threads are parked, there is no kernel to tick, and its memory is ordinary host memory.
- **Clone, not boot.** A running world is cloned by copy-on-write of the sentry's address spaces and a copy of its layer's index. A clone starts from the same warm state.

### The machine definition

A world is a machine belljar defines, not the host's. Everything a program can observe comes from a versioned document named by its digest, `world/1`:

| What a program observes | In the definition |
|---|---|
| System-call interface | Linux, one version of the interface |
| File names | Case-sensitive, bytes as given, one length limit, from carboy's format on every host |
| File metadata | POSIX modes, symlinks, a fixed timestamp resolution, inode numbers from the image's index |
| Directory order | Sorted |
| Page size | One size, if the hypervisor allows it (spike 4) |
| CPU features | In deterministic mode, a baseline for each architecture; otherwise all, recorded |
| Processor count, memory size | Fixed values in deterministic mode |
| Clock, time zone, locale, host name, user, entropy | Fixed, or given by the caller |

belljar reports its **fingerprint**: its version, the definition's digest and the CPU features it presented, so a caller can put them in a receipt.

### Interface

- **The library comes first.** The core's port to the caller: `start` a program with its zones and its boundary port, then `wait`, `signal` and `clone` the world. The platform is a port of the core, so each hypervisor is one adapter.
- **One command:** `belljar run [--image PATH] [--layer PATH] [--json] -- PROGRAM [ARGS...]` runs a program in a world with no boundary crossing allowed, and reports how it ended. It follows the project's command-line rules, including `--json` and `schema`. A person needs it to try a program, and a script to run one, so the product is not a library alone.

### Crates

Named under organisation ADR 0001, each created when its piece starts.

| Crate | Is |
|---|---|
| `belljar` | The core: types, the `Platform` and `Boundary` ports, the machine definition, the errors. Depends on nothing |
| `belljar-linux` | The Linux system-call interface: the sentry's answers, the scheduler, the memory allocator. Depends on the core only |
| `belljar-hvf` | The Hypervisor.framework adapter of `Platform` |
| `belljar-kvm` | The KVM adapter of `Platform` |
| `belljar-whp` | The Windows Hypervisor Platform adapter of `Platform` |
| `belljar-testkit` | A fake platform that fails on demand, a fake boundary, and the contract every `Platform` passes |
| `belljar-cli` | The command, an adapter that holds no logic another caller would need |
| `belljar-consumer` | No code: tests that use only the library crates, as another product would |

### Plan of the implementation

The simplest use case first, each step usable and measured. Each step is an ADR first, with its criteria; every measurement is recorded with ledgerbook, on the developer's Mac. The bar of 25% against the host is the one ampoule ADR 0036 already uses.

| Step | What | Done when |
|---|---|---|
| 1, spike: the sentry runs | A static aarch64 program that makes a null system call, under a sentry of a few hundred lines, on Hypervisor.framework | Recorded: the cost of a system call against the host's, the start time and the RAM against ampoule's microVM. Go if start and RAM beat the microVM; otherwise the product stops here and says why |
| 2, spike: the approach for Linux | gvx against ampoule's microVM: start, RAM, a 100,000-file read, a `cargo build` | Recorded. A measurement of the approach, not a candidate to adopt |
| 3, spike: the machine definition | On Hypervisor.framework: a guest with 4 KiB pages, and masked ID registers, checked from inside | Recorded which rows of the definition the hypervisor allows; the definition drops a row it does not |
| 4, static programs over an image | A static program reads a carboy image and writes a carboy layer | The 100,000-file read within 25% of the host |
| 5, `git` and `cargo build` | The system calls their trace lists: threads, `fork` and `exec`, pipes, signals, `epoll`, `mmap`, `/proc` | A fixed `cargo build` within 25% of the host; the conformance tests for those calls pass |
| 6, a harness on Node | The system calls a Node harness makes, from its trace | A harness runs a turn; a tool call (`fork` and `exec`) is measured |
| 7, clone | Copy-on-write of a running world | Recorded: the time to clone a world with a warm toolchain, and the memory of 1, 10 and 50 clones |
| 8, deterministic mode and replay | A deterministic scheduler and a recorded boundary log | The same run twice gives the same output digest |
| 9, KVM and WHP | The adapters on a real Linux and a real Windows machine | Each adapter passes the platform contract. After the macOS steps, as the project's work order says |

The order of steps 5 and 6 follows the traces of the toolchains and harnesses its users name first. A Darwin interface, for macOS programs, is not planned: it is an open question below.

### The advantage claimed, and how it is judged

- **The claims to test:** a world starts faster and holds less memory than a microVM; file reads within 25% of the host; a clone of a running world in milliseconds, with little memory for each clone; the same behaviour on every host for a Linux program.
- **The comparison** is recorded with ledgerbook, on the same machine and input, against ampoule's microVM, gvx, and the host. A claim that does not hold is dropped, not softened.

### How the repositories work together

Another product depends on belljar through a path dependency while they are developed side by side, and through a git tag once it is stable. belljar depends on carboy the same way.

### Supported systems and tests

- **macOS, Linux and Windows,** macOS first. Linux and Windows are built and linted in a container; the KVM and WHP adapters need a real machine with a hypervisor, so their behaviour is not verified until step 9.
- **No inference engine is involved,** so the runtimes do not apply.
- **Tests:** the core with the fake platform (unit and integration); the platform contract for each adapter; the conformance tests against the real Linux kernel as the oracle, in the local 30-minute group; fuzz tests of the system-call decoder and of every structure the program can write that the sentry reads, as both are untrusted input; fault injection of a vCPU that stops or a page that cannot be mapped; security tests that a program cannot reach a host file outside its zones or cross the boundary without the port.

### Criteria

- **Publish:**
  - It meets organisation 0006-compatibility.md.
  - Its API has not changed while the chrysopoet products were its only users.
  - The repository is checked for secrets and internal paths.
  - The claimed advantages are shown by the comparison above, or are not claimed.
  - The name is checked again on crates.io and on GitHub. On 2026-12-09 it was free on both, and as a Homebrew formula and cask.

## Consequences

**Positive**
- A sandbox can run Linux programs on macOS with no guest kernel, no file server and no balloon.
- Cloning, a read set, checkpoints and replay are designed in.
- One behaviour on every system for Linux programs, from one sentry and one machine definition.

**Negative**
- The Linux system-call surface is large; the sentry is new code that runs untrusted input, to review and fuzz for as long as it exists.
- A program that needs a real kernel does not run in belljar; its user keeps a microVM for it.
- Three platform adapters, two of which cannot be tested on the developer's machine.
- If spike 1 fails its bar, the product stops before it has a use.

## Alternatives considered

- **Adopt gVisor.** Mature, but Linux only, garbage-collected memory, and a file model built for something else. Rejected; its tests are borrowed as conformance tests.
- **Adopt or join LiteBox.** Rust, but no macOS platform and experimental; its interface would need the read set, zones and cloning added. Rejected for now; revisited at each stage change.
- **Use gvx.** It shows the approach, but brings Go, Seatbelt and gVisor's memory model. Rejected; measured in spike 2.
- **Keep only a microVM.** A real kernel runs everything, but each world pays for a guest kernel and a file server. Not adopted as the only way; a microVM stays the way for programs that need a real kernel.
- **A library alone, with no command.** A person and a script run programs in it, so it ships one. Rejected.
