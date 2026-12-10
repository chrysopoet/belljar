//! Diagnosis, not a result: how long the sentry's answers take on the host, per call, over the
//! image of a real tree. Ignored by default; run with `cargo test --release -- --ignored --nocapture`.

use std::sync::atomic::AtomicU64;
use std::time::Instant;

use belljar_linux::{Sentry, SliceMemory, Step, nr};
use carboy::{DEFAULT_MISSES, Image, ReadSet};

const PROGRAM_BASE: u64 = 0x4020_0000;
const IMAGE_BASE: u64 = 0x8000_0000;

fn image_of_real_tree() -> Option<Vec<u8>> {
    std::fs::read("/tmp/belljar-4a/ws-100000.img").ok()
}

#[test]
#[ignore]
fn per_call_cost_over_the_real_image() {
    let Some(image_bytes) = image_of_real_tree() else {
        eprintln!("no /tmp/belljar-4a/ws-100000.img; skipped");
        return;
    };
    let image = Image::open(&image_bytes).expect("image");
    let n = image.number_space() as usize;
    let bits: Vec<AtomicU64> = (0..ReadSet::words_for(n as u32).max(1))
        .map(|_| AtomicU64::new(0))
        .collect();
    let misses: Vec<AtomicU64> = (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect();
    let mut program = vec![0u8; 16 << 20];
    let names: Vec<String> = (0..1000)
        .flat_map(|d| (0..100).map(move |f| format!("d{d:04}/f{f:03}.txt")))
        .collect();
    // Each path is placed in the program's memory, NUL-ended, 128 bytes apart.
    let mut addr = Vec::with_capacity(names.len());
    for (i, name) in names.iter().enumerate().take(100_000) {
        let at = 0x1000 + i * 128;
        program[at..at + name.len()].copy_from_slice(name.as_bytes());
        addr.push(PROGRAM_BASE + at as u64);
    }
    let buf = PROGRAM_BASE + (15 << 20);
    let mem = SliceMemory::new(PROGRAM_BASE, &mut program, IMAGE_BASE, &image_bytes);
    let mut s = Sentry::new(image, mem, ReadSet::new(&bits, &misses));

    // Open, read whole, close: the program's loop per file.
    let t = Instant::now();
    let mut calls = 0u64;
    let mut sink = 0i64;
    for &a in &addr {
        let fd = match s.syscall(nr::OPENAT, [(-100i64) as u64, a, 0, 0, 0, 0]) {
            Step::Return(v) => v,
            _ => unreachable!(),
        };
        calls += 1;
        if fd < 0 {
            continue;
        }
        for _ in 0..2 {
            if let Step::Return(v) = s.syscall(nr::READ, [fd as u64, buf, 4096, 0, 0, 0]) {
                sink ^= v;
            }
            calls += 1;
        }
        if let Step::Return(v) = s.syscall(nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]) {
            sink ^= v;
        }
        calls += 1;
    }
    let elapsed = t.elapsed();
    eprintln!(
        "open+read+read+close over {} files: {:.1} ms, {} calls, {:.0} ns a call (sink {sink})",
        addr.len(),
        elapsed.as_secs_f64() * 1e3,
        calls,
        elapsed.as_nanos() as f64 / calls as f64
    );
}

/// The same loop with a layer (ADR 0023): while the layer is empty, and after one change, when
/// every path is resolved through it.
#[test]
#[ignore]
fn per_call_cost_with_a_layer() {
    use belljar_linux::LayerZone;
    use carboy::layer::{Capacity, Layer, LayerLayout};
    let Some(image_bytes) = image_of_real_tree() else {
        eprintln!("no /tmp/belljar-4a/ws-100000.img; skipped");
        return;
    };
    let image = Image::open(&image_bytes).expect("image");
    let n = image.number_space() as usize;
    let bits: Vec<AtomicU64> = (0..ReadSet::words_for(n as u32).max(1))
        .map(|_| AtomicU64::new(0))
        .collect();
    let misses: Vec<AtomicU64> = (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect();
    let cap = Capacity {
        entries: 1 << 15,
        path_bytes: 4 << 20,
        extents: 1 << 16,
        data_pages: 1 << 10,
    };
    let mut layer = vec![0u8; LayerLayout::new(cap).unwrap().total as usize];
    Layer::new(&mut layer, &image, cap, 512).unwrap();
    let mut paths = vec![0u8; LayerZone::PATHS_LEN];
    let mut program = vec![0u8; 16 << 20];
    let names: Vec<String> = (0..1000)
        .flat_map(|d| (0..100).map(move |f| format!("d{d:04}/f{f:03}.txt")))
        .collect();
    let mut addr = Vec::with_capacity(names.len());
    for (i, name) in names.iter().enumerate() {
        let at = 0x1000 + i * 128;
        program[at..at + name.len()].copy_from_slice(name.as_bytes());
        addr.push(PROGRAM_BASE + at as u64);
    }
    let created = 0x1000 + 100_000 * 128;
    program[created..created + 9].copy_from_slice(b"made.txt\0");
    let created = PROGRAM_BASE + created as u64;
    let buf = PROGRAM_BASE + (15 << 20);
    let mem = SliceMemory::new(PROGRAM_BASE, &mut program, IMAGE_BASE, &image_bytes);
    let zone = LayerZone {
        mem: &mut layer,
        budget: 512,
        paths: &mut paths,
        epoch_ns: 0,
        start: 0,
        frequency: 24_000_000,
    };
    let mut s = Sentry::new(image, mem, ReadSet::new(&bits, &misses)).with_layer(zone);
    for pass in ["empty layer", "after one change"] {
        let t = Instant::now();
        let mut calls = 0u64;
        for &a in &addr {
            let Step::Return(fd) = s.syscall(nr::OPENAT, [(-100i64) as u64, a, 0, 0, 0, 0]) else {
                unreachable!()
            };
            calls += 1;
            assert!(fd >= 0, "{pass}: open gave {fd}");
            for _ in 0..2 {
                let _ = s.syscall(nr::READ, [fd as u64, buf, 4096, 0, 0, 0]);
                calls += 1;
            }
            let _ = s.syscall(nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]);
            calls += 1;
        }
        let elapsed = t.elapsed();
        eprintln!(
            "{pass}: open+read+read+close over {} files: {:.1} ms, {:.0} ns a call",
            addr.len(),
            elapsed.as_secs_f64() * 1e3,
            elapsed.as_nanos() as f64 / calls as f64
        );
        let Step::Return(fd) =
            s.syscall(nr::OPENAT, [(-100i64) as u64, created, 0o101, 0o644, 0, 0])
        else {
            unreachable!()
        };
        assert!(fd >= 0);
    }
}
