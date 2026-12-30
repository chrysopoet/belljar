//! The program behind the measurements of carboy's image (ADR k7qa), run by ledgerbook specs.
//! Each command prints one JSON object on standard output.
//!
//! ```text
//! measure pack [--threads N] TREE IMAGE        pack a folder; time, size, padding
//! measure open IMAGE                           map and open with no check, then the full check
//! measure read --by path|number [--threads N] [--at OFFSET --len BYTES] IMAGE
//!                                              list every folder and read every file of an image;
//!                                              with --at, of the BYTES-long image that starts
//!                                              OFFSET bytes into the file (the EROFS spike's
//!                                              one-file layout)
//! measure host TREE                            the same read with the host's own calls
//! measure read --order shuffled IMAGE          every file once, in a random order, one thread
//! measure refresh TREE LINE [--journal] [--touch-count N] [--racy-count N] [--behind K]
//!                                              refresh a line after changing N files; or right
//!                                              after a refresh that changed N files (racy); or
//!                                              from a token K events behind
//! measure replay-trace BEFORE AFTER TRACE --workspace DIR
//!                                              replay an strace log's changes under DIR in a layer
//!                                              over the tree BEFORE lists; compare with AFTER
//! measure refresh-parts TREE LINE [--journal] [--touch-count N]
//!                                              the same refresh, its parts timed apart:
//!                                              the build in memory, the write, the sync
//! measure sync DIR --bytes N --how full|plain|barrier|none
//!                                              write N bytes beside DIR, sync them, rename
//! measure journal-age ROOT FOLDER              replay FSEvents from event 0; is FOLDER's last change in it
//! measure journal-behind ROOT --events K       replay FSEvents from K events before now
//! measure layer-list --files N                 list folders through a layer of N files
//! measure checkpoint --files N                 checkpoint and rewind a layer of N files
//! measure layer-flush --files N --scale S --how synced|unsynced
//!                                              flush a layer file of a world's capacity (times S)
//!                                              after writing N files of 1,000 bytes
//! measure make-tree DIR --files N               N files of 64 bytes, 100 to a folder; kept once made
//! measure compose WORK --pack-mib N --how copy|shared
//!                                              make a world's image of a root image (32 MiB), a
//!                                              pack image of N MiB placed at toolchains/pack and
//!                                              100 files of the world's own, copying the bytes or
//!                                              taking the root's and the pack's in place; the two
//!                                              images are made once in WORK and kept
//! measure diff TREE LINE --what WHAT --changes N
//!                                              make N changes in TREE, then time WHAT: `diff` of the
//!                                              line's images before and after; `diff-snapshot` of
//!                                              the image before and a snapshot not of the line;
//!                                              the alternatives ADR 3tun rejected, `by-number` of
//!                                              the line's images and `by-path` of the image and the
//!                                              snapshot; `refresh-diff` and `refresh-diff-journal`
//!                                              (the refresh, then the diff); or `walk-compare` (a
//!                                              parallel walk compared with the walk before)
//! ```

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use belljar_image::{Access, Entry, Image, Kind, ReadSet};
use belljar_layer::{MappedImage, snapshot_with};

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// The hash of one file, from its path and its bytes, as spike 0 computes it, so the checksums and
/// the cost of hashing compare with ADRs 0003 and 0004. Files are combined by adding their hashes.
fn file_hash(path: &[u8], bytes: &[u8]) -> u64 {
    const P: u64 = 0x0000_0100_0000_01b3;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in path {
        h = (h ^ b as u64).wrapping_mul(P);
    }
    let (words, tail) = bytes.as_chunks::<8>();
    for c in words {
        h = (h ^ u64::from_le_bytes(*c)).wrapping_mul(P).rotate_left(29);
    }
    for &b in tail {
        h = (h ^ b as u64).wrapping_mul(P);
    }
    h ^ bytes.len() as u64
}

fn arg(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1).cloned())
}

fn positional(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
        } else if a.starts_with("--") {
            skip = true;
        } else {
            out.push(a.clone());
        }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().cloned() else {
        eprintln!("measure: name a command: pack, open, read, host, refresh or checkpoint");
        std::process::exit(2);
    };
    let rest = &args[1..];
    let threads: usize = arg(rest, "--threads")
        .map(|t| t.parse().expect("--threads takes a number"))
        .unwrap_or_else(belljar_image::build::default_threads);
    let pos = positional(rest);
    match command.as_str() {
        "pack" => pack(Path::new(&pos[0]), Path::new(&pos[1]), threads),
        "open" => open(Path::new(&pos[0])),
        "read" if arg(rest, "--order").as_deref() == Some("shuffled") => {
            read_shuffled(Path::new(&pos[0]))
        }
        "read" => read(
            Path::new(&pos[0]),
            &arg(rest, "--by").unwrap_or_else(|| "path".into()),
            threads,
            arg(rest, "--at").map(|n| {
                let len = arg(rest, "--len").expect("--at needs --len");
                (
                    n.parse().expect("--at takes a number of bytes"),
                    len.parse().expect("--len takes a number of bytes"),
                )
            }),
        ),
        "refresh-parts" => refresh_parts(
            Path::new(&pos[0]),
            Path::new(&pos[1]),
            arg(rest, "--touch-count").map(|n| n.parse().expect("--touch-count takes a number")),
            rest.iter().any(|a| a == "--journal"),
            threads,
        ),
        "sync" => sync(
            Path::new(&pos[0]),
            arg(rest, "--bytes")
                .map(|n| n.parse().expect("--bytes takes a number"))
                .unwrap_or(16_000_000),
            &arg(rest, "--how").unwrap_or_else(|| "full".into()),
        ),
        "journal-age" => journal_age(Path::new(&pos[0]), Path::new(&pos[1])),
        "journal-behind" => journal_behind(
            Path::new(&pos[0]),
            arg(rest, "--events")
                .map(|n| n.parse().expect("--events takes a number"))
                .unwrap_or(1_000_000),
        ),
        "layer-list" => layer_list(
            arg(rest, "--files")
                .map(|n| n.parse().expect("--files takes a number"))
                .unwrap_or(10_000),
        ),
        "compose" => compose(
            Path::new(&pos[0]),
            arg(rest, "--pack-mib")
                .map(|n| n.parse().expect("--pack-mib takes a number"))
                .unwrap_or(300),
            &arg(rest, "--how").unwrap_or_else(|| "shared".into()),
            threads,
        ),
        "layer-flush" => layer_flush(
            arg(rest, "--files")
                .map(|n| n.parse().expect("--files takes a number"))
                .unwrap_or(0),
            arg(rest, "--scale")
                .map(|n| n.parse().expect("--scale takes a number"))
                .unwrap_or(1),
            &arg(rest, "--how").unwrap_or_else(|| "synced".into()),
        ),
        "host" => host(Path::new(&pos[0])),
        "checkpoint" => checkpoint(
            arg(rest, "--files")
                .map(|n| n.parse().expect("--files takes a number"))
                .unwrap_or(10_000),
        ),
        "refresh" => refresh(
            Path::new(&pos[0]),
            Path::new(&pos[1]),
            arg(rest, "--touch"),
            arg(rest, "--touch-count").map(|n| n.parse().expect("--touch-count takes a number")),
            arg(rest, "--racy-count").map(|n| n.parse().expect("--racy-count takes a number")),
            arg(rest, "--behind").map(|n| n.parse().expect("--behind takes a number")),
            rest.iter().any(|a| a == "--journal"),
            threads,
        ),
        "make-tree" => make_tree(
            Path::new(&pos[0]),
            arg(rest, "--files")
                .map(|n| n.parse().expect("--files takes a number"))
                .unwrap_or(100_000),
        ),
        "diff" => diff(
            Path::new(&pos[0]),
            Path::new(&pos[1]),
            &arg(rest, "--what").expect("--what names what is timed"),
            arg(rest, "--changes")
                .map(|n| n.parse().expect("--changes takes a number"))
                .unwrap_or(100),
            threads,
        ),
        "replay-trace" => replay_trace(
            Path::new(&pos[0]),
            Path::new(&pos[1]),
            Path::new(&pos[2]),
            &arg(rest, "--workspace").expect("--workspace names the traced folder"),
        ),
        other => {
            eprintln!("measure: unknown command '{other}'");
            std::process::exit(2);
        }
    }
}

