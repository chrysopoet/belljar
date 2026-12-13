+++
id = "5gf9"
title = "A working folder and umask per process"
date = 2026-12-11
needs = ["rncn", "dpam", "pae9", "naan"]
amends = ["rncn", "as6z", "pae9"]
supersedes = []

[[claims]]
id = "c1"
text = "The working folder starts at the root, follows chdir and .., and a refused chdir changes nothing"
check = "test crates/belljar-linux/tests/cwd.rs::the_working_folder_starts_at_the_root_and_follows_chdir"

[[claims]]
id = "c2"
text = "getcwd checks its buffer"
check = "test crates/belljar-linux/tests/cwd.rs::getcwd_checks_its_buffer"

[[claims]]
id = "c3"
text = "A relative path is resolved from the working folder"
check = "test crates/belljar-linux/tests/cwd.rs::a_relative_path_is_resolved_from_the_working_folder"

[[claims]]
id = "c4"
text = "A working folder in the image resolves while the layer has no change"
check = "test crates/belljar-linux/tests/cwd.rs::a_working_folder_of_the_image_resolves_while_the_layer_has_no_change"

[[claims]]
id = "c5"
text = "Changing folders 300 times takes no descriptor and one description at a time"
check = "test crates/belljar-linux/tests/cwd.rs::chdir_leaves_no_descriptor_and_a_description_per_working_folder_only"

[[claims]]
id = "c6"
text = "fchdir takes a folder descriptor and refuses the rest, and the folder keeps its description when the descriptor closes"
check = "test crates/belljar-linux/tests/cwd.rs::fchdir_takes_a_folder_descriptor_and_refuses_the_rest"

[[claims]]
id = "c7"
text = "A forked child has its parent's working folder and umask, and changes its own"
check = "test crates/belljar-linux/tests/cwd.rs::a_fork_child_has_its_parents_working_folder_and_umask_and_changes_its_own"

[[claims]]
id = "c8"
text = "A process that ends gives back its working folder"
check = "test crates/belljar-linux/tests/cwd.rs::a_process_that_ends_gives_back_its_working_folder"

[[claims]]
id = "c9"
text = "umask returns the old mask, keeps nine bits, and shapes the modes of new files"
check = "test crates/belljar-linux/tests/cwd.rs::umask_returns_the_old_mask_keeps_nine_bits_and_shapes_new_modes"

[[claims]]
id = "c10"
text = "execve finds a relative program from the working folder"
check = "test crates/belljar-linux/tests/cwd.rs::execve_finds_a_relative_program_from_the_working_folder"

[[claims]]
id = "c11"
text = "A sealed world has a working folder in the image and a umask"
check = "test crates/belljar-linux/tests/answers.rs::a_sealed_world_has_a_working_folder_in_the_image_and_a_umask"

[[claims]]
id = "c12"
text = "A working folder is inherited, changed by a child alone, and used by a relative execve"
check = "test crates/belljar-hvf/tests/fork.rs::a_working_folder_is_inherited_changed_by_a_child_alone_and_used_by_a_relative_execve"
+++
# ADR 5gf9: A working folder and umask per process

## Context

Every program of a world starts in the root, and nothing moves it: `getcwd` answers `/` whatever the program did ([ADR as6z](as6z-step-5b-a-dynamically-linked-program-runs.md)), `chdir` is `ENOSYS`, and `umask` is `ENOSYS` while a new file or folder always has the mask `022` fixed in the layer's code ([ADR rncn](../4-data/rncn-step-4c-a-world-writes-a-layer-and-spills.md)). A build runs in a project's folder and finds its files by relative paths.

Facts, from `strace -f` of the toolchain's own `cargo build --release --offline` in a Linux container on 2026-12-11 (28,822 lines, the same trace as ADR synu): `cargo` starts each `rustc` with `fork`, then `chdir("/tmp/b")` in the child and `execve`; `rustc` is given relative paths (`src/main.rs`), so a `chdir` that is accepted and has no effect would start `rustc` in the root and fail. `umask(000)` followed by `umask(022)` appears once, in a thread that reads the mask by setting it. `getcwd` appears 26 times.

Facts read from the code on 2026-12-11:

- A relative path is resolved from a folder in two ways: through the image by a folder's number (`base`), while the layer has no change, and through the layer by a path (`base_path`), once it has. Both read a `dirfd` and, for `AT_FDCWD`, take the root.
- A process has its own descriptors, which are swapped in when its call is answered ([ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md)). A description of a folder keeps its path in the layer's pool, which `openat` of a folder already makes and `getdents` already reads.

## Decision

