# ADR chrysopoet/belljar/77cj: A world's priority: a speculative world runs on what the machine has spare

## Context

- A swarm of forks runs many clones of one world at once, most of them speculative: no one waits for them, and their answer may be thrown away ([ADR pn7j](2026-12-14-213252-pn7j-clones-of-a-running-world-a-world-kept-at-its-read-of-standa.md)). A speculative world that runs flat out must not slow the real work its caller waits for.
- A world's threads are host threads: the thread that calls `Platform::run`, the vCPU threads it starts, the ring thread and the threads that clear given-back memory. Each runs at the class the host gives it. On macOS a new thread starts at the default class, whatever class the thread that started it had.
- macOS ranks threads by quality-of-service class, per thread. At the background class a thread runs on the efficiency cores alone on Apple silicon, and its disk and network work are throttled. A process has no share of the CPU to cap, so there is no hard cap per world.
- The bound was set before the work: with eight speculative worlds that spin without end, a real world's time stays within ×1.10 of its time alone.

## Decision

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
