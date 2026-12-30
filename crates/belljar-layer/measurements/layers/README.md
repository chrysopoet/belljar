# Layers

Measure composing, forking and reading layers. Use the prepared trees described in each specification and check that every layer produces the expected files.

From the package root, check the Rust targets with `cargo check --offline --example fork --example measure --example session --example tree`.

From the repository root validate each spec, starting with `ledgerbook spec check crates/carboy-fs/measurements/layers/compose.toml`. Review inputs and limits before running. Keep run data in Ledgerbook.

## Repeated misses

Use the Carboy cold build recipe in Belljar at `01c0b09`, under
`crates/belljar-hvf/measurements/worlds`. Export `V` for the private
case-sensitive volume and `D` for the three signed binaries. Vendor the
workspace with host Cargo 1.100.0. Use the root digest in `misses.toml`.
Build Belljar against this Carboy library for each configuration.

* Save the original CLI as `$D/ordered`.
* For `$D/larger`, multiply both array lengths in the sentry's static
  MISSES declaration by four. Keep the original constructor.
* For `$D/distinct`, leave both lengths unchanged and replace the
  sentry's `ReadSet::new` with `ReadSet::distinct`.

Check that `misses.sh invalid` exits 2 and a distinct trial returns
status zero and a complete set. Run `ledgerbook spec run
crates/carboy-fs/measurements/layers/misses.toml` from the repository root.
Allow 15 fresh guests up to a minute each. Compare completeness and
occupied slots after two consecutive builds. The ordered count saturates
at capacity. Distinct slots count hashes, so two names with the same hash
occupy one slot. A full table may require probing every slot. Callers must
check completeness after writers stop and recheck all paths on overflow.

On Apple silicon, project Ledgerbook batch `20261227T080359-61d2` recorded
947 entries in all 15 trials. All five original buffers filled at 8,192
slots and reported incomplete. The larger table held 11,407 ordered misses
and the distinct table held 2,184 hashes, both complete in every trial.
Choose distinct tracking when order and frequency are unnecessary. It
keeps the 64 KiB table. Timing ranges overlap. The tree differs from the
earlier cold build fixture and these counts cover two builds.

## Large cache

Start at the Carboy root on APFS with an empty private scratch directory
in `LARGE_CACHE`, at least 64 GiB free, jq and zsh. Use a single reader.
Budget 15 trials of up to 90 seconds each. No cache eviction is requested.
Create 128 allocated files with different headers and 64 MiB apiece.

```zsh
set -eo pipefail
cargo build --release --example measure --locked --offline
d=${LARGE_CACHE:?}
m=target/release/examples/measure
mkdir "$d/tree"
(
  cd "$d/tree"
  mkfile 64m shard-{001..128}
  for f in shard-*; do
    printf '%s' "$f" | dd of="$f" conv=notrunc 2>/dev/null
  done
)
cp -cpR "$d/tree" "$d/edited"
printf '\001' | dd of="$d/edited/shard-001" bs=1 seek=67108863 conv=notrunc 2>/dev/null
cp -cpR "$d/tree" "$d/mutable"
"$m" refresh "$d/tree" "$d/line"
"$m" refresh "$d/mutable" "$d/seed"
BASE_TREE=$("$m" pack "$d/tree" "$d/base.img" | jq -er .digest)
EDITED_TREE=$("$m" pack "$d/edited" "$d/edited.img" | jq -er .digest)
export BASE_TREE EDITED_TREE
spec=crates/carboy-fs/measurements/layers/large-cache
sh "$spec.sh" unchanged
sh "$spec.sh" changed
if BASE_TREE=wrong sh "$spec.sh" unchanged; then exit 1; else test $? = 4; fi
ledgerbook spec run "$spec.toml"
```

Compare `operation`, the helper’s internal interval. Each pack walks,
hashes and writes the full image. Both refreshes walk the folder without
a journal. The changed trial flips one byte before timing starts. Each
refresh starts with a private copy of its saved line. Copying the source
after saving the line changes file identities and forces a different test.
The controls compare content digests against fresh packs and require the
changed refresh to read one file. Image size is the logical output length.
Actual device traffic and cold reads of model weights remain unmeasured.

On Apple silicon, project Ledgerbook batch `20261227T083243-0302`
completed five trials per operation with both expected tree digests.

| Operation | Median ms | Range ms | New image bytes |
|---|---:|---:|---:|
| Full pack | 16700.739 | 16614.465–16921.872 | 8589967360 |
| Unchanged refresh | 1.431 | 1.349–1.559 | 0 |
| One changed file | 130.776 | 129.817–133.933 | 67141632 |

The changed refresh read one 64 MiB shard even though only one byte
changed. Replacing the whole source directory would invalidate the
identity comparison. A control that did so reread all 128 files.

## Image lookups and repeated content

Set `TMPDIR` to an empty private scratch directory with 256 MiB available.
From the repository root build with
`cargo build --offline --locked --release --example image_index`.
Run `target/release/examples/image_index repeated shared` and
`target/release/examples/image_index unique direct`. Require both to pass.
Use `repeated stale` to redirect the edited file to a previous duplicate.
It must fail with “redirected read differs after mutation”.
Then run `ledgerbook spec run crates/carboy-fs/measurements/layers/image-index.toml`.
Allow 28 trials of up to 20 seconds each.

Each operation visits 2,048 files in a synthetic 32 MiB image. Rewrite
one file without changing its metadata and rebuild the image. Compare
all bytes and all row numbers. Both lookup and payload read order are
reversed in the groups ending in `shared`.

* `build` constructs a supplementary hash table keyed by parent number
  and borrowed name. Both paths start with the parent entries available.
  Compare `direct` (find_child) with `indexed`, including `build` for one pass.
* `duplicate` counts equal payload bytes beyond the first copy. `reuse`
  groups entries by stored digest and checks candidate bytes for equality.
  The `read` and `shared` phases copy into separate buffers using row
  numbers selected before timing. The second uses one owner per payload.
  This estimates potential savings without changing the image format.
* `extent` reads the same bytes from a freshly written and checked
  ExtentFile, allocating a vector for each extent. This separate phase
  includes file reads and allocations. It excludes creation and validation.
  Compare like operations across payload sets and check both orders before
  drawing conclusions. All phases use warm data.

Project Ledgerbook batch `20261227T084124-2672` completed all 28
trials on Apple silicon. Ranges below span the four group medians.
The extra index took 37.9–40.6 µs to construct. Its lookup pass took
32.7–36.3 µs against 70.7–73.9 µs for find_child. Building it absorbs
about one pass of savings even with parent and entry lists already
available. Extent reads took 5.58–5.93 ms.

The repeated case had 32,489,472 duplicate bytes after mutation. Copying
through shared owners took 2.02–2.24 ms against 2.58–2.65 ms directly.
Grouping and confirming contents took another 0.79–0.80 ms. The unique
case had no duplicates and the faster copy path changed with order.
Keep the current reader pending a workload that reuses the auxiliary
structures. These phase medians do not establish end-to-end savings.