1. **The working folder is an open description of a folder that no descriptor names.** A process starts with none, which is the root. `chdir(path)` opens the folder as `openat` with `O_DIRECTORY` does, takes the description from the descriptor it was given, and makes it the process's working folder, as `fchdir(fd)` does with the description its descriptor names. The one before loses its name. So the folder's path, its number, its record in the read set and its end with the last name are what a `dirfd`'s are, and the layer's pool holds its path. `chdir` is `ENOENT`, `ENOTDIR`, `ELOOP`, `EFAULT` as an open of that path would be; `fchdir` is `EBADF` for a descriptor not open and `ENOTDIR` for one that is not a folder.
2. **Relative paths start there.** `AT_FDCWD`, in every call that takes a `dirfd` and in `execve` and `statfs`, names the working folder: its number for a path resolved in the image, its path for one resolved in the layer. `..` from it goes up as from any folder.
3. **`getcwd`** writes `/`, the folder's path from the root and the end, and answers the bytes written, the end included; `ERANGE` when the buffer is too small, `EFAULT` when it is not memory. The path is the folder's real one, symlinks resolved, as Linux's is.
4. **`umask(mask)`** sets the process's mask to the nine permission bits of `mask` and answers the old one, a process starting with `022`. A new file or folder of the layer is made with `mode & ~mask`, as it was with the fixed one.
5. **Each process has its own, and a child starts with its parent's.** The working folder and the mask are kept with the descriptors and swapped in with them. `fork` and `vfork` copy both, the child naming the parent's description of the folder; `execve` keeps both; a process that ends gives its name of the folder back, so a description lives until the last process that names it ends.
6. **A working folder takes one of the 64 descriptions of the world while it is not the root,** which the descriptors of every process share, so a world holds one description fewer for each distinct folder its processes have as working folders. `chdir` is `EMFILE` when none is free, and needs one free descriptor for the moment it takes to open the folder. A process with no `chdir` takes none.
7. **Not carried, and said so:** `chroot`, and `chdir` to a folder whose path is longer than the layer's path limit; `/proc/self/cwd` and a working folder that is removed or renamed while it is one (its path stays as it was).

### Results

Measured on 2026-12-11 on the Apple M5 Pro with ledgerbook, the specs in `measurements/belljar/step-5m`, load average 3 to 4 from other work; the before is the merge of ADR fr7h (`c91274c`), built in a worktree, and interleaved with the after.

| Measure | Result | Batch |
|---|---|---|
| The whole read of `ws-100000`, debug, 20 runs each, two sittings | before 480,662 (476,782 to 502,341) and 480,647; after 485,737 (481,612 to 504,575) and 486,468: **+1.1% and +1.2%**, the ranges overlap, under the gate of 500,000 (ADR vaev decision 10) | `20261211T032402-76c4`, `20261211T032530-acc2` |
| `null_call`, `fstat`, `read_and_seek`, 100,000 each, debug | each within the noise: `null_call` 62,584 and 61,971 after against 61,718 and 61,412 before | `20261211T032431-bfcb`, `20261211T032547-e0d6` |
| `open_close_in_folder`, 100,000, debug | 225,987 and 227,642 after against 222,475 and 221,050 before: +1.6% and +3.0%, the ranges overlap (the first sitting) or touch (the second) | the same |

A shortcut for the common case, a first test of the root in `base` before the call, was tried and measured in a third sitting (batches `20261211T032450-d2fe`, `20261211T032507-4aed`): the walk was 513,389, worse and over the gate, so it was dropped. The cost of the working folder, one load and one test on each relative call, is not worth more code here; the gate has 2.7% left, and the next ADR on the call path must measure it again.

### Tests

- `tests/cwd.rs` of `belljar-linux`, 10 tests, with a layer: the folder starts at the root and follows `chdir`, in the layer and in the image, up with `..`, with the refusals and no change after one; `getcwd`'s buffer checks; relative paths opened and made from the folder; the folder of the image resolves before the layer has a change and after; 300 changes between two folders leave no descriptor and take one description; `fchdir` and its refusals, and the folder keeping its description when the descriptor closes; a fork child has its parent's folder and mask and changes its own, whichever runs; 100 children that take a folder and end leave every description free; `umask`'s old value, its nine bits and the modes it makes of new files and folders; `execve` of a relative name from the folder. `tests/answers.rs`: a world with no layer, the same calls on the image.
- `tests/fork.rs` of `belljar-hvf`, from `fork.c`: `chdir` and `getcwd`, a relative `open`, a child that has its parent's folder and mask, changes its own and runs a relative `execve`, and a parent that keeps its own.

Not verified: a real `cargo` in a project folder (the build gate is later); a working folder in a world with many processes under load; Windows behaviour (crosscheck only builds and lints).

## Consequences

- `cargo` can start `rustc` in a package's folder, and a shell's `cd` and relative paths work.
- A relative call reads one more field, and the walk costs about 1% more; the gate has 2.7% left.
- A world with many processes in different folders has fewer descriptions to open files with; one per distinct folder.
- A path from `getcwd` of a folder that was renamed afterwards is stale.

## Alternatives considered

- **A path kept in the process and resolved at each relative call.** A string copy and a lookup on every relative call, which the walk makes 100,000 times; a description keeps the number and the path already resolved.
- **A working folder that is a descriptor above the 64.** Every table is an array of 64 and the close-on-exec marks are one word; a 65th entry changes them all for the one place it is used.
- **Leave `chdir` at `ENOSYS`.** `cargo` does not start `rustc` without it.
