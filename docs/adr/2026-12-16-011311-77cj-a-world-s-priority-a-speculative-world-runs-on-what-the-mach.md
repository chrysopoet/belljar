+++
id = "chrysopoet/belljar/77cj"
area = "design"
needs = ["chrysopoet/belljar/pn7j"]

[[claim]]
id = "c1"
text = "A world never runs above the thread that runs it: Normal keeps the caller's class, Utility takes the lower of utility and the caller's, Background takes background"
check = "test crates/belljar-hvf/src/qos.rs::a_world_never_runs_above_the_thread_that_runs_it"

[[claim]]
id = "c2"
text = "The thread that runs a world holds the world's class for the run, a thread it starts takes that class, and it gets its own class back after"
check = "test crates/belljar-hvf/src/qos.rs::the_callers_thread_takes_the_worlds_class_for_the_run_and_its_own_after"

[[claim]]
id = "c3"
text = "A world's vCPU threads and the thread that runs it run at the world's priority while it runs, a kept vCPU thread takes the next world's, and the caller's thread is back at its own after"
check = "test crates/belljar-hvf/tests/priority.rs::a_worlds_threads_run_at_its_priority_and_a_kept_thread_takes_the_next_worlds"

[[claim]]
id = "c4"
text = "Another product runs a clone at Background, and it gives the same answer as a clone at Normal"
check = "test crates/belljar-consumer/tests/consumer.rs::a_caller_keeps_a_running_world_and_starts_clones_of_it"

[[claim]]
id = "c5"
text = "With eight Background worlds spinning on two threads each, a real world at Normal takes at most 1.10 times its time alone, at the median"
check = "command bash crates/belljar-hvf/measurements/worlds/archive.sh --measurement belljar-priority-gate --batch 20261216T012534-417f --group background-8 --observation slowdown --require-median-at-most slowdown=1.10"

[[claim]]
id = "c6"
text = "Utility worlds also keep the real world within 1.10 times its time alone, at the median"
check = "command bash crates/belljar-hvf/measurements/worlds/archive.sh --measurement belljar-priority-gate --batch 20261216T012534-417f --group utility-8 --observation slowdown --require-median-at-most slowdown=1.10"

[[claim]]
id = "c7"
text = "Background worlds slow the real world less than the same worlds at Normal do"
check = "command ledgerbook compare --measurement belljar-priority-gate --batch 20261216T012534-417f --observation slowdown --a normal-8 --b background-8 --require-better background-8"
+++
# A world's priority: a speculative world runs on what the machine has spare

## Context

- A swarm of forks runs many clones of one world at once, most of them speculative: no one waits for them, and their answer may be thrown away ([ADR pn7j](2026-12-14-213252-pn7j-clones-of-a-running-world-a-world-kept-at-its-read-of-standa.md)). A speculative world that runs flat out must not slow the real work its caller waits for.
- A world's threads are host threads: the thread that calls `Platform::run`, the vCPU threads it starts, the ring thread and the threads that clear given-back memory. Each runs at the class the host gives it. On macOS a new thread starts at the default class, whatever class the thread that started it had.
- macOS ranks threads by quality-of-service class, per thread. At the background class a thread runs on the efficiency cores alone on Apple silicon, and its disk and network work are throttled. A process has no share of the CPU to cap, so there is no hard cap per world.
- The bound was set before the work: with eight speculative worlds that spin without end, a real world's time stays within ×1.10 of its time alone.

## Current State

- **A world has a priority, `World::priority`,** one of `Priority::Normal` (the default), `Priority::Utility` and `Priority::Background`. A clone takes it as a fresh world does: `World::clone_of(path).priority(Priority::Background)`.
- **A world never runs above the thread that runs it.** `Normal` keeps the caller's class; `Utility` takes the utility class, or the caller's when it is lower; `Background` takes the background class.
- **Every thread of the world takes its class.** The thread that runs the world holds it for the run and gets its own back after. The vCPU threads, the ring thread and the threads that clear memory take the class of the thread that starts them, and a kept vCPU thread takes the class of the next world it runs.
- **On macOS the class is the thread's quality-of-service class,** set in one module of the platform (`qos.rs`). A platform on another system maps the three priorities to what that system offers, or says it cannot.
- **The caps stay as they are:** `World::memory` caps a fresh world's memory, a clone keeps its snapshot's, and `World::cpus` sets the processors a world is told of.
- **The spec `priority-gate.toml` measures the bound:** a real world at `Normal` does a fixed load, timed in turn alone and with eight processes whose worlds spin on two threads each, at each priority.

## Consequences

**Positive**

- A caller marks its speculative clones `Background`, and its real world keeps its speed while they run on what the machine has spare.
- The priority is one field of the world, so a caller that runs each clone in a process of its own passes it on with the rest of the world.

**Negative**

- A background world can starve while the machine is busy: on Apple silicon it never runs on a performance core. A caller that waits for a world's answer gives it `Normal` or `Utility`.
- The priority ranks threads; it does not cap them. A speculative world still holds its memory, and a caller limits how many it starts.
- Not verified: Linux and Windows hosts, which have no platform. Intel Macs, whose cores are all of one kind, are not measured.

## Alternatives considered

- **A hard cap on a world's share of the CPU.** macOS has no per-thread or per-process quota, so a cap would be a timer that stops and resumes the vCPUs, costing latency to every world. Rejected.
- **A priority for the whole process.** A caller that runs real and speculative worlds in one process could not tell them apart, and the setting would outlive the world. Rejected: the class is per thread and per run.
- **The process's nice value or its background state (`setpriority`).** The nice value ranks threads by time share but keeps them on every core, and the process-wide background state has the fault above. Rejected for the quality-of-service class.
- **Leave the caller to set its own thread's class.** The vCPU threads and the other threads a world starts would not inherit it, so the world would run at the default class. Rejected.
