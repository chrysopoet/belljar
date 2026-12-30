+++
id = "chrysopoet/belljar/nz4h"
area = "interfaces"
needs = ["chrysopoet/belljar/4bc4", "chrysopoet/belljar/x397"]

[[claim]]
id = "c1"
text = "The default boundary port refuses every crossing with EACCES"
check = "test crates/belljar/tests/boundary.rs::closed_refuses_every_crossing_with_eacces"

[[claim]]
id = "c2"
text = "A sealed world with no port refuses socket with EACCES"
check = "test crates/belljar-hvf/tests/boundary.rs::a_world_with_no_port_makes_no_socket"

[[claim]]
id = "c3"
text = "A connection the port allows is carried both ways over the host stream, and the port sees its address"
check = "test crates/belljar-hvf/tests/boundary.rs::a_connection_the_port_allows_is_carried_both_ways"

[[claim]]
id = "c4"
text = "A connection to an external Unix socket path is a crossing the port decides and carries"
check = "test crates/belljar-hvf/tests/boundary.rs::a_unix_socket_path_is_a_crossing_too"

[[claim]]
id = "c5"
text = "The port's refusal reaches the program's connect as -errno"
check = "test crates/belljar-hvf/tests/boundary.rs::the_ports_refusal_reaches_connect"

[[claim]]
id = "c6"
text = "A non-blocking link reads EAGAIN before its answer, and ppoll waits until the answer comes"
check = "test crates/belljar-hvf/tests/boundary.rs::a_non_blocking_link_waits_in_ppoll_until_its_answer_comes"

[[claim]]
id = "c7"
text = "An edge-triggered epoll entry of a link reports the answer once it comes"
check = "test crates/belljar-hvf/tests/boundary.rs::an_edge_triggered_epoll_entry_reports_the_answer_once_it_comes"

[[claim]]
id = "c8"
text = "getpeername gives the address the program connected to"
check = "test crates/belljar-hvf/tests/boundary.rs::getpeername_gives_the_address_the_program_connected_to"

[[claim]]
id = "c9"
text = "A write after shutdown of the writing side is EPIPE"
check = "test crates/belljar-hvf/tests/boundary.rs::a_write_after_shutdown_is_epipe"

[[claim]]
id = "c10"
text = "A world keeps its port when it is cloned, and two worlds share a port only when it is the same one"
check = "test crates/belljar/tests/boundary.rs::a_world_keeps_its_port_when_it_is_cloned_and_equal_ports_are_the_same_one"

[[claim]]
id = "c11"
text = "A link carries the host stream it was made from"
check = "test crates/belljar/tests/boundary.rs::a_link_carries_the_hosts_stream_it_was_made_from"

[[claim]]
id = "c12"
text = "The host reads a Unix path to its first zero and keeps an abstract name's bytes"
check = "test crates/belljar-hvf/src/links.rs::a_unix_path_ends_at_its_first_zero_and_an_abstract_name_keeps_its_bytes"

[[claim]]
id = "c13"
text = "An edge-triggered entry for a link's input and output, reported writable first, reports the answer that comes after a read that found nothing"
check = "test crates/belljar-hvf/tests/boundary.rs::an_edge_triggered_entry_reported_writable_reports_the_answer_that_comes_after"

[[claim]]
id = "c14"
text = "An edge-triggered entry reports data that comes on a link after a read shorter than asked, with the set looked at before that read and the data there before the next wait"
check = "test crates/belljar-hvf/tests/boundary.rs::an_edge_triggered_entry_reports_data_that_comes_after_a_short_read"
+++
# A boundary port: every crossing of a world goes to the caller's port, which refuses by default

## Context

A world reached nothing outside itself: the sentry answered a socket of its own pairs (`AF_UNIX`) inside the world and refused every other `socket` call with `EACCES` ([ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md): "it reaches nothing else"). A caller that must let a world reach a relay, a port on the host or a host socket had no way to say so. A sandbox product with a relay for its network sends such a world to a VM with a kernel instead. Closing that gap needs one way for a caller to decide each crossing, so the rule stays in one place, the default stays closed, and the program sees an ordinary socket.

