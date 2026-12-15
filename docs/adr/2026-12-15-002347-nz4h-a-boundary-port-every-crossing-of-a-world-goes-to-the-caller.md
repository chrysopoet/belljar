# ADR nz4h: A boundary port: every crossing of a world goes to the caller's port, which refuses by default

## Context

A world reaches nothing outside itself today. The sentry refuses every `socket` call that is not a pair inside the world with `EACCES` (`process.rs`), so a network socket is refused, and it answers only `AF_UNIX` pairs ([ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md): "it reaches nothing else"). A caller that must let a world reach a host port or a relay has no way to say so, so ampoule's belljar tier takes a world with a host, a host port or a socket to the microVM instead (ampoule's ADR kk9u). Closing that gap needs one way for a caller to decide each crossing, so the rule stays in one place and the default stays closed.

## Decision

- **Every crossing goes to a `Boundary` port the caller gives.** A crossing is a call that leaves the world: a connection to a network address, or to a host socket path. The sentry describes the crossing as data (`Crossing`: the kind, and the address or path as bytes) and asks the port. It decides nothing itself.
- **The default port refuses every crossing.** `Boundary` has a default implementation, `Closed`, which refuses. A caller that gives no port gets the behaviour of today: a network socket is refused with the same error as now (`EACCES`), so no existing run changes.
- **A caller's port answers in one of two ways:** `Allow`, which gives the sentry a connection it can pump bytes through, or `Refuse(errno)`, which the sentry returns to the program as that error. A port's refusal ends that call only; the world keeps running.
- **The port is given with the world,** `World::boundary(port)`, so `Platform::run` needs no new argument. Each platform adapter passes the port to the sentry unchanged; the port is the only path out.
- **Scope of this ADR:** network connections and host sockets. A terminal and a program outside the world are crossings too, and stay as the plan's `boundary-port` item until their own decisions are made.
- **Domain types only.** `Crossing`, `Refusal` and `Connection` are belljar's own types; no transport type crosses into the core.

## Consequences

- A caller can let a world reach a relay or a host port without belljar deciding the access.
- A world with no port is unchanged, so the existing tests and the consumer's behaviour hold.
- Every crossing is one call to one port, so the caller can log, count or refuse each one.
- The sentry gains a path to the host for each allowed connection; the pumping of bytes is new code in the sentry and in each platform adapter, and is the bulk of the work.

## Alternatives considered

- **The policy file lists the allowed addresses.** A world's policy belongs to its caller (ampoule's policy, its ADR nbn5); belljar would then decide access, which belljar does not do. Rejected.
- **A flag on `belljar run` per address.** Works for a person, not for a caller: a library would need the same rule in two places. Rejected for the port.
- **Refuse by a fixed errno for every crossing, with no port.** Keeps the default, but gives no way to allow anything. Rejected.
