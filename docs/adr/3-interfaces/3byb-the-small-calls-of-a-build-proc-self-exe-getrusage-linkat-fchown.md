+++
id = "3byb"
title = "The small calls of a build"
date = 2026-12-11
needs = ["rncn", "72jc", "pae9", "5gf9"]
amends = ["rncn", "72jc"]
supersedes = []

[[claims]]
id = "c1"
text = "/proc/self/exe is the program execve loaded, cut to the buffer, with EINVAL for a size of 0 and EFAULT for a bad buffer"
check = "test crates/belljar-linux/tests/selfinfo.rs::proc_self_exe_is_the_path_of_the_program_execve_loaded"

[[claims]]
id = "c2"
text = "After a relative execve, /proc/self/exe is the path it loaded"
check = "test crates/belljar-linux/tests/selfinfo.rs::proc_self_exe_follows_a_relative_execve"

[[claims]]
id = "c3"
text = "Other paths under /proc are not links"
check = "test crates/belljar-linux/tests/selfinfo.rs::other_paths_of_proc_are_still_not_links"

[[claims]]
id = "c4"
text = "getrusage writes zeros for its three kinds and checks its arguments"
check = "test crates/belljar-linux/tests/selfinfo.rs::getrusage_gives_zeros_and_checks_its_arguments"

[[claims]]
id = "c5"
text = "A hard link is refused, with EPERM for an existing file and ENOENT for a missing one, so a program copies"
check = "test crates/belljar-linux/tests/selfinfo.rs::a_hard_link_is_not_carried_so_a_program_copies"

[[claims]]
id = "c6"
text = "fchown accepts the owner every file has and refuses another owner"
check = "test crates/belljar-linux/tests/selfinfo.rs::fchown_accepts_the_owner_every_file_has_and_refuses_another"

[[claims]]
id = "c7"
text = "A sealed world refuses links and owner changes and answers getrusage"
check = "test crates/belljar-linux/tests/answers.rs::a_sealed_world_refuses_links_and_owners_and_answers_getrusage"

[[claims]]
id = "c8"
text = "A program run by execve reads its own path, and getrusage is zero"
check = "test crates/belljar-hvf/tests/fork.rs::a_program_run_by_execve_reads_its_own_path_and_getrusage_is_zero"
+++
# ADR 3byb: The small calls of a build

## Context

[ADR 5gf9](5gf9-a-working-folder-and-a-umask-for-each-process.md) left four calls of the gate's trace that the sentry still does not answer. Each is small, and `cargo` stops at the first it does not get.

Facts, from the trace of [ADR fr7h](fr7h-socket-pairs-as-two-pipes.md):

- `readlinkat(AT_FDCWD, "/proc/self/exe", buf, 4096 or 256)` 7 times, the first of them the first thing `cargo` does, each answered with the toolchain's own path (72 bytes). `cargo` and `rustc` find their sysroot and their sibling programs from it.
- `linkat(AT_FDCWD, old, AT_FDCWD, new, 0)` twice, both of a file `rustc` made in `target/release/build/…/out/` to its place in `target/release/`.
- `fchown(fd, 0, 0)` once, on a file under the cargo home.
- `getrusage(RUSAGE_SELF, …)` once, in `rustc`.

Today `readlinkat` of that path is `ENOENT` (there is no `/proc`), `linkat`, `fchown` and `getrusage` are `ENOSYS` (a sealed world: `linkat` is not in its refused list either), and a world has no record of which program a process runs.

Facts read from the code on 2026-12-11:

- `execve` finds the program through the image by its number, or through the layer by a path, and loads it at one commit point ([ADR 72jc](72jc-execve-the-sentry-loads-a-program.md)). The layer path of the program is already in hand there; the image's is one call (`image_path`) from its number.
- Every file of a world is owned by user 0 and group 0, and `wait4` answers its `rusage` with zeros ([ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md)).
- carboy's `Layer` has no hard link: it creates, renames and removes files, links to a name only by `symlink` ([ADR rncn](../4-data/rncn-step-4c-a-world-writes-a-layer-and-spills.md)). A hard link is a change to carboy, which is another product.

## Decision

