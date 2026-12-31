//! Advisory file read-ahead for a caller-supplied image read set.
//!
//! Asks the host kernel to read ahead the byte ranges of a carboy image through the file
//! descriptor (`F_RDADVISE` on macOS) rather than a mapping, so nothing is double-charged to the
//! process's physical footprint. `poet-vm` retains no read set between runs.

use std::path::Path;

use poet_vm::Error;

/// Default coalescing gap between adjacent byte ranges: one 16 KiB host page.
pub const DEFAULT_COALESCE_GAP: u64 = 16 << 10;

/// Coalesces `(offset, len)` byte ranges into sorted, non-overlapping spans, merging any two
/// ranges separated by at most `gap` bytes and dropping zero-length ranges.
pub fn coalesce_ranges(ranges: &[(u64, u64)], gap: u64) -> Vec<(u64, u64)> {
    let mut spans: Vec<(u64, u64)> = ranges
        .iter()
        .filter_map(|&(off, len)| {
            if len == 0 {
                return None;
            }
            Some((off, off.saturating_add(len)))
        })
        .collect();
    spans.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::with_capacity(spans.len());
    for (start, end) in spans {
        if let Some(last) = merged.last_mut()
            && start <= last.1.saturating_add(gap)
        {
            last.1 = last.1.max(end);
            continue;
        }
        merged.push((start, end));
    }
    merged
        .into_iter()
        .map(|(start, end)| (start, end - start))
        .collect()
}

/// Asks the host to read ahead `ranges` (each `(offset, len)`) of the file at `path` through its
/// file descriptor (never a mapping), returning the number of advisory calls issued.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub fn read_ahead_file(path: &Path, ranges: &[(u64, u64)]) -> Result<usize, Error> {
    use std::fs::File;
    use std::os::fd::AsRawFd;

    /// Darwin `F_RDADVISE`: issue an advisory async read with no copy to user space.
    const F_RDADVISE: i32 = 44;
    /// Maximum bytes per `F_RDADVISE` call (`ra_count` is `i32`).
    const MAX_CHUNK: u64 = 16 << 20;

    #[repr(C)]
    struct Radvisory {
        ra_offset: i64,
        ra_count: i32,
    }

    unsafe extern "C" {
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    }

    let merged = coalesce_ranges(ranges, DEFAULT_COALESCE_GAP);
    if merged.is_empty() {
        return Ok(0);
    }
    let file = File::open(path).map_err(|_| Error::ImageUnreadable {
        path: path.to_path_buf(),
    })?;
    let file_len = file
        .metadata()
        .map_err(|_| Error::ImageUnreadable {
            path: path.to_path_buf(),
        })?
        .len();
    let fd = file.as_raw_fd();
    let mut calls = 0usize;
    for (start, len) in merged {
        if start >= file_len {
            continue;
        }
        let end = start.saturating_add(len).min(file_len);
        let mut off = start;
        while off < end {
            let chunk = (end - off).min(MAX_CHUNK);
            let Ok(ra_offset) = i64::try_from(off) else {
                break;
            };
            let radv = Radvisory {
                ra_offset,
                ra_count: chunk as i32,
            };
            // SAFETY: `fd` is a valid open file descriptor and `radv` is an initialized
            // `struct radvisory` matching Darwin's `F_RDADVISE` ABI.
            let rc = unsafe { fcntl(fd, F_RDADVISE, &radv) };
            if rc != 0 {
                return Err(Error::Host { call: "F_RDADVISE" });
            }
            calls += 1;
            off += chunk;
        }
    }
    Ok(calls)
}

/// On non-macOS hosts, file read-ahead is a no-op and returns `Ok(0)`.
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
pub fn read_ahead_file(_path: &Path, _ranges: &[(u64, u64)]) -> Result<usize, Error> {
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesce_sorts_deduplicates_and_merges_within_gap() {
        let out = coalesce_ranges(
            &[
                (100_000, 64),
                (0, 0),
                (100_064, 128),
                (4096, 64),
                (4096 + 64 + 16_384, 64),
                (500_000, 32),
            ],
            16_384,
        );
        assert_eq!(
            out,
            vec![(4096, 64 + 16_384 + 64), (100_000, 192), (500_000, 32)]
        );
    }

    #[test]
    fn coalesce_handles_overlapping_and_empty_inputs() {
        assert!(coalesce_ranges(&[], DEFAULT_COALESCE_GAP).is_empty());
        assert!(coalesce_ranges(&[(10, 0), (20, 0)], DEFAULT_COALESCE_GAP).is_empty());
        assert_eq!(
            coalesce_ranges(&[(100, 200), (150, 50), (250, 100)], 0),
            vec![(100, 250)]
        );
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn read_ahead_file_advises_and_clamps_ranges() {
        let path = std::env::temp_dir().join(format!("poet-vm-ra-test-{}.bin", std::process::id()));
        std::fs::write(&path, vec![0x5au8; 64 << 10]).expect("write test file");
        let calls = read_ahead_file(&path, &[(0, 4096), (8192, 8192), (60_000, 100_000)])
            .expect("F_RDADVISE succeeds");
        assert!(calls >= 1);
        let zero = read_ahead_file(&path, &[(1 << 20, 4096)]).expect("past-EOF is ignored");
        assert_eq!(zero, 0);
        let _ = std::fs::remove_file(&path);
    }
}
