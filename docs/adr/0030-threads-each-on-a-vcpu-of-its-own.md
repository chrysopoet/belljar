---
number: 0030
title: "Threads: each on a vCPU of its own, the sentry behind one lock, and every wait carried out on the host"
type: piece
status: Approved
date: 2026-12-10
amends: [0007, 0027]
needs: [0001, 0007, 0021, 0027, 0029]
---
# ADR 0030: Threads: each on a vCPU of its own, the sentry behind one lock, and every wait carried out on the host

Approved by the owner's standing instruction of 2026-12-10 to approve belljar's ADRs with the recommended options, after it was built and verified. Written alongside its code; it stayed Proposed until it was verified.

## Context

[ADR 0028](0028-what-step-5-and-6-still-need.md) puts threads second, after a larger region ([ADR 0029](0029-program-memory-backed-on-first-touch.md)). `cargo`, `rustc` and Node start threads with `clone` and `CLONE_THREAD`, join and wait on them with the futex, and size their pools by the CPUs `sched_getaffinity` reports. A world ran one thread on one vCPU. The sentry kept its state in a static with no lock, the vectors saved the registers a call may change, `gettid` was the process's ID, and the program was told of one CPU.

Facts checked on 2026-12-10, on an Apple M5 Pro with macOS 27.2:

- A VM has at most 64 vCPUs (`hv_vm_get_max_vcpu_count`, [ADR 0029](0029-program-memory-backed-on-first-touch.md)). A vCPU is made, run and destroyed on one host thread, and `hv_vcpus_exit` stops a vCPU's run from any thread.
- The sentry's own stack reaches 27.8 KiB on the calls of the tests, a write through a layer the deepest (a one-off probe: the stack area, zero at the start, scanned after each world of the hypervisor's tests). A thread's sentry stack cannot be carved out of the sentry's 2 MiB block, which has about 500 KiB free.
- glibc 2.44 passes `CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD | CLONE_SYSVSEM | CLONE_SETTLS | CLONE_PARENT_SETTID | CLONE_CHILD_CLEARTID` and tries `clone3` first; musl adds `CLONE_DETACHED`. Rust's standard library calls `ppoll` on descriptors 0 to 2 at start.

## Decision

