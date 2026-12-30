+++
id = "chrysopoet/belljar/hku3"
area = "interfaces"
needs = ["chrysopoet/belljar/hf8d", "chrysopoet/belljar/nz4h", "chrysopoet/belljar/srkc"]

[[claim]]
id = "c1"
text = "On a pseudo-terminal of the host, a program finds a terminal and a character device, reads its window size and its settings in Linux's form, sets it raw, reads it with TCGETS2 at 38400 and sets echo again with TCSETS2, which the host's terminal then has, and reads its foreground group"
check = "test crates/belljar-hvf/tests/terminal.rs::a_programs_terminal_calls_are_answered_on_the_hosts_terminal"

[[claim]]
id = "c2"
text = "An interrupt and a window change the caller sends cut short the program's read of the terminal, its handlers run, it reads the new size, and it then reads a key"
check = "test crates/belljar-hvf/tests/terminal.rs::signals_the_caller_sends_cut_short_a_wait_on_the_terminal"

[[claim]]
id = "c3"
text = "Linux's settings read back through the host's, each flag and control character on its own bit and place"
check = "test crates/belljar-hvf/src/termios.rs::linuxs_settings_read_back_through_darwins"

[[claim]]
id = "c4"
text = "Setting Linux's settings keeps the host's bits Linux lacks and its speeds, and the speed reads as 38400"
check = "test crates/belljar-hvf/src/termios.rs::darwins_bits_linux_lacks_and_its_speeds_are_kept"

[[claim]]
id = "c5"
text = "A terminal link is a character device whose settings calls go to the host, a pipe's are ENOTTY, and the foreground group is set only to a group with a running process"
check = "test crates/belljar-linux/tests/terminal.rs::a_terminal_link_sends_its_calls_to_the_host_and_keeps_the_foreground_group"

[[claim]]
id = "c6"
text = "A signal from outside is taken at the next call and is due to the foreground group's process"
check = "test crates/belljar-linux/tests/terminal.rs::a_signal_from_outside_goes_to_the_foreground_group_at_the_next_call"

[[claim]]
id = "c7"
text = "A signaller's watcher gets each signal sent until it is dropped, and a signal sent with no watcher is dropped"
check = "test crates/belljar/src/signaller.rs::a_watcher_gets_each_signal_until_it_is_dropped"

[[claim]]
id = "c8"
text = "An interrupt from the caller reaches the foreground program while it computes without calls"
check = "test crates/belljar-hvf/tests/terminal.rs::the_callers_interrupt_reaches_a_loop_without_calls"
+++
# A terminal the caller gives: Linux's terminal calls answered on the host's, and signals the caller sends

## Context

- Read on 2026-12-15: a caller gives a world its standard streams ([ADR hf8d](2026-12-15-013631-hf8d-the-first-program-s-start-its-environment-its-working-folder.md)), and a terminal among them answers as a pipe: every terminal call is `ENOTTY`, so a shell, an editor or a prompt sees no terminal.
- A program on a terminal reads and sets its settings (`TCGETS`, `TCSETS`), its window size (`TIOCGWINSZ`), and its foreground process group (`TIOCGPGRP`, `TIOCSPGRP`), and takes `SIGINT` on the interrupt key and `SIGWINCH` when the window changes.
- A terminal's settings are kept by the host's kernel, whose line discipline does the editing, the echo and the conversions. Linux's `struct termios` and the host's differ in their flags' bits, in the places of their control characters and in their sizes.
- The interrupt key reaches the host's foreground process group of the terminal's session, and no process of the world is one of the host's.
- A link's calls go to the host, never waiting, and a wait is cut short on the host by a thread's interrupt ([ADR nz4h](2026-12-15-002347-nz4h-a-boundary-port-every-crossing-of-a-world-goes-to-the-caller.md), [ADR srkc](2026-12-10-224225-srkc-threads-locks-and-signals.md)).

## Current State

- **A terminal is a kind of standard stream.** A stream the caller gives that the host finds is a terminal becomes a terminal link: it reads and writes as a pipe does, `fstat` gives a character device, and the socket calls are `ENOTSOCK`.
- **Its settings are the host terminal's,** read and written in Linux's form. `TCGETS` reads the host's settings and gives Linux's `struct termios`; `TCSETS`, `TCSETSW` and `TCSETSF` set the host's from Linux's, now, once the output is written, or once it is written and the input dropped; `TCFLSH` drops a queue. `TCGETS2` and `TCSETS2`, `TCSETSW2` and `TCSETSF2`, which glibc uses since 2.42, are the same calls with the speeds after the settings. Each flag and control character both systems have is mapped by a table; a bit the host has and Linux lacks, and the host's speeds, are kept as they were, and the speed reads as 38400. So the host's line discipline edits, echoes and converts as the program asked.
- **Its window size is the host terminal's,** read and set with `TIOCGWINSZ` and `TIOCSWINSZ`.
- **The foreground group is the world's.** `TIOCGPGRP` gives it, the first process's group at the start; `TIOCSPGRP` sets it to a group with a running process, else `EPERM`. `TIOCSCTTY`, `TIOCNOTTY`, `TCSBRK` and `TCXONC` succeed and do nothing: the terminal is the controlling terminal of the world's one session, and a write reaches it when it is made. `TIOCGSID` gives the first process's ID.
- **A caller sends a terminal's signals with a `Signaller`** given with `World::signalled_by`: `Interrupt` (`SIGINT`), `Quit` (`SIGQUIT`) and `WindowChanged` (`SIGWINCH`). The host sets the signal's bit in a word of the control block, cuts short waits and asks each running vCPU to take an IRQ. The sentry takes the word at a call, on return from a wait or in the IRQ vector, and sends each signal to every running process of the foreground group, as a timer's signal is sent.
- **The caller turns its keys into signals.** It reads the terminal's settings from its own side, and sends `Interrupt` for the interrupt key when `ISIG` is set, as a line discipline does; the host's own line discipline sends its signal to no process of the world.

## Consequences

**Positive**

- A shell, an editor or a prompt runs on a terminal the caller gives, sets it raw, reads its size, and takes the interrupt key and the window's changes.
- The host's line discipline does the terminal's work, so belljar keeps no copy of it.
- Any caller sends a world a terminal's signals, with or without a terminal.

**Negative**

- Each outside signal requests an exit on every running vCPU, including those outside the foreground group.
- `SIGTSTP` and job control are not given: a world stops no process, so the suspend key is a byte the program reads.
- Cutting every thread's wait short makes a wait of a thread outside the foreground group end once with nothing for it, a wake its program may see.
- A terminal call that waits on the host, `TCSETSW` while the output is written, holds the links' lock meanwhile.
- Not verified: Linux and Windows hosts, which have no platform.

## Alternatives considered

- **A line discipline of belljar's own,** on a host terminal kept raw: it would find the interrupt key itself, but copies the editing, the echo and every conversion of a kernel's. Rejected for the host's.
- **The host's process made the terminal's session leader,** so its line discipline signals belljar's process, which sends the signal on. It needs a session and a controlling terminal of the host process for each run, and a signal handler in a library. Rejected: the caller already reads every key it writes.
- **The settings forwarded as the host's bytes.** The program would read the host's layout as Linux's. Rejected.
- **Wait for the next system call.** A foreground program can compute indefinitely between calls, leaving the interrupt key ineffective.
