//! Prints one ledgerbook run: the host's read of every file under a folder, the work `map_files
//! read` does in a world (ADR 0026), so the two are compared on the same work. Each file is read
//! into one buffer of 1 MiB and every 8-byte word is summed the same way.
//!
//!     host_read FOLDER

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::time::Instant;

fn walk(dir: &Path, buf: &mut [u8], sum: &mut u64, bytes: &mut u64, files: &mut u64) {
    let mut items: Vec<_> = fs::read_dir(dir)
        .expect("a folder")
        .map(|e| e.expect("an entry"))
        .collect();
    items.sort_by_key(|e| e.file_name());
    for item in items {
        let kind = item.file_type().expect("a kind");
        if kind.is_dir() {
            walk(&item.path(), buf, sum, bytes, files);
        } else if kind.is_file() {
            let mut f = File::open(item.path()).expect("a file");
            loop {
                let n = f.read(buf).expect("a read");
                if n == 0 {
                    break;
                }
                for w in buf[..n - n % 8].chunks_exact(8) {
                    let word = u64::from_le_bytes(w.try_into().expect("8 bytes"));
                    *sum = sum.wrapping_mul(1_000_003).wrapping_add(word);
                }
                *bytes += n as u64;
            }
            *files += 1;
        }
    }
}

fn main() {
    let folder = std::env::args().nth(1).expect("host_read FOLDER");
    let mut buf = vec![0u8; 1 << 20];
    let (mut sum, mut bytes, mut files) = (0u64, 0u64, 0u64);
    let t = Instant::now();
    walk(
        Path::new(&folder),
        &mut buf,
        &mut sum,
        &mut bytes,
        &mut files,
    );
    let ms = t.elapsed().as_secs_f64() * 1e3;
    println!("{{\"total_ms\":{ms:.3},\"files\":{files},\"bytes\":{bytes},\"sum\":\"{sum}\"}}");
}