fn pack(tree: &Path, image: &Path, threads: usize) {
    let t = Instant::now();
    let made =
        snapshot_with(&belljar_layer::walk::DirSource::new(tree), image, threads).expect("pack");
    let total = ms(t);
    let mapped =
        MappedImage::open_unchecked(image).expect("valid layer measurement requires this step");
    let img = mapped.image();
    let mut file_bytes = 0u64;
    for n in 0..img.number_space() {
        let e = img
            .entry(n)
            .expect("valid layer measurement requires this step");
        file_bytes += e.size();
    }
    let layout = img.layout();
    println!(
        "{{\"total_ms\":{total:.3},\"entries\":{},\"image_bytes\":{},\"data_bytes\":{},\"padding_bytes\":{},\"threads\":{threads},\"digest\":\"{}\"}}",
        made.entries,
        made.len,
        layout.data_len,
        layout.data_len - file_bytes,
        hex(&made.digest)
    );
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn open(image: &Path) {
    let t = Instant::now();
    let mapped =
        MappedImage::open_unchecked(image).expect("valid layer measurement requires this step");
    let open_ms = ms(t);
    let t = Instant::now();
    mapped
        .image()
        .verify()
        .expect("valid layer measurement requires this step");
    let verify_ms = ms(t);
    println!(
        "{{\"open_ms\":{open_ms:.4},\"verify_ms\":{verify_ms:.3},\"entries\":{}}}",
        mapped.image().len()
    );
}

/// Reads a folder's files as a program does: a listing, then for each file a lookup (by path or by
/// entry number), a read with the data, a read that returns nothing, and its bit in the read set.
fn read_folder(
    image: &Image<'_>,
    folder: &Entry<'_>,
    by_path: bool,
    reads: &ReadSet<'_>,
    buf: &mut [u8],
) -> (u64, u64) {
    let mut sum = 0u64;
    let mut files = 0u64;
    reads.record(Access::List, folder.number());
    for child in image
        .list(folder)
        .expect("valid layer measurement requires this step")
    {
        let child = child.expect("valid layer measurement requires this step");
        if child.kind() != Kind::File {
            continue;
        }
        let entry = if by_path {
            image
                .find(child.path())
                .expect("measurement fixture must be present and readable")
                .expect("valid layer measurement requires this step")
        } else {
            image
                .entry(child.number())
                .expect("valid layer measurement requires this step")
        };
        reads.record(Access::Open, entry.number());
        // A read with the data, and one that finds the end, as a program reads a file.
        let mut at = 0u64;
        loop {
            let n = image
                .read_at(&entry, at, &mut buf[at as usize..])
                .expect("valid layer measurement requires this step");
            if n == 0 {
                break;
            }
            at += n as u64;
        }
        sum = sum.wrapping_add(file_hash(entry.path(), &buf[..at as usize]));
        files += 1;
    }
    (sum, files)
}

fn read(path: &Path, by: &str, threads: usize, at: Option<(usize, usize)>) {
    let by_path = match by {
        "path" => true,
        "number" => false,
        other => panic!("--by takes path or number, not {other}"),
    };
    let t_all = Instant::now();
    let (mapped, raw);
    let image = match at {
        None => {
            mapped = MappedImage::open_unchecked(path)
                .expect("valid layer measurement requires this step");
            mapped.image()
        }
        Some((at, len)) => {
            // SAFETY: the file is not written while it is mapped; a measurement owns it.
            raw = unsafe {
                memmap2::Mmap::map(
                    &File::open(path).expect("measurement fixture must be present and readable"),
                )
                .expect("valid layer measurement requires this step")
            };
            Image::open(&raw[at..at + len]).expect("valid layer measurement requires this step")
        }
    };
    let open_ms = ms(t_all);
    let bits: Vec<AtomicU64> = (0..ReadSet::words_for(image.number_space()))
        .map(|_| AtomicU64::new(0))
        .collect();
    let room: Vec<AtomicU64> = (0..belljar_image::DEFAULT_MISSES)
        .map(|_| AtomicU64::new(0))
        .collect();
    let reads = ReadSet::new(&bits, &room);
    // The folders, found before the clock starts, as a program finds them from its own walk.
    let folders: Vec<u32> = (0..image.number_space())
        .filter(|&n| {
            image
                .entry(n)
                .map(|e| e.kind() == Kind::Folder)
                .unwrap_or(false)
        })
        .collect();
    // Two passes: the first as a program meets the image in a new process (caches and clock cold),
    // the second with them warm, as spike 0b measured with a table built before its clock started.
    let mut passes = [0f64; 2];
    let mut first_all = 0f64;
    let (mut sum_out, mut files_out) = (0u64, 0u64);
    for (pass, slot) in passes.iter_mut().enumerate() {
        let next = AtomicUsize::new(0);
        let sum = AtomicU64::new(0);
        let files = AtomicU64::new(0);
        let t = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..threads.max(1) {
                s.spawn(|| {
                    let mut buf = vec![0u8; 2 << 20];
                    let (mut my_sum, mut my_files) = (0u64, 0u64);
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&n) = folders.get(i) else { break };
                        let folder = image
                            .entry(n)
                            .expect("valid layer measurement requires this step");
                        let (s, f) = read_folder(&image, &folder, by_path, &reads, &mut buf);
                        my_sum = my_sum.wrapping_add(s);
                        my_files += f;
                    }
                    sum.fetch_add(my_sum, Ordering::Relaxed);
                    files.fetch_add(my_files, Ordering::Relaxed);
                });
            }
        });
        *slot = ms(t);
        if pass == 0 {
            first_all = ms(t_all);
        }
        sum_out = sum.load(Ordering::Relaxed);
        files_out = files.load(Ordering::Relaxed);
    }
    let (first_ms, total_ms, all_ms, files) = (passes[0], passes[1], first_all, files_out);
    assert_eq!(reads.numbers().count() as u64, files + folders.len() as u64);
    println!(
        "{{\"total_ms\":{total_ms:.3},\"first_ms\":{first_ms:.3},\"open_ms\":{open_ms:.4},\"all_ms\":{all_ms:.3},\"files\":{files},\"threads\":{threads},\"per_file_ns\":{:.1},\"checksum\":\"{:016x}\"}}",
        total_ms * 1e6 / files.max(1) as f64,
        sum_out
    );
}

fn host(tree: &Path) {
    let t = Instant::now();
    let mut buf = vec![0u8; 2 << 20];
    let mut sum = 0u64;
    let mut files = 0u64;
    let mut todo = vec![tree.to_path_buf()];
    while let Some(dir) = todo.pop() {
        let mut items: Vec<_> = fs::read_dir(&dir)
            .expect("valid layer measurement requires this step")
            .map(|e| e.expect("valid layer measurement requires this step"))
            .collect();
        items.sort_by_key(|e| e.file_name());
        let mut folder_sum = 0u64;
        for item in items {
            let ft = item
                .file_type()
                .expect("valid layer measurement requires this step");
            if ft.is_dir() {
                todo.push(item.path());
            } else if ft.is_file() {
                let mut f =
                    File::open(item.path()).expect("valid layer measurement requires this step");
                let mut at = 0;
                loop {
                    let n = f
                        .read(&mut buf[at..])
                        .expect("valid layer measurement requires this step");
                    if n == 0 {
                        break;
                    }
                    at += n;
                }
                let path = item.path();
                let rel = path
                    .strip_prefix(tree)
                    .expect("valid layer measurement requires this step");
                folder_sum = folder_sum
                    .wrapping_add(file_hash(rel.as_os_str().as_encoded_bytes(), &buf[..at]));
                files += 1;
            }
        }
        sum = sum.wrapping_add(folder_sum);
    }
    let total_ms = ms(t);
    println!(
        "{{\"total_ms\":{total_ms:.3},\"first_ms\":{total_ms:.3},\"open_ms\":0,\"all_ms\":{total_ms:.3},\"files\":{files},\"per_file_ns\":{:.1},\"checksum\":\"{sum:016x}\"}}",
        total_ms * 1e6 / files.max(1) as f64
    );
}

/// Refreshes the line in `line` from `tree`, after rewriting the file `touch` (relative to `tree`)
/// if one is named: the walk, the comparison, and the write of what changed. A line that does not
/// exist yet is made first, outside the clock. Prints how many entry numbers the refresh kept.
#[allow(clippy::too_many_arguments)]
fn refresh(
    tree: &Path,
    line_dir: &Path,
    touch: Option<String>,
    touch_count: Option<usize>,
    racy_count: Option<usize>,
    behind: Option<u64>,
    journal: bool,
    threads: usize,
) {
    use belljar_image::build::Refresh;
    let line = belljar_layer::Line::new(line_dir);
    let source = belljar_layer::walk::DirSource::new(tree);
    let fse = belljar_fsevents::FsEvents::new(tree).expect("a journal");
    let run = |line: &belljar_layer::Line| -> (Refresh, String) {
        if journal {
            let r = line
                .refresh_from_with(&source, &fse, threads)
                .expect("refresh");
            let how = match r.walked {
                None => format!("hint:{}", r.hinted_folders),
                Some(why) => format!("walk:{why:?}"),
            };
            (r.refresh, how)
        } else {
            (
                line.refresh_with(&source, threads).expect("refresh"),
                "walk".into(),
            )
        }
    };
    if line
        .current()
        .expect("valid layer measurement requires this step")
        .is_none()
    {
        run(&line);
    }
    // Right after a refresh that changed these files: they are racy, and equal (ADR k7qa).
    if let Some(n) = racy_count {
        let files = pick_files(&line, n);
        touch_files(tree, &files);
        if journal {
            std::thread::sleep(std::time::Duration::from_millis(1000));
        }
        run(&line);
        // FSEvents stalls a replay of events younger than about a second by about 150 ms
        // (ledgerbook batch 20261210T011826-9059, see measurements/carboy/adr-0010/refresh-spec.toml).
        if journal {
            std::thread::sleep(std::time::Duration::from_millis(1000));
        }
    }
    // A stored token `k` events behind now, as a line last refreshed that long ago.
    if let Some(k) = behind {
        use belljar_image::journal::Journal;
        let now = fse.now().expect("a token");
        let id = u64::from_le_bytes(
            now.0[16..24]
                .try_into()
                .expect("valid layer measurement requires this step"),
        );
        let mut token = now.0[..16].to_vec();
        token.extend_from_slice(&id.saturating_sub(k).to_le_bytes());
        let at = line_dir.join("current");
        let text =
            std::fs::read_to_string(&at).expect("valid layer measurement requires this step");
        let mut out: String = text
            .lines()
            .filter(|l| !l.starts_with("token "))
            .map(|l| format!("{l}\n"))
            .collect();
        out.push_str(&format!("token {}\n", hex(&token)));
        std::fs::write(&at, out).expect("valid layer measurement requires this step");
    }
    let before: std::collections::HashMap<Vec<u8>, u32> = {
        let m = line
            .current()
            .expect("measurement fixture must be present and readable")
            .expect("valid layer measurement requires this step");
        let img = m.image();
        (0..img.number_space())
            .filter_map(|n| img.entry(n).ok())
            .map(|e| (e.path().to_vec(), e.number()))
            .collect()
    };
    let mut touched: Vec<String> = touch.into_iter().collect();
    if let Some(n) = touch_count {
        touched.extend(pick_files(&line, n));
    }
    touch_files(tree, &touched);
    if journal && !touched.is_empty() {
        // The journal records a change a little after it is made (ADR k7qa); a caller that
        // refreshes at each turn refreshes later than this.
        std::thread::sleep(std::time::Duration::from_millis(1000));
    }
    let t = Instant::now();
    let (done, how) = run(&line);
    let total = ms(t);
    let m = line
        .current()
        .expect("measurement fixture must be present and readable")
        .expect("valid layer measurement requires this step");
    let img = m.image();
    let kept = (0..img.number_space())
        .filter_map(|n| img.entry(n).ok())
        .filter(|e| before.get(e.path()) == Some(&e.number()))
        .count();
    let (made, read, kept_files, bytes, base) = match &done {
        Refresh::Unchanged => (0, 0, 0, 0, 0),
        Refresh::Made(s) => (
            1,
            s.files_read,
            s.files_kept,
            s.len,
            u8::from(s.base.is_some()),
        ),
    };
    println!(
        "{{\"total_ms\":{total:.3},\"made\":{made},\"files_read\":{read},\"files_kept\":{kept_files},\"image_bytes\":{bytes},\"has_base\":{base},\"entries\":{},\"kept_numbers\":{kept},\"threads\":{threads},\"how\":\"{how}\",\"digest\":\"{}\"}}",
        img.len(),
        hex(&img.digest())
    );
}

