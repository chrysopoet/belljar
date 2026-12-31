//! Spike: can a carboy image carry metadata a Linux kernel mounts, and at what cost (question Q2 of
//! ADR k7qa, decided by ADR cswv). A one-off program, not a shipped crate: ledgerbook runs it from
//! the specs beside it. The writer is the crate `carboy-erofs`; this program only times it.
//!
//! ```text
//! erofs fixture DIR                         write the mixed tree (carboy_testkit::mixed_tree)
//! erofs build carboy|sidecar TREE OUT       pack TREE into OUT, and with `sidecar` OUT.erofs,
//!                                           timed; prints one JSON object
//! ```
//!
//! The spike's embedded layout (one file, the image at byte 16384) was measured and not built: its
//! figures are in ledgerbook's `carboy-kernel-mount-build` and `-read` runs.

use std::path::{Path, PathBuf};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = || -> ! {
        eprintln!("erofs: usage: erofs fixture DIR | erofs build carboy|sidecar TREE OUT");
        std::process::exit(2)
    };
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["fixture", dir] => fixture(Path::new(dir)),
        ["build", layout @ ("carboy" | "sidecar"), tree, out] => {
            build(layout, Path::new(tree), Path::new(out))
        }
        _ => usage(),
    }
}

#[cfg(not(unix))]
fn fixture(_: &Path) {
    eprintln!("erofs: the fixture needs a Unix file system");
    std::process::exit(1)
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

#[cfg(unix)]
fn fixture(dir: &Path) {
    match poet_vm_testkit::image::mixed_tree(dir) {
        Ok((files, random_bytes)) => {
            println!("{{\"files\":{files},\"random_bytes\":{random_bytes}}}");
        }
        Err(e) => {
            eprintln!("erofs: {}: {e}", dir.display());
            std::process::exit(1)
        }
    }
}

fn build(layout: &str, tree: &Path, out: &Path) {
    let source = poet_vm_layer::walk::DirSource::new(tree);
    let threads = poet_vm_image::build::default_threads();
    let t = Instant::now();
    let made = poet_vm_layer::snapshot_with(&source, out, threads).expect("pack");
    let pack_ms = ms(t);
    let (image_len, digest) = (made.len, made.digest);
    let (total_bytes, stats) = if layout == "sidecar" {
        let mapped = poet_vm_layer::MappedImage::open_unchecked(out).expect("map");
        let stats =
            poet_vm_erofs::write_sidecar(&mapped.image(), &sidecar_path(out)).expect("sidecar");
        (image_len + stats.len, Some(stats))
    } else {
        (image_len, None)
    };
    let total_ms = ms(t);
    let s = stats.unwrap_or_default();
    println!(
        "{{\"total_ms\":{total_ms:.3},\"pack_ms\":{pack_ms:.3},\"erofs_ms\":{:.3},\"image_bytes\":{image_len},\"total_bytes\":{total_bytes},\"extra_bytes\":{},\"meta_bytes\":{},\"inline_bytes\":{},\"copied_bytes\":{},\"referenced_bytes\":{},\"inodes\":{},\"digest\":\"{}\"}}",
        total_ms - pack_ms,
        total_bytes - image_len,
        s.meta_bytes,
        s.inline_bytes,
        s.copied_bytes,
        s.referenced_bytes,
        s.inodes,
        hex(&digest)
    );
}

fn sidecar_path(image: &Path) -> PathBuf {
    let mut s = image.as_os_str().to_owned();
    s.push(".erofs");
    PathBuf::from(s)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
