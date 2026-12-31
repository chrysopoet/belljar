+++
id = "chrysopoet/belljar/linux-runtime-and-boundary"
area = "interfaces"
needs = ["chrysopoet/belljar/process-vm-architecture", "chrysopoet/belljar/memory-layers-and-resets"]

[[claim]]
id = "c1"
text = "The shared no_std ELF loader places static, PIE, and dynamically linked programs with their interpreter"
check = "test crates/belljar-linux/src/elf.rs::a_dynamic_program_gets_its_interpreter_after_it"

[[claim]]
id = "c2"
text = "A world runs up to 64 concurrent threads on dedicated vCPUs and refuses the 65th cleanly"
check = "test crates/belljar-hvf/tests/threads.rs::a_world_runs_up_to_64_threads_and_refuses_the_next"

[[claim]]
id = "c3"
text = "File descriptors share open file descriptions across dup/dup3 and support pipes, poll, epoll, eventfd, and inotify"
check = "test crates/belljar-linux/tests/pipes.rs::duplicates_share_the_offset_and_the_status_flags"

[[claim]]
id = "c4"
text = "waitid reports exited children via siginfo, honors WNOWAIT and WNOHANG, and matches Linux refusals"
check = "test crates/belljar-linux/tests/processes.rs::waitid_reports_an_ended_child_in_a_siginfo_and_reaps_it"

[[claim]]
id = "c5"
text = "Concurrent forks copy the child ID block outside the sentry lock without corrupting parent or sibling memory"
check = "test crates/belljar-hvf/tests/fork.rs::threads_fork_and_exec_at_once_and_each_child_gets_its_own_arguments"

[[claim]]
id = "c6"
text = "A closed boundary port refuses every outbound connection attempt with EACCES"
check = "test crates/belljar/tests/boundary.rs::closed_refuses_every_crossing_with_eacces"

[[claim]]
id = "c7"
text = "A connection permitted by the caller's Boundary port carries full-duplex traffic between guest and host"
check = "test crates/belljar-hvf/tests/boundary.rs::a_connection_the_port_allows_is_carried_both_ways"

[[claim]]
id = "c8"
text = "A caller-provided terminal answers Linux termios/ioctl calls on the host terminal and exposes /dev/pts/0 and /dev/tty"
check = "test crates/belljar-hvf/tests/terminal.rs::a_program_finds_its_terminals_name_and_opens_dev_tty"

[[claim]]
id = "c9"
text = "Pathname AF_UNIX stream sockets work within a writable world and integrate with epoll"
check = "test crates/belljar-linux/tests/layer.rs::pathname_streams_keep_their_names_and_exchange_bytes"
+++

# Linux Runtime, Concurrency, Terminals, In-World Sockets, and Boundary Port

## Current State

- **Programs, ELF loading, and processes:**
  - A single `no_std`, zero-allocation ELF loader (`belljar-linux/src/elf.rs`) serves both the host (initial launch) and the sentry (`execve`/`execveat`), supporting `ET_EXEC`, `ET_DYN` (PIE + dynamic linker), up to 16 loadable segments, and `#!` scripts.
  - Process lifecycle supports `clone`/`fork`/`vfork`, `wait4`, and `waitid` (`P_ALL`, `P_PID`, `P_PGID`, `WEXITED`, `WNOHANG`, `WNOWAIT`, `__WNOTHREAD`, `__WALL`, `__WCLONE`).
  - For a fork requiring only the child ID write in a shared block, the sentry pins the source block and copies it into a reserved private block outside the sentry lock before launching the child, reducing lock hold contention.
- **Threads, locks, and signals:**
  - Each guest thread runs on its own kept vCPU and host thread, up to 64 live threads/processes per world (`EAGAIN` beyond 64).
  - Supports futexes, advisory `flock` and `fcntl` record locks, signal masks/handlers (`rt_sigaction`, `rt_sigprocmask`, `sigaltstack`, `rt_sigreturn` via an NX-safe read-only trampoline), and synchronous `SIGSEGV` delivery to guest handlers.
- **Descriptors, pipes, events, and in-world IPC:**
  - Per-process descriptor tables (up to 1,024 fds) reference shared open file descriptions (`dup`, `dup2`, `dup3`, `F_DUPFD`, `close_range`), pipes (up to 511), `ppoll`, `pselect6`, `epoll_*`, `eventfd2`, `inotify`, `socketpair`, in-guest loopback TCP (`AF_INET`/`AF_INET6`), and pathname `AF_UNIX` stream sockets (`S_IFSOCK` nodes in the writable layer).
- **Host boundary port (`World::boundary`):**
  - Worlds have zero ambient network or host IPC access. Every non-loopback `connect` crossing (`Crossing::Connect { address }`, `Address::Inet` or `Address::Unix`) is submitted to the caller's `Boundary` port, which defaults to closed (`EACCES`) or returns `Decision::Link` wrapping a host-opened `TcpStream`/`UnixStream`.
- **Host-backed terminal (`/dev/pts/0`):**
  - When the caller passes a TTY in `World::streams`, the guest sees a character device named `/dev/pts/0` via `/proc/self/fd/N` and `/dev/tty`, with Linux `struct termios` ioctls (`TCGETS`/`TCSETS*`, window size) translated to Darwin termios and external `Signaller` delivery (`Interrupt`, `Quit`, `WindowChanged`).

## Rationale & Trade-offs

- **Bounded static sentry tables (64 threads, 1,024 fds, 511 pipes, 64 boundary links):** Keeps the EL1 sentry `no_std`, deterministic, and immune to unbounded guest-driven kernel heap exhaustion. Workloads needing >64 simultaneous threads would require multiplexed vCPU scheduling in a future change.
- **Explicit `Boundary` port instead of virtual NIC/NAT:** Mediating crossings at the socket-connect decision point lets callers enforce allowlists, secret substitution, and audit logging without emulating an Ethernet/TCP/IP stack in the sentry.
- **Lock-free fork child-ID copy:** Moving page copies out of the global sentry lock reduces multi-thread fork contention without complicating the full sentry lock hierarchy.

## Verification

- ELF, processes, pipes, and in-world Unix sockets: `cargo test -p belljar-linux --lib elf && cargo test -p belljar-linux --test processes --test pipes --test layer`
- Threads, forks, boundary port, and terminal: `cargo test -p belljar --test boundary && cargo test -p belljar-hvf --test threads --test fork --test boundary --test terminal`
