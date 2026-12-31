//! The program behind the measurements of forked layers, run by the ledgerbook spec beside it
//! (`fork.toml`). It prints one JSON object on standard output.
//!
//! ```text
//! fork --how copy-open|fork --kept-mib M --count N --dir DIR [--write-kib K]
//! ```
//!
//! A kept layer over an empty image is given `M` files of 1 MiB and flushed. Then `N` layers go on
//! from it, each given a file of `K` KiB and flushed, all kept open; then each is dropped and its
//! file removed. `fork_ms` is the making of one fork, `work_ms` its write and flush. `copy-open`
//! copies the kept file (`std::fs::copy`, which clones it on APFS) and opens the copy with
//! `LayerFile::open`, which reads its pages into memory. `fork` is `LayerFile::fork` (ADR 37g4),
//! which clones the kept file and maps the clone; a fork that is not shared does not pass. Disk is the growth of the used bytes of
//! the volume that holds `DIR`, which the spec gives a disk image of its own; memory is the growth
//! of this process's physical footprint. macOS only.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("fork: macOS only");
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
    use poet_vm_layer::{LayerFile, MappedImage, MappedLayer, Sharing, snapshot_with};

    const MIB: f64 = 1024.0 * 1024.0;

    /// The capacity of every layer: room for the largest kept layer and the forks' writes.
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

    fn footprint() -> f64 {
        let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        // SAFETY: the buffer is a rusage_info_v2, the flavour asked for.
        let got = unsafe {
            libc::proc_pid_rusage(
                std::process::id() as i32,
                libc::RUSAGE_INFO_V2,
                (&mut info as *mut libc::rusage_info_v2).cast(),
            )
        };
        assert_eq!(got, 0, "proc_pid_rusage");
        info.ri_phys_footprint as f64 / MIB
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
        let how = arg(&words, "--how").expect("--how copy-open");
        let kept_mib = number(&words, "--kept-mib", 1);
        let count = number(&words, "--count", 1);
        let write_kib = number(&words, "--write-kib", 64) as usize;
        let dir = PathBuf::from(arg(&words, "--dir").expect("--dir DIR"));
        let run = dir.join(format!("fork-{}", std::process::id()));
        std::fs::create_dir_all(run.join("empty"))
            .expect("valid layer measurement requires this step");
        let load = load_1m();
        let out = measure(&run, &how, kept_mib, count, write_kib);
        let _ = std::fs::remove_dir_all(&run);
        println!("{out}, \"load_1m\": {load}}}");
    }

    fn write_kept(path: &Path, image: &Image<'_>, mib: u64) {
        let mut kept = LayerFile::create(path, image, CAPACITY, 64)
            .expect("valid layer measurement requires this step");
        let mut data = vec![0u8; 1 << 20];
        for i in 0..mib {
            data.fill(i as u8);
            let name = format!("kept{i}.bin");
            kept.apply(|l| l.create_file(name.as_bytes(), 0o644, 1))
                .expect("valid layer measurement requires this step");
            kept.apply(|l| l.write(name.as_bytes(), 0, &data, 1).map(|_| ()))
                .expect("valid layer measurement requires this step");
        }
        kept.flush()
            .expect("valid layer measurement requires this step");
    }

    /// What every fork does: a file of its own, written and flushed; then whether it reads its
    /// own file and the kept layer's last file back.
    fn work<M: AsRef<[u8]> + AsMut<[u8]>>(
        layer: &mut LayerFile<'_, '_, M>,
        data: &[u8],
        kept_mib: u64,
    ) -> bool {
        layer
            .apply(|l| l.create_file(b"scratch.bin", 0o644, 2))
            .expect("valid layer measurement requires this step");
        layer
            .apply(|l| l.write(b"scratch.bin", 0, data, 2).map(|_| ()))
            .expect("valid layer measurement requires this step");
        layer
            .flush()
            .expect("valid layer measurement requires this step");
        let last = format!("kept{}.bin", kept_mib - 1);
        let mut buf = [0u8; 16];
        layer
            .apply(|l| {
                let n = l.read_at(last.as_bytes(), 4096, &mut buf)?;
                let m = l.read_at(b"scratch.bin", 0, &mut buf[8..])?;
                Ok::<_, LayerError>(n == 16 && m == 8)
            })
            .expect("valid layer measurement requires this step")
            && buf[..8] == [(kept_mib - 1) as u8; 8]
            && buf[8..] == data[..8]
    }

    /// A layer that went on from the kept one, kept open until it is discarded.
    #[allow(dead_code)]
    enum Fork<'i, 'a> {
        Copied(LayerFile<'i, 'a>),
        Mapped(LayerFile<'i, 'a, MappedLayer>),
    }

    fn measure(run: &Path, how: &str, kept_mib: u64, count: u64, write_kib: usize) -> String {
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
        let kept = run.join("kept.layer");
        let before_kept = used_bytes(run);
        write_kept(&kept, &image, kept_mib);
        let used0 = used_bytes(run);
        let fp0 = footprint();
        let data = vec![0xa5u8; write_kib * 1024];
        let mut fork_ms = vec![];
        let mut work_ms = 0.0;
        let mut ok = true;
        let mut forks = vec![];
        for n in 0..count {
            let path = run.join(format!("fork{n}.layer"));
            let t = Instant::now();
            match how {
                "copy-open" => {
                    std::fs::copy(&kept, &path)
                        .expect("valid layer measurement requires this step");
                    let mut layer = LayerFile::open(&path, &image, 64)
                        .expect("valid layer measurement requires this step");
                    fork_ms.push(ms(t));
                    let t = Instant::now();
                    ok &= work(&mut layer, &data, kept_mib);
                    work_ms += ms(t);
                    forks.push((path, Fork::Copied(layer)));
                }
                "fork" => {
                    let (mut layer, sharing) = LayerFile::fork(&kept, &path, &image, 64)
                        .expect("valid layer measurement requires this step");
                    fork_ms.push(ms(t));
                    ok &= sharing == Sharing::Shared;
                    let t = Instant::now();
                    ok &= work(&mut layer, &data, kept_mib);
                    work_ms += ms(t);
                    forks.push((path, Fork::Mapped(layer)));
                }
                other => panic!("--how takes copy-open or fork, not {other}"),
            }
        }
        let fp1 = footprint();
        let used1 = used_bytes(run);
        // The kept layer is unchanged: it does not see a fork's file.
        let kept_bytes = poet_vm_layer::read_layer_file(&kept)
            .expect("valid layer measurement requires this step");
        let view = poet_vm_image::layer::LayerView::open(&kept_bytes, &image)
            .expect("valid layer measurement requires this step");
        ok &= view.verify().is_ok()
            && view.generation() == 1
            && view.stat(b"scratch.bin") == Err(LayerError::NotFound);
        let t = Instant::now();
        for (path, layer) in forks {
            drop(layer);
            std::fs::remove_file(&path).expect("valid layer measurement requires this step");
        }
        let discard_ms = ms(t);
        let n = count as f64;
        fork_ms.sort_by(f64::total_cmp);
        format!(
            "{{\"how\": \"{how}\", \"fork_ms\": {:.3}, \"fork_max_ms\": {:.3}, \"work_ms\": {:.3}, \"per_fork_mib\": {:.3}, \"disk_per_fork_mib\": {:.3}, \"kept_disk_mib\": {:.3}, \"discard_ms\": {:.4}, \"ok\": {ok}",
            fork_ms.iter().sum::<f64>() / n,
            fork_ms.last().copied().unwrap_or(0.0),
            work_ms / n,
            (fp1 - fp0).max(0.0) / n,
            used1.saturating_sub(used0) as f64 / MIB / n,
            used0.saturating_sub(before_kept) as f64 / MIB,
            discard_ms / n,
        )
    }
}