1. **Each thread runs on a vCPU of its own, on a host thread of its own.** The first thread runs on the platform's vCPU, on the caller's thread, as before. Each thread the program starts gets a new vCPU, made on a new host thread of the world's `std::thread::scope`, so every thread has ended before the world's output is taken. A world runs up to 64 threads: the vCPUs a VM may have. One more `clone` is `EAGAIN`.
2. **The core decides; the host carries out** (amends [ADR 0007](0007-step-4a-a-static-program-reads-an-image.md)'s table of the calls the host answers, which forwarded every one with `hvc #0`). `belljar-linux` keeps the threads by slot (`thread.rs`): `clone` of a thread, its ID, its end, the futex's checks and timeouts, the sleeps. What blocks or starts a vCPU is a step the sentry carries out with the host, after it has let go of its lock:
   - `Step::Start`: `hvc #5`, with the slot, the stack and the thread pointer. The sentry copies the parent's 31 registers to the slot's frame in its block, and the host starts the new vCPU in the program, where the parent's call returns, with those registers and `x0` zero, its stack and thread pointer, and the parent's `FPCR` and `FPSR`.
   - `Step::Wait`, `Step::Wake`, `Step::Sleep` and `Step::ExitThread`: `hvc #6`, kinds 0 to 3.
3. **A `clone` is a thread when it shares memory, files, handlers and the thread group** (`THREAD_FLAGS`), with any of glibc's and musl's other flags. Any other `clone` is `ENOSYS` until processes ([ADR 0028](0028-what-step-5-and-6-still-need.md), step 3). `clone3` is `ENOSYS`, and the C library falls back to `clone`. An ID word the program does not map is skipped, as on Linux.
4. **Thread IDs.** Slot 0 is the process, ID 1. Each new thread takes the next ID from 2. `gettid` and `set_tid_address` are the thread's (amends [ADR 0027](0027-step-5b-a-dynamically-linked-program-runs.md), whose world had one thread). A thread's `exit` clears its ID word and wakes one waiter on it, which is how a C library joins. The last thread's `exit` ends the world with its status, as `exit_group` does.
5. **The futex:** `FUTEX_WAIT`, `FUTEX_WAKE` and their `BITSET` forms, private or shared alike, as a world is one process. `WAIT` takes a relative timeout on the monotonic clock, `WAIT_BITSET` an absolute one on the clock `FUTEX_CLOCK_REALTIME` names. The sentry checks the word, the alignment, the bitset and the timeout. A word that has already changed is `EAGAIN` without the host. The priority-inheritance and requeue operations are `ENOSYS`: glibc's mutexes and condition variables use none of them.
6. **The host keeps the waits** in `Crew` (`belljar-hvf/src/crew.rs`), which knows no hypervisor and is tested on every system. A wait reads the word through the tables under the crew's lock, so a wake made after the word changed is never missed. A word the program no longer maps is `EFAULT`.
7. **Sleeps.** `nanosleep` and `clock_nanosleep` (relative or `TIMER_ABSTIME`) sleep on the host, and are never cut short, as no signal reaches a world yet. `ppoll` answers at once, as every descriptor of a world is ready (files and devices read and write at once, standard input is a closed pipe, the output streams take writes). Asked about no descriptor, `ppoll` is a sleep. `sched_yield` is 0, as no thread shares a vCPU. `sched_getscheduler`, `sched_getparam` and `sched_setaffinity` answer as a normal-priority thread whose wish for CPUs is kept by nobody.
8. **The program is told the host's CPUs** (amends ADR 0027, which said one) (`hw.activecpu`, at most 64, at `CONTROL + 120`), so it sizes its threads to the machine.
9. **The sentry's state is behind one lock**, taken by each call and each fault once the world runs more than one thread. With one thread no other vCPU runs, and only the caller can start one, so the lock is not taken, and a call costs what it did before threads. The count is stored with release order before the lock is let go.
10. **A thread's sentry stack is a pool block** at `slot * 2 MiB`, below the program's memory, reachable only at EL1 and never executable. It is backed when the slot is first used and kept for the slot's next thread. The first thread keeps the 64 KiB stack in the sentry's block.
11. **The world's end stops every thread.** The first `exit_group` or fault ends the world in `Crew`. Every wait and sleep returns, no thread starts, and the vCPUs still running are stopped with `hv_vcpus_exit`, every millisecond, until each has left. Each vCPU's loop checks for the end before every run, so one that was between runs does not start another.
12. **A program's fault reports its own syndrome:** `ESR_EL1` rather than the `hvc` the sentry made, so `Error::GuestFault` says what the program did. Found while running threads.

### Results

Measured with ledgerbook from belljar's workspace; specs in the organisation's `measurements/belljar/step-5d/`. "Before" is `0e29408`, built in a worktree, run interleaved with "after". The guest counter runs at 24 MHz.

| Measurement | Before | After | Batch |
|---|---|---|---|
| A call the sentry answers, one thread (100,000 `close` of a closed descriptor) | 52,843 ticks (52,149–62,621), 22.0 ns a call | 53,366 ticks (52,606–55,308), 22.2 ns a call: within the noise | `20261210T223506-44e7` |
| The same, with the lock always taken (rejected, decision 9) | 52,804 ticks | 64,315 ticks (63,022–66,890), 26.8 ns a call | `20261210T223317-ed83` |
| 200,000 `getpid`, one thread / a second thread alive and waiting (the lock taken, uncontended) | – | 158,046 ticks (130,400–200,920) / 172,230 (145,264–220,547): 32.9 ns and 35.9 ns a call; the spreads overlap | `20261210T223541-097f` |
| A thread's start and join, 1,000 times | – | 845,329 ticks (771,874–1,069,640): 35 µs each | `20261210T223526-4ddc` |
| A futex round trip between two threads, 10,000 times | – | 2,116,672 ticks (1,440,720–2,234,187): 8.8 µs each | same |
| 8 threads making 20,000 calls each, on the one lock | – | 1,106,274 ticks (1,020,833–1,222,470): 288 ns a call | same |
| The read of ws-100000 (gate 480,000 ticks, debug build) | 434,908 ticks (430,476–451,892) | 443,375 (436,883–456,149): within the noise | `20261210T223611-f29a` |
| A world's start, the clear done / right after another | 240 / 341 µs | 232 / 437 µs: both within the noise | `20261210T223643-8dd2` |

Real programs, run with `belljar run` on 2026-12-10:

- A Rust program built with the standard library for `aarch64-unknown-linux-musl` (static) runs 8 threads with a `Mutex` and a channel, a `Condvar` handshake and 16 scoped threads. It is told of 15 CPUs, and gives the right sum.
- A program linked against glibc 2.44 from potion's userland pack starts 8 `pthread` threads, which wait on a condition variable, allocate in their own arenas and are joined, in its image. It runs with the right count, sum and distinct IDs, three runs out of three.
- glibc's `nproc` prints 15.

### Tests

- `belljar-linux/tests/threads.rs`: `clone` of a thread and its IDs; a refused `clone`; 63 slots and the 64th refused; a failed start frees its slot; a thread's end clears its ID word, and the last ends the world; the futex's checks and both kinds of timeout; the sleeps; the scheduling calls; `ppoll`; the CPUs.
- `belljar-hvf/src/crew.rs` (unit tests, on every system): a wait sleeps until its wake; a changed or unmapped word and a timeout return; a wake reaches only its bitset and count; the end stops every wait, sleep and start, and the first thread waits for the others.
- `belljar-hvf/tests/threads.rs`, with `belljar-testkit`'s `threads` program: 8 threads share memory and have their own IDs; a futex handoff, 200 starts in one slot, then a new world; 63 threads and the 64th refused with `EAGAIN`; any thread ends the world while the first waits, or runs with no call; the last thread's `exit`; a thread's fault, with its own syndrome; a sleep lasts its time.

## Consequences

- `cargo`, `rustc` and Node can start their threads. They still need processes, pipes and signals (ADR 0028, steps 3 and 4).
- A single-threaded world pays nothing for threads: its calls, its walk and its start are within the noise of before.
- **The lock serialises the sentry.** With 8 threads making only calls, a call costs 288 ns instead of 33. A program that reads files from many threads at once, as `cargo` does, will feel it. Calls that touch no shared state (`getpid`, `gettid`, the clocks) could skip the lock, and a vDSO would take the clocks out of the sentry altogether. Both are measured in their own ADR, against the gate's `cargo build`.
- A thread's start costs 35 µs, mostly in making the vCPU and the host thread. A pool of vCPUs kept between threads would cut it, if a caller needs it.
- Each slot used keeps a 2 MiB pool block for its sentry stack until the world ends. Only the pages touched cost host memory, and the clear zeroes the block.
- No signal reaches a thread: `tgkill` is not answered, a sleep is never interrupted, and each thread's signal mask is accepted and kept by nobody (ADR 0028, step 4).
- The SIMD registers are not copied to a new thread. A C library's thread start does not rely on them.
- Protections are still not enforced ([ADR 0027](0027-step-5b-a-dynamically-linked-program-runs.md)), so a thread's guard page does not stop an overflow of its stack.

## Alternatives considered

- **The lock always taken.** Measured above: a call costs 26.8 ns instead of 22.0, which would have spent most of the walk's margin to its gate. Rejected for decision 9, which costs nothing measurable.
- **A lock per part of the state** (descriptors, memory, layer). Rejected for now: the sentry's state is one `Sentry` whose calls touch several parts. The contended cost is measured above. The finer split waits for the measurement that shows it matters (the gate's `cargo build`).
- **The waits in the sentry, spinning.** Rejected: a thread that waits would hold a vCPU at full speed, and a wait of seconds (a condition variable, `join`) would cost a core. The host's wait sleeps.
- **Sentry stacks in the sentry's block.** Rejected: its stack reaches 27.8 KiB, and the block has room for about 500 KiB, too little for 63 threads with margin.
- **Threads as host threads sharing one vCPU, switched by the sentry.** Rejected: it serialises every thread on one core, and needs a scheduler in the sentry, with timer interrupts. One vCPU a thread lets the host's scheduler run them in parallel.
- **`clone3` answered as well.** Not needed: glibc and musl fall back to `clone`. It is added when a program needs it.

## Open questions

None. What is left is in the consequences, and goes to the deferred ADR.