## Current State

- **Every crossing goes to a `Boundary` port the caller gives,** `World::boundary(port)`. A crossing is a stream connection a program makes: its `connect`, with the address as `Crossing::Connect { address }`, an `Address::Inet { ip, port }` or an `Address::Unix { path }`. Nothing else decides one.
- **The port answers with a link or a refusal.** `Decision::Link(link)` is a connected stream on the host, made by the port from a `UnixStream` or a `TcpStream`; the program's socket is carried over it, byte for byte. `Decision::Refuse { errno }` makes `connect` return `-errno`, and the world keeps running.
- **A closed port refuses every crossing.** A sealed world without a port returns `EACCES` from `socket`. A world with a layer also supports local pathname streams (ADR em46). A connection to an existing layer entry stays inside the world.
- **The sentry keeps the socket; the host does its I/O, never waiting.** For an external connection, the program's `socket` of `AF_INET`, `AF_INET6` or `AF_UNIX`, `SOCK_STREAM`, is a link, one of 64 a world may have. Its reads, writes, `shutdown`, `getpeername`, `FIONREAD` and readiness are host calls on the link's stream, which is non-blocking on the host and raises no signal there. A call that must wait waits on the host for the link or for anything a `poll` waits for, and is asked again, so `poll`, `ppoll`, `pselect6`, epoll (edge-triggered as well) and non-blocking sockets behave as on Linux. A link's change counter moves, and a waiting `poll` looks again, when a read or a write finds nothing to do or does less than it asked: a read shorter than asked took what was there, so the next data is an edge, as an async runtime that reads once expects. Blocking stays the sentry's decision, and a signal or the world's end cuts a wait short as it cuts a futex wait.
- **Only what a program's stream needs.** `MSG_PEEK`, `MSG_DONTWAIT` and `MSG_NOSIGNAL`; `getsockopt` of the socket's type, family, error and buffers; every `setsockopt` taken with no effect, as options are the host stream's. No datagram socket, no `listen` or `accept`, no `sendmsg` or `recvmsg`: none is needed to reach a relay or a host port, and each is refused rather than guessed.
- **A deterministic world makes no external connections.** An external `connect` is `EACCES`, as a link's timing is the host's.
- **Domain types only.** `Crossing`, `Address`, `Decision`, `Link` and `Port` are belljar's own; the host stream is a descriptor, never a transport type of a caller.
- **A terminal and a program outside the world are crossings too.** Each is decided when it is built; until then the sentry refuses it as before.

## Consequences

- A caller lets a world reach a relay, a host port or a host socket by giving a port that maps the address to a stream it opens; belljar decides no access.
- A closed port still permits local pathname streams inside a writable world (ADR em46).
- The caller can log, count or refuse each external connection at the port.
- A read or a write of a link is a host call, and a wait for a link is a `poll` on the host; a link's round trip is the host's plus a call's exit.
- A clone keeps its snapshot's port flag but starts with no link: a link is the host's, and a snapshot keeps the world, not the host.
- Not verified: Linux and Windows, where belljar has no platform.

## Alternatives considered

- **The crossing at `socket`, with no address.** Built first: the port could only say yes or no to a family, and a socket it allowed had nothing to carry. Replaced by the crossing at `connect`.
- **A host thread that pumps the link into a pipe of the world,** so the socket is a socket pair inside. Every wait and `poll` would come for free, but the host would write the sentry's pipes, which only the sentry's lock guards, from outside it. Rejected for host calls under the sentry's control.
- **The policy file lists the allowed addresses.** belljar would then decide access, which it does not do. Rejected.
- **A flag on `belljar run` per address.** Works for a person, not for a caller: a library would need the same rule in two places. Rejected for the port.
- **A link's change counter moved only by a read or a write that finds nothing to do.** A runtime that stops reading at a short read, as tokio does, waited for an edge that never came: an HTTPS download through the world's relay stalled until the relay dropped the connection. Rejected for a move at a short read or write too.
