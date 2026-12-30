+++
id = "chrysopoet/belljar/x397"
area = "design"
needs = ["chrysopoet/belljar/4bc4"]

[[claim]]
id = "c1"
text = "A file opened by path gives its bytes"
check = "test crates/belljar-linux/tests/answers.rs::openat_and_read_give_the_file_bytes"

[[claim]]
id = "c2"
text = "A read advances through a file and stops at its end"
check = "test crates/belljar-linux/tests/answers.rs::read_advances_and_stops_at_the_end"

[[claim]]
id = "c3"
text = "lseek moves a file's offset from the start, the current position or the end, and refuses an offset before the start"
check = "test crates/belljar-linux/tests/answers.rs::lseek_moves_in_each_whence_and_refuses_bad_ones"

[[claim]]
id = "c4"
text = "A path that does not exist is refused as not found"
check = "test crates/belljar-linux/tests/answers.rs::a_missing_path_is_enoent_and_a_miss_is_recorded"

[[claim]]
id = "c5"
text = "A file opened as a folder is refused as not a directory, and a folder is not read as a file"
check = "test crates/belljar-linux/tests/answers.rs::a_file_is_not_a_directory_and_a_folder_is_not_a_file"

[[claim]]
id = "c6"
text = "A listing gives dot and dot-dot, then the children in the image's order"
check = "test crates/belljar-linux/tests/answers.rs::getdents_lists_dot_dotdot_then_the_children_in_image_order"

[[claim]]
id = "c7"
text = "A listing in several calls gives every entry once"
check = "test crates/belljar-linux/tests/answers.rs::a_small_buffer_gives_every_entry_once_across_calls"

[[claim]]
id = "c8"
text = "A listing buffer too small for one record is refused"
check = "test crates/belljar-linux/tests/answers.rs::a_buffer_too_small_for_one_record_is_einval"

[[claim]]
id = "c9"
text = "A pointer outside the program or into the image is refused as a bad address"
check = "test crates/belljar-linux/tests/answers.rs::pointers_outside_the_program_or_into_the_image_are_efault"

[[claim]]
id = "c10"
text = "A path longer than the path limit is refused as too long"
check = "test crates/belljar-linux/tests/answers.rs::a_path_longer_than_path_max_is_enametoolong"

[[claim]]
id = "c11"
text = "Writes to standard output and standard error are forwarded to the host, and an unknown call is forwarded by its number"
check = "test crates/belljar-linux/tests/answers.rs::the_host_gets_writes_to_standard_streams_exit_and_every_unknown_call"

[[claim]]
id = "c12"
text = "A symlink inside the image is followed to its file"
check = "test crates/belljar-linux/tests/answers.rs::a_link_inside_the_image_is_followed_and_one_leaving_it_is_enoent"

[[claim]]
id = "c13"
text = "A file of the image reads as its bytes, and a run's status is the program's"
check = "test crates/belljar-hvf/tests/hypervisor.rs::the_platform_passes_the_contract"

[[claim]]
id = "c14"
text = "A damaged image is refused before anything runs"
check = "test crates/belljar-hvf/tests/hypervisor.rs::an_image_with_damaged_structure_is_refused_before_anything_runs"

[[claim]]
id = "c15"
text = "A file that is not an aarch64 program is refused before any mapping"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_program_that_is_not_static_aarch64_is_refused_before_mapping"

[[claim]]
id = "c16"
text = "A program fault ends the run with the fault, and the platform runs the next world"
check = "test crates/belljar-hvf/tests/threads.rs::a_thread_that_faults_ends_the_world_with_the_fault"

[[claim]]
id = "c17"
text = "A missing image is refused with its own code and exit status 2"
check = "test crates/belljar-cli/tests/cli.rs::a_missing_image_is_refused_with_its_code_and_exit_2"

[[claim]]
id = "c18"
text = "A program that is not an executable is refused with exit status 2"
check = "test crates/belljar-cli/tests/cli.rs::a_program_that_is_not_an_executable_is_refused_with_exit_2"

[[claim]]
id = "c19"
text = "The root help shows the run command's usage"
check = "test crates/belljar-cli/tests/cli.rs::help_and_version_exit_0"

