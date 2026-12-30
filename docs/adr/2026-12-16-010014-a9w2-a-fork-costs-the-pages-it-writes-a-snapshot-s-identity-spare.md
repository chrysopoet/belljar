+++
id = "chrysopoet/belljar/a9w2"
area = "design"
needs = ["chrysopoet/belljar/pn7j"]

[[claim]]
id = "c1"
text = "A snapshot's identity reads back from its text form as the same identity, and a text of another form is refused"
check = "test crates/belljar/src/checked.rs::the_text_form_reads_back_as_the_same_identity_for_many_values"

[[claim]]
id = "c2"
text = "A text that is empty, has a word of more than 16 digits, a digit that is not hexadecimal, or not seven words is refused"
check = "test crates/belljar/src/checked.rs::a_text_of_another_form_is_refused"

[[claim]]
id = "c3"
text = "A new platform told the identity of an unchanged snapshot runs a clone of it; told an old identity of a damaged file, or told nothing, it refuses the file as damaged"
check = "test crates/belljar-hvf/tests/clone.rs::a_clone_told_its_snapshot_was_checked_skips_the_check_only_while_the_file_is_unchanged"

[[claim]]
id = "c4"
text = "A damaged snapshot or one of another image is still refused before anything maps"
check = "test crates/belljar-hvf/tests/clone.rs::a_damaged_snapshot_or_another_image_is_refused_before_anything_maps"

[[claim]]
id = "c5"
text = "Another product passes a snapshot's identity as text to a new platform, and its clone runs"
check = "test crates/belljar-consumer/tests/consumer.rs::a_caller_keeps_a_running_world_and_starts_clones_of_it"

[[claim]]
id = "c6"
text = "A clone in a process of its own, told its snapshot's identity, costs at most 2.5 MiB of footprint above the pages it wrote, with 64 such processes at once (4.17 MiB in all, 3.17 above, before the work)"
check = "command bash crates/belljar-hvf/measurements/worlds/archive.sh --measurement belljar-fork-memory --batch 20261216T010607-0dc1 --group checked-64 --observation over_written_mib --require-median-at-most over_written_mib=2.5MiB"

[[claim]]
id = "c7"
text = "Its first clone starts in at most 5 ms, where the check of a 76 MiB snapshot took over 100 ms"
check = "command bash crates/belljar-hvf/measurements/worlds/archive.sh --measurement belljar-fork-memory --batch 20261216T010607-0dc1 --group checked-64 --observation first_ms --require-median-at-most first_ms=5"

[[claim]]
id = "c8"
text = "A clone told its snapshot's identity costs less per process than one that checks the file, with 64 at once"
check = "command ledgerbook compare --measurement belljar-fork-memory --batch 20261216T010607-0dc1 --observation per_clone_mib --a unchecked-64 --b checked-64 --require-better checked-64"

[[claim]]
id = "c9"
text = "A clone cancelled while it writes 32 MiB ends in at most 1 ms"
check = "command bash crates/belljar-hvf/measurements/worlds/archive.sh --measurement belljar-fork-discard --batch 20261216T010807-7da7 --group discard-32 --observation discard_ms --require-median-at-most discard_ms=1"

[[claim]]
id = "c10"
text = "Its memory is back with the platform in at most 5 ms after it ends"
check = "command bash crates/belljar-hvf/measurements/worlds/archive.sh --measurement belljar-fork-discard --batch 20261216T010807-7da7 --group discard-32 --observation released_ms --require-median-at-most released_ms=5"
+++
# A fork costs the pages it writes: a snapshot's identity spares a new platform the read of the whole file

## Context

- A clone maps its snapshot's extents privately, so it is charged the pages it writes ([ADR pn7j](2026-12-14-213252-pn7j-clones-of-a-running-world-a-world-kept-at-its-read-of-standa.md)). A caller that runs each clone in a process of its own, as a swarm of forks does, starts a new platform per clone.
- Measured on 2026-12-16 (measurement `belljar-fork-memory`, one process per clone of a 64 MiB world that writes 1 MiB): a clone cost 4.17 MiB of footprint, 3.17 MiB above what it wrote. A plain Rust process is 1.72 MiB of it, the platform 0.23 MiB, and 1.05 MiB was the check of the snapshot's digest.
- A platform checks a snapshot's digest once per file identity, by reading the whole file. carboy's check reads it through a 1 MiB buffer on the heap, which the allocator keeps dirty after it is freed, and the read took about 158 ms for a 76 MiB snapshot. Every new process paid both.
- The digest lies inside the file it covers, so it shows damage, not who wrote the file. A platform that knows the file has not changed since it was checked learns nothing more from checking it again.
- Discarding a clone already releases its pages at once: a cancelled clone that wrote 32 MiB ends in 0.09 ms, and its memory is back in 0.48 ms (measurement `belljar-fork-discard`). A clone's clean pages are the file's, which the host may drop, and are not charged to it.

## Current State

- **A snapshot has an identity, `Checked`,** seven words the platform reads from the file's metadata when it writes the snapshot or checks its digest. On macOS they are the device, the inode, the length, and the modification and change times in seconds and nanoseconds. `Snapshot::checked` gives it to the caller, with a text form (`Display`, `FromStr`) for passing it to another process.
- **`World::checked(identity)` tells a clone's platform that the file was checked.** The platform reads the file's identity; when it equals the one told, the clone maps the extents without reading the whole file. When it differs, the file has changed since, and the platform checks the digest as before, refusing a damaged file as `Error::SnapshotDamaged`.
- **A platform keeps the identities of the files it checked or wrote,** so its own clones never check a file it wrote, and a file once checked is not checked again while it is unchanged.
- **Discard and idle stay as they are:** a discarded clone's pages go back at once, and an idle clone's clean pages are the file's. The specs `fork-memory.toml` and `fork-discard.toml` hold the figures.

## Consequences

**Positive**

- A clone in a new process costs the pages it writes and the process: the check's 1 MiB and its read of the whole file are gone, and the first clone starts in about a millisecond instead of in time that grows with the snapshot.
- A caller that forks a process per clone passes one line of text to the child, and nothing else changes.

**Negative**

- A caller that tells a platform a wrong identity for a damaged file whose metadata it also forged gets the damage mapped in. Only a writer that can already write the file can do that, and that writer could write a valid digest too.
- The process itself, about 1.7 MiB on macOS, is still paid per clone. A pool of waiting processes is a plan item of its own.
- carboy's check still keeps its buffer for a file checked whole. A check that leaves no heap is carboy's to make, and is a plan item.
- Not verified: Linux and Windows hosts, which have no platform. Their identity words are the platform's to choose.

## Alternatives considered

- **Check the digest in every new process, with a smaller buffer.** It removes the memory but not the read of the whole file, which grows with the snapshot. Rejected as the default; a smaller buffer in carboy still helps a file checked whole.
- **No check at all for a clone.** A damaged file would be mapped in without notice. Rejected: a damaged file is refused unless the caller says it was checked and the file is unchanged.
- **A token signed with a key of the platform.** The digest is not an authentication, and a writer of the file can write a new one, so a signature adds a key to keep and protects nothing more. Rejected.
- **Keep one platform for many clones.** It already skips the check, but a caller that isolates clones in processes of their own cannot share one. Rejected as the only way.
