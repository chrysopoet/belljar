# carboy open-question measurements

The ledgerbook specs behind what the open questions of carboy's [ADRs 0004 to 0009](../../../docs/adr/) found, and the decisions of [ADR k7qa](../../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md). The program is carboy's `crates/carboy-fs/measurements/layers/measure.rs`, built by each spec's setup; `make-trees.sh` makes the extra trees and images, and `remount.sh` detaches and attaches the disk image of the cold specs. Run them as [the folder above](../README.md#running-one) says. The results are in the ADRs.

| Spec | Measurement | Question |
|---|---|---|
| `sync-spec.toml` | `carboy-oq-sync` | What each way to sync a written image costs |
| `refresh-parts-spec.toml`, `refresh-spec.toml` | `carboy-oq-refresh-parts`, `carboy-oq-refresh` | Where the time of a refresh goes; racy files |
| `flat-spec.toml` | `carboy-oq-flat` | A refresh of 100,000 files in one folder |
| `journal-behind-spec.toml`, `journal-age-spec.toml` | `carboy-oq-journal-behind`, `carboy-oq-journal-age` | The cost of a replay, and how far back FSEvents keeps history |
| `layer-list-spec.toml` | `carboy-oq-layer-list` | Listing a folder through a layer |
| `renames-spec.toml` | `carboy-oq-renames` | Renames of folders in traced builds |
| `footprint-spec.toml` | `carboy-oq-footprint` | The footprint of a table built in a process |
| `host-scale-spec.toml` | `carboy-oq-host-scale` | The host's read against the number of files |
| `cold-read-spec.toml`, `cold-walk-spec.toml` | `carboy-oq-cold-read`, `carboy-oq-cold-walk` | Cold metadata, with the volume remounted |
| `order-spec.toml` | `carboy-oq-order` | The order of the data in a cold read |

The cold specs need `sudo -n purge`. `journal-age-spec.toml` names folders of this Mac's other projects, picked by the age of their last change: it holds the Mac's figures and is not reproducible elsewhere.
