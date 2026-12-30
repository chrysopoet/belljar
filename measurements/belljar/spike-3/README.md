# belljar spike 3

Step 3 of [belljar ADR 4bc4](../../../docs/adr/2026-12-09-124338-4bc4-belljar-product.md), recorded as [belljar ADR x397](../../../docs/adr/2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md). It is a copy of spike 1's program and sentry, changed for the probe, and it is thrown away when belljar starts the real crates.

| Part | Is |
|---|---|
| `guest/sentry.S` | The sentry at EL1, as spike 1's, plus a system call `0x1000 + n` that reads ID register `n` at EL1 and returns it |
| `guest/*.c`, `guest/*.S` | The guest programs, one for each command below |
| `src/lib.rs` | The layout of guest memory, the ELF loader and the page tables (4 KiB and 16 KiB granules), tested in `tests/tables.rs` |
| `src/vm.rs` | The run on Hypervisor.framework: the VM's stage-2 granule, the masks set on the vCPU before the first instruction, and the extra mappings |
| `src/main.rs` | The command: each subcommand runs one VM and prints one JSON object; `spike-3 --help` lists them |

Build, sign with the hypervisor entitlement, and test:

```sh
cargo build --release && codesign -s - -f --entitlements entitlements.plist target/release/spike-3
cargo test --release
```

| Command | Spec | Measures |
|---|---|---|
| `probe --row NAME` | `probe-spec.toml` | Which ID-register masks the hypervisor allows, read back from inside the guest |
| `probe --row baseline` | `pagesize-spec.toml` | The host's page size and the guest's granule support |
| `start` | `start-compare-spec.toml` | The start of a world that runs nothing, against gvx and the microVM |
| `start --guest G --ipa I --json` | `granule-start-spec.toml` | The start under each guest and stage-2 granule, and its exact peak footprint |
| `pages --guest G --ipa I` | `pages-spec.toml` | A 4 KiB page mapped at a 4 KiB boundary, under each guest and stage-2 granule |
| `touch --ipa I --stride S` | `touch-spec.toml` | A first write to 64 MiB of new guest memory under each stage-2 granule: time and footprint |
| `sve --claim C --enable E`, `control --enable E` | `sve-spec.toml`, `control-spec.toml` | One SVE instruction with the SVE claim and the access enable; an undefined instruction as the control |
| `sme --enable E` | `sme-spec.toml` | The host's SME readings and CPACR_EL1 read back |
| `sme-insn --enable E`, `sme-stream --enable E` | `sme-insn-spec.toml`, `sme-stream-spec.toml` | A plain SME instruction; RDVL inside streaming mode |
| `keep --enable E` | `keep-spec.toml` | Streaming mode and Z0 across 1000 calls the host answers |

Each spec's header says how to run it, from belljar's checkout.
