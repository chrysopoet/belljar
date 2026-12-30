+++
id = "chrysopoet/belljar/z6eg"
area = "interfaces"
needs = ["chrysopoet/belljar/2qux"]

[[claim]]
id = "c1"
text = "The pool's peak counts the blocks held at once, in use or warm: a block freed and taken again is held all along, a block given back holds nothing until taken again, and a reset starts again"
check = "test crates/belljar-linux/src/pool.rs::the_peak_counts_the_blocks_held_at_once_and_a_block_given_back_leaves_it"

[[claim]]
id = "c2"
text = "On the hypervisor a world that touches 64 MiB reports at least 64 MiB and less than 96 MiB, the next world on the platform that touches 1 MiB reports less than 32 MiB, and a world under a 64 MiB ceiling reports at most the ceiling"
check = "test crates/belljar-hvf/tests/heap.rs::a_world_reports_the_most_memory_it_held_at_once"

[[claim]]
id = "c3"
text = "run --json prints peak_memory_bytes, and the schema requires it"
check = "test crates/belljar-cli/tests/cli.rs::the_schema_refuses_what_the_command_never_prints"

[[claim]]
id = "c4"
text = "A world's peak memory is at least the growth of the process's lifetime peak footprint across it and less than 8 MiB above it, in every run of a world that touches 1, 64 or 256 MiB and of a read of a 64 MiB image"
check = "command bash crates/belljar-hvf/measurements/worlds/archive.sh --measurement belljar-world-peak --batch 20261215T095715-4699"
+++
# A world reports the most memory it held at once: its pool blocks in use or kept warm

## Context

- Read on 2026-12-15: an outcome says what a world did, but not what memory it took. A caller that runs many worlds in one process, one after another, sees only the process's footprint, whose lifetime peak is the largest world's plus the platform's, and cannot tell one world's from the next.
- A world's memory is its pool of 2 MiB blocks ([ADR 2qux](2026-12-10-105108-2qux-guest-memory.md)). The sentry hands a block out on first touch and takes it back when nothing maps it. A free block stays warm, holding the host's memory, until it has been free for the hold time above the warm reserve, and then goes back to the host.
- The host backs a block's pages as they are touched, so a block may hold less than 2 MiB of the host's memory.

## Current State

- **`Outcome::peak_memory` is the most memory the world held at once,** in bytes: the most pool blocks that held the host's memory at the same time, in use or free and kept warm, from the blocks its program was loaded in, times 2 MiB.
- **The pool counts it as it hands blocks out and gives them back.** A block is held from the time it is first touched, or touched again after it went back to the host, until it goes back. The sentry writes the peak to the result block's last word at exit, and the host reads it into the outcome. A clone counts from its snapshot's world's.
- **The command prints it** as `peak_memory_bytes` in `run --json`.
- **It bounds what the world cost the process, from above:** at least the growth of the process's lifetime peak footprint across the world, and less than 8 MiB above it, for a world that touches 1, 64 or 256 MiB and for a read of a 64 MiB image (measurement `belljar-world-peak`, the platform's first world).

## Consequences

**Positive**

- A caller learns each world's memory from its outcome, whatever else the process ran.
- The figure costs a counter in the pool, and a word at exit.

**Negative**

- Whole blocks bound it: a world whose blocks it touched only in part reads above what it took, by up to a few blocks.
- The platform's own memory (its region, tables and the image's mapping) and a layer's memory on the host are not in it. A caller that pays them counts the process.
- Not verified: Linux and Windows hosts, which have no platform.

## Alternatives considered

- **The process's footprint before and after the world.** It holds the platform and whatever else the process does, and its lifetime peak cannot be reset, so a second world below the first's peak shows nothing. Rejected for the world's own count.
- **The blocks the world dirtied.** A block freed and taken again counts once, but one given back and touched again also counts once, and the figure is what the world touched, not what it held at once. Rejected for the peak.
- **The pages resident in the pool at the world's end** (`mincore` on the host). The end is not the peak, and a world that frees its memory before it ends reads low. Rejected.
- **The blocks in use alone.** A free block kept warm still holds the host's memory. Rejected for in use or warm.
