//! The program behind the measurement of a long session of forks under a disk budget, run by the
//! ledgerbook spec beside it (`session.toml`). It prints one JSON object on standard output.
//!
//! ```text
//! session --how none|collect --kept-mib M --rounds R --branches N --headroom-mib H --dir DIR
//!         [--write-kib K]
//! ```
//!
//! A `LayerTree` (ADR e86t) over the image of an empty folder starts with a trunk of `M` files of
//! 1 MiB. Each of `R` rounds forks `N` branches from the trunk, gives each a file of `K` KiB of its
//! own and flushes it, then adopts the first branch as the trunk. The budget is `M + H` MiB. With
//! `collect`, each round then asks `LayerTree::collectable` for what to discard to keep the tree
//! within the budget, and discards it; with `none`, nothing is discarded. After each round the
//! used bytes of the volume that holds `DIR` are read. `peak_disk_mib` is their largest growth
//! over a round, from before the trunk was made, `peak_over_budget_mib` that less the budget,
//! `peak_counted_mib` the largest total the tree counted, `collect_ms` the median time of a
//! round's collection and discards, and `layers_left` the layers at the end. `ok` says that the
//! trunk is the last branch adopted, no file is a stray, and, with `collect`, that every round
//! fitted. macOS only.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("session: macOS only");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
fn main() {
    mac::main();
}

#[cfg(target_os = "macos")]
mod mac {
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    use belljar_image::layer::Capacity;
    use belljar_layer::{LayerFile, LayerTree, MappedImage, Sharing, snapshot_with};

    const MIB: f64 = 1024.0 * 1024.0;

    /// The capacity of every layer: room for the trunk and every round's writes over it.
    const CAPACITY: Capacity = Capacity {
        entries: 4096,
        path_bytes: 128 * 1024,
        extents: 16384,
        data_pages: 32768,
    };

    fn arg(words: &[String], name: &str) -> Option<String> {
        words
            .iter()
            .position(|w| w == name)
            .and_then(|i| words.get(i + 1).cloned())
    }

    fn number(words: &[String], name: &str, default: u64) -> u64 {
        arg(words, name).map_or(default, |n| {
            n.parse()
                .unwrap_or_else(|_| panic!("{name} takes a number"))
        })
    }

    fn used_bytes(path: &Path) -> u64 {
        use std::os::unix::ffi::OsStrExt;
        // SAFETY: a plain call with no pointer.
        unsafe { libc::sync() };
        let c = std::ffi::CString::new(path.as_os_str().as_bytes())
            .expect("valid layer measurement requires this step");
        let mut s: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: a valid C string and a statfs buffer.
        assert_eq!(unsafe { libc::statfs(c.as_ptr(), &mut s) }, 0, "statfs");
        (s.f_blocks - s.f_bfree) * u64::from(s.f_bsize)
    }

    fn load_1m() -> f64 {
        let mut l = [0f64; 3];
        // SAFETY: a buffer of three doubles.
        unsafe { libc::getloadavg(l.as_mut_ptr(), 3) };
        l[0]
    }

    fn put<M: AsRef<[u8]> + AsMut<[u8]>>(
        layer: &mut LayerFile<'_, '_, M>,
        name: &str,
        data: &[u8],
    ) {
        layer
            .apply(|l| l.create_file(name.as_bytes(), 0o644, 1))
            .unwrap_or_else(|e| panic!("session create {name}: {e:?}"));
        layer
            .apply(|l| l.write(name.as_bytes(), 0, data, 1).map(|_| ()))
            .unwrap_or_else(|e| panic!("session write {name}: {e:?}"));
    }

    struct Session {
        how: String,
        kept_mib: u64,
        rounds: u64,
        branches: u64,
        headroom_mib: u64,
        write_kib: usize,
    }

    pub fn main() {
        let words: Vec<String> = std::env::args().skip(1).collect();
        let how = arg(&words, "--how").expect("--how none|collect");
        assert!(
            how == "none" || how == "collect",
            "--how takes none or collect"
        );
        let session = Session {
            how,
            kept_mib: number(&words, "--kept-mib", 1),
            rounds: number(&words, "--rounds", 1).max(1),
            branches: number(&words, "--branches", 1).max(1),
            headroom_mib: number(&words, "--headroom-mib", 64),
            write_kib: number(&words, "--write-kib", 256) as usize,
        };
        let dir = PathBuf::from(arg(&words, "--dir").expect("--dir DIR"));
        let run = dir.join(format!("session-{}", std::process::id()));
        std::fs::create_dir_all(run.join("empty"))
            .expect("valid layer measurement requires this step");
        let load = load_1m();
        let out = measure(&run, &session);
        let _ = std::fs::remove_dir_all(&run);
        println!("{out}, \"load_1m\": {load}}}");
    }