/// A layer with `files` small files written, in folders of 100: the time and the bytes of a
/// checkpoint of it, and of a rewind to it after 100 more files (carboy ADR k7qa).
/// A flush of a layer file with the capacity a process VM gives a world's layer (131,072 rows,
/// 4 MiB of paths, 65,536 extents, 32,768 data pages), each times `scale`, after `files` files
/// of 1,000 bytes. Prints the flush's time and the file's bytes written so far.
/// A tree of `mib` MiB in files of 128 KiB and one of 1 KiB for each, 64 to a folder, each file's
/// bytes from its number, as a toolchain holds large and small files.
fn mib_tree(mib: u64, seed: u8) -> belljar_testkit::image::FakeTree {
    let mut t = belljar_testkit::image::FakeTree::new();
    let files = mib * 8;
    for i in 0..files {
        let mut big = vec![seed; 128 * 1024];
        big[..8].copy_from_slice(&i.to_le_bytes());
        t.file(format!("d{}/f{i}.bin", i / 64).as_bytes(), &big);
        t.file(
            format!("d{}/f{i}.txt", i / 64).as_bytes(),
            &[seed ^ i as u8; 1024],
        );
    }
    t.modified = (1_000_000, 0);
    t
}

/// Makes the image of `tree` at `path` once; a later run maps the kept one.
fn kept_image(path: &Path, tree: impl FnOnce() -> belljar_testkit::image::FakeTree) -> MappedImage {
    if MappedImage::open(path).is_err() {
        belljar_layer::snapshot(&tree(), path).expect("a kept image");
    }
    MappedImage::open(path).expect("a kept image")
}

fn compose(work: &Path, pack_mib: u64, how: &str, threads: usize) {
    use belljar_image::place::{ImageSource, Placed};
    fs::create_dir_all(work).expect("the work folder");
    let root_map = kept_image(&work.join("root-32.img"), || mib_tree(32, 1));
    let pack_map = kept_image(&work.join(format!("pack-{pack_mib}.img")), || {
        mib_tree(pack_mib, 2)
    });
    let (root, pack) = (root_map.image(), pack_map.image());
    let mut own = belljar_testkit::image::FakeTree::new();
    for i in 0..100 {
        own.file(format!("src/f{i}.rs").as_bytes(), &[b'x'; 2000]);
    }
    let (rs, ps) = (ImageSource::new(&root, 0), ImageSource::new(&pack, 1));
    let placed = Placed::new(&rs)
        .at(b"toolchains/pack", &ps)
        .expect("a place")
        .at(b"work", &own)
        .expect("a place");
    let out = work.join(format!("world-{how}.img"));
    let _ = fs::remove_file(&out);
    let t = Instant::now();
    let made = match how {
        "copy" => snapshot_with(&placed, &out, threads),
        "shared" => belljar_layer::snapshot_shared(&placed, &[root, pack], &out, threads),
        other => {
            eprintln!("measure: --how is copy or shared, not {other}");
            std::process::exit(2);
        }
    }
    .expect("the world's image");
    let compose_ms = ms(t);
    // The image reads back with what it needs, and holds every entry of the root and the pack,
    // the folders `toolchains`, `work` and `work/src`, and the 100 own files.
    let reads_back = match how {
        "copy" => MappedImage::open(&out).is_ok(),
        _ => MappedImage::open_with(
            &out,
            None,
            &[
                &work.join("root-32.img"),
                &work.join(format!("pack-{pack_mib}.img")),
            ],
        )
        .is_ok(),
    } && made.entries == root.len() + pack.len() + 103;
    let image_bytes = fs::metadata(&out).expect("the image").len();
    let _ = fs::remove_file(&out);
    println!(
        "{{\"compose_ms\":{compose_ms:.3},\"image_bytes\":{image_bytes},\"files_shared\":{},\"files_read\":{},\"reads_back\":{reads_back}}}",
        made.files_shared, made.files_read
    );
    if !reads_back {
        std::process::exit(3);
    }
}

