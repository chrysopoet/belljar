+++
id = "chrysopoet/belljar/5gzn"
area = "interfaces"
needs = ["chrysopoet/belljar/dpam", "chrysopoet/belljar/cp5n"]

[[claim]]
id = "c1"
text = "A scripted turn runs its tool calls in a world, records each call's status, signal, error and output, runs the calls after a failed one, and exits 1 when a call failed"
check = "test crates/belljar-hvf/tests/node.rs::node_runs_a_scripted_turn_of_tool_calls"

[[claim]]
id = "c2"
text = "The same plan gives the same transcript on each run in a world"
check = "test crates/belljar-hvf/tests/node.rs::node_gives_the_same_transcript_for_the_same_plan"

[[claim]]
id = "c3"
text = "A turn of 200 tool calls, each a fork and exec, takes less wall time in a world than the same turn in Docker's container of the same root, and the spreads of the two do not overlap"
check = "command ledgerbook compare --measurement belljar-step-6m-turn --observation wall_time --a world_turn --b docker_turn --require-better world_turn"
+++
# A harness on Node: a scripted turn of tool calls runs in a world, and a tool call costs less than in Docker

## Context

A harness runs a model's turns, and a turn is tool calls: each is a program run by `fork` and `exec`, or a shell command. The sandbox design asks that a harness run in a world and that a tool call be cheap, so both are measured (organisation ADR db9u, "For a harness"). Node in a world already runs its event loop, child processes, `git` and `fs.watch` ([ADR dpam](2026-12-11-000643-dpam-descriptors-pipes-and-events.md); the opt-in test `node_runs_what_a_harness_needs`). What is missing is a turn.

Facts that limit the decision:

- The model is not belljar's. ampoule reaches a model through a port (organisation ADR db9u), so a turn here is a plan given up front: the tool calls the model would ask for.
- macOS and Linux put the same programs in different folders (`/bin/echo` on macOS, `/usr/bin/echo` in the root). A plan that names a program by path must name one that exists on both, so a shell call is used for `echo`, and `/usr/bin/true` and `/usr/bin/nope` (a path that is not there) are the same on both.
- The Node root of step 6h of the organisation's `measurements/belljar` is pinned by digest. Docker runs the same root, so it is the reference for a tool call, as step 6h and 6i already use it.
- In the probe of 2026-12-14, a 1,000-call loop of `spawnSync('/usr/bin/true')` took 490 µs a call in the world and 580 to 640 µs in Docker's container (Docker Desktop's Linux VM). That probe is not recorded in ledgerbook; the measurement below is.

## Current State

1. **The harness is a Node program, `tests/harness/turn.js`,** which belljar has no code for. belljar gives it a world; the root is the caller's ([ADR dpam](2026-12-11-000643-dpam-descriptors-pipes-and-events.md)).
2. **A plan drives a turn.** The plan is JSON: `turns`, each with `calls` run in order, and an optional `repeat`. A call is `{"argv": [...]}`, a program run directly (one `fork` and one `exec`), or `{"sh": "..."}`, a command run by `/bin/sh -c`. Every call runs, whether an earlier one failed or not.
3. **The transcript is one JSON line:** for each call `status`, `signal`, `error` (libuv's name, such as `ENOENT`) and `stdout`. A summary line gives the turns, the calls and the failures, and the process exits 1 when a call failed, so a failed call is visible in the run's status.
4. **No code of belljar's runs the harness,** so the tool calls are the programs' own: a missing program is `ENOENT` by [ADR cp5n](2026-12-14-004948-cp5n-answer-waitid-a-child-s-end-by-its-siginfo-wnowait-and-the-r.md).
5. **The measurement** is `measurements/belljar/step-6x/turn.toml`: a turn of 200 `/usr/bin/true` calls, each a `fork` and `exec`, in a world and in the Docker container of the same root, repeated and interleaved, with ledgerbook's wall time of each run.

## Consequences

- A harness can run its tool calls in a world, and a failed call is reported in the transcript, not hidden.
- The plan's paths must exist on the root; a plan for another root names its own programs.
- The transcript is for a test or a measurement. A harness that drives a model needs the model port, which is ampoule's and not decided here.
- The turn is measured as a whole, with the start of the world, so the number includes belljar's start. The per-call cost is that number less the start, and the start is recorded in step 6k.
- The claim is on time only. The world's peak resident memory in the same runs is larger than the container's, as ledgerbook records it (`peak_memory`, `tree_peak_footprint`); memory is not claimed here, and the expectation of a small footprint stays open for the sandbox's own measurements.
- The claim is on time only. The world's peak resident memory in the same runs is larger than the container's, as ledgerbook records it (`peak_memory`, `tree_peak_footprint`); memory is not claimed here, and the expectation of a small footprint stays open for the sandbox's own measurements.

## Alternatives considered

- **A harness written in Rust, with belljar's own spawn.** Rejected: the harness is Node's, as a harness is, and the tool calls must be Node's `child_process` calls, which are what a harness uses.
- **Shell scripts for a turn.** Rejected: a shell does not give each call its status and error as data, and its `fork` is a shell's, not a harness's.
- **A model in the loop in the test.** Rejected: a model is not deterministic, and its port is not decided (organisation ADR db9u).
- **Measure a turn against the host's Node.** Rejected as the reference: macOS spawns through a different path, and the host's figure (about 4.7 ms a call in the probe) compares two systems, not two roots. The host stays a cell of the measurement for context only.