    fn measure(run: &Path, s: &Session) -> String {
        let image_path = run.join("empty.img");
        snapshot_with(
            &belljar_layer::walk::DirSource::new(run.join("empty")),
            &image_path,
            1,
        )
        .expect("valid layer measurement requires this step");
        let mapped =
            MappedImage::open(&image_path).expect("valid layer measurement requires this step");
        let image = mapped.image();
        let layers = run.join("layers");
        let tree =
            LayerTree::open(&layers, &image).expect("valid layer measurement requires this step");
        let budget = (s.kept_mib + s.headroom_mib) << 20;
        let used0 = used_bytes(run);

        let mut trunk = tree
            .create("start", CAPACITY, 64)
            .expect("valid layer measurement requires this step");
        let mut data = vec![0u8; 1 << 20];
        for i in 0..s.kept_mib {
            data.fill(i as u8);
            put(&mut trunk, &format!("kept{i}.bin"), &data);
        }
        trunk
            .flush()
            .expect("valid layer measurement requires this step");
        drop(trunk);

        let mut ok = true;
        let mut peak_disk = 0u64;
        let mut peak_counted = 0u64;
        let mut collect_ms = Vec::new();
        let mut trunk = "start".to_string();
        let mut write = vec![0u8; s.write_kib * 1024];
        for r in 0..s.rounds {
            for b in 0..s.branches {
                let name = format!("r{r}b{b}");
                let (mut layer, sharing) = tree.fork(&trunk, &name, 64).unwrap_or_else(|error| {
                    let message = format!(
                        "session fork round={r} branch={b} parent={trunk} child={name}: {error:?}"
                    );
                    // Failed runs retain their directory even when the runner drops stderr.
                    eprintln!("{message}");
                    if let Err(e) = std::fs::write(run.join("failure.txt"), &message) {
                        eprintln!("saving fork failure: {e}");
                    }
                    std::process::exit(1)
                });
                ok &= sharing == Sharing::Shared;
                write.fill((r * s.branches + b) as u8);
                put(&mut layer, &format!("{name}.bin"), &write);
                layer
                    .flush()
                    .unwrap_or_else(|e| panic!("session flush {name}: {e:?}"));
            }
            trunk = format!("r{r}b0");
            tree.adopt(&trunk)
                .unwrap_or_else(|e| panic!("session adopt {trunk}: {e:?}"));
            if s.how == "collect" {
                let t = Instant::now();
                let c = tree
                    .collectable(budget)
                    .expect("valid layer measurement requires this step");
                for name in &c.layers {
                    tree.discard(name)
                        .expect("valid layer measurement requires this step");
                }
                collect_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                ok &= c.fits;
            }
            peak_counted = peak_counted.max(
                tree.usage()
                    .expect("valid layer measurement requires this step")
                    .total_bytes,
            );
            peak_disk = peak_disk.max(used_bytes(run).saturating_sub(used0));
        }
        ok &= tree
            .trunk()
            .expect("valid layer measurement requires this step")
            .as_deref()
            == Some(trunk.as_str());
        ok &= tree
            .strays()
            .expect("valid layer measurement requires this step")
            .is_empty();
        let layers_left = tree
            .usage()
            .expect("valid layer measurement requires this step")
            .layers
            .len();
        collect_ms.sort_by(f64::total_cmp);
        let median = collect_ms.get(collect_ms.len() / 2).copied().unwrap_or(0.0);
        format!(
            "{{\"how\": \"{}\", \"peak_disk_mib\": {:.3}, \"peak_over_budget_mib\": {:.3}, \"peak_counted_mib\": {:.3}, \"collect_ms\": {median:.4}, \"layers_left\": {layers_left}, \"ok\": {ok}",
            s.how,
            peak_disk as f64 / MIB,
            (peak_disk as f64 - budget as f64) / MIB,
            peak_counted as f64 / MIB,
        )
    }
}