fn layer_flush(files: usize, scale: u32, how: &str) {
    use belljar_image::layer::Capacity;
    let dir = std::env::temp_dir().join(format!("carboy-measure-flush-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("empty")).expect("valid layer measurement requires this step");
    let image_path = dir.join("empty.img");
    snapshot_with(
        &belljar_layer::walk::DirSource::new(dir.join("empty")),
        &image_path,
        1,
    )
    .expect("pack");
    let mapped =
        MappedImage::open(&image_path).expect("valid layer measurement requires this step");
    let image = mapped.image();
    let cap = Capacity {
        entries: (1 << 17) * scale,
        path_bytes: (4 << 20) * scale,
        extents: (1 << 16) * scale,
        data_pages: (1 << 15) * scale,
    };
    let mut file = belljar_layer::LayerFile::create(&dir.join("layer"), &image, cap, 4096)
        .expect("valid layer measurement requires this step");
    for i in 0..files {
        file.apply(|layer| {
            let d = format!("d{}", i / 100);
            if i.is_multiple_of(100) {
                layer.mkdir(d.as_bytes(), 0o755, 1)?;
            }
            let p = format!("{d}/f{i}.rs");
            layer.create_file(p.as_bytes(), 0o644, 1)?;
            layer.write(p.as_bytes(), 0, &[b'x'; 1000], 1).map(|_| ())
        })
        .expect("valid layer measurement requires this step");
    }
    let t = Instant::now();
    match how {
        "synced" => {
            file.flush()
                .expect("valid layer measurement requires this step");
        }
        "unsynced" => flush_unsynced(&mut file),
        other => panic!("--how takes synced or unsynced, not {other}"),
    }
    let flush_ms = ms(t);
    let view_ok = {
        let bytes = belljar_layer::read_layer_file(&dir.join("layer"))
            .expect("valid layer measurement requires this step");
        let view = belljar_image::layer::LayerView::open(&bytes, &image)
            .expect("valid layer measurement requires this step");
        view.verify().is_ok() && view.generation() == 1
    };
    println!(
        "{{\"flush_ms\":{flush_ms:.4},\"files\":{files},\"scale\":{scale},\"read_back\":{view_ok}}}"
    );
    drop(file);
    drop(mapped);
    let _ = std::fs::remove_dir_all(&dir);
    if !view_ok {
        std::process::exit(3);
    }
}

/// The flush that leaves the sync to the caller.
fn flush_unsynced(file: &mut belljar_layer::LayerFile<'_, '_>) {
    file.flush_unsynced()
        .expect("valid layer measurement requires this step");
}

fn checkpoint(files: usize) {
    use belljar_image::layer::{Capacity, Layer, LayerLayout};
    let empty = std::env::temp_dir().join(format!("carboy-measure-empty-{}", std::process::id()));
    std::fs::create_dir_all(&empty).expect("valid layer measurement requires this step");
    let image_path = empty.with_extension("img");
    snapshot_with(&belljar_layer::walk::DirSource::new(&empty), &image_path, 1).expect("pack");
    let mapped =
        MappedImage::open(&image_path).expect("valid layer measurement requires this step");
    let image = mapped.image();
    let n = files as u32 + 200;
    let cap = Capacity {
        entries: n + n / 100 + 16,
        path_bytes: n * 24,
        extents: 64,
        data_pages: n / 8 + 64,
    };
    let lay = LayerLayout::new(cap).expect("valid layer measurement requires this step");
    let mut mem = vec![0u8; lay.total as usize];
    let mut layer = Layer::new(&mut mem, &image, cap, u32::MAX)
        .expect("valid layer measurement requires this step");
    let make = |layer: &mut Layer<'_, '_, '_>, i: usize| {
        let d = format!("d{}", i / 100);
        if i.is_multiple_of(100) {
            layer
                .mkdir(d.as_bytes(), 0o755, 1)
                .expect("valid layer measurement requires this step");
        }
        let p = format!("{d}/f{i}.rs");
        layer
            .create_file(p.as_bytes(), 0o644, 1)
            .expect("valid layer measurement requires this step");
        layer
            .write(p.as_bytes(), 0, &[b'x'; 1000], 1)
            .expect("valid layer measurement requires this step");
    };
    for i in 0..files {
        make(&mut layer, i);
    }
    let rows = files + files.div_ceil(100);
    let mut cp = vec![0u8; layer.checkpoint_len()];
    let t = Instant::now();
    let bytes = layer
        .checkpoint(&mut cp)
        .expect("valid layer measurement requires this step");
    let checkpoint_ms = ms(t);
    for i in files..files + 100 {
        make(&mut layer, i);
    }
    let t = Instant::now();
    layer
        .rewind(&cp)
        .expect("valid layer measurement requires this step");
    let rewind_ms = ms(t);
    println!(
        "{{\"checkpoint_ms\":{checkpoint_ms:.4},\"rewind_ms\":{rewind_ms:.4},\"checkpoint_bytes\":{bytes},\"index_bytes\":{},\"rows\":{rows},\"bytes_per_row\":{:.2}}}",
        lay.slots * 4,
        bytes as f64 / rows as f64
    );
    drop(mapped);
    let _ = std::fs::remove_file(&image_path);
    let _ = std::fs::remove_dir_all(&empty);
}

/// `n` files of the line's current image, spread over the tree: the first file of every
/// (folders / n)th folder below the root, or, when the root holds no folder (a flat tree), every
/// (files / n)th file of the root.
fn pick_files(line: &belljar_layer::Line, n: usize) -> Vec<String> {
    let m = line
        .current()
        .expect("measurement fixture must be present and readable")
        .expect("valid layer measurement requires this step");
    let img = m.image();
    let top: Vec<_> = img
        .list(
            &img.root()
                .expect("measurement fixture must be present and readable"),
        )
        .expect("valid layer measurement requires this step")
        .filter_map(|c| c.ok())
        .collect();
    let folders: Vec<_> = top.iter().filter(|c| c.kind() == Kind::Folder).collect();
    let mut out = Vec::new();
    if folders.is_empty() {
        let files: Vec<_> = top.iter().filter(|c| c.kind() == Kind::File).collect();
        let step = (files.len() / n.max(1)).max(1);
        for f in files.iter().step_by(step).take(n) {
            out.push(
                String::from_utf8(f.path().to_vec())
                    .expect("valid layer measurement requires this step"),
            );
        }
        return out;
    }
    let step = (folders.len() / n.max(1)).max(1);
    for f in folders.iter().step_by(step).take(n) {
        let file = img
            .list(f)
            .expect("valid layer measurement requires this step")
            .filter_map(|c| c.ok())
            .find(|c| c.kind() == Kind::File)
            .expect("a file in each folder");
        out.push(
            String::from_utf8(file.path().to_vec())
                .expect("valid layer measurement requires this step"),
        );
    }
    out
}

/// Rewrites each file, flipping its last byte, so its size stays and only its content and times
/// change.
fn touch_files(tree: &Path, files: &[String]) {
    for rel in files {
        let at = tree.join(rel);
        let mut bytes = std::fs::read(&at).expect("the file to touch");
        if let Some(b) = bytes.last_mut() {
            *b ^= 1;
        }
        std::fs::write(&at, &bytes).expect("valid layer measurement requires this step");
    }
}

/// A sink in memory, so a refresh's build is timed without the file it would write.
struct MemSink(std::sync::Mutex<Vec<u8>>);

impl belljar_image::build::Sink for MemSink {
    fn set_len(&self, len: u64) -> Result<(), belljar_image::build::SinkError> {
        self.0
            .lock()
            .expect("valid layer measurement requires this step")
            .resize(len as usize, 0);
        Ok(())
    }
    fn write_at(&self, offset: u64, bytes: &[u8]) -> Result<(), belljar_image::build::SinkError> {
        let mut v = self
            .0
            .lock()
            .expect("valid layer measurement requires this step");
        let end = offset as usize + bytes.len();
        if v.len() < end {
            v.resize(end, 0);
        }
        v[offset as usize..end].copy_from_slice(bytes);
        Ok(())
    }
}

/// The parts of a refresh by walk, timed apart (carboy ADR k7qa, open question on the delta):
/// the walk, comparison and build of the new image in memory; writing it to a file; and the
/// sync `Line` makes before the rename (`F_FULLFSYNC` on macOS). The line itself is not changed,
/// so every run refreshes the same image against the files changed before it. With `journal`, a
/// token is taken before the changes and the build lists only what FSEvents says changed since,
/// after a wait of 1 s outside the clock, so the build is the metadata with almost no walk.
fn refresh_parts(
    tree: &Path,
    line_dir: &Path,
    touch_count: Option<usize>,
    journal: bool,
    threads: usize,
) {
    use belljar_image::journal::Journal;
    let line = belljar_layer::Line::new(line_dir);
    let source = belljar_layer::walk::DirSource::new(tree);
    if line
        .current()
        .expect("valid layer measurement requires this step")
        .is_none()
    {
        line.refresh_with(&source, threads)
            .expect("the first image");
    }
    let fse = belljar_fsevents::FsEvents::new(tree).expect("a journal");
    let token = journal.then(|| fse.now().expect("a token"));
    if let Some(n) = touch_count {
        let files = pick_files(&line, n);
        touch_files(tree, &files);
    }
    let hint = token.map(|t| {
        std::thread::sleep(std::time::Duration::from_millis(1000));
        fse.changes(&t, u64::MAX)
    });
    let image_path = line
        .current_path()
        .expect("measurement fixture must be present and readable")
        .expect("valid layer measurement requires this step");
    let written = std::fs::metadata(&image_path)
        .and_then(|m| m.modified())
        .expect("measurement fixture must be present and readable")
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() as i64, d.subsec_nanos()))
        .expect("valid layer measurement requires this step");
    let mapped = line
        .current()
        .expect("measurement fixture must be present and readable")
        .expect("valid layer measurement requires this step");
    let image = mapped.image();
    let previous = belljar_image::build::Previous {
        image: &image,
        written,
    };
    let sink = MemSink(std::sync::Mutex::new(Vec::new()));
    let t = Instant::now();
    let done = match &hint {
        Some(h) => belljar_image::build::refresh_hinted(previous, h, &source, &sink, threads),
        None => belljar_image::build::refresh_with(previous, &source, &sink, threads),
    }
    .expect("refresh");
    let build_ms = ms(t);
    let bytes = sink
        .0
        .into_inner()
        .expect("valid layer measurement requires this step");
    let files_read = match &done {
        belljar_image::build::Refresh::Made(s) => s.files_read,
        belljar_image::build::Refresh::Unchanged => 0,
    };
    let tmp = line_dir.join(format!(".parts.{}.partial", std::process::id()));
    let t = Instant::now();
    let f = File::create(&tmp).expect("valid layer measurement requires this step");
    std::io::Write::write_all(&mut &f, &bytes).expect("valid layer measurement requires this step");
    let write_ms = ms(t);
    let t = Instant::now();
    f.sync_all()
        .expect("valid layer measurement requires this step");
    let sync_ms = ms(t);
    drop(f);
    std::fs::remove_file(&tmp).expect("valid layer measurement requires this step");
    println!(
        "{{\"build_ms\":{build_ms:.3},\"write_ms\":{write_ms:.3},\"sync_ms\":{sync_ms:.3},\"image_bytes\":{},\"files_read\":{files_read},\"threads\":{threads}}}",
        bytes.len()
    );
}

#[cfg(unix)]
unsafe extern "C" {
    fn fsync(fd: i32) -> i32;
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
}

/// Writes `bytes` to a new file in `dir`, syncs it as `how` says, and renames it into place, as
/// `Line` writes an image (`bytes` of 16 MB) and its `current` file (about 200): the cost of each
/// way to sync (carboy ADR k7qa, open question on the delta). `full` is `F_FULLFSYNC`, which the
/// standard library's `sync_all` makes on macOS; `plain` is `fsync`; `barrier` is
/// `F_BARRIERFSYNC`; `none` does not sync.
fn sync(dir: &Path, bytes: usize, how: &str) {
    use std::io::Write;
    std::fs::create_dir_all(dir).expect("valid layer measurement requires this step");
    let data = vec![b'x'; bytes];
    let tmp = dir.join(format!(".sync.{}.partial", std::process::id()));
    let to = dir.join("sync.bin");
    let t = Instant::now();
    let mut f = File::create(&tmp).expect("valid layer measurement requires this step");
    f.write_all(&data)
        .expect("valid layer measurement requires this step");
    let write_ms = ms(t);
    let t = Instant::now();
    match how {
        "full" => f
            .sync_all()
            .expect("valid layer measurement requires this step"),
        #[cfg(unix)]
        "plain" => {
            use std::os::fd::AsRawFd;
            // SAFETY: a plain call on a descriptor this function owns.
            assert_eq!(unsafe { fsync(f.as_raw_fd()) }, 0, "fsync");
        }
        #[cfg(target_os = "macos")]
        "barrier" => {
            use std::os::fd::AsRawFd;
            const F_BARRIERFSYNC: i32 = 85;
            // SAFETY: a plain call on a descriptor this function owns.
            assert_eq!(
                unsafe { fcntl(f.as_raw_fd(), F_BARRIERFSYNC) },
                0,
                "F_BARRIERFSYNC"
            );
        }
        "none" => {}
        other => panic!("--how takes full, plain, barrier or none, not {other}"),
    }
    let sync_ms = ms(t);
    drop(f);
    let t = Instant::now();
    std::fs::rename(&tmp, &to).expect("valid layer measurement requires this step");
    let rename_ms = ms(t);
    println!(
        "{{\"write_ms\":{write_ms:.3},\"sync_ms\":{sync_ms:.3},\"rename_ms\":{rename_ms:.3},\"total_ms\":{:.3},\"bytes\":{bytes}}}",
        write_ms + sync_ms + rename_ms
    );
}