[[claim]]
id = "c20"
text = "A fixed program is placed in the range that holds its lowest segment, a movable one in the first range, and an address outside both ranges is refused"
check = "test crates/belljar-linux/src/elf.rs::a_fixed_program_goes_in_the_range_of_its_lowest_segment_and_a_movable_one_in_the_first"

[[claim]]
id = "c21"
text = "A fixed program linked at 0x400000 or 0x10000 goes in the low range, a movable one in the first range, and an address below both or in the gap between them is refused"
check = "test crates/belljar-hvf/src/elf.rs::a_fixed_program_goes_where_its_lowest_segment_is_and_a_movable_one_in_the_first_range"

[[claim]]
id = "c22"
text = "A dynamic program linked low has its interpreter placed after it in the low range"
check = "test crates/belljar-hvf/src/elf.rs::a_dynamic_program_linked_low_has_its_interpreter_after_it_in_the_same_range"

[[claim]]
id = "c23"
text = "A heap keeps both program ranges, listed higher first, whichever range it was made in"
check = "test crates/belljar-linux/src/heap.rs::a_heap_has_its_two_ranges_higher_first_whichever_it_was_made_in"

[[claim]]
id = "c24"
text = "A second program range that meets the first range or the window is refused"
check = "test crates/belljar-linux/src/heap.rs::a_second_range_that_meets_the_first_or_the_window_is_refused"

[[claim]]
id = "c25"
text = "A restart into the other range moves the break there and keeps both ranges, and a plain restart stays in its range"
check = "test crates/belljar-linux/src/heap.rs::a_restart_moves_to_the_other_range_and_keeps_both"

[[claim]]
id = "c26"
text = "A program linked at 0x10000 runs and ends with its status, as the same code above the block does"
check = "test crates/belljar-hvf/tests/low.rs::a_program_linked_at_0x10000_runs_and_ends_with_its_status"

[[claim]]
id = "c27"
text = "A program linked at 0x10000 has a working break and mappings"
check = "test crates/belljar-hvf/tests/low.rs::a_low_program_has_a_break_and_mappings"

[[claim]]
id = "c28"
text = "A program linked at 0x10000 runs eight threads and its own checks pass"
check = "test crates/belljar-hvf/tests/low.rs::a_low_program_runs_threads_whose_sentry_stacks_are_in_the_sentry_area"

[[claim]]
id = "c29"
text = "A fork of a program linked at 0x10000 leaves each side seeing only its own writes"
check = "test crates/belljar-hvf/tests/low.rs::a_low_program_forks_and_each_side_sees_only_its_own_writes"

[[claim]]
id = "c30"
text = "An execve from a low program to one above, from one above to a low one, and from low to low each gives the new program clear registers and the arguments given"
check = "test crates/belljar-hvf/tests/low.rs::execve_goes_from_a_low_program_to_one_above_and_back"

[[claim]]
id = "c31"
text = "The sentry's area starts above the thread stacks and ends below the physmap"
check = "test crates/belljar-hvf/src/layout.rs::the_windows_do_not_overlap"

[[claim]]
id = "c32"
text = "An image of sixteen GiB is mapped in full, one table for each GiB, with nothing mapped past its end"
check = "test crates/belljar-hvf/src/layout.rs::an_image_of_sixteen_gib_is_mapped_whole"

[[claim]]
id = "c33"
text = "An image larger than sixteen GiB is refused as too large"
check = "test crates/belljar-hvf/src/layout.rs::an_image_over_sixteen_gib_is_refused"

[[claim]]
id = "c34"
text = "The program, image, layer and mapping windows do not overlap: the image ends where the layer's range starts, and the layer's range ends where the program's mappings start, below the pool"
check = "test crates/belljar-hvf/src/layout.rs::the_windows_do_not_overlap"

[[claim]]
id = "c35"
text = "The image's blocks are read-only to the program, and the block past the image's end is unmapped"
check = "test crates/belljar-hvf/src/layout.rs::the_tables_map_the_sentry_and_image_with_the_right_access"

