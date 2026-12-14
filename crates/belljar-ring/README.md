# belljar-ring

The layout of the ring that the sentry writes write requests into and the host answers from, shared by both sides so it is written once ([ADR zyq4](../../docs/adr/2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md)).

- **Depends on:** nothing. It is `no_std` and uses `core` only, so the guest's sentry and the host adapter can both take it.
- **Owns:** the word offsets of the ring, the control field that turns it on, the claim rule (a request is claimed by compare-and-swap from `seq - 1` to `seq`), and the decoding of a write request with its checks (`write_call`, `request`).
- **Errors:** `Error` names each refusal: `NotAWrite`, `BadDescriptor`, `BadBuffer`. A malformed record is an error, never a panic.
- **Tests:** unit tests for the claim and the decoding, and a doc test.

The layout constants are the public items of the crate; the module's documentation is the reference.
