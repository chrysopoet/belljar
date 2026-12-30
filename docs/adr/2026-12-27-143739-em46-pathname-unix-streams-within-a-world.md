+++
id = "chrysopoet/belljar/em46"
area = "interfaces"
needs = ["chrysopoet/belljar/dpam", "chrysopoet/belljar/nz4h"]

[[claim]]
id = "c1"
text = "A pathname stream exchanges bytes and keeps its endpoint names through unlink and rebind"
check = "test crates/belljar-linux/tests/layer.rs::pathname_streams_keep_their_names_and_exchange_bytes"

[[claim]]
id = "c2"
text = "A listener bounds its queue, wakes epoll and drops pending streams on last close"
check = "test crates/belljar-linux/tests/layer.rs::a_listener_wakes_epoll_and_drops_queued_ends_on_last_close"
+++
# Pathname Unix streams within a world

## Context

A program can start a worker and give it a pathname for a private stream.
The worker needs to find that stream after exec. An unnamed socket pair
requires the parent to pass an open descriptor. A host listener would
expose a connection outside the world.

## Current State

- In a world with a writable layer, `bind` creates an `S_IFSOCK` node
  under the usual path and write rules. A listener owns its node number
  until the last close. Unlink removes the directory entry. Rebinding
  makes a new node. A stale node refuses connections.
- `listen` queues up to backlog plus one streams in arrival order.
  Each end uses one of the world's 64 link numbers, including an end
  waiting for acceptance. Each connection uses two pipes (ADR dpam).
  A full queue or an empty accept waits on the poll word, or returns
  `EAGAIN` for a nonblocking socket. The listener becomes readable
  when a connection arrives. Closing it releases queued ends.
- `accept` and `accept4` return a new description. Only `accept4`
  can set nonblocking and close-on-exec flags at creation. Both ends
  remember their local and peer addresses independently of unlink.
- An existing path resolves inside the world. For an unbound client
  only, a missing path or abstract address can still reach a configured
  boundary port (ADR nz4h). The caller decides every crossing.

## Consequences

Local listeners require no host socket. Abstract listeners and datagrams
remain unsupported. A sealed world without a boundary still refuses
`socket`. The two contract tests use a real layer and fake program memory.

For the process check, build Ampoule and its Belljar runner from the
same checkout and sign the runner as described in Ampoule's README.
Copy `crates/belljar-hvf/tests/fixtures/unix/main.go` into an empty
project directory and run the following there with that build on PATH.

```sh
printf 'memory_mib = 2048\ncpus = 2\ntoolchains = ["go@1.27.4"]\n' |
  ampoule vm run --init --workspace . --timeout 4m -- sh -c 'go run main.go'
```

Expect `/tmp/repro.sock`, then `ping pong` and exit zero. The child
dials the parent and checks its reply. The parent checks removal of the
socket path by Go's listener on close.
