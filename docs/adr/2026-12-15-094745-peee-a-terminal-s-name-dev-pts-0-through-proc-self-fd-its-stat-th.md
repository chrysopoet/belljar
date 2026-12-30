+++
id = "chrysopoet/belljar/peee"
area = "interfaces"
needs = ["chrysopoet/belljar/hku3"]

[[claim]]
id = "c1"
text = "A terminal's descriptor links to /dev/pts/0 under /proc/self/fd, its stat through the descriptor, an empty path and the name agree on device, inode and device number 136:0, statx gives that number, /dev/tty opens the terminal again, and with no terminal open neither name is there"
check = "test crates/belljar-linux/tests/terminal.rs::a_terminal_is_named_dev_pts_0_and_its_name_is_its_descriptors"

[[claim]]
id = "c2"
text = "On a pseudo-terminal of the host, a program finds its terminal's name as ttyname does, /dev/pts/0, and opens /dev/tty, on which TCGETS answers"
check = "test crates/belljar-hvf/tests/terminal.rs::a_program_finds_its_terminals_name_and_opens_dev_tty"
+++
# A terminal's name: /dev/pts/0 through /proc/self/fd, its stat the descriptor's, and /dev/tty

## Context

- Read on 2026-12-15: a terminal the caller gives answers Linux's terminal calls ([ADR hku3](2026-12-15-020854-hku3-a-terminal-the-caller-gives-linux-s-terminal-calls-answered.md)), but it has no name. `tty` says `not a tty`, and a program that opens `/dev/tty` to ask for a password finds nothing.
- glibc's `ttyname` and musl's both read the link `/proc/self/fd/N`, then `stat` the path it names and take it only when its device, inode and device number are those `fstat` gives for the descriptor. glibc then searches `/dev/pts` and `/dev` when the link is missing.
- On Linux the first pseudo-terminal is `/dev/pts/0`: a character device of `devpts`, inode 3, device 136:0.
- A world has no `/dev` of its own beyond the devices the sentry answers by name (`/dev/null` and the others), and no `/proc/self/fd`.

## Current State

- **A terminal the caller gives is `/dev/pts/0`,** whichever of the host's it is, and every terminal stream of the world has that one name.
- **`/proc/self/fd/N` reads as `/dev/pts/0`** for a descriptor `N` that is a terminal. Any other descriptor's entry is left to the other calls, as before.
- **The terminal's `stat` is the same through its descriptor and its name:** `devpts`'s device, inode 3, a character device with mode 0620, device 136:0. `statx` gives the device numbers too.
- **`/dev/pts/0` and `/dev/tty` name the terminal while the running process has one open.** `stat` and an access check answer for it, and an open gives a new descriptor of the terminal's description, as `dup` does. With no terminal open, both are the image's paths, which a world's image does not hold.

## Consequences

**Positive**

- `tty` prints `/dev/pts/0`, and a program finds its terminal by `ttyname` and opens `/dev/tty` for a prompt, with glibc or musl.
- The answer is the sentry's: nothing of the host's terminal names crosses into the world.

**Negative**

- An open of `/dev/tty` shares the description of the terminal's descriptor, so `O_NONBLOCK` set on one is set on the other. On Linux each open is a description of its own.
- Two terminals the caller gives have the same name.
- The folders `/dev/pts` and `/proc/self/fd` are not listed: a program that lists them to find its terminal finds nothing.
- Not verified: Linux and Windows hosts, which have no platform.

## Alternatives considered

- **The host terminal's own name,** such as `/dev/ttys003`. It shows a path of the host's, and a world has no device of that name. Rejected.
- **A number for each terminal stream,** `/dev/pts/0` to `/dev/pts/2`. One host terminal given as three streams would read as three terminals, which `ttyname` compares and a shell shows. Rejected for one name.
- **A description of its own for each open of `/dev/tty`.** A link has one description, and closing the last of it closes the host's stream: a second description would need the link counted apart. Rejected until a program shows the difference.
