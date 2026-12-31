//! The program behind the measurements of a tree of layers, run by the ledgerbook spec beside it
//! (`tree.toml`). It prints one JSON object on standard output.
//!
//! ```text
//! tree --how files|tree --kept-mib M --branches N --dir DIR [--write-kib K]
//! ```
//!
//! A trunk over an empty image is given `M` files of 1 MiB and flushed. `N` branches go on from
//! it, and each branch has a child that goes on from it; each is given a file of `K` KiB and
//! flushed (`LayerFile::fork`, ADR 37g4). Then the first branch is adopted as the trunk, and the
//! old trunk is discarded with every layer under it but the adopted branch and its child: `2N - 1`
//! layers. `files` is what a caller does with the layer files alone: the trunk's name written to a
//! file and renamed into place, then each discarded layer's file removed. `tree` is a `LayerTree`
//! (ADR e86t), which also keeps a record of each layer and works out what to remove from the
//! records. `adopt_ms` is the
//! adopting, `discard_ms` the discarding divided by the layers it removed, and
//! `disk_per_layer_mib` the growth of the used bytes of the volume that holds `DIR` over the
//! branches and children, divided by their count. macOS only.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("tree: macOS only");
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

    use poet_vm_image::Image;
    use poet_vm_image::layer::{Capacity, LayerError};
    use poet_vm_layer::{LayerFile, LayerTree, MappedImage, Sharing, snapshot_with};

    const MIB: f64 = 1024.0 * 1024.0;

    /// The capacity of every layer: room for the largest trunk and the writes under it.
    const CAPACITY: Capacity = Capacity {
        entries: 1024,
        path_bytes: 64 * 1024,
        extents: 8192,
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

    fn ms(t: Instant) -> f64 {
        t.elapsed().as_secs_f64() * 1000.0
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

    pub fn main() {
        let words: Vec<String> = std::env::args().skip(1).collect();
        let how = arg(&words, "--how").expect("--how files");
        let kept_mib = number(&words, "--kept-mib", 1);
        let branches = number(&words, "--branches", 1).max(1);
        let write_kib = number(&words, "--write-kib", 64) as usize;
        let dir = PathBuf::from(arg(&words, "--dir").expect("--dir DIR"));
        let run = dir.join(format!("tree-{}", std::process::id()));
        std::fs::create_dir_all(run.join("empty"))
            .expect("valid layer measurement requires this step");
        let load = load_1m();
        let out = measure(&run, &how, kept_mib, branches, write_kib);
        let _ = std::fs::remove_dir_all(&run);
        println!("{out}, \"load_1m\": {load}}}");
    }

    fn fill_trunk<M: AsRef<[u8]> + AsMut<[u8]>>(trunk: &mut LayerFile<'_, '_, M>, mib: u64) {
        let mut data = vec![0u8; 1 << 20];
        for i in 0..mib {
            data.fill(i as u8);
            let name = format!("kept{i}.bin");
            trunk
                .apply(|l| l.create_file(name.as_bytes(), 0o644, 1))
                .expect("valid layer measurement requires this step");
            trunk
                .apply(|l| l.write(name.as_bytes(), 0, &data, 1).map(|_| ()))
                .expect("valid layer measurement requires this step");
        }
        trunk
            .flush()
            .expect("valid layer measurement requires this step");
    }

    /// What every branch and child does: a file of its own, written and flushed; then whether it
    /// reads its own file and the trunk's last file back.
    fn work<M: AsRef<[u8]> + AsMut<[u8]>>(
        layer: &mut LayerFile<'_, '_, M>,
        name: &str,
        data: &[u8],
        kept_mib: u64,
    ) -> bool {
        layer
            .apply(|l| l.create_file(name.as_bytes(), 0o644, 2))
            .expect("valid layer measurement requires this step");
        layer
            .apply(|l| l.write(name.as_bytes(), 0, data, 2).map(|_| ()))
            .expect("valid layer measurement requires this step");
        layer
            .flush()
            .expect("valid layer measurement requires this step");
        let last = format!("kept{}.bin", kept_mib - 1);
        let mut buf = [0u8; 16];
        layer
            .apply(|l| {
                let n = l.read_at(last.as_bytes(), 4096, &mut buf)?;
                let m = l.read_at(name.as_bytes(), 0, &mut buf[8..])?;
                Ok::<_, LayerError>(n == 16 && m == 8)
            })
            .expect("valid layer measurement requires this step")
            && buf[..8] == [(kept_mib - 1) as u8; 8]
            && buf[8..] == data[..8]
    }

    /// What one way of keeping the tree does: make the trunk, fork a layer from another, adopt,
    /// discard, and say what is left.
    trait Tree {
        fn trunk(&mut self, image: &Image<'_>, kept_mib: u64);
        fn fork(
            &mut self,
            image: &Image<'_>,
            from: &str,
            id: &str,
            data: &[u8],
            kept_mib: u64,
        ) -> bool;
        fn adopt(&mut self, id: &str);
        /// Discards the old trunk and what is under it; gives the number of layers removed.
        fn discard_old_trunk(&mut self, branches: u64) -> u64;
        /// Whether the adopted branch and its child are left, and nothing else.
        fn left(&mut self) -> bool;
    }

    /// The layer files alone, and a file naming the trunk.
    struct Files {
        dir: PathBuf,
    }

    impl Files {
        fn path(&self, id: &str) -> PathBuf {
            self.dir.join(format!("{id}.layer"))
        }
    }

    impl Tree for Files {
        fn trunk(&mut self, image: &Image<'_>, kept_mib: u64) {
            let mut trunk = LayerFile::create(&self.path("trunk"), image, CAPACITY, 64)
                .expect("valid layer measurement requires this step");
            fill_trunk(&mut trunk, kept_mib);
        }

        fn fork(
            &mut self,
            image: &Image<'_>,
            from: &str,
            id: &str,
            data: &[u8],
            kept_mib: u64,
        ) -> bool {
            let (mut layer, sharing) = LayerFile::fork(&self.path(from), &self.path(id), image, 64)
                .expect("valid layer measurement requires this step");
            sharing == Sharing::Shared && work(&mut layer, id, data, kept_mib)
        }

        fn adopt(&mut self, id: &str) {
            let tmp = self.dir.join("trunk-name.tmp");
            std::fs::write(&tmp, id).expect("valid layer measurement requires this step");
            std::fs::rename(&tmp, self.dir.join("trunk-name"))
                .expect("valid layer measurement requires this step");
        }

        fn discard_old_trunk(&mut self, branches: u64) -> u64 {
            let mut gone = vec!["trunk".to_string()];
            for b in 1..branches {
                gone.push(format!("c{b}"));
                gone.push(format!("b{b}"));
            }
            for id in &gone {
                std::fs::remove_file(self.path(id))
                    .expect("valid layer measurement requires this step");
            }
            gone.len() as u64
        }

        fn left(&mut self) -> bool {
            let mut names: Vec<String> = std::fs::read_dir(&self.dir)
                .expect("valid layer measurement requires this step")
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|n| n.ends_with(".layer"))
                .collect();
            names.sort();
            names == ["b0.layer", "c0.layer"]
        }
    }

    /// A `LayerTree` (ADR e86t): the layer files, a record of each, and the tree's file.
    struct Layered<'i, 'a> {
        tree: LayerTree<'i, 'a>,
    }

    impl Tree for Layered<'_, '_> {
        fn trunk(&mut self, _image: &Image<'_>, kept_mib: u64) {
            let mut trunk = self
                .tree
                .create("trunk", CAPACITY, 64)
                .expect("valid layer measurement requires this step");
            fill_trunk(&mut trunk, kept_mib);
        }

        fn fork(
            &mut self,
            _image: &Image<'_>,
            from: &str,
            id: &str,
            data: &[u8],
            kept_mib: u64,
        ) -> bool {
            let (mut layer, sharing) = self
                .tree
                .fork(from, id, 64)
                .expect("valid layer measurement requires this step");
            sharing == Sharing::Shared && work(&mut layer, id, data, kept_mib)
        }

        fn adopt(&mut self, id: &str) {
            self.tree
                .adopt(id)
                .expect("valid layer measurement requires this step");
        }

        fn discard_old_trunk(&mut self, _branches: u64) -> u64 {
            self.tree
                .discard("trunk")
                .expect("valid layer measurement requires this step")
                .len() as u64
        }

        fn left(&mut self) -> bool {
            let names: Vec<String> = self
                .tree
                .usage()
                .expect("valid layer measurement requires this step")
                .layers
                .into_iter()
                .map(|l| l.name)
                .collect();
            names == ["b0", "c0"]
                && self
                    .tree
                    .strays()
                    .expect("valid layer measurement requires this step")
                    .is_empty()
                && self
                    .tree
                    .trunk()
                    .expect("valid layer measurement requires this step")
                    .as_deref()
                    == Some("b0")
        }
    }

    fn measure(run: &Path, how: &str, kept_mib: u64, branches: u64, write_kib: usize) -> String {
        let image_path = run.join("empty.img");
        snapshot_with(
            &poet_vm_layer::walk::DirSource::new(run.join("empty")),
            &image_path,
            1,
        )
        .expect("valid layer measurement requires this step");
        let mapped =
            MappedImage::open(&image_path).expect("valid layer measurement requires this step");
        let image = mapped.image();
        let layers = run.join("layers");
        std::fs::create_dir_all(&layers).expect("valid layer measurement requires this step");
        let mut tree: Box<dyn Tree + '_> = match how {
            "files" => Box::new(Files { dir: layers }),
            "tree" => Box::new(Layered {
                tree: LayerTree::open(&layers, &image)
                    .expect("valid layer measurement requires this step"),
            }),
            other => panic!("--how takes files or tree, not {other}"),
        };
        tree.trunk(&image, kept_mib);
        let used0 = used_bytes(run);
        let data = vec![0xa5u8; write_kib * 1024];
        let mut ok = true;
        for b in 0..branches {
            ok &= tree.fork(&image, "trunk", &format!("b{b}"), &data, kept_mib);
            ok &= tree.fork(&image, &format!("b{b}"), &format!("c{b}"), &data, kept_mib);
        }
        let used1 = used_bytes(run);
        let t = Instant::now();
        tree.adopt("b0");
        let adopt_ms = ms(t);
        let t = Instant::now();
        let removed = tree.discard_old_trunk(branches);
        let discard_ms = ms(t) / removed as f64;
        ok &= tree.left();
        format!(
            "{{\"how\": \"{how}\", \"adopt_ms\": {adopt_ms:.4}, \"discard_ms\": {discard_ms:.4}, \"disk_per_layer_mib\": {:.3}, \"removed\": {removed}, \"ok\": {ok}",
            used1.saturating_sub(used0) as f64 / MIB / (2 * branches) as f64,
        )
    }
}