1. **`/proc/self/exe` is the path of the program the process runs.** `readlinkat` of exactly `/proc/self/exe` answers the absolute path of the file `execve` loaded (a script's is its interpreter, as on Linux), cut to the buffer's size with no end written, as `readlink` does; `EINVAL` for a size of 0 or less, `EFAULT` for a buffer that is not memory. The path is the real one: the layer's resolved path, or the image's path of the entry found. It is kept with the process, set at the commit point of `execve`, copied by `fork` and `vfork`, and swapped in with the descriptors ([ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md)). Any other path goes to the calls that were there.
2. **The first program of a world has none:** the host loaded it from bytes and names no path, so its `readlinkat` of `/proc/self/exe` is `ENOENT` until it calls `execve`. A caller that needs it (the gate runs `cargo` as that first program) has a later ADR give the host a way to name it.
3. **`getrusage(who, usage)`** with `RUSAGE_SELF`, `RUSAGE_CHILDREN` or `RUSAGE_THREAD` writes the 144 bytes of `struct rusage` as zeros, as `wait4` does; `EINVAL` for another `who`, `EFAULT` for a buffer that is not memory. Nothing is measured: no code of the trace reads more than the call's success.
4. **`linkat` is `EPERM` for a file that exists, and `ENOENT` for one that does not:** the layer keeps no hard links, and Linux answers `EPERM` for a filesystem that has none. A program that links as an optimisation copies instead. The new name is not made, and the checks of the new name (`EEXIST`, `ENOTDIR`) are not made. `AT_SYMLINK_FOLLOW` says whether a symlink is followed to find the old file. A sealed world refuses it with `EROFS`, as it does every change.
5. **`fchown` and `fchownat` accept the owner every file has:** user 0 and group 0, and `-1` for "leave it", change nothing and answer 0; any other owner is `EPERM`, as for a process that may not give its files away. `EBADF` for a descriptor not open, `ENOENT` for a path that is not there. A sealed world refuses both with `EROFS`.
6. **Not carried, and said so:** a hard link (so `link` is `EPERM`, never a second name for one file), an owner that is not 0, `/proc/self/exe` through a relative path or a link (`readlinkat("proc/self/exe")` from the root, a symlink to it), the rest of `/proc` (`/proc/self/cwd`, `/proc/cpuinfo` stay `ENOENT`), and the time `getrusage` would measure.

### Results

Measured on 2026-12-11 on the Apple M5 Pro with ledgerbook, the specs in `measurements/belljar/step-5n`, load average 3 to 4 from other work; the before is the merge of ADR 5gf9 (`df84934`), built in a worktree, and interleaved with the after. The calls are matched first by `process_call`, so every call pays for two more arms of one match.

| Measure | Result | Batch |
|---|---|---|
| The whole read of `ws-100000`, debug, 20 runs each | before 486,389 (483,261 to 504,471), after 485,710 (479,668 to 497,332): **−0.1%**, within the noise, under the gate of 500,000 (ADR vaev decision 10) | `20261211T033713-3b6d` |
| `null_call`, `fstat`, `read_and_seek`, `open_close_in_folder`, 100,000 each, debug, 10 runs | each within the noise: `null_call` 61,970 after against 62,182 before; `fstat` 81,148 against 83,022; `read_and_seek` 140,537 against 139,895; `open_close_in_folder` 228,520 against 228,576 | `20261211T033741-7cab` |

The walk's headroom stays at the 2.7% ADR 5gf9 left.

### Tests

- `tests/selfinfo.rs` of `belljar-linux`, 6 tests: `/proc/self/exe` after an `execve` of a program written to the layer, absolute, cut to a short buffer, `EINVAL` and `EFAULT`, and `ENOENT` for the program the host loaded; the same after a relative `execve` from a working folder; the other paths of `/proc` and a file that is not a link; `getrusage` with its three `who`s writing the struct and nothing after it, `EINVAL` and `EFAULT`; `linkat` as `EPERM` or `ENOENT` and no new name; `fchown` and `fchownat` with the owner accepted, `-1`, another owner, a descriptor not open and a path not there. `tests/answers.rs`: a sealed world refuses `linkat`, `fchown` and `fchownat`, answers `getrusage` and has no `/proc/self/exe`. The random calls of `tests/properties.rs` include all five calls.
- `tests/fork.rs` of `belljar-hvf`, from `fork.c`: a child that runs `execve` of a program of the image reads `/proc/self/exe` as `/bin/fork` (the image's route), and `getrusage` answers zeros.

Not verified: that `cargo`'s copy, after its `link` is `EPERM`, works in a world (the build gate is the next ADR, which runs it); a program that reads `/proc/self/exe` of the first process (decision 2); Windows behaviour (crosscheck only builds and lints).

## Consequences

- `cargo` and `rustc` find their own paths, once a program started by `execve` runs them.
- `cargo` copies each artifact it would have linked: a second file in the layer for each, which counts against the layer's budget.
- A world cannot make a hard link; a program that needs one (and does not fall back to a copy) fails with `EPERM`.
- A process's size grows by 256 bytes for its path.

## Alternatives considered

- **Copy the file in the sentry for `linkat`.** The layer has no read of a file's whole content to write again, so it is a loop through the budget, in the sentry, for a call whose caller copies by itself. Rejected.
- **Hard links in carboy's layer.** Right if a program needs a link that does not fall back; a change to another product, which an ADR there proposes for its owner. Not needed by the trace.
- **`EXDEV` for `linkat`.** Also makes a program copy, but names a cause that is not true: both names are in one filesystem. `EPERM` is what Linux says for one without links.
- **`ENOSYS` for `fchown` and `getrusage`.** `cargo` does not start without them.
- **A path of `/proc/self/exe` kept in the layer's pool.** The pool belongs to descriptions; 256 bytes in the process's own record is simpler and goes with `fork`.
