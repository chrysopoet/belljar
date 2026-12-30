//! The ways of walking a host folder for its entries' sizes, modes and times, as a pack or a
//! refresh must, and of reading every file's bytes.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use carboy_spike_0::file_hash;

/// How the walk lists a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    /// Names and kinds only, from the directory entries. The floor: no size, mode or time.
    Names,
    /// `read_dir`, then one `fstatat` for each entry.
    ReadDirStat,
    /// `getattrlistbulk`: names, kinds, sizes, modes and times, many entries per call.
    Bulk,
}

/// How the walk splits its work between threads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Split {
    /// A folder is the unit: the thread that lists it reads its files. Idle threads spin.
    Folder,
    /// A folder's listing is one unit and its files are read in chunks of [`CHUNK`], by any
    /// thread. Idle threads wait on a condition variable.
    File,
}

/// Files in one unit of work of [`Split::File`].
pub const CHUNK: usize = 256;

/// What a walk found. `meta` adds up every file's size, mode and modification second.
#[derive(Default)]
pub struct Found {
    pub files: u64,
    pub dirs: u64,
    pub meta: u64,
    pub content: u64,
    pub bytes: u64,
}

#[repr(C)]
struct AttrList {
    bitmapcount: u16,
    reserved: u16,
    commonattr: u32,
    volattr: u32,
    dirattr: u32,
    fileattr: u32,
    forkattr: u32,
}

unsafe extern "C" {
    fn getattrlistbulk(
        dirfd: i32,
        alist: *mut AttrList,
        buf: *mut u8,
        bufsize: usize,
        options: u64,
    ) -> i32;
}

const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;
const ATTR_CMN_NAME: u32 = 0x1;
const ATTR_CMN_OBJTYPE: u32 = 0x8;
const ATTR_CMN_MODTIME: u32 = 0x400;
const ATTR_CMN_ACCESSMASK: u32 = 0x2_0000;
const ATTR_FILE_DATALENGTH: u32 = 0x200;
const FSOPT_PACK_INVAL_ATTRS: u64 = 0x8;
const VREG: u32 = 1;
const VDIR: u32 = 2;

fn mix(size: u64, mode: u32, mtime: i64) -> u64 {
    size.wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .wrapping_add(((mode & 0o7777) as u64) << 40)
        .wrapping_add(mtime as u64)
}

fn rd_u32(b: &[u8], at: usize) -> u32 {
    u32::from_ne_bytes(b[at..at + 4].try_into().expect("4 bytes"))
}

fn rd_u64(b: &[u8], at: usize) -> u64 {
    u64::from_ne_bytes(b[at..at + 8].try_into().expect("8 bytes"))
}

/// One entry of a folder: its name, whether it is a folder, and its file facts.
pub(crate) struct Item {
    pub(crate) name: OsString,
    pub(crate) dir: bool,
    pub(crate) file: bool,
    pub(crate) meta: u64,
    pub(crate) bytes: u64,
}

pub(crate) use list as list_dir;

