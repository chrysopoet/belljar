---
number: 0059
title: "An image of up to 16 GiB, mapped at 4 GiB, with the program's mappings above it"
type: piece
status: Approved
date: 2026-12-11
amends: [0029, 0034]
needs: [0026, 0029, 0034, 0045]
---
# ADR 0059: An image of up to 16 GiB, mapped at 4 GiB, with the program's mappings above it

Approved by the owner on 2026-12-11.

## Context

The build gate of the sandbox design is a `cargo build` with its toolchain and userland from potion's packs. The userland now holds a C compiler and linker (potion's ADR 0009), and the root that holds it, the Rust pack and three projects is a carboy image of 1.22 GB (1,219,901,322 bytes). A world maps at most 1 GiB of image: the image is at `0x8000_0000`, in level 1 entry 2 alone, with the layer in entry 3 and the program's mappings from `0x1_0000_0000` ([ADR 0029](0029-program-memory-backed-on-first-touch.md), [ADR 0034](0034-processes-vfork-wait4-and-an-address-space-each.md)). [ADR 0044](0044-what-real-programs-found-signal-returns-device-reads-int-arguments-and-copies.md) already named an image over 1 GiB as something that stops the gate. A toolchain and a userland together pass 1 GiB as soon as either is a real one.

The image's entries are 2 MiB blocks in level 2 tables, one table for each GiB, in the first space's level 1 table; every space shares those entries (`shared_l1`). The physical address space is 36 bits; the pool is at `0x8_0000_0000` and takes up to 32 GiB.

**Order.** The code of this ADR was written before the ADR, which breaks the principle that an ADR is written first (general documentation rules). Found by `principles-check` on 2026-12-11; the decision is the one the code has, and the ADR is kept as the record of it.

## Decision

1. **The image is at `0x1_0000_0000` (4 GiB), in the guest's physical and virtual addresses alike, and is at most 16 GiB** (level 1 entries 4 to 19). It ends at `0x5_0000_0000`, below the pool. A larger image is refused before anything is mapped, as `ImageTooLarge`, as before.
2. **Its entries stay 2 MiB blocks in level 2 tables,** one table for each GiB of image, which every address space shares, as the 1 GiB image's did. A 1.22 GB image takes two tables; 16 GiB would take 16 of the 112. Level 1 blocks of 1 GiB would take none, but an address past the image's end in its last GiB would then be a fault of the machine's second stage, an error of the run, where now it is a fault the sentry answers. Rejected.
3. **The program's mappings start at the image's end, `0x5_0000_0000`,** up to below the stack, as before. The old image range, `0x8000_0000` to `0xC000_0000`, is left unused. The layer stays at `0xC000_0000`.
4. **The sentry's shared entries are the threads' stacks and pipes, the layer (3), the image (4 to 19) and the physmap.** The sentry's control check takes the image's length up to 16 GiB.
5. **No setting.** The limit follows from the layout.

### Criteria and how they are checked

| Criterion | Checked by | Result |
|---|---|---|
| An image of 16 GiB is mapped whole, a table for each GiB, nothing past it; one byte over 1 GiB takes a second table; one byte over 16 GiB is refused | `layout.rs` unit tests | pass |
| The ranges do not overlap: the program's below the layer, the layer below the image, the image ending where the window starts and below the pool | `layout.rs`'s compile-time checks | pass |
| A file that ends past the first GiB of a 1.25 GiB image reads whole, by mapping and by reading, with the host's bytes | `tests/large_image.rs` (ignored; about 5 s in release) | pass. Before this ADR the run is refused as `image_too_large` |
| Every earlier test, with the test programs that named the window's old start moved to the new one (`fork.c`, `threads.c`, `touch_big.c`) | `cargo test --workspace` | 374 pass |
| No cost where the image is read: the whole read of ws-100000 (the walk gate, at most 500,000 ticks) | ledgerbook `belljar-step-6f-image`, batch `20261211T120010-72d6`, 20 runs each, interleaved, debug | before (main, 8bfc261) median 486,944 ticks (481,069 to 507,896), after 487,556 (481,500 to 504,740): within the noise. The gate holds |
| A real build on an image over 1 GiB | The build gate from potion's packs on the 1.22 GB image (ADR 0060, which follows this one) | passes |

The walk gate on main alone, on the same machine before this work: median 485,469 ticks (480,659 to 499,078), n=20, `belljar-step-6f-walk`, batch `20261211T112618-55bb`. It meets the gate with about 3 % to spare, as [ADR 0058](0058-what-is-still-needed-after-the-cancel-and-the-schema-check.md), item 2, asked to know. The machine's load average was about 2.4, not idle.

## Consequences

- A world maps a toolchain and a userland in one image, up to 16 GiB.
- A program's mappings start at 20 GiB instead of 4 GiB. A program that asks for a fixed address between 4 and 20 GiB is refused, as one between 2 and 4 GiB was.
- **Not verified:** an image near 16 GiB on the hypervisor (the unit tests check its tables; the largest run was 1.25 GiB); Linux and Windows behaviour.

## Alternatives considered

- **Level 1 blocks of 1 GiB for the image.** No tables, but a read past the image's end in its last GiB becomes an error of the run (decision 2). Rejected.
- **Grow the image down from `0x8000_0000` and keep the window at 4 GiB.** Only 1 GiB more fits below the sentry's block. Rejected.
- **Several images, one for each pack, mapped at their own places.** The right shape for packs shared between worlds, but the layer is over one image, and a second image is a carboy question first. Kept for the deferred ADR.
- **Smaller packs** (no static libraries, no `lto-dump`). The pack would no longer be what the distribution installs, and a real userland would still pass 1 GiB soon. Rejected.

## Open questions

None.
