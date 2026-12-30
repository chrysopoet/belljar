//! A pack with the work the real format adds: a SHA-256 for each file, a Merkle root over the
//! tree, a stored path index and the two entry-number tables, written to a file of the layout
//! ADR 0004 describes. Not the real format: its cost, so step 1's criterion can be checked now.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Instant;

use sha2::{Digest, Sha256};

use carboy_spike_0::compare_paths;

use crate::index::{Hash, sip};
use crate::walk::{List, list_dir};

const PAGE: u64 = 16 * 1024;

/// A file read by the pack: its row, its SHA-256 and its bytes.
type ReadFile = (usize, [u8; 32], Vec<u8>);

struct Ent {
    path: Vec<u8>,
    dir: bool,
    size: u64,
}

/// What a pack did, and how long each part took.
pub struct PackReport {
    pub entries: usize,
    pub files: usize,
    pub list_ms: f64,
    pub read_ms: f64,
    pub sort_ms: f64,
    pub merkle_ms: f64,
    pub index_ms: f64,
    pub write_ms: f64,
    pub sync_ms: f64,
    pub pack_ms: f64,
    pub image_bytes: u64,
    pub padding_bytes: u64,
    pub root: [u8; 32],
}

/// Lists every folder under `root` on `threads` threads, with the bulk listing.
fn collect(root: &Path, threads: usize) -> Result<Vec<Ent>, String> {
    let q = Mutex::new((
        VecDeque::from([(root.to_path_buf(), Vec::<u8>::new())]),
        1usize,
    ));
    let ready = Condvar::new();
    let out = Mutex::new(Vec::new());
    let failed: Mutex<Option<String>> = Mutex::new(None);
    let worker = || {
        let (mut items, mut scratch, mut mine) = (Vec::new(), Vec::new(), Vec::new());
        loop {
            let next = {
                let mut g = q.lock().expect("lock");
                loop {
                    if let Some(w) = g.0.pop_front() {
                        break Some(w);
                    }
                    if g.1 == 0 {
                        break None;
                    }
                    g = ready.wait(g).expect("lock");
                }
            };
            let Some((dir, rel)) = next else {
                ready.notify_all();
                break;
            };
            let mut subs = Vec::new();
            if let Err(e) = list_dir(&dir, List::Bulk, &mut items, &mut scratch) {
                *failed.lock().expect("lock") = Some(e);
            }
            for it in items.drain(..) {
                let mut p = rel.clone();
                if !p.is_empty() {
                    p.push(b'/');
                }
                p.extend_from_slice(it.name.as_bytes());
                if it.dir {
                    subs.push((dir.join(&it.name), p.clone()));
                    mine.push(Ent {
                        path: p,
                        dir: true,
                        size: 0,
                    });
                } else if it.file {
                    mine.push(Ent {
                        path: p,
                        dir: false,
                        size: it.bytes,
                    });
                }
            }
            let mut g = q.lock().expect("lock");
            let added = subs.len();
            g.0.extend(subs);
            g.1 = g.1 + added - 1;
            drop(g);
            if added > 0 {
                ready.notify_all();
            }
        }
        out.lock().expect("lock").append(&mut mine);
    };
    std::thread::scope(|s| {
        for _ in 0..threads.max(1) {
            s.spawn(worker);
        }
    });
    if let Some(e) = failed.into_inner().expect("lock") {
        return Err(e);
    }
    Ok(out.into_inner().expect("lock"))
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

/// Packs `tree` into `out` on `threads` threads. With `align`, a file of 16 KiB or more starts on
/// a 16 KiB boundary.
pub fn pack(tree: &Path, out: &Path, threads: usize, align: bool) -> Result<PackReport, String> {
    let start = Instant::now();
    let t = Instant::now();
    let mut ents = collect(tree, threads)?;
    let list_ms = ms(t);

    let t = Instant::now();
    ents.sort_by(|a, b| compare_paths(&a.path, &b.path));
    let sort_ms = ms(t);

    // Read and hash every file, in chunks taken from a shared counter.
    let t = Instant::now();
    let files: Vec<usize> = (0..ents.len()).filter(|&i| !ents[i].dir).collect();
    let next = AtomicUsize::new(0);
    let failed: Mutex<Option<String>> = Mutex::new(None);
    let parts: Vec<Vec<ReadFile>> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..threads.max(1))
            .map(|_| {
                s.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let at = next.fetch_add(256, Ordering::Relaxed);
                        if at >= files.len() {
                            break;
                        }
                        for &i in &files[at..(at + 256).min(files.len())] {
                            let p = tree.join(std::ffi::OsStr::from_bytes(&ents[i].path));
                            match fs::read(&p) {
                                Ok(b) => {
                                    let d: [u8; 32] = Sha256::digest(&b).into();
                                    mine.push((i, d, b));
                                }
                                Err(e) => *failed.lock().expect("lock") = Some(e.to_string()),
                            }
                        }
                    }
                    mine
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().expect("reader")).collect()
    });
    if let Some(e) = failed.into_inner().expect("lock") {
        return Err(e);
    }
    let mut digest = vec![[0u8; 32]; ents.len()];
    let mut data: Vec<Vec<u8>> = vec![Vec::new(); ents.len()];
    for part in parts {
        for (i, d, b) in part {
            digest[i] = d;
            data[i] = b;
        }
    }
    let read_ms = ms(t);

    // The Merkle tree: a folder's digest is the SHA-256 of its children's names, kinds and
    // digests, in order; the root's is the image's.
    let t = Instant::now();
    let n = ents.len();
    let mut parent = vec![n; n];
    let mut stack: Vec<usize> = Vec::new();
    for i in 0..n {
        while let Some(&d) = stack.last() {
            let dp = &ents[d].path;
            let p = &ents[i].path;
            if p.len() > dp.len() && p.starts_with(dp) && p[dp.len()] == b'/' {
                break;
            }
            stack.pop();
        }
        parent[i] = stack.last().copied().unwrap_or(n);
        if ents[i].dir {
            stack.push(i);
        }
    }
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
    for i in 0..n {
        children[parent[i]].push(i);
    }
    let name = |i: usize| -> &[u8] {
        let p = &ents[i].path;
        p.iter()
            .rposition(|&c| c == b'/')
            .map_or(&p[..], |at| &p[at + 1..])
    };
    let fold = |kids: &[usize], digest: &[[u8; 32]]| -> [u8; 32] {
        let mut h = Sha256::new();
        for &k in kids {
            h.update((name(k).len() as u32).to_le_bytes());
            h.update(name(k));
            h.update([ents[k].dir as u8]);
            h.update(digest[k]);
        }
        h.finalize().into()
    };
    for i in (0..n).rev() {
        if ents[i].dir {
            digest[i] = fold(&children[i], &digest);
        }
    }
    let root = fold(&children[n], &digest);
    let merkle_ms = ms(t);

    // The stored path index (tagged SipHash) and the two number tables.
    let t = Instant::now();
    let size = (2 * n).next_power_of_two().max(2);
    let mask = size - 1;
    let mut slots = vec![u64::MAX; size];
    for (i, e) in ents.iter().enumerate() {
        let h = Hash::Sip.of(&e.path);
        let mut at = h as usize & mask;
        while slots[at] != u64::MAX {
            at = (at + 1) & mask;
        }
        slots[at] = (h >> 32) << 32 | i as u64;
    }
    debug_assert_eq!(sip(b""), Hash::Sip.of(b""));
    let index_ms = ms(t);

    // Write: header, entries, names, index, numbers, then the data from a 16 KiB boundary.
    let t = Instant::now();
    let tmp = out.with_extension("tmp");
    let f = File::create(&tmp).map_err(|e| e.to_string())?;
    let mut w = BufWriter::with_capacity(1 << 20, f);
    let mut written: u64 = 0;
    let mut put = |w: &mut BufWriter<File>, b: &[u8]| -> Result<(), String> {
        written += b.len() as u64;
        w.write_all(b).map_err(|e| e.to_string())
    };
    put(&mut w, b"CBY1")?;
    put(&mut w, &(n as u64).to_le_bytes())?;
    put(&mut w, &root)?;
    let names_len: usize = ents.iter().map(|e| e.path.len()).sum();
    let meta_len = 44 + n * 64 + names_len + size * 8 + n * 8;
    let data_off = (meta_len as u64).div_ceil(PAGE) * PAGE;
    let mut at = 0u64;
    let mut offsets = vec![0u64; n];
    let mut padding = data_off - meta_len as u64;
    for i in 0..n {
        if ents[i].dir {
            continue;
        }
        let len = data[i].len() as u64;
        if align && len >= PAGE && !at.is_multiple_of(PAGE) {
            let to = at.div_ceil(PAGE) * PAGE;
            padding += to - at;
            at = to;
        }
        offsets[i] = at;
        at += len;
    }
    let mut name_at = 0u32;
    for (i, e) in ents.iter().enumerate() {
        let mut row = [0u8; 64];
        row[0..4].copy_from_slice(&name_at.to_le_bytes());
        row[4..8].copy_from_slice(&(e.path.len() as u32).to_le_bytes());
        row[8] = e.dir as u8;
        row[12..16].copy_from_slice(&(i as u32).to_le_bytes());
        row[16..24].copy_from_slice(&e.size.to_le_bytes());
        row[24..32].copy_from_slice(&offsets[i].to_le_bytes());
        row[32..64].copy_from_slice(&digest[i]);
        name_at += e.path.len() as u32;
        put(&mut w, &row)?;
    }
    for e in &ents {
        put(&mut w, &e.path)?;
    }
    for s in &slots {
        put(&mut w, &s.to_le_bytes())?;
    }
    for i in 0..n as u32 {
        put(&mut w, &i.to_le_bytes())?; // row to number
    }
    for i in 0..n as u32 {
        put(&mut w, &i.to_le_bytes())?; // number to row
    }
    let zeros = vec![0u8; PAGE as usize];
    put(&mut w, &zeros[..(data_off - meta_len as u64) as usize])?;
    let mut pos = 0u64;
    for i in 0..n {
        if ents[i].dir {
            continue;
        }
        if offsets[i] > pos {
            put(&mut w, &zeros[..(offsets[i] - pos) as usize])?;
            pos = offsets[i];
        }
        put(&mut w, &data[i])?;
        pos += data[i].len() as u64;
    }
    let f = w.into_inner().map_err(|e| e.to_string())?;
    let write_ms = ms(t);
    let t = Instant::now();
    f.sync_all().map_err(|e| e.to_string())?;
    fs::rename(&tmp, out).map_err(|e| e.to_string())?;
    let sync_ms = ms(t);
    Ok(PackReport {
        entries: n,
        files: files.len(),
        list_ms,
        read_ms,
        sort_ms,
        merkle_ms,
        index_ms,
        write_ms,
        sync_ms,
        pack_ms: ms(start),
        image_bytes: written,
        padding_bytes: padding,
        root,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_gives_the_same_root_every_time_and_for_any_thread_count() {
        let root =
            std::env::temp_dir().join(format!("carboy-spike-0b-pack-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let tree = root.join("tree");
        for (p, n) in [
            ("a/x.txt", 64),
            ("a/deep/y.txt", 40_000),
            ("a-b/z.txt", 0),
            ("b.txt", 3),
        ] {
            let f = tree.join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, vec![b'x'; n]).unwrap();
        }
        let one = pack(&tree, &root.join("1.img"), 1, false).unwrap();
        let four = pack(&tree, &root.join("4.img"), 4, true).unwrap();
        assert_eq!(one.root, four.root);
        assert_eq!((one.entries, one.files), (7, 4));
        assert!(four.image_bytes >= one.image_bytes);
        fs::write(tree.join("b.txt"), b"changed").unwrap();
        assert_ne!(
            pack(&tree, &root.join("c.img"), 2, false).unwrap().root,
            one.root
        );
        fs::remove_dir_all(root).unwrap();
    }
}
