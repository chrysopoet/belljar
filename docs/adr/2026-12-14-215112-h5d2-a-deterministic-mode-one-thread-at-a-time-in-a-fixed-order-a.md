+++
id = "chrysopoet/belljar/h5d2"
area = "design"
needs = ["chrysopoet/belljar/4bc4", "chrysopoet/belljar/srkc"]

[[claim]]
id = "c1"
text = "Threads that take turns run in the order they were made ready, and sleeps end in the order of their limits on the turns' own clock, not the wall's"
check = "test crates/belljar-hvf/src/crew.rs::turns_run_threads_in_the_order_they_were_made_ready_and_sleeps_on_their_own_clock"

[[claim]]
id = "c2"
text = "A woken thread runs after the thread that woke it gives up its turn, before a wait whose limit has not been reached"
check = "test crates/belljar-hvf/src/crew.rs::a_woken_thread_runs_after_the_one_that_woke_it_gives_up_its_turn"

[[claim]]
id = "c3"
text = "The same deterministic world gives the same output five times, with threads that race on a counter losing no add; another seed gives other random bytes; the same program in a world that is not deterministic gives other random bytes each run"
check = "test crates/belljar-hvf/tests/deterministic.rs::the_same_deterministic_world_gives_the_same_output_and_another_seed_other_random_bytes"

[[claim]]
id = "c4"
text = "A deterministic world is told of one CPU and 4 GiB, its wall clock starts at 2000-01-01, and its monotonic clock counts the sleeps it made and little else"
check = "test crates/belljar-hvf/tests/deterministic.rs::a_deterministic_world_is_told_of_fixed_values_and_its_clocks_count_its_own_time"

[[claim]]
id = "c5"
text = "A deterministic clone preserves clock, generator, ordered sleepers and counter traps. The next ordinary world reads the counter again."
check = "test crates/belljar-hvf/tests/deterministic.rs::deterministic_clones_preserve_clock_entropy_turns_and_counter_traps"

[[claim]]
id = "c8"
text = "Replay supplies a recorded socket response without calling the live port and refuses a changed or incomplete request sequence."
check = "test crates/belljar-hvf/tests/boundary.rs::replay_checks_the_request_and_never_opens_a_live_connection"

[[claim]]
id = "c9"
text = "A spinning guest lets its sibling run after a repeatable number of iterations that increases with the instruction quantum."
check = "test crates/belljar-hvf/tests/deterministic.rs::fixed_instruction_turns_repeat_and_release_a_sibling_without_calls"

[[claim]]
id = "c6"
text = "The platform passes the contract, a deterministic world that gives the same output twice included"
check = "test crates/belljar-hvf/tests/hypervisor.rs::the_platform_passes_the_contract"

[[claim]]
id = "c7"
text = "Done: the same run twice gives the same output digest. Python 3.13 with threads, random numbers, a string hash, os.urandom, a uuid4 and the clocks gives one output digest in every deterministic run"
check = "command ledgerbook --db \"$HOME/.chrysopoet/workspaces/chrysopoet/ledgerbook/ledgerbook.db\" summary --measurement belljar-deterministic --group deterministic --observation output_sha256 --require-completed --require-one-value output_sha256"
+++
# A deterministic mode: one thread at a time in a fixed order, a clock of the run's own, seeded entropy and fixed machine values

## Context

The product's ADR names a deterministic scheduler and replay as properties of the sentry's own ([ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md)). A caller that reruns a world to compare, to find a fault or to check a result needs the same output from the same world. Today the output of a world varies from run to run for four reasons:

- its threads run in parallel, each on a vCPU of its own, so their order is the machine's ([ADR srkc](2026-12-10-224225-srkc-threads-locks-and-signals.md));
- its clocks read the machine's counter and the host's wall clock;
- its random bytes, `AT_RANDOM`'s among them, are the host's;
- it is told of the machine's CPUs, memory and processor features.

Every wait and sleep of a thread already happens on the host, in the crew of the world's threads, never inside the guest. A program may also read the counter register itself, without a call.

## Current State

1. **`World::deterministic(seed)` makes a world deterministic.** It is a mode, on demand, because it costs the threads' parallelism.
2. **Its threads take turns.** One thread runs at a time. By default it hands over when it waits, sleeps or ends. With `HvfPlatform::with_instruction_quantum`, it also hands over after a fixed count of EL0 software steps while another thread is ready. The sentry reports each step to the host outside its lock. A handoff resets the count and does not advance virtual time. The next is the oldest thread made ready: started, woken or signalled by the thread that ran. When none is ready, the wait or sleep whose time limit is nearest ends, on a clock of the turns' own, as if its time ran out. Nothing that depends on real time decides the order. A stopped thread runs without the turn, only to where it leaves.
3. **Its clocks count the run's own time.** The wall clock starts at 2000-01-01T00:00:00Z. The counter the clocks read starts at 0, moves one microsecond for each call, and moves by the time each sleep asked for and by the limit of each wait that ran out. A sleep takes no real time.
4. **Its random bytes come from the seed:** `getrandom`, `/dev/urandom` and `AT_RANDOM`, by SplitMix64 on the host. They are not secret.
5. **It is told of fixed values:** one CPU, 4 GiB of memory, and floating point and Advanced SIMD as its processor's features, whatever the machine has.
6. **A read of the counter register by the program traps,** and the run ends with `GuestFault`. A value that changes from run to run is refused, not given.
7. **A deterministic world has no ring.** A snapshot keeps its generator position, turn clock, blocked queue and guest clock. The reader resumes first. A clone inherits the mode and refuses a new seed.
8. **Replay a boundary log without a live port.** For a fresh, read-only, single-threaded program the caller can record socket calls through an explicit live port. Replay checks the program, image, ordered requests, sent bytes and complete consumption. It supplies recorded responses without connecting. Other inputs, clocks and entropy can still affect output.

## Consequences

- The same deterministic world gives the same output every time: Python 3.13 with four threads that sleep and draw random numbers, a string hash, `os.urandom`, a `uuid4` and the clocks gives one output digest over repeated runs, and a different digest in each run that is not deterministic. Measured as `belljar-deterministic`.
- A spinner can starve a sibling under the default policy. Instruction turns cost a host exit per step during contention. Exceptions can break exclusive load and store sequences, so keep a cancellation limit. Reapply the same platform policy when replaying a snapshot.
- A program that reads the counter register itself fails in this mode. The usual C libraries and Python read the clocks with calls, as belljar has no vDSO.
- A world that sleeps runs faster than in real time, since a sleep takes none.
- A private boundary log can contain sensitive bytes. Keep it with the original workload. Recording can cause real effects and a failed recording must never be retried automatically. Replay refuses unsupported calls or a mismatch without asking the live port.

## Alternatives considered

- **Let threads run in parallel, and record the order of their calls to replay it.** The order of memory accesses between calls is not recorded, so a program with a data race would replay differently. Rejected for one thread at a time.
- **Switch threads at every call, round robin.** Deterministic too, but each call would wake another host thread, and a program would see an order no machine gives. Rejected for switching where a thread waits, as a single CPU would.
- **Switch on a hardware instruction counter.** Hypervisor.framework gives no exit on a count of guest instructions. Software stepping costs more but gives a repeatable boundary.
- **Keep real sleeps.** Deterministic as well, but slower, and a time limit racing a wake would decide the order by the machine's timing. Rejected.
- **Give the program the counter it reads, by emulating the trapped read.** Possible later, if a program needs it; refusing it is the smaller step and fails loudly.

## Claims

Each claim's check is in the record of this ADR.
