# ADR nz4h: A boundary port: every crossing of a world goes to the caller's port, which refuses by default

## Context

A world reaches nothing outside itself today. The sentry answers a socket of its own pairs (`AF_UNIX`) inside the world, and refuses every other `socket` call with `EACCES` ([ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md): "it reaches nothing else"). A caller that must let a world reach a relay or a host port has no way to say so, so ampoule's belljar tier takes a world with a host, a host port or a socket to the microVM (ampoule's ADR kk9u). Closing that gap needs one way for a caller to decide each crossing, so the rule stays in one place and the default stays closed.

## Decision

- **Every crossing goes to a `Boundary` port the caller gives.** A crossing is a socket call that leaves the world: a socket of any family other than the world's own pairs. The sentry does not answer it. It forwards the call to the host, which asks the port with `Crossing::Socket { domain, kind, protocol }`, the arguments as the program gave them. Nothing else decides a crossing.
- **The default port refuses every crossing.** `Closed` refuses with `EACCES`, which is what a world with no port gets today, so no existing run changes.
- **A port's answer reaches the program.** `Decision::Refuse { errno }` makes the call return `-errno`, and the world keeps running. `Decision::Allow` makes the call return `-ENOSYS`: the socket an allowed crossing makes is not carried yet, and the program is told so rather than given a socket that does not work. Carrying it is the later part of this port (item `boundary-port` of the plan).
- **The port is given with the world,** `World::boundary(port)`; the default is `Closed`. A world keeps its port when it is cloned.
- **Scope:** socket calls. A connection, a terminal and a program outside the world are crossings too; each is decided when it is built, and until then the sentry refuses it as today.
- **Domain types only.** `Crossing`, `Decision` and `Port` are belljar's own types in the core crate; no transport type crosses into it.

## Consequences

- A caller can decide a world's socket crossings without belljar deciding access.
- A world with no port is unchanged, so the existing tests and the consumer's behaviour hold.
- Each crossing is one call to one port, so the caller can log, count or refuse it.
- The host carries each forwarded socket call, so a socket call costs a host call, not a sentry answer; no run makes one today.
- Not verified: Linux and Windows, where belljar has no platform.

## Alternatives considered

- **One crossing per kind: a connection to an address, a host socket by path.** A connection needs a socket first, so the first call that can be decided is the socket call itself. The kinds are chosen when the connection is carried. Rejected for now.
- **The policy file lists the allowed addresses.** A policy says what a caller allows, and belljar would then decide access, which it does not do. Rejected.
- **A flag on `belljar run` per address.** Works for a person, not for a caller: a library would need the same rule in two places. Rejected for the port.
- **Refuse every socket with a fixed error, and no port.** Keeps the default, but gives no way to allow anything. Rejected.
