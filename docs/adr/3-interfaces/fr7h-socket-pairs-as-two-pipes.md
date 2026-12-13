+++
id = "fr7h"
title = "Socket pairs over two pipes"
date = 2026-12-11
needs = ["dpam", "vaev", "synu"]
amends = ["dpam"]
supersedes = []

[[claims]]
id = "c1"
text = "A socket pair carries bytes both ways, as two pipes, for stream and seqpacket types"
check = "test crates/belljar-linux/tests/pipes.rs::a_socket_pair_carries_bytes_both_ways_as_two_pipes"

[[claims]]
id = "c2"
text = "socketpair checks its domain, type and flags, and socket is refused with EACCES"
check = "test crates/belljar-linux/tests/pipes.rs::socketpair_checks_its_arguments_and_gives_its_flags"

[[claims]]
id = "c3"
text = "A receive waits for the peer and ends with 0 when the peer closes"
check = "test crates/belljar-linux/tests/pipes.rs::a_receive_waits_for_the_peer_and_ends_when_the_peer_closes"

[[claims]]
id = "c4"
text = "A send to a closed peer is EPIPE and raises SIGPIPE unless MSG_NOSIGNAL is given"
check = "test crates/belljar-linux/tests/pipes.rs::a_send_to_a_closed_peer_is_epipe_and_raises_sigpipe_unless_asked_not_to"

[[claims]]
id = "c5"
text = "Flags a socket does not carry are refused, and socket calls on what is not a socket are ENOTSOCK"
check = "test crates/belljar-linux/tests/pipes.rs::a_socket_refuses_what_it_does_not_carry_and_what_is_not_a_socket"

[[claims]]
id = "c6"
text = "A socket has a socket stat, no name, and is not seekable"
check = "test crates/belljar-linux/tests/pipes.rs::a_socket_has_a_socket_stat_no_name_and_is_not_seekable"

[[claims]]
id = "c7"
text = "A socket is readable with bytes or once its peer is gone, and a poll waits for it"
check = "test crates/belljar-linux/tests/pipes.rs::poll_reports_a_socket_as_it_is"

[[claims]]
id = "c8"
text = "A duplicate keeps a pair open until its last name closes"
check = "test crates/belljar-linux/tests/pipes.rs::a_poll_waits_for_a_socket_and_a_duplicate_keeps_the_pair_open"

[[claims]]
id = "c9"
text = "A pair uses two pipes and gives them back when closed"
check = "test crates/belljar-linux/tests/pipes.rs::socket_pairs_use_two_pipes_each_and_give_them_back"

[[claims]]
id = "c10"
text = "A socket pair ends when the child execs and carries what it sent"
check = "test crates/belljar-hvf/tests/fork.rs::a_socket_pair_ends_when_the_child_execs_and_carries_what_it_sent"

[[claims]]
id = "c11"
text = "Round trips over a socket pair complete"
check = "test crates/belljar-hvf/tests/pipes.rs::round_trips_over_a_socket_pair_complete"
+++
# ADR fr7h: Socket pairs over two pipes

## Context

[ADR synu](synu-a-poll-that-waits-for-a-pipe.md) left the next call of the gate's trace: `socketpair`. `cargo` opens a pair of `AF_UNIX`, `SOCK_SEQPACKET | SOCK_CLOEXEC` sockets before it starts each process, and waits in `recvfrom` on one end. Until now `socketpair` is `EACCES` ([ADR dpam](dpam-descriptions-pipes-and-duplicates.md): "a world reaches no socket"), so the first process `cargo` starts fails.

Facts, from `strace -f` of the toolchain's own `cargo build --release --offline` in a Linux container on 2026-12-11 (28,822 lines, the same trace as ADR synu):

- Three `socketpair(AF_UNIX, SOCK_SEQPACKET|SOCK_CLOEXEC, 0, …)` and three `recvfrom(fd, …)` on one of its ends, each issued by the thread that then `clone`s the process (`fork`), with `recvfrom` waiting while the child runs `chdir` and `execve`. Both descriptors are close-on-exec, so the child's `execve` closes the child's ends, and the parent's `recvfrom` ends with 0 bytes, which is how it learns the `execve` worked. The trace has no child whose `execve` fails, so no message through the pair.
- No `sendto`, `sendmsg`, `recvmsg`, `shutdown`, `setsockopt` or `getsockopt` appears.

Facts read from the code and from Linux's manual on 2026-12-11:

