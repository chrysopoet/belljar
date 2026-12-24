# ADR chrysopoet/belljar/hku3: A terminal the caller gives: Linux's terminal calls answered on the host's, and signals the caller sends

## Context

- Read on 2026-12-15: a caller gives a world its standard streams ([ADR hf8d](2026-12-15-013631-hf8d-the-first-program-s-start-its-environment-its-working-folder.md)), and a terminal among them answers as a pipe: every terminal call is `ENOTTY`, so a shell, an editor or a prompt sees no terminal.
- A program on a terminal reads and sets its settings (`TCGETS`, `TCSETS`), its window size (`TIOCGWINSZ`), and its foreground process group (`TIOCGPGRP`, `TIOCSPGRP`), and takes `SIGINT` on the interrupt key and `SIGWINCH` when the window changes.
- A terminal's settings are kept by the host's kernel, whose line discipline does the editing, the echo and the conversions. Linux's `struct termios` and the host's differ in their flags' bits, in the places of their control characters and in their sizes.
- The interrupt key reaches the host's foreground process group of the terminal's session, and no process of the world is one of the host's.
- A link's calls go to the host, never waiting, and a wait is cut short on the host by a thread's interrupt ([ADR nz4h](2026-12-15-002347-nz4h-a-boundary-port-every-crossing-of-a-world-goes-to-the-caller.md), [ADR srkc](2026-12-10-224225-srkc-threads-locks-and-signals.md)).

## Decision

- **A terminal is a kind of standard stream.** A stream the caller gives that the host finds is a terminal becomes a terminal link: it reads and writes as a pipe does, `fstat` gives a character device, and the socket calls are `ENOTSOCK`.
- **Its settings are the host terminal's,** read and written in Linux's form. `TCGETS` reads the host's settings and gives Linux's `struct termios`; `TCSETS`, `TCSETSW` and `TCSETSF` set the host's from Linux's, now, once the output is written, or once it is written and the input dropped; `TCFLSH` drops a queue. `TCGETS2` and `TCSETS2`, `TCSETSW2` and `TCSETSF2`, which glibc uses since 2.42, are the same calls with the speeds after the settings. Each flag and control character both systems have is mapped by a table; a bit the host has and Linux lacks, and the host's speeds, are kept as they were, and the speed reads as 38400. So the host's line discipline edits, echoes and converts as the program asked.
- **Its window size is the host terminal's,** read and set with `TIOCGWINSZ` and `TIOCSWINSZ`.
- **The foreground group is the world's.** `TIOCGPGRP` gives it, the first process's group at the start; `TIOCSPGRP` sets it to a group with a running process, else `EPERM`. `TIOCSCTTY`, `TIOCNOTTY`, `TCSBRK` and `TCXONC` succeed and do nothing: the terminal is the controlling terminal of the world's one session, and a write reaches it when it is made. `TIOCGSID` gives the first process's ID.
- **A caller sends a terminal's signals with a `Signaller`** given with `World::signalled_by`: `Interrupt` (`SIGINT`), `Quit` (`SIGQUIT`) and `WindowChanged` (`SIGWINCH`). The host sets the signal's bit in a word of the control block, and cuts short every thread's wait. The sentry takes the word at each call and as each wait ends, and sends each signal to every running process of the foreground group, as a timer's signal is sent.
- **The caller turns its keys into signals.** It reads the terminal's settings from its own side, and sends `Interrupt` for the interrupt key when `ISIG` is set, as a line discipline does; the host's own line discipline sends its signal to no process of the world.

## Consequences

**Positive**

- A shell, an editor or a prompt runs on a terminal the caller gives, sets it raw, reads its size, and takes the interrupt key and the window's changes.
- The host's line discipline does the terminal's work, so belljar keeps no copy of it.
- Any caller sends a world a terminal's signals, with or without a terminal.

**Negative**

- A signal from outside reaches a thread at its next system call or as its wait ends: a thread that computes and makes no call takes it only when it next calls. A caller's cancel still ends such a world.
- `SIGTSTP` and job control are not given: a world stops no process, so the suspend key is a byte the program reads.
- Cutting every thread's wait short makes a wait of a thread outside the foreground group end once with nothing for it, a wake its program may see.
- A terminal call that waits on the host, `TCSETSW` while the output is written, holds the links' lock meanwhile.
- Not verified: Linux and Windows hosts, which have no platform.

## Alternatives considered

- **A line discipline of belljar's own,** on a host terminal kept raw: it would find the interrupt key itself, but copies the editing, the echo and every conversion of a kernel's. Rejected for the host's.
- **The host's process made the terminal's session leader,** so its line discipline signals belljar's process, which sends the signal on. It needs a session and a controlling terminal of the host process for each run, and a signal handler in a library. Rejected: the caller already reads every key it writes.
- **The settings forwarded as the host's bytes.** The program would read the host's layout as Linux's. Rejected.
- **A signal delivered by interrupting the vCPU** (an interrupt the sentry takes while the program computes). It reaches a thread that makes no call, but needs an interrupt path in the sentry that nothing else uses yet. Rejected for now; the plan keeps it.