/// Every file of an image read once, by path, in a random order fixed by a seed, on one thread:
/// against `read`'s order (folder by folder, as the data lies), it shows what the order of the
/// data costs a cold read (carboy ADR k7qa, open question on the layout of the data).
fn read_shuffled(path: &Path) {
    let t_all = Instant::now();
    let mapped =
        MappedImage::open_unchecked(path).expect("valid layer measurement requires this step");
    let image = mapped.image();
    let mut files: Vec<u32> = (0..image.number_space())
        .filter(|&n| {
            image
                .entry(n)
                .map(|e| e.kind() == Kind::File)
                .unwrap_or(false)
        })
        .collect();
    // xorshift64*, seeded, so every run reads in the same order.
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    for i in (1..files.len()).rev() {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        let j = (x.wrapping_mul(0x2545_f491_4f6c_dd1d) % (i as u64 + 1)) as usize;
        files.swap(i, j);
    }
    let paths: Vec<Vec<u8>> = files
        .iter()
        .map(|&n| {
            image
                .entry(n)
                .expect("valid layer measurement requires this step")
                .path()
                .to_vec()
        })
        .collect();
    let mut buf = vec![0u8; 2 << 20];
    let mut sum = 0u64;
    let t = Instant::now();
    for p in &paths {
        let entry = image
            .find(p)
            .expect("measurement fixture must be present and readable")
            .expect("valid layer measurement requires this step");
        let mut at = 0u64;
        loop {
            let n = image
                .read_at(&entry, at, &mut buf[at as usize..])
                .expect("valid layer measurement requires this step");
            if n == 0 {
                break;
            }
            at += n as u64;
        }
        sum = sum.wrapping_add(file_hash(entry.path(), &buf[..at as usize]));
    }
    let first_ms = ms(t);
    let all_ms = ms(t_all);
    println!(
        "{{\"first_ms\":{first_ms:.3},\"all_ms\":{all_ms:.3},\"files\":{},\"checksum\":\"{sum:016x}\"}}",
        paths.len()
    );
}

/// Replays FSEvents over `root` through carboy's journal from event 0, the oldest token there can
/// be, and says whether the hint covers `folder`, whose last change is the newest change time of
/// the folder and of its entries. No program can set a change time, so an event for the folder
/// was recorded then: a hint that names neither the folder nor every folder has lost it, and a
/// folder covered shows the history reaches back that far (carboy ADR k7qa, open question on how
/// long FSEvents keeps history). Event 0 is used because `FSEventsGetLastEventIdForDeviceBeforeTime`
/// answers 0 for every time on macOS 27.
#[cfg(target_os = "macos")]
fn journal_age(root: &Path, folder: &Path) {
    use belljar_image::journal::{Hint, Journal, Token};
    use std::os::unix::fs::MetadataExt;
    let root = root
        .canonicalize()
        .expect("valid layer measurement requires this step");
    let folder = folder
        .canonicalize()
        .expect("valid layer measurement requires this step");
    let ctime = |m: &std::fs::Metadata| m.ctime() as f64 + m.ctime_nsec() as f64 / 1e9;
    let mut newest = ctime(
        &std::fs::symlink_metadata(&folder).expect("valid layer measurement requires this step"),
    );
    for item in std::fs::read_dir(&folder).expect("valid layer measurement requires this step") {
        let m = std::fs::symlink_metadata(
            item.expect("measurement fixture must be present and readable")
                .path(),
        )
        .expect("valid layer measurement requires this step");
        newest = newest.max(ctime(&m));
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("valid layer measurement requires this step")
        .as_secs_f64();
    let fse = belljar_fsevents::FsEvents::new(&root).expect("a journal");
    let current = fse.now().expect("a token");
    let mut token = current.0[..16].to_vec();
    token.extend_from_slice(&0u64.to_le_bytes());
    let rel = folder
        .strip_prefix(&root)
        .expect("valid layer measurement requires this step")
        .as_os_str()
        .as_encoded_bytes()
        .to_vec();
    let t = Instant::now();
    let hint = fse.changes(&Token(token), u64::MAX);
    let replay_ms = ms(t);
    let (verdict, folders) = match &hint {
        Hint::Everything(why) => (format!("walk:{why:?}"), 0),
        Hint::Folders(list) => {
            let covered = list.iter().any(|d| {
                d.path == rel
                    || (d.subtree
                        && (d.path.is_empty()
                            || (rel.starts_with(&d.path) && rel.get(d.path.len()) == Some(&b'/'))))
            });
            (
                if covered { "covered" } else { "missed" }.to_string(),
                list.len(),
            )
        }
    };
    println!(
        "{{\"age_days\":{:.3},\"replay_ms\":{replay_ms:.3},\"verdict\":\"{verdict}\",\"covered\":{},\"folders\":{folders}}}",
        (now - newest) / 86_400.0,
        verdict == "covered",
    );
}

#[cfg(not(target_os = "macos"))]
fn journal_age(_root: &Path, _file: &Path) {
    eprintln!("measure: journal-age needs FSEvents, macOS only");
    std::process::exit(2);
}

/// A layer of `files` small files in folders of 100, over an image of 1,000 folders of 100 files:
/// the time to list, through the layer, a folder of the layer, a folder of the image the layer
/// has not touched, and the same folder straight from the image (carboy ADR k7qa, open question
/// on an index of each folder's rows). Each listing is repeated, and its median kept.
fn layer_list(files: usize) {
    use belljar_image::layer::{Capacity, Layer, LayerLayout};
    let tree = std::env::temp_dir().join("carboy-measure-layer-list-tree");
    if !tree.join(".made").exists() {
        let _ = std::fs::remove_dir_all(&tree);
        for d in 0..1000 {
            let dir = tree.join(format!("i{d:04}"));
            std::fs::create_dir_all(&dir).expect("valid layer measurement requires this step");
            for f in 0..100 {
                std::fs::write(dir.join(format!("f{f:03}.txt")), [b'x'; 64])
                    .expect("valid layer measurement requires this step");
            }
        }
        std::fs::write(tree.join(".made"), b"")
            .expect("valid layer measurement requires this step");
    }
    let image_path = tree.with_extension("img");
    if !image_path.exists() {
        snapshot_with(&belljar_layer::walk::DirSource::new(&tree), &image_path, 4).expect("pack");
    }
    let mapped =
        MappedImage::open(&image_path).expect("valid layer measurement requires this step");
    let image = mapped.image();
    let n = files as u32 + 200;
    let cap = Capacity {
        entries: n + n / 100 + 16,
        path_bytes: n * 24,
        extents: 64,
        data_pages: n / 8 + 64,
    };
    let lay = LayerLayout::new(cap).expect("valid layer measurement requires this step");
    let mut mem = vec![0u8; lay.total as usize];
    let mut layer = Layer::new(&mut mem, &image, cap, u32::MAX)
        .expect("valid layer measurement requires this step");
    for i in 0..files {
        let d = format!("d{}", i / 100);
        if i.is_multiple_of(100) {
            layer
                .mkdir(d.as_bytes(), 0o755, 1)
                .expect("valid layer measurement requires this step");
        }
        let p = format!("{d}/f{i}.rs");
        layer
            .create_file(p.as_bytes(), 0o644, 1)
            .expect("valid layer measurement requires this step");
        layer
            .write(p.as_bytes(), 0, &[b'x'; 1000], 1)
            .expect("valid layer measurement requires this step");
    }
    let reps = 51;
    let time = |f: &mut dyn FnMut() -> usize| -> (f64, usize) {
        let mut v = Vec::with_capacity(reps);
        let mut count = 0;
        for _ in 0..reps {
            let t = Instant::now();
            count = f();
            v.push(t.elapsed().as_secs_f64() * 1e6);
        }
        v.sort_by(|a, b| {
            a.partial_cmp(b)
                .expect("valid layer measurement requires this step")
        });
        (v[reps / 2], count)
    };
    let (layer_folder_us, a) = time(&mut || {
        let mut c = 0;
        layer
            .list(b"d0", &mut |_, _| c += 1)
            .expect("valid layer measurement requires this step");
        c
    });
    let (image_folder_us, b) = time(&mut || {
        let mut c = 0;
        layer
            .list(b"i0500", &mut |_, _| c += 1)
            .expect("valid layer measurement requires this step");
        c
    });
    let (root_us, r) = time(&mut || {
        let mut c = 0;
        layer
            .list(b"", &mut |_, _| c += 1)
            .expect("valid layer measurement requires this step");
        c
    });
    let (direct_us, d) = time(&mut || {
        let folder = image
            .find(b"i0500")
            .expect("measurement fixture must be present and readable")
            .expect("valid layer measurement requires this step");
        image
            .list(&folder)
            .expect("valid layer measurement requires this step")
            .count()
    });
    assert_eq!((a, b, d), (100.min(files), 100, 100));
    println!(
        "{{\"layer_folder_us\":{layer_folder_us:.2},\"image_folder_us\":{image_folder_us:.2},\"root_us\":{root_us:.2},\"direct_us\":{direct_us:.2},\"root_entries\":{r},\"rows\":{}}}",
        files + files.div_ceil(100)
    );
}

/// Replays FSEvents over `root` through carboy's journal from a token `events` event IDs before
/// now, as a token stored that many events ago: how long the replay takes, and what it answers
/// (carboy ADR k7qa, open question on how long FSEvents keeps history).
fn journal_behind(root: &Path, events: u64) {
    use belljar_image::journal::{Hint, Journal, Token};
    let fse = belljar_fsevents::FsEvents::new(root).expect("a journal");
    let now = fse.now().expect("a token");
    let id = u64::from_le_bytes(
        now.0[16..24]
            .try_into()
            .expect("valid layer measurement requires this step"),
    );
    let since = id.saturating_sub(events);
    let mut token = now.0[..16].to_vec();
    token.extend_from_slice(&since.to_le_bytes());
    let t = Instant::now();
    let hint = fse.changes(&Token(token), u64::MAX);
    let replay_ms = ms(t);
    let (how, folders) = match &hint {
        Hint::Everything(why) => (format!("walk:{why:?}"), 0),
        Hint::Folders(list) => ("hint".to_string(), list.len()),
    };
    println!(
        "{{\"replay_ms\":{replay_ms:.3},\"how\":\"{how}\",\"folders\":{folders},\"events_behind\":{},\"current_id\":{id}}}",
        id - since
    );
}

/// One entry of a listing made by `find DIR -mindepth 1 -printf '%y\t%P\t%l\n'`.
fn listing(path: &Path) -> std::collections::BTreeMap<Vec<u8>, (char, Vec<u8>)> {
    let text = std::fs::read(path).expect("a listing");
    let mut out = std::collections::BTreeMap::new();
    for line in text.split(|&b| b == b'\n') {
        let mut parts = line.splitn(3, |&b| b == b'\t');
        let (Some(kind), Some(rel)) = (parts.next(), parts.next()) else {
            continue;
        };
        let target = parts.next().unwrap_or_default().to_vec();
        let kind = match kind {
            b"f" => 'f',
            b"d" => 'd',
            b"l" => 'l',
            _ => continue,
        };
        out.insert(
            rel.to_vec(),
            (kind, if kind == 'l' { target } else { Vec::new() }),
        );
    }
    out
}

/// The arguments of a call as strace writes them, split at the commas outside quotes, braces and
/// brackets.
fn split_args(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut depth, mut quoted, mut escaped) = (0i32, false, false);
    let mut cur = String::new();
    for c in args.chars() {
        if quoted {
            cur.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                quoted = false;
            }
            continue;
        }
        match c {
            '"' => {
                quoted = true;
                cur.push(c);
            }
            '{' | '[' | '(' => {
                depth += 1;
                cur.push(c);
            }
            '}' | ']' | ')' => {
                depth -= 1;
                cur.push(c);
            }
            ',' if depth == 0 => out.push(std::mem::take(&mut cur).trim().to_string()),
            c => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

/// A quoted strace string, unescaped: `\"`, `\\`, `\n`, `\t`, `\xHH` and octal.
fn unquote(arg: &str) -> Option<Vec<u8>> {
    let inner = arg.strip_prefix('"')?;
    let inner = inner
        .strip_suffix("...")
        .unwrap_or(inner)
        .strip_suffix('"')?;
    let b = inner.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 == b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        i += 1;
        match b[i] {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'x' => {
                out.push(u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).ok()?, 16).ok()?);
                i += 2;
            }
            d @ b'0'..=b'7' => {
                let mut v = u32::from(d - b'0');
                let mut n = 1;
                while n < 3 && i + 1 < b.len() && (b'0'..=b'7').contains(&b[i + 1]) {
                    i += 1;
                    v = v * 8 + u32::from(b[i] - b'0');
                    n += 1;
                }
                out.push(v as u8);
            }
            c => out.push(c),
        }
        i += 1;
    }
    Some(out)
}

