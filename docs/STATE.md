# State: src

Stage: public.

## Architecture
- `chrysopoet/vm/linux-runtime-and-boundary` [interfaces]: Linux Runtime, Concurrency, Terminals, In-World Sockets, and Boundary Port — **Programs, ELF loading, and processes:** A single `no_std`, zero-allocation ELF loader (`poet-vm-linux/src/elf.rs`) serves both the host (initial launch) and the sentry (`execv...
- `chrysopoet/vm/memory-layers-and-resets` [data]: Guest Memory Pool, Copy-on-Write Layers, File Mappings, and Kept-Platform Resets — **2 MiB guest memory pool with give-back and peak reporting:** The sentry block (2 MiB at `0x4000_0000`) holds sentry code, page tables, control/result blocks, and stack. The gu...
- `chrysopoet/vm/process-vm-architecture` [product]: Process VM Architecture, Sentry Ring, Consolidated Image Crates, and Runner — **No-guest-kernel process VM:** `poet-vm` runs an untrusted aarch64 Linux program in a hardware-isolated virtual machine without booting a guest kernel. A small `no_std` sentry ...
- `chrysopoet/vm/security-hardening` [design]: Security Hardening: Fuzzing, Hardware Page Protections, App Sandbox Runner, and Threat Model — **Continuous fuzz targets and deterministic regression suites:** `cargo-fuzz` / libFuzzer targets under `fuzz/fuzz_targets/` cover all four untrusted input boundaries: `fuzz_sys...
- `chrysopoet/vm/snapshots-clones-and-determinism` [design]: Snapshots, Copy-on-Write Clones, Determinism, and World Priority — **Running-world snapshots and private CoW clones:** `Platform::snapshot(world, path)` runs a world until it blocks reading `stdin` with no input remaining, then serializes its e...

## Plan
- Ready: chrysopoet/vm/fork-memory-of-a-pack, chrysopoet/vm/snapshot-in-command

## Open Questions
- Q1, Q2, Q8