- A pipe ([ADR dpam](dpam-descriptions-pipes-and-duplicates.md)) is a description with a ring of bytes, a count of readers and of writers, a wait word, and the answers of `poll`: it waits, wakes, hangs up and breaks as a connected pair does when one end closes. A socket pair is two of them, one for each direction.
- A world reaches no network and no other world. A pair made by `socketpair` is connected to its other end only, inside the world, so it adds no access.
- `recvfrom` of a connected socket sets the address length it was given to 0 when the peer has no name, and `sendto` with a destination on a connected stream or seqpacket socket is `EISCONN` (Linux's `unix_stream_sendmsg`).

## Decision

1. **A pair is two pipes.** `socketpair(AF_UNIX, type, 0, sv)` makes two pipes and two descriptions of a new kind, `Slot::Socket { rx, tx }`: one end reads `rx` and writes `tx`, the other the reverse. A description that is closed for the last time closes both its pipes' ends, as a pipe's does. So a read of a pair whose peer closed is 0, a send to one is `EPIPE` after `SIGPIPE` ([ADR vaev](vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md)), a read of an empty one waits for a write or the peer's close, and dups, `fork` and `execve`'s close-on-exec work as for any description.
2. **The arguments.** The domain is `AF_UNIX` (`EAFNOSUPPORT` for another); the type is `SOCK_STREAM` or `SOCK_SEQPACKET` with `SOCK_CLOEXEC` and `SOCK_NONBLOCK`; any other bit is `EINVAL`, any other type `ESOCKTNOSUPPORT`; the protocol is 0 (`EPROTONOSUPPORT`). A pair needs two free pipes (`ENFILE`), two descriptors and two descriptions (`EMFILE`). `socket` stays `EACCES`.
3. **The calls.** On a socket: `read`, `write` and `writev` as a pipe's; `recvfrom` and `sendto` with no address, as `read` and `write` with `MSG_DONTWAIT` and, for `sendto`, `MSG_NOSIGNAL` (no `SIGPIPE`); `recvfrom` sets an address length it was given to 0; `sendto` with a destination is `EISCONN`; any other flag is `ENOTSUP` (`MSG_PEEK`, `MSG_OOB`, `MSG_WAITALL`, `MSG_TRUNC`). `fstat` is a socket (`S_IFSOCK`, mode 0777), `lseek` and `pread` are `ESPIPE`, `FIONREAD` gives the bytes waiting, `getsockname` and `getpeername` give `AF_UNIX` and a length of 2 (no name). `fcntl` gives `O_RDWR`, and the size calls of a pipe are `EBADF`. `recvfrom` and `sendto` on a descriptor that is not a socket are `ENOTSOCK`, on one that is not open `EBADF`.
4. **Poll.** A socket is readable with bytes or with the peer gone (a read answers 0), writable with room, hung up with the peer gone. A poll that waits is woken by the changes of either pipe, as ADR synu says.
5. **Not carried, and said so:** message boundaries of `SOCK_SEQPACKET` (both types carry a stream of bytes, so a short `recvfrom` leaves the rest instead of dropping it, and two sends can be one receive); `SOCK_DGRAM`; `sendmsg`, `recvmsg` and so file descriptors in messages; `shutdown`, `setsockopt` and `getsockopt` (`ENOSYS`); a socket with a name, `bind`, `listen`, `connect` and `accept`. A program that needs one of these gets its error, not a wrong answer.

### Results

Measured on 2026-12-11 on the Apple M5 Pro with ledgerbook, the specs in `measurements/belljar/step-5l`, load average 3 to 4 from other work; the before is the merge of ADR synu (`8da820b`), built in a worktree, and interleaved with the after.

| Measure | Result | Batch |
|---|---|---|
| 2,000 round trips of one byte between two threads, release: over two pipes with `read` and `write`, and over a pair with `sendto` and `recvfrom` | pipes 439,999 ticks (272,993 to 482,484), 9.2 µs a trip; sockets 476,456 (396,371 to 484,908), 9.9 µs: within the noise | `20261211T031407-aad4` |
| The pipe calls before and after, release: 2,000 round trips, and 2,000 writes and reads of 4 KiB | round trips 469,767 (322,055 to 499,132) against 476,058 (368,056 to 484,886); writes and reads 21,909 against 22,281: within the noise | `20261211T031428-52b7` |
| The whole read of `ws-100000`, debug, 20 runs each | before 480,145 (476,357 to 483,792), after 480,754 (474,503 to 495,289): within the noise, and under the gate of 500,000 (ADR vaev decision 10) | `20261211T031432-a2a1` |
| `null_call`, `fstat`, `read_and_seek`, `open_close_in_folder`, 100,000 each, debug | each within the noise (`null_call` 62,584 against 61,603) | `20261211T031445-8aac` |

### Tests

- `tests/pipes.rs` of `belljar-linux`, 8 new tests: a pair carries bytes both ways, for both types, and a direction is its own; the arguments and the flags (close-on-exec and non-blocking, `O_RDWR`), and `socket` still refused; a `recvfrom` waits for the peer and ends with 0 when the peer closes; a send to a closed peer is `EPIPE`, with `SIGPIPE` unless `MSG_NOSIGNAL` (the default action ends the process, ignored it is dropped); what is not carried and what is not a socket; the stat, `lseek`, `FIONREAD` and the empty name; `ppoll` of a pair, with it waiting and woken, and a duplicate keeping the pair open until its last name closes; 15 pairs use the 31 pipes, the 16th is `ENFILE`, and a closed pair gives its pipes back. The random calls of `tests/properties.rs` include `socketpair`, `sendto`, `recvfrom`, `getsockname` and `ppoll`.
- `tests/fork.rs` of `belljar-hvf`, from `fork.c`: `cargo`'s channel as it is in the trace: a parent that forks, closes its copy of the child's end and waits in `recvfrom`, reads 0 when the child's `execve` closes the child's ends; then a child that sends four bytes and ends, read, then 0. `tests/pipes.rs`: 1,000 round trips over a pair.

Not verified: a real `cargo` over this channel (the build gate is a later ADR); Linux's own socket conformance tests (deferred with conformance); Windows behaviour (crosscheck only builds and lints).

## Consequences

- `cargo` can start a process: its `socketpair`, its wait in `recvfrom`, and the end of it at the child's `execve`.
- A pair costs two of the 31 pipes, so a world has at most 15 at once. `cargo` has one open at a time for each process it is starting.
- Message boundaries are lost: a program that relies on one send being one receive (a datagram protocol over `SOCK_SEQPACKET`) gets a stream. That is the cost of the simple form, and a pipe of messages is the change if a program needs it.
- A socket with a name, and the network, stay out of reach.

## Alternatives considered

- **A new kind of ring with message boundaries.** Right for `SOCK_SEQPACKET`; a second implementation of a ring, a second set of waits and wakes, and nothing in the gate's trace needs the boundaries. Left for a program that does.
- **Keep `socketpair` as `EACCES`.** `cargo` does not start a process without it.
- **One pipe for both directions.** A pipe has one reader end and one writer end; two directions need two.