/// The folder a descriptor argument names with `-y`: `3</a/b>` or `AT_FDCWD</a/b>`.
fn fd_path(arg: &str) -> Option<Vec<u8>> {
    let open = arg.find('<')?;
    let close = arg.rfind('>')?;
    (close > open).then(|| arg.as_bytes()[open + 1..close].to_vec())
}

fn normalise_path(p: &[u8]) -> Vec<u8> {
    let mut parts: Vec<&[u8]> = Vec::new();
    for c in p.split(|&b| b == b'/') {
        match c {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    let mut out = Vec::new();
    for c in parts {
        out.push(b'/');
        out.extend_from_slice(c);
    }
    out
}

/// A path argument, made absolute against its descriptor's folder, or `cwd`.
fn full_path(dirfd: Option<&str>, path: &str, cwd: &[u8]) -> Option<Vec<u8>> {
    let p = unquote(path)?;
    if p.starts_with(b"/") {
        return Some(normalise_path(&p));
    }
    let base = dirfd.and_then(fd_path).unwrap_or_else(|| cwd.to_vec());
    Some(normalise_path(&[&base[..], b"/", &p[..]].concat()))
}

/// Replays the changes an `strace -f -y` log made under `workspace` in a layer over an image of
/// the tree `before` lists (empty files, folders and symlinks), and compares the tree the layer
/// shows with the one `after` lists (carboy ADR k7qa, the traced build's folder renames). Only
/// the calls that succeeded are replayed; file contents are not, so the comparison is of paths,
/// kinds and symlink targets.
fn replay_trace(before: &Path, after: &Path, trace: &Path, workspace: &str) {
    use belljar_image::layer::{Capacity, Layer, LayerError, LayerLayout};
    let ws = normalise_path(workspace.as_bytes());
    let before_list = listing(before);
    let after_list = listing(after);
    let tree = std::env::temp_dir().join(format!("carboy-replay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tree);
    std::fs::create_dir_all(&tree).expect("valid layer measurement requires this step");
    for (rel, (kind, target)) in &before_list {
        let at = tree.join(std::str::from_utf8(rel).expect("UTF-8 paths"));
        match kind {
            'd' => {
                std::fs::create_dir_all(&at).expect("valid layer measurement requires this step")
            }
            'f' => {
                std::fs::create_dir_all(
                    at.parent()
                        .expect("measurement fixture must be present and readable"),
                )
                .expect("valid layer measurement requires this step");
                std::fs::write(&at, b"").expect("valid layer measurement requires this step");
            }
            _ => {
                #[cfg(not(unix))]
                let _ = target;
                std::fs::create_dir_all(
                    at.parent()
                        .expect("measurement fixture must be present and readable"),
                )
                .expect("valid layer measurement requires this step");
                #[cfg(unix)]
                std::os::unix::fs::symlink(
                    std::str::from_utf8(target)
                        .expect("measurement fixture must be present and readable"),
                    &at,
                )
                .expect("valid layer measurement requires this step");
            }
        }
    }
    let image_path = tree.with_extension("img");
    snapshot_with(&belljar_layer::walk::DirSource::new(&tree), &image_path, 4).expect("pack");
    let mapped =
        MappedImage::open(&image_path).expect("valid layer measurement requires this step");
    let image = mapped.image();
    let text = String::from_utf8_lossy(&std::fs::read(trace).expect("the trace")).into_owned();
    let n = (before_list.len() + after_list.len()) as u32 * 2 + 10_000;
    let cap = Capacity {
        entries: n,
        path_bytes: n * 128,
        extents: n,
        data_pages: n / 64 + 1024,
    };
    let lay = LayerLayout::new(cap).expect("valid layer measurement requires this step");
    let mut mem = vec![0u8; lay.total as usize];
    let mut layer = Layer::new(&mut mem, &image, cap, u32::MAX)
        .expect("valid layer measurement requires this step");
    let rel = |p: &[u8]| -> Option<Vec<u8>> {
        if p == ws.as_slice() {
            return Some(Vec::new());
        }
        p.strip_prefix(&ws[..])
            .and_then(|r| r.strip_prefix(b"/"))
            .map(|r| r.to_vec())
    };
    let (mut ops, mut refused, mut renames, mut folder_renames, mut folder_renames_ok) =
        (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut refusals: std::collections::BTreeMap<String, u64> = Default::default();
    let mut pending: std::collections::HashMap<String, String> = Default::default();
    let cwd = ws.clone();
    let mut t: i64 = 0;
    let mut note = |what: &str, e: LayerError, refused: &mut u64| {
        *refused += 1;
        *refusals.entry(format!("{what}:{e:?}")).or_default() += 1;
    };
    for raw in text.lines() {
        let Some((pid, rest)) = raw.split_once(' ') else {
            continue;
        };
        if pid.parse::<u64>().is_err() {
            continue;
        }
        let rest = rest.trim_start();
        let line = if let Some(head) = rest.strip_suffix(" <unfinished ...>") {
            pending.insert(pid.to_string(), head.to_string());
            continue;
        } else if rest.starts_with("<... ") {
            let Some(at) = rest.find("resumed>") else {
                continue;
            };
            match pending.remove(pid) {
                Some(head) => format!("{head}{}", &rest[at + "resumed>".len()..]),
                None => continue,
            }
        } else {
            rest.to_string()
        };
        let (Some(open), Some(eq)) = (line.find('('), line.rfind(" = ")) else {
            continue;
        };
        if eq < open {
            continue;
        }
        let name = &line[..open];
        let Some(args) = line[open + 1..eq].trim_end().strip_suffix(')') else {
            continue;
        };
        let result = &line[eq + 3..];
        if result.starts_with('-') || result.starts_with('?') {
            continue;
        }
        let a = split_args(args);
        let path_at = |fd: Option<usize>, i: usize| -> Option<Vec<u8>> {
            full_path(
                fd.and_then(|f| a.get(f)).map(|s| s.as_str()),
                a.get(i)?,
                &cwd,
            )
        };
        t += 1;
        let time = t * 1_000;
        match name {
            "mkdir" | "mkdirat" => {
                let p = if name == "mkdir" {
                    path_at(None, 0)
                } else {
                    path_at(Some(0), 1)
                };
                if let Some(r) = p.as_deref().and_then(rel) {
                    ops += 1;
                    if let Err(e) = layer.mkdir(&r, 0o755, time) {
                        note("mkdir", e, &mut refused);
                    }
                }
            }
            "open" | "openat" | "creat" => {
                let flags = match name {
                    "creat" => "O_CREAT|O_TRUNC",
                    "open" => a.get(1).map(|s| s.as_str()).unwrap_or(""),
                    _ => a.get(2).map(|s| s.as_str()).unwrap_or(""),
                };
                if !flags.contains("O_CREAT") && !flags.contains("O_TRUNC") {
                    continue;
                }
                let Some(r) = fd_path(result).as_deref().and_then(rel) else {
                    continue;
                };
                ops += 1;
                match layer.stat(&r) {
                    Err(LayerError::NotFound) => {
                        if let Err(e) = layer.create_file(&r, 0o644, time) {
                            note("create", e, &mut refused);
                        }
                    }
                    Ok(s) if s.kind == Kind::File && flags.contains("O_TRUNC") => {
                        if let Err(e) = layer.truncate(&r, 0, time) {
                            note("truncate", e, &mut refused);
                        }
                    }
                    _ => {}
                }
            }
            "unlink" | "unlinkat" | "rmdir" => {
                let p = if name == "unlinkat" {
                    path_at(Some(0), 1)
                } else {
                    path_at(None, 0)
                };
                if let Some(r) = p.as_deref().and_then(rel) {
                    ops += 1;
                    if let Err(e) = layer.remove(&r) {
                        note("remove", e, &mut refused);
                    }
                }
            }
            "symlink" | "symlinkat" => {
                let target = a.first().and_then(|s| unquote(s)).unwrap_or_default();
                let p = if name == "symlink" {
                    path_at(None, 1)
                } else {
                    path_at(Some(1), 2)
                };
                if let Some(r) = p.as_deref().and_then(rel) {
                    ops += 1;
                    if let Err(e) = layer.symlink(&r, &target, time) {
                        note("symlink", e, &mut refused);
                    }
                }
            }
            "link" | "linkat" => {
                let p = if name == "link" {
                    path_at(None, 1)
                } else {
                    path_at(Some(2), 3)
                };
                if let Some(r) = p.as_deref().and_then(rel) {
                    ops += 1;
                    // A layer has no hard links: the new name is a file of its own.
                    if let Err(e) = layer.create_file(&r, 0o644, time) {
                        note("link", e, &mut refused);
                    }
                }
            }
            "rename" | "renameat" | "renameat2" => {
                let (from, to) = if name == "rename" {
                    (path_at(None, 0), path_at(None, 1))
                } else {
                    (path_at(Some(0), 1), path_at(Some(2), 3))
                };
                let (Some(from), Some(to)) = (from, to) else {
                    continue;
                };
                match (rel(&from), rel(&to)) {
                    (Some(f), Some(to)) => {
                        ops += 1;
                        renames += 1;
                        let folder = matches!(layer.stat(&f), Ok(s) if s.kind == Kind::Folder);
                        folder_renames += u64::from(folder);
                        match layer.rename(&f, &to) {
                            Ok(()) => folder_renames_ok += u64::from(folder),
                            Err(e) => note(
                                if folder { "rename-folder" } else { "rename" },
                                e,
                                &mut refused,
                            ),
                        }
                    }
                    // Into the workspace from outside: a new file there.
                    (None, Some(to)) => {
                        ops += 1;
                        if let Ok(s) = layer.stat(&to)
                            && s.kind != Kind::Folder
                        {
                            let _ = layer.remove(&to);
                        }
                        if let Err(e) = layer.create_file(&to, 0o644, time) {
                            note("rename-in", e, &mut refused);
                        }
                    }
                    (Some(f), None) => {
                        ops += 1;
                        if let Err(e) = layer.remove(&f) {
                            note("rename-out", e, &mut refused);
                        }
                    }
                    (None, None) => {}
                }
            }
            _ => {}
        }
    }
    layer.view().verify().expect("the layer checks");
    // The tree the layer shows.
    let mut shown: std::collections::BTreeMap<Vec<u8>, (char, Vec<u8>)> = Default::default();
    let mut todo = vec![Vec::<u8>::new()];
    while let Some(folder) = todo.pop() {
        let mut found = Vec::new();
        layer
            .list(&folder, &mut |name, s| found.push((name.to_vec(), s.kind)))
            .expect("valid layer measurement requires this step");
        for (name, kind) in found {
            let p = if folder.is_empty() {
                name
            } else {
                [&folder[..], b"/", &name[..]].concat()
            };
            let entry = match kind {
                Kind::Folder => {
                    todo.push(p.clone());
                    ('d', Vec::new())
                }
                Kind::File => ('f', Vec::new()),
                Kind::Symlink => (
                    'l',
                    layer
                        .view()
                        .read_link(&p)
                        .expect("valid layer measurement requires this step")
                        .to_vec(),
                ),
                Kind::Fifo => ('p', Vec::new()),
                Kind::Socket => ('s', Vec::new()),
            };
            shown.insert(p, entry);
        }
    }
    let missing: Vec<_> = after_list
        .iter()
        .filter(|(p, e)| shown.get(*p) != Some(e))
        .collect();
    let extra = shown
        .keys()
        .filter(|p| !after_list.contains_key(*p))
        .count();
    for (p, e) in missing.iter().take(10) {
        eprintln!(
            "not as after: {} {:?} (layer {:?})",
            String::from_utf8_lossy(p),
            e.0,
            shown.get(*p).map(|s| s.0)
        );
    }
    for p in shown
        .keys()
        .filter(|p| !after_list.contains_key(*p))
        .take(10)
    {
        eprintln!("not in after: {}", String::from_utf8_lossy(p));
    }
    let refusals: Vec<String> = refusals.iter().map(|(k, v)| format!("{k}={v}")).collect();
    println!(
        "{{\"ops\":{ops},\"renames\":{renames},\"folder_renames\":{folder_renames},\"folder_renames_ok\":{folder_renames_ok},\"refused\":{refused},\"refusals\":\"{}\",\"before_entries\":{},\"after_entries\":{},\"layer_entries\":{},\"missing\":{},\"extra\":{extra},\"equal\":{}}}",
        refusals.join(" "),
        before_list.len(),
        after_list.len(),
        shown.len(),
        missing.len(),
        u8::from(missing.is_empty() && extra == 0)
    );
    drop(mapped);
    let _ = std::fs::remove_file(&image_path);
    let _ = std::fs::remove_dir_all(&tree);
}

/// Makes `dir` with `files` files of 64 bytes, 100 to a folder (`d0000/f000.txt`, ...), the shape
/// of spike 0's `ws-N`. A tree already made, with its `.made` marker, is kept.
fn make_tree(dir: &Path, files: usize) {
    if dir.join(".made").exists() {
        return;
    }
    let _ = fs::remove_dir_all(dir);
    for i in 0..files {
        let folder = dir.join(format!("d{:04}", i / 100));
        if i % 100 == 0 {
            fs::create_dir_all(&folder).expect("valid layer measurement requires this step");
        }
        fs::write(folder.join(format!("f{:03}.txt", i % 100)), [b'x'; 64])
            .expect("valid layer measurement requires this step");
    }
    fs::write(dir.join(".made"), b"").expect("valid layer measurement requires this step");
}

/// Makes `n` changes in a tree of `make_tree`'s shape, five in each of `n / 5` folders spread over
/// the tree: a file rewritten with its size kept, a file's mode switched, a file made or removed,
/// and a file renamed (two changes). Each run switches them back and forth, so every run changes
/// the tree by `n`, whatever the run before it did.
fn change_tree(tree: &Path, n: usize) {
    let mut folders: Vec<String> = fs::read_dir(tree)
        .expect("valid layer measurement requires this step")
        .map(|e| {
            e.expect("valid layer measurement requires this step")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.starts_with('d'))
        .collect();
    folders.sort();
    let groups = (n / 5).max(1).min(folders.len());
    let step = folders.len() / groups;
    for folder in folders.iter().step_by(step).take(groups) {
        let at = tree.join(folder);
        let rewrite = at.join("f000.txt");
        let mut bytes = fs::read(&rewrite).expect("valid layer measurement requires this step");
        *bytes
            .last_mut()
            .expect("valid layer measurement requires this step") ^= 1;
        fs::write(&rewrite, &bytes).expect("valid layer measurement requires this step");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let moded = at.join("f001.txt");
            let mode = fs::metadata(&moded)
                .expect("valid layer measurement requires this step")
                .permissions()
                .mode()
                & 0o777;
            let next = if mode == 0o600 { 0o644 } else { 0o600 };
            fs::set_permissions(&moded, fs::Permissions::from_mode(next))
                .expect("valid layer measurement requires this step");
        }
        let made = at.join("new.txt");
        if made.exists() {
            fs::remove_file(&made).expect("valid layer measurement requires this step");
        } else {
            fs::write(&made, [b'n'; 64]).expect("valid layer measurement requires this step");
        }
        let (a, b) = (at.join("f002.txt"), at.join("g002.txt"));
        if a.exists() {
            fs::rename(&a, &b).expect("valid layer measurement requires this step");
        } else {
            fs::rename(&b, &a).expect("valid layer measurement requires this step");
        }
    }
}

/// What a walk records of each entry, to compare with the next walk.
type Stat = (Option<Kind>, u32, u64, (i64, u32), (i64, u32), u64);

/// Lists every folder of `tree` with the walk's own listing (`getattrlistbulk` on macOS), on
/// `threads` threads, one level of folders at a time, and keeps each entry's kind, mode, size,
/// times and inode.
fn walk_stats(tree: &Path, threads: usize) -> std::collections::HashMap<Vec<u8>, Stat> {
    use belljar_image::build::Source;
    let source = belljar_layer::walk::DirSource::new(tree);
    let found = std::sync::Mutex::new(std::collections::HashMap::new());
    let mut level: Vec<Vec<u8>> = vec![Vec::new()];
    while !level.is_empty() {
        let next_at = AtomicUsize::new(0);
        let deeper = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..threads.max(1) {
                scope.spawn(|| {
                    loop {
                        let i = next_at.fetch_add(1, Ordering::Relaxed);
                        let Some(folder) = level.get(i) else { break };
                        let mut mine = Vec::new();
                        let mut sub = Vec::new();
                        for e in source.list(folder).expect("list") {
                            let path = if folder.is_empty() {
                                e.name.clone()
                            } else {
                                [&folder[..], b"/", &e.name[..]].concat()
                            };
                            if e.kind == Some(Kind::Folder) {
                                sub.push(path.clone());
                            }
                            mine.push((
                                path,
                                (e.kind, e.mode, e.size, e.modified, e.changed, e.inode),
                            ));
                        }
                        found
                            .lock()
                            .expect("valid layer measurement requires this step")
                            .extend(mine);
                        deeper
                            .lock()
                            .expect("valid layer measurement requires this step")
                            .extend(sub);
                    }
                });
            }
        });
        level = deeper
            .into_inner()
            .expect("valid layer measurement requires this step");
    }
    found
        .into_inner()
        .expect("valid layer measurement requires this step")
}

/// The paths that differ between two walks: added, removed, of another kind, or a file or symlink
/// with another mode, size, time or inode. A folder is compared by its kind and mode, since its
/// times move with every entry added to it or removed.
fn walk_differences(
    before: &std::collections::HashMap<Vec<u8>, Stat>,
    after: &std::collections::HashMap<Vec<u8>, Stat>,
) -> usize {
    let mut n = 0;
    for (path, now) in after {
        match before.get(path) {
            None => n += 1,
            Some(was) if was.0 != now.0 => n += 1,
            Some(was) if now.0 == Some(Kind::Folder) => n += usize::from(was.1 != now.1),
            Some(was) => n += usize::from(was != now),
        }
    }
    n + before.keys().filter(|p| !after.contains_key(*p)).count()
}

/// The changes of one image to another, counted, with `carboy::diff`.
fn count_diff(before: &Image<'_>, after: &Image<'_>) -> usize {
    let mut n = 0;
    belljar_image::diff(before, after, &mut |_, _| n += 1).expect("diff");
    n
}

/// Whether two entries of one path are the same for a changeset: kind, and mode, size and digest
/// for a file, digest for a symlink, mode for a folder.
fn same_entry(b: &Entry<'_>, a: &Entry<'_>) -> bool {
    b.kind() == a.kind()
        && match a.kind() {
            Kind::File => b.mode() == a.mode() && b.size() == a.size() && b.digest() == a.digest(),
            Kind::Symlink => b.digest() == a.digest(),
            Kind::Folder | Kind::Fifo | Kind::Socket => b.mode() == a.mode(),
        }
}

/// A rejected alternative of ADR 3tun, for the comparison: the entries of two images of one line
/// matched by entry number, after a pass that checks every number names one path in both.
fn count_by_number(before: &Image<'_>, after: &Image<'_>) -> usize {
    fn at<'a>(i: &Image<'a>, n: u32) -> Option<Entry<'a>> {
        i.entry(n).ok()
    }
    for n in 0..before.number_space().min(after.number_space()) {
        if let (Some(b), Some(a)) = (at(before, n), at(after, n)) {
            assert_eq!(b.path(), a.path(), "the images are of one line");
        }
    }
    let mut count = 0;
    for n in 0..before.number_space().max(after.number_space()) {
        match (at(before, n), at(after, n)) {
            (Some(b), Some(a)) => count += usize::from(!same_entry(&b, &a)),
            (None, Some(a)) => match before
                .find(a.path())
                .expect("valid layer measurement requires this step")
            {
                Some(b) => count += usize::from(!same_entry(&b, &a)),
                None => count += 1,
            },
            (Some(b), None) => {
                count += usize::from(
                    after
                        .find(b.path())
                        .expect("valid layer measurement requires this step")
                        .is_none(),
                )
            }
            (None, None) => {}
        }
    }
    count
}

/// A rejected alternative of ADR 3tun, for the comparison: every entry of each image looked up in
/// the other by path.
fn count_by_path(before: &Image<'_>, after: &Image<'_>) -> usize {
    let mut count = 0;
    for n in 0..after.number_space() {
        let Ok(a) = after.entry(n) else { continue };
        match before
            .find(a.path())
            .expect("valid layer measurement requires this step")
        {
            Some(b) => count += usize::from(!same_entry(&b, &a)),
            None => count += 1,
        }
    }
    for n in 0..before.number_space() {
        let Ok(b) = before.entry(n) else { continue };
        count += usize::from(
            after
                .find(b.path())
                .expect("valid layer measurement requires this step")
                .is_none(),
        );
    }
    count
}

/// One run of `measure diff`: the line is brought up to the tree, `changes` changes are made,
/// then `what` is timed. Prints `total_ms`, the changes found, and `passed` when they are the
/// changes made; exits 3 when they are not.
fn diff(tree: &Path, line_dir: &Path, what: &str, changes: usize, threads: usize) {
    let source = belljar_layer::walk::DirSource::new(tree);
    let line = belljar_layer::Line::new(line_dir);
    let journal = what == "refresh-diff-journal";
    let fse = belljar_fsevents::FsEvents::new(tree).expect("a journal");
    if journal {
        line.refresh_from_with(&source, &fse, threads)
            .expect("refresh");
    } else {
        line.refresh_with(&source, threads).expect("refresh");
    }
    let before = line
        .current()
        .expect("valid layer measurement requires this step")
        .expect("an image");
    let walked = (what == "walk-compare").then(|| walk_stats(tree, threads));
    change_tree(tree, changes);
    if journal {
        // The journal records a change a little after it is made (ADR k7qa).
        std::thread::sleep(std::time::Duration::from_millis(1000));
    }
    let (total, found) = match what {
        "diff" | "by-number" => {
            line.refresh_with(&source, threads).expect("refresh");
            let after = line
                .current()
                .expect("valid layer measurement requires this step")
                .expect("an image");
            let t = Instant::now();
            let n = if what == "diff" {
                count_diff(&before.image(), &after.image())
            } else {
                count_by_number(&before.image(), &after.image())
            };
            (ms(t), n)
        }
        "diff-snapshot" | "by-path" => {
            // A snapshot not of the line, with one entry more at the head of the root folder, so
            // every number after it names another path than in the line. The entry is removed
            // again at once, and is one change more.
            let fresh = line_dir.with_extension("fresh.img");
            let shift = tree.join("!shift");
            fs::write(&shift, b"").expect("valid layer measurement requires this step");
            snapshot_with(&source, &fresh, threads).expect("snapshot");
            fs::remove_file(&shift).expect("valid layer measurement requires this step");
            let other = MappedImage::open_unchecked(&fresh)
                .expect("valid layer measurement requires this step");
            let t = Instant::now();
            let n = if what == "diff-snapshot" {
                count_diff(&before.image(), &other.image())
            } else {
                count_by_path(&before.image(), &other.image())
            };
            let total = ms(t);
            drop(other);
            let _ = fs::remove_file(&fresh);
            (total, n - 1)
        }
        "refresh-diff" | "refresh-diff-journal" => {
            let t = Instant::now();
            if journal {
                line.refresh_from_with(&source, &fse, threads)
                    .expect("refresh");
            } else {
                line.refresh_with(&source, threads).expect("refresh");
            }
            let after = line
                .current()
                .expect("valid layer measurement requires this step")
                .expect("an image");
            let n = count_diff(&before.image(), &after.image());
            (ms(t), n)
        }
        "walk-compare" => {
            let t = Instant::now();
            let now = walk_stats(tree, threads);
            let n = walk_differences(
                walked
                    .as_ref()
                    .expect("valid layer measurement requires this step"),
                &now,
            );
            (ms(t), n)
        }
        other => {
            eprintln!(
                "measure: --what takes diff, diff-snapshot, by-number, by-path, refresh-diff, refresh-diff-journal or walk-compare, not '{other}'"
            );
            std::process::exit(2);
        }
    };
    println!(
        "{{\"total_ms\":{total:.3},\"changes\":{found},\"expected\":{changes},\"passed\":{},\"threads\":{threads},\"load_1m\":{:.2}}}",
        found == changes,
        load_1m()
    );
    // A run that did not find exactly the changes made does not pass.
    if found != changes {
        std::process::exit(3);
    }
}

/// The system's load average over the last minute, which the runs record because the machine is
/// shared; -1 where the system gives none.
fn load_1m() -> f64 {
    #[cfg(unix)]
    {
        let mut load = [0f64; 3];
        // SAFETY: getloadavg writes at most the 3 doubles it is given.
        if unsafe { getloadavg(load.as_mut_ptr(), 3) } >= 1 {
            return load[0];
        }
    }
    -1.0
}

#[cfg(unix)]
unsafe extern "C" {
    fn getloadavg(loadavg: *mut f64, nelem: i32) -> i32;
}