pub(crate) fn list(
    dir: &Path,
    how: List,
    out: &mut Vec<Item>,
    scratch: &mut Vec<u8>,
) -> Result<(), String> {
    out.clear();
    match how {
        List::Names | List::ReadDirStat => {
            for e in fs::read_dir(dir).map_err(|e| e.to_string())? {
                let e = e.map_err(|e| e.to_string())?;
                let t = e.file_type().map_err(|e| e.to_string())?;
                let (mut meta, mut bytes) = (0, 0);
                if how == List::ReadDirStat && t.is_file() {
                    let m = e.metadata().map_err(|e| e.to_string())?;
                    meta = mix(m.len(), m.mode(), m.mtime());
                    bytes = m.len();
                }
                out.push(Item {
                    name: e.file_name(),
                    dir: t.is_dir(),
                    file: t.is_file(),
                    meta,
                    bytes,
                });
            }
        }
        List::Bulk => {
            let f = File::open(dir).map_err(|e| e.to_string())?;
            let mut al = AttrList {
                bitmapcount: 5,
                reserved: 0,
                commonattr: ATTR_CMN_RETURNED_ATTRS
                    | ATTR_CMN_NAME
                    | ATTR_CMN_OBJTYPE
                    | ATTR_CMN_MODTIME
                    | ATTR_CMN_ACCESSMASK,
                volattr: 0,
                dirattr: 0,
                fileattr: ATTR_FILE_DATALENGTH,
                forkattr: 0,
            };
            if scratch.len() < 128 * 1024 {
                scratch.resize(128 * 1024, 0);
            }
            loop {
                // SAFETY: `scratch` is a live buffer of the length given, `al` is a valid
                // attrlist, and the descriptor is open.
                let n = unsafe {
                    getattrlistbulk(
                        f.as_raw_fd(),
                        &mut al,
                        scratch.as_mut_ptr(),
                        scratch.len(),
                        FSOPT_PACK_INVAL_ATTRS,
                    )
                };
                if n < 0 {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                if n == 0 {
                    break;
                }
                let mut at = 0;
                for _ in 0..n {
                    let rec = &scratch[at..];
                    let len = rd_u32(rec, 0) as usize;
                    // After the length: the returned attribute set (5 words), the name
                    // reference, the object type, the modification time, the access mask, and
                    // for a file its data length.
                    let name_at = 4 + 20;
                    let off = rd_u32(rec, name_at) as i32 as isize;
                    let nlen = rd_u32(rec, name_at + 4) as usize;
                    let start = (name_at as isize + off) as usize;
                    let name = &rec[start..start + nlen.saturating_sub(1)];
                    let ty = rd_u32(rec, name_at + 8);
                    let sec = rd_u64(rec, name_at + 12) as i64;
                    let mode = rd_u32(rec, name_at + 12 + 16);
                    let (mut meta, mut bytes) = (0, 0);
                    if ty == VREG {
                        bytes = rd_u64(rec, name_at + 12 + 16 + 4);
                        meta = mix(bytes, mode, sec);
                    }
                    out.push(Item {
                        name: OsStr::from_bytes(name).to_os_string(),
                        dir: ty == VDIR,
                        file: ty == VREG,
                        meta,
                        bytes,
                    });
                    at += len;
                }
            }
        }
    }
    Ok(())
}

fn read_file(p: &Path, buf: &mut Vec<u8>) -> Result<u64, String> {
    buf.clear();
    File::open(p)
        .and_then(|mut f| f.read_to_end(buf))
        .map_err(|e| e.to_string())?;
    Ok(file_hash(b"", buf))
}

/// Walks `root` split as `split` says.
pub fn walk_split(
    root: &Path,
    how: List,
    split: Split,
    threads: usize,
    read: bool,
) -> Result<(Found, f64), String> {
    match split {
        Split::Folder => walk(root, how, threads, read),
        Split::File => walk_by_file(root, how, threads, read),
    }
}

enum Work {
    Dir(PathBuf),
    Files(Arc<PathBuf>, Vec<OsString>),
}

struct Queue {
    items: VecDeque<Work>,
    /// Items queued or being worked on.
    pending: usize,
}

/// [`Split::File`]: listings and chunks of files in one queue, idle threads waiting.
fn walk_by_file(
    root: &Path,
    how: List,
    threads: usize,
    read: bool,
) -> Result<(Found, f64), String> {
    let start = Instant::now();
    let q = Mutex::new(Queue {
        items: VecDeque::from([Work::Dir(root.to_path_buf())]),
        pending: 1,
    });
    let ready = Condvar::new();
    let total = Mutex::new(Found::default());
    let failed: Mutex<Option<String>> = Mutex::new(None);
    let worker = || {
        let (mut items, mut scratch, mut buf) = (Vec::new(), Vec::new(), Vec::new());
        let mut mine = Found::default();
        loop {
            let work = {
                let mut g = q.lock().expect("lock");
                loop {
                    if let Some(w) = g.items.pop_front() {
                        break Some(w);
                    }
                    if g.pending == 0 {
                        break None;
                    }
                    g = ready.wait(g).expect("lock");
                }
            };
            let Some(work) = work else {
                ready.notify_all();
                break;
            };
            let mut new = Vec::new();
            match work {
                Work::Dir(dir) => match list(&dir, how, &mut items, &mut scratch) {
                    Err(e) => *failed.lock().expect("lock") = Some(e),
                    Ok(()) => {
                        mine.dirs += 1;
                        let dir = Arc::new(dir);
                        let mut chunk = Vec::new();
                        for it in items.drain(..) {
                            if it.dir {
                                new.push(Work::Dir(dir.join(&it.name)));
                            } else if it.file {
                                mine.files += 1;
                                mine.meta = mine.meta.wrapping_add(it.meta);
                                mine.bytes += it.bytes;
                                if read {
                                    chunk.push(it.name);
                                    if chunk.len() == CHUNK {
                                        new.push(Work::Files(
                                            dir.clone(),
                                            std::mem::take(&mut chunk),
                                        ));
                                    }
                                }
                            }
                        }
                        if !chunk.is_empty() {
                            new.push(Work::Files(dir, chunk));
                        }
                    }
                },
                Work::Files(dir, names) => {
                    for n in names {
                        match read_file(&dir.join(n), &mut buf) {
                            Ok(h) => mine.content = mine.content.wrapping_add(h),
                            Err(e) => *failed.lock().expect("lock") = Some(e),
                        }
                    }
                }
            }
            let mut g = q.lock().expect("lock");
            let added = new.len();
            g.items.extend(new);
            g.pending = g.pending + added - 1;
            drop(g);
            if added > 0 {
                ready.notify_all();
            }
        }
        let mut t = total.lock().expect("lock");
        t.files += mine.files;
        t.dirs += mine.dirs;
        t.meta = t.meta.wrapping_add(mine.meta);
        t.content = t.content.wrapping_add(mine.content);
        t.bytes += mine.bytes;
    };
    if threads <= 1 {
        worker();
    } else {
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(worker);
            }
        });
    }
    if let Some(e) = failed.into_inner().expect("lock") {
        return Err(e);
    }
    let ms = start.elapsed().as_secs_f64() * 1e3;
    Ok((total.into_inner().expect("lock"), ms))
}