[[claim]]
id = "c36"
text = "No sentry stack starts on a 16 KiB boundary, and each starts 16-byte aligned inside its own block with the first above the page tables"
check = "test crates/belljar-hvf/src/layout.rs::no_sentry_stack_starts_at_a_16_kib_boundary"

[[claim]]
id = "c37"
text = "A read copies every byte at each alignment of file and buffer, and leaves the bytes beside the copy as they were"
check = "test crates/belljar-hvf/tests/copies.rs::a_read_copies_every_byte_at_every_alignment_and_nothing_beside"

[[claim]]
id = "c38"
text = "A fork's write to a shared 2 MiB block copies the whole block, and each side keeps every byte"
check = "test crates/belljar-hvf/tests/copies.rs::a_forks_write_copies_the_whole_block"

[[claim]]
id = "c39"
text = "A file's inode number is its entry number in the image, with its type and size"
check = "test crates/belljar-linux/tests/answers.rs::fstat_and_newfstatat_give_the_type_size_and_entry_number"

[[claim]]
id = "c40"
text = "A lookup that finds nothing is recorded in the read set"
check = "test crates/belljar-linux/tests/answers.rs::a_missing_path_is_enoent_and_a_miss_is_recorded"

[[claim]]
id = "c41"
text = "A read set too small for its lookups says it is incomplete"
check = "test crates/belljar-linux/tests/answers.rs::a_read_set_keeps_what_was_read_and_says_so_when_it_is_too_small"

[[claim]]
id = "c42"
text = "A lookup relative to an open folder starts from that folder"
check = "test crates/belljar-linux/tests/answers.rs::relative_paths_start_at_the_descriptor_folder"

[[claim]]
id = "c43"
text = "A read below 64 KiB is the program's fault, for a program the host loaded at 0x10000 and for one an execve loaded, and the program's own first page at 0x10000 reads"
check = "test crates/belljar-hvf/tests/low.rs::a_read_below_64_kib_is_the_programs_fault_and_its_own_first_page_reads"

[[claim]]
id = "c44"
text = "go builds a program with goroutines and crypto/sha256 and the program runs, in a belljar world whose root is potion's userland and Go packs alone"
check = "command bash crates/belljar-hvf/measurements/worlds/archive.sh --measurement belljar-go-criterion --condition build=default-parallelism"

[[claim]]
id = "c45"
text = "A cold build of carboy in a world is not slower after the change than before it (belljar's main), within the noise of ten runs"
check = "command ledgerbook compare --measurement belljar-go-1-hot-path-gate --observation wall_time --a head-carboy --b work-carboy --require-not-worse work-carboy"

[[claim]]
id = "c46"
text = "A world's start is not slower after the change than before it (belljar's main), within the noise of ten runs"
check = "command ledgerbook compare --measurement belljar-go-1-hot-path-start --observation median_ns --a head --b work --require-not-worse work"

[[claim]]
id = "c47"
text = "A cold Cargo test build and rebuild with the toolchain in the image report complete coverage beyond 8192 failed lookups on macOS"
check = "command ledgerbook --db \"$HOME/.chrysopoet/workspaces/chrysopoet/ledgerbook/ledgerbook.db\" summary --measurement belljar-rebuild-misses --group build-twice --require-completed"

[[claim]]
id = "c48"
text = "One hundred thousand opens of the same missing name count individually without exhausting the read set"
check = "test crates/belljar-hvf/tests/hypervisor.rs::repeated_missing_opens_are_counted_without_exhausting_the_read_set"
+++
# The sentry, the machine it runs on, and the file calls on an image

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

## Current State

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
- **The read set** uses Carboy’s `ReadSet::distinct` in guest memory. Each entry has a bit for opens, reads, metadata, lookups and listings. A fresh zeroed 8,192-slot table stores one copy of each nonzero missing path hash, with a separate flag for zero. Repeated lookups share a slot. The result reports the entry count, all failed lookups including repeats and whether any access could not be recorded. An incomplete set cannot justify reuse. A world whose image holds its toolchain records its misses too. In Carboy batch `20261227T080712-6823` the build and rebuild used 2,184 distinct hashes for 11,407 misses. The original ordered table overflowed. This does not bound other workloads.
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
