# ADR chrysopoet/belljar/x397: The sentry, the machine it runs on, and the file calls on an image

## Context

belljar runs a Linux program with no guest kernel. A small program, the sentry, runs at the guest's EL1 on Hypervisor.framework and answers the program's system calls. The program runs at EL0. Facts that limit the design:

- A `svc` from EL0 is taken at the guest's EL1 without leaving the guest. Only an `hvc` or a stage-2 fault exits to the host. So a call the sentry answers costs no exit, and a call forwarded to the host costs one.
- Hypervisor.framework allows one VM per process.
- The host's page is 16 KiB, and the default stage 2 backs guest-physical memory in 16 KiB pages. macOS 26 can set the stage 2 to 4 KiB (`hv_vm_config_set_ipa_granule`), which then charges each 4 KiB page a guest touches. A 4 KiB mapping needs a 4 KiB stage 2.
- The guest is offered 4 KiB and 16 KiB translation granules, not 64 KiB.
- The host Mac has SME2 and no SVE. Hypervisor.framework accepts an ID-register mask on a vCPU, and the guest reads back what it was given, even a feature the host lacks. A claimed SVE instruction faults on this host.
- carboy's core crate is `no_std`, allocates nothing, never calls the host and reads an image in place. carboy decides what a read is, how a path is hashed and resolved, and when a layer spills. The sentry links it.
- A world's read of an image is dominated by the system calls of the guest: a trap into the sentry and the sentry's answer. A call that crosses to the host is too slow for the read of a large tree, so the read must be answered in the guest. The ring for the crossings that remain, and the gates, are in [ADR zyq4](2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md).
- Debian's compilers, and every program built with `-static -no-pie`, are linked at 0x400000. Go's programs, `go` itself and what it builds, are static and linked at 0x10000 (checked 2026-12-14, Go 1.27.4 for `arm64`).
- The sentry is built soft-float, so a call never touches the program's SIMD registers.
- The precompiled `memcpy` of the target's standard library is built for strict alignment and copies 8 bytes a step. The sentry's copies (a fork's 2 MiB block, a file page, a read) run under its lock.

## Decision

### The machine

- **Page size.** The guest uses 4 KiB pages on the hypervisor's default stage 2 of 16 KiB. Every mapping of host memory into a guest is aligned to 16 KiB, in address and in size. The adapter creates its VMs with the default stage 2, so it needs no macOS 26 API.
- **CPU features** are masked by clearing fields before the first instruction. The masks the definition offers are the ID_AA64ISAR0 fields for atomics (LSE), CRC32, AES and SHA2, and the SVE field of ID_AA64PFR0.
- **SME is masked and SVE is not claimed,** in every mode. ID_AA64PFR1_EL1's SME field reads 0 and SME access stays off in CPACR_EL1. An SME instruction traps to the sentry, which delivers SIGILL, as Linux does on a machine without SME. A program that tests the feature sees none.
- **Every row of the machine definition for page size and CPU features is allowed by the hypervisor.**

### The sentry's build

- **`belljar-sentry` is built by `belljar-hvf`'s `build.rs`:** a nested `cargo build --release` for the guest target in its own target directory under `OUT_DIR`, then `ld.lld` links the objects with a script to a flat binary at the sentry's base. When the rustup target is missing, `build.rs` fails with an error that names the command that installs it.
- **The sentry's logic is one crate** (`belljar-linux`), so the tests of its answers run on every system, with a fake guest memory. The guest binary is glue only.
- **The program is an aarch64 Linux ELF,** static or dynamically linked ([ADR as6z](2026-12-10-184358-as6z-processes-and-programs.md)). The product takes any such program by path and builds none. `belljar-testkit` builds the test programs with `clang` and `ld.lld`.

### What the sentry answers in the guest

The sentry answers the file calls from the image or its own state, with no exit, and uses carboy's own code to read the image: belljar holds no copy of carboy's format and no code that knows it.

- **`openat`** reads the path in place from the guest's memory and looks it up with carboy's `resolve`, from the folder the descriptor holds (the working folder for `AT_FDCWD`). A folder's descriptor holds its entry number and the hash state of its path, so a lookup relative to it hashes only the name, and carboy follows `.`, `..` and symlinks within the image. Where carboy stops (`..` at the root, a symlink whose target is absolute or leaves the image) the sentry resolves the path by name from the world's root, by the rules of [ADR rncn](2026-12-10-165922-rncn-layer.md). The sentry also gives the Linux error for each outcome (`ENOENT`, `ELOOP`, `ENOTDIR`). It records the read set, opens a file or a folder, and returns the lowest free descriptor. **`close`** frees it.
- **A descriptor is a small `Copy` value in a table of fixed size.** A file's slot holds its entry number and its offset; a folder's holds its number and its position. A file call is dispatched before the checks other calls get, and allocates nothing.
- **`read`** gives the bytes of the file at the descriptor's offset, and checks only the bytes it copies, so a read at a file's end touches no memory of the program. **`lseek`** does `SEEK_SET`, `SEEK_CUR` and `SEEK_END` on a file and refuses an offset before the start; on a folder it gives `ESPIPE`.
- **`getdents64`** lists a folder in Linux's `linux_dirent64` layout: `.` and `..`, then the children in the image's order, from the descriptor's index. It checks the program's buffer once. Called with a small buffer, it gives every entry once across calls, and resumes with carboy's constant-time `nth`. A buffer too small for one record is `EINVAL`.
- **`fstat` and `newfstatat`** fill the 128-byte aarch64 `struct stat`: the entry number as the inode, the type bits (`S_IFREG`, `S_IFDIR`, `S_IFLNK`) and permission bits from the image, the size and the modification time. `AT_SYMLINK_NOFOLLOW` stats a link itself.
- **The inode number is the entry's number in the image,** in `getdents64` and in `stat` alike. carboy keeps an unchanged path's entry number across a refresh of an image, so a program sees the same inode number for an unchanged file after a refresh, and `git status` after a refresh that changed one file hashes one file.
- **Errors.** A path that does not exist is `ENOENT`. A file used as a folder is `ENOTDIR`, and a folder read as a file is refused. A path is read up to `PATH_MAX` bytes, and one with no NUL in that length is `ENAMETOOLONG`.
- **Pointers from the program are checked** before any read or write: an address outside the program's memory, or into the image, is `EFAULT`.
- **A symlink is followed.** A target that leaves the image resolves from the world's root, as under `chroot`, so it names what the image holds there, or nothing (`ENOENT`).
- **The read set** is carboy's `ReadSet`: a bitmap in the world's own memory with a bit for each entry, and slots for misses, whose buffer belljar sizes and gives from the world's memory. carboy defines its type and when a bit is set. The sentry calls it for each open, read, `stat`, lookup and listing. A lookup that finds nothing is recorded with the path's hash, so a reuse that relied on a path's absence can be checked. The host gets the set back with the run's result. A set too small for its lookups is reported incomplete, never complete. belljar keeps no read set between runs: the caller keeps it. A world counts its misses on macOS itself, with no trace of its calls: the buffer is carboy's 8,192 slots, one for each miss, repeated misses included. An image that holds the toolchain records the toolchain's misses too, which a count of the workspace alone leaves out, so a cold test build of a Rust workspace comes close to the buffer, and a build followed by a rebuild runs out of it and is reported incomplete.
- **Writes to descriptors 1 and 2 and `exit_group` go to the host,** which keeps the output and ends the run with the status. A write from a buffer below `PROGRAM.0` goes to the host as an ordinary call, not through the ring.
- **Any call that no part of belljar answers is forwarded, and the host refuses the run** with `UnknownCall`, a constant that carries the call's number. Nothing answers an unknown call with a guess. The calls the other ADRs decide are answered as they say.
- **The sentry opens the image once,** at its first call, with `Image::open` (the header check). The host has verified the whole image before.

### The host

- **Before mapping,** the host opens the image with `carboy-fs`'s `MappedImage::open`, which verifies its structure ([ADR jup3](2026-12-10-105750-jup3-world-resets-a-kept-platform.md) says when). A damaged image is refused with `ImageDamaged`, which names what failed, and nothing is mapped. carboy's verification does not check file content against its digests, so a flipped byte in a file's data is not refused on the host; a verification of content is carboy's to give, and belljar does not read the digests itself. A file that is not an aarch64 program is refused before any mapping.
- **The image is mapped from its file,** privately, read-only (`mmap(MAP_PRIVATE)` and `hv_vm_map`), and is never copied into the guest's memory. Its pages are shared, through the page cache, by every world that maps it. A 64 MiB image read in full adds under 1 MiB of footprint. carboy's crate never panics, so a fault in an image is an error the sentry turns into `EIO`.
- **One world per process in the command.** The adapter keeps one VM, and a world resets it ([ADR jup3](2026-12-10-105750-jup3-world-resets-a-kept-platform.md)).
- **The run result is a value:** the status, the output bytes, the exits, the read set's count and whether it is incomplete, and the guest's own clock, the ticks between the program's first and last instruction, read at EL0 with `cntvct_el0` (its frequency is `cntfrq_el0`).
- **Failures are typed** and matched by variant, never by text: `ImageDamaged`, `ImageTooLarge`, `ImageUnreadable`, `NotAarch64Program`, `InterpreterNotFound`, `SegmentOutside`, `UnknownCall { nr }`, `GuestFault { syndrome, far }`, `Hypervisor { call, code }` and `Host { call }`, with the errors of the layer and the command in [ADR rncn](2026-12-10-165922-rncn-layer.md) and [ADR qsu9](2026-12-11-104134-qsu9-command-line.md). A program fault ends the run with the fault, and the platform runs the next world.

### Where things are in the guest's address space

- **The sentry's block** is 2 MiB at `0x4000_0000`, reached by EL1 only. It holds the sentry, its state and the control block the host writes before a run. The memory behind it, the pool and the program's heap and mappings are [ADR 2qux](2026-12-10-105108-2qux-guest-memory.md)'s.
- **The image is at `0x1_0000_0000` (4 GiB)** in the guest's physical and virtual addresses alike, and is at most 16 GiB (level 1 entries 4 to 19). It ends at `0x5_0000_0000`, where the layer's range starts, below the pool. A larger image is refused before anything is mapped, as `ImageTooLarge`. There is no setting: the limit follows from the layout.
- **The image's entries are 2 MiB blocks in level 2 tables,** one table for each GiB of image, shared by every address space. A 16 GiB image takes 16 tables. Its blocks are read-only to the program, and the block past its end is unmapped.
- **The layer's range follows the image,** from `0x5_0000_0000`, 8 GiB (level 1 entries 20 to 27), in the guest's physical and virtual addresses alike, for EL1 alone ([ADR rncn](2026-12-10-165922-rncn-layer.md)). Its physical addresses lie between the image's and the pool's, so it needs no translation of its own.
- **The program's mappings start at the layer's range's end, `0x7_0000_0000`,** up to below the stack. A program that asks for a fixed address between 4 and 28 GiB is refused. The range from `0x8000_0000` to the image is unused. The ranges do not overlap: the program's below the image, the image ending where the layer's range starts, the layer's range ending where the program's window starts and below the pool. Layout tests check this at compile time.
- **The sentry's shared entries** are the threads' stacks and pipes, the layer, the image and the physmap. The sentry's control check takes the image's length up to 16 GiB.

### Programs linked low

- **There are two program ranges.** `PROGRAM` is the range above the sentry's block, from `0x4020_0000` to `0x8000_0000`. `PROGRAM_LOW` is `0x1_0000` to `0x4000_0000`, below the block, from 64 KiB, where Go links its programs.
- **The pages below 64 KiB stay unmapped, so a null pointer still faults.** The first 2 MiB block is always a level 3 table ([ADR tu5k](2026-12-10-174524-tu5k-image-file-mappings.md)'s slot) whose first 16 pages are invalid entries with a software mark, `GUARD` (bit 58), which no slot's block fills. The sentry makes the block such a table wherever it would name it: when the program's memory there is first backed, at a fault, at a file mapping, and at the start, where the host's first program in the block is a block entry the sentry turns into a table that names the same pages. A release of the whole block takes the table, and the next backing makes it again. A touch below 64 KiB is outside the program's memory, so it is the program's fault, as before.
- **A fixed program (`ET_EXEC`) goes in the range that holds its lowest segment.** A movable one (`ET_DYN`) goes in `PROGRAM`. Its interpreter is placed after it, on the next 2 MiB boundary, in the same range. A fixed program whose lowest segment is in neither range, or whose segments leave the range, is `ENOEXEC` (on the host, `SegmentOutside`). `belljar_linux::elf::range_for` makes the choice, so the host's first load and the sentry's `execve` follow one rule.
- **The break starts above the program in its range and ends at the range's limit.** For the low range that is `0x4000_0000`, so at most about 1 GiB. The heap keeps the other range, lists both higher first, and an `execve` from a program in one range to a program in the other moves the heap. A second range that meets the first or the window is refused.
- **`in_program` accepts both ranges,** in the sentry and in the host's layout. A pointer in the sentry's block is not a program pointer.
- **The sentry's own area is at `SENTRY_AREA`, `0x72_0000_0000`,** above the program's stack and below the physmap, in a level 1 entry of its own that every space shares, reached by EL1 only. The thread in a `slot` has its stack in the block `slot` blocks in. The pipes' blocks follow the 64 slots (`SENTRY_AREA + 64 * BLOCK`). Level 1 entry 0 is an entry of the program like any other: a `fork` copies it, and a space that ends gives it back.
- **Not carried:** a program linked below 64 KiB, or in the sentry's block.

### The sentry's stacks

- **Each sentry stack starts 1 KiB below its block's end** (`layout::STACK_MARGIN`), the first thread's and every other thread's alike. A stack top on a 16 KiB boundary, the host's page, makes opens and closes slower with no cause found in the code. Each stack holds 63 KiB.
- **A test keeps it:** no stack top lies on a 16 KiB boundary, each is 16-byte aligned and inside its own block, and the first stays above the page tables.

### The sentry's `memcpy`

- **The sentry links a `memcpy` of its own** (`crates/belljar-sentry/src/memcpy.S`) in place of the precompiled one. It copies 64 bytes a step with four `ldp` and four `stp` of general registers, then 8 bytes a step, then single bytes. It uses no SIMD register, so a call still keeps the program's SIMD registers.
- **It does not align its accesses.** Every address the sentry reaches is Normal memory (`MAIR_EL1` is `0xff`, every descriptor uses index 0) and `SCTLR_EL1.A` is clear, so an unaligned `ldp` or `stp` is allowed. `memmove` and `memset` stay the precompiled ones.
- **Its contract is the C one:** the ranges do not overlap. A caller that needs overlap uses `memmove`.
- **Tests:** a read of a file at every alignment of the file and of the buffer, at lengths around each step of the copy (0 to 16,397 bytes), checks every byte and the 64 bytes on each side. Another test checks every byte of two 2 MiB blocks that a fork's writes copy.

## Consequences

- The file calls cost the sentry's work, not an exit, and a read is a table of slots, a hash lookup and a copy. The sentry's logic is one `no_std` crate, tested on every system with a fake memory.
- carboy's format is read by one piece of code, in the guest and on the host alike. belljar depends on a carboy crate built for a guest: `no_std`, no allocation, and a hash with a state that can be saved.
- A reuse that rests on a path's absence is checked, not assumed. The read set grows by the lookups that find nothing, which a build makes by the thousand, and a world's result may mark it incomplete.
- Tools that keep inode numbers do not redo their work after a refresh. Keeping entry numbers across a refresh constrains carboy's pack.
- Content damage in an image is not refused on the host: carboy's verification checks structure.
- The image is mapped from its file, so a read adds no footprint of its own, and a world maps a toolchain and a userland in one image, up to 16 GiB.
- The guest binary needs the `aarch64-unknown-none-softfloat` target and a nested cargo build. `belljar-sentry` is outside the workspace, so the workspace's checks do not build it: `crosscheck` and the step checks build it by name.
- A world whose memory is sparse pays whole 16 KiB pages. The sentry's allocator keeps memory dense, which is where the default stage 2 is fastest, and memory is mapped in 16 KiB units, which matches it.
- A program built the usual way, without `-pie`, runs, and so does one that `execve`s one: the compiler programs, Go's static programs at `0x10000`, a `cargo build`'s link. The first 2 MiB block costs a level 3 table whenever it is backed. A low program's break is at most about 1 GiB, and its segments and interpreter must fit below the sentry's block. A write from a low buffer to descriptor 1 or 2 does not use the ring.
- The sentry's own memory is at an address no program can name.
- The sentry keeps a function of the standard library written in assembly. It counts on every address being Normal memory: a device mapping in the sentry's tables would need its own copy.
- A cost that follows the stack's place, and no code, can come back unseen. The calls' benchmark against the last release is what finds it.
- The sentry answers SME with SIGILL.
- Linux and Windows behaviour is not verified: the sentry runs only on Hypervisor.framework. `crosscheck` builds and lints for them.

## Alternatives considered

- **A 4 KiB stage 2** (`HV_IPA_GRANULE_4KB`). Rejected: memory filled densely takes 3.4 times as long, against the dense allocator, and it needs macOS 26.
- **A stage 2 chosen per world.** Rejected: two paths to build and test, for a gain only sparse worlds see.
- **16 KiB guest pages.** Rejected: Linux programs are built and tested for 4 KiB pages.
- **Present SME when the host has it.** Rejected: the sentry would need to save SME state on its thread switches and in signal frames, and worlds would differ between Macs.
- **Claim SVE so that programs that test for it run.** Rejected: a claimed SVE instruction faults on this host.
- **Forward the file calls to the host.** Rejected: an exit per call is ten times the read gate.
- **Write the sentry's file logic in assembly with a precomputed table,** or a reader of carboy's format written in belljar. Rejected: it copies carboy's format into belljar, held by two pieces of code in two products.
- **Build the path index when an image is opened.** No change to carboy's format, but a world pays for it at every start. Rejected by carboy.
- **Set a read-set bit on open only.** Rejected: a reuse after a path appears would be wrong.
- **The sentry resolves every path of a sealed world itself.** Rejected: each reader of an image would hold its own rules for links.
- **Join the folder's path and the name in a buffer of the slot.** Rejected: a copy for each call and a limit on a path's length in the slot.
- **A fast path in the sentry for a name with no `/`.** Rejected: resolution is carboy's.
- **An inode number derived from the path's hash.** Rejected: two paths can share it, which a program cannot tell from a hard link.
- **Answer unknown calls with `ENOSYS`.** Rejected: programs would fail later with a wrong result. The run fails loudly with `UnknownCall`.
- **Put the image in the region's memory,** or a private copy of an image for each world. Rejected: slower, and charged twice the image's size for each world.
- **Read the sharing of an image's pages from the system's free pages.** Rejected as a measure: it cannot show sharing.
- **Verify image content in belljar.** Rejected: the format and its digests are carboy's.
- **Build `belljar-sentry` in the workspace.** Rejected: `cargo test --workspace` would depend on a target's linker.
- **One program range from `0x20_0000` to `0x8000_0000`.** Rejected: it contains the sentry's block, so a pointer into it would pass `in_program`.
- **Start the low range at 2 MiB, with the first block left unbacked.** No table for the first block, and a null pointer faulted as well, but Go's programs, at `0x10000`, did not start. Replaced on 2026-12-14.
- **Mark the guard pages without EL0 access instead of invalid.** A permission fault for a null pointer instead of a translation fault, but every rewrite of a slot's attributes would have to keep the mark. Rejected.
- **Leave the stacks and pipes in the first GiB and put the low range after them.** Rejected: a program at `0x400000` would be below it, and that is the default to support.
- **Per-process range checks in `in_program`.** Rejected: one more load on every call that checks a pointer, and `in_program` has no heap.
- **Refuse programs linked low.** Rejected: the C driver cannot be changed without a different gcc, and Go's static programs would still not run.
- **Level 1 blocks of 1 GiB for the image.** Rejected: a read past the image's end in its last GiB would be an error of the run, not a fault the sentry answers.
- **Grow the image down from `0x8000_0000`.** Rejected: only 1 GiB more fits below the sentry's block.
- **Several images in one world, one for each pack.** No copy of each pack into one root, but the layer is over one image, and a layer over several images is carboy's to decide first. Rejected.
- **Smaller packs.** Rejected: the pack would no longer be what the distribution installs, and a real userland would soon pass 1 GiB anyway.
- **Move the sentry's statics instead of its stack.** Rejected: it did not change the cost.
- **Keep the precompiled `memcpy`, or copy with SIMD registers.** Rejected: its loop is much slower for a 2 MiB block, and SIMD copies would need the program's SIMD registers saved around each copy.
- **Rebuild the standard library without strict alignment** (`-Zbuild-std`). Rejected: it needs a nightly toolchain, and the portable `memcpy` is still 8 bytes a step.