/// Walks `root` on `threads` threads (one means this thread), reading every file's bytes if
/// `read` is set. Returns what it found and the milliseconds it took.
pub fn walk(root: &Path, how: List, threads: usize, read: bool) -> Result<(Found, f64), String> {
    let start = Instant::now();
    let stack = Mutex::new(vec![root.to_path_buf()]);
    let pending = AtomicUsize::new(1);
    let (files, dirs, meta, content, bytes) = (
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
    );
    let failed: Mutex<Option<String>> = Mutex::new(None);
    let worker = || {
        let (mut items, mut scratch, mut buf) = (Vec::new(), Vec::new(), Vec::new());
        let (mut f, mut d, mut m, mut c, mut b) = (0u64, 0u64, 0u64, 0u64, 0u64);
        loop {
            let next = stack.lock().expect("lock").pop();
            let Some(dir) = next else {
                if pending.load(Ordering::Acquire) == 0 {
                    break;
                }
                std::thread::yield_now();
                continue;
            };
            if let Err(e) = list(&dir, how, &mut items, &mut scratch) {
                *failed.lock().expect("lock") = Some(e);
                pending.fetch_sub(1, Ordering::AcqRel);
                continue;
            }
            d += 1;
            let mut subs = Vec::new();
            for it in items.drain(..) {
                let p = dir.join(&it.name);
                if it.dir {
                    subs.push(p);
                } else if it.file {
                    f += 1;
                    m = m.wrapping_add(it.meta);
                    b += it.bytes;
                    if read {
                        match read_file(&p, &mut buf) {
                            Ok(h) => c = c.wrapping_add(h),
                            Err(e) => *failed.lock().expect("lock") = Some(e),
                        }
                    }
                }
            }
            pending.fetch_add(subs.len(), Ordering::AcqRel);
            stack.lock().expect("lock").extend(subs);
            pending.fetch_sub(1, Ordering::AcqRel);
        }
        files.fetch_add(f, Ordering::Relaxed);
        dirs.fetch_add(d, Ordering::Relaxed);
        meta.fetch_add(m, Ordering::Relaxed);
        content.fetch_add(c, Ordering::Relaxed);
        bytes.fetch_add(b, Ordering::Relaxed);
    };
    if threads <= 1 {
        worker();
    } else {
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(worker);
            }
        });
    }
    if let Some(e) = failed.into_inner().expect("lock") {
        return Err(e);
    }
    let ms = start.elapsed().as_secs_f64() * 1e3;
    Ok((
        Found {
            files: files.into_inner(),
            dirs: dirs.into_inner(),
            meta: meta.into_inner(),
            content: content.into_inner(),
            bytes: bytes.into_inner(),
        },
        ms,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tree(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "carboy-spike-0b-walk-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        for (p, n) in [
            ("a/x.txt", 64),
            ("a/deep/y.txt", 5000),
            ("b.txt", 3),
            ("c/d/e/f.txt", 0),
        ] {
            let f = root.join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, vec![b'x'; n]).unwrap();
        }
        // Many files in one folder, so a listing needs more than one call.
        for i in 0..3000 {
            fs::write(
                root.join(format!("many-{i:05}-with-a-longer-name.txt")),
                [b'y'; 10],
            )
            .unwrap();
        }
        root
    }

    #[test]
    fn every_listing_and_thread_count_finds_the_same_files_and_facts() {
        let root = tree("same");
        let (base, _) = walk(&root, List::ReadDirStat, 1, true).unwrap();
        assert_eq!(base.files, 3004);
        assert_eq!(base.dirs, 6);
        for (how, threads) in [(List::Bulk, 1), (List::Bulk, 4), (List::ReadDirStat, 4)] {
            let (f, _) = walk(&root, how, threads, true).unwrap();
            assert_eq!(
                (f.files, f.dirs, f.bytes),
                (base.files, base.dirs, base.bytes)
            );
            assert_eq!(f.meta, base.meta, "{how:?} on {threads} threads");
            assert_eq!(f.content, base.content, "{how:?} on {threads} threads");
        }
        for threads in [1, 4] {
            let (f, _) = walk_split(&root, List::Bulk, Split::File, threads, true).unwrap();
            assert_eq!(
                (f.files, f.dirs, f.bytes, f.meta, f.content),
                (base.files, base.dirs, base.bytes, base.meta, base.content),
                "split by file on {threads} threads"
            );
        }
        let (names, _) = walk(&root, List::Names, 2, false).unwrap();
        assert_eq!((names.files, names.dirs), (base.files, base.dirs));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_missing_folder_fails_and_does_not_hang() {
        let gone = std::env::temp_dir().join("carboy-spike-0b-no-such-folder");
        for how in [List::Names, List::ReadDirStat, List::Bulk] {
            assert!(walk(&gone, how, 3, false).is_err());
            assert!(walk_split(&gone, how, Split::File, 3, true).is_err());
        }
    }
}
