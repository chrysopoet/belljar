//! One-off: the time of one copy of SIZE bytes by the sentry's current loop (8 bytes a step, as
//! compiler_builtins' memcpy for a strict-align target) or by 64 bytes a step with ldp/stp.
//! copybench word|pair SIZE [anon|file] -> {"ns_per_copy": N}. Sources and destinations rotate over
//! 64 MiB each, so a copy reads memory past the caches, as a fork's first write does. With `file`,
//! the source is a shared read-only mapping of a 64 MiB file, read once before, as the image is.
use std::arch::asm;
use std::time::Instant;

unsafe fn word(d: *mut u8, s: *const u8, n: usize) {
    unsafe {
        asm!("cbz {n}, 2f", "1:", "ldr {t}, [{s}], #8", "str {t}, [{d}], #8", "subs {n}, {n}, #8", "b.ne 1b", "2:",
            d = inout(reg) d => _, s = inout(reg) s => _, n = inout(reg) n => _, t = out(reg) _, options(nostack));
    }
}
unsafe fn pair(d: *mut u8, s: *const u8, n: usize) {
    unsafe {
        asm!("cbz {n}, 2f", "1:",
            "ldp {a}, {b}, [{s}]", "ldp {c}, {e}, [{s}, #16]", "ldp {f}, {g}, [{s}, #32]", "ldp {h}, {i}, [{s}, #48]",
            "add {s}, {s}, #64",
            "stp {a}, {b}, [{d}]", "stp {c}, {e}, [{d}, #16]", "stp {f}, {g}, [{d}, #32]", "stp {h}, {i}, [{d}, #48]",
            "add {d}, {d}, #64", "subs {n}, {n}, #64", "b.ne 1b", "2:",
            d = inout(reg) d => _, s = inout(reg) s => _, n = inout(reg) n => _,
            a = out(reg) _, b = out(reg) _, c = out(reg) _, e = out(reg) _, f = out(reg) _, g = out(reg) _, h = out(reg) _, i = out(reg) _,
            options(nostack));
    }
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let size: usize = a[2].parse().expect("size argument");
    let span = 64 << 20;
    let file = a.get(3).is_some_and(|k| k == "file");
    let owned = vec![7u8; span];
    let src: &[u8] = if file {
        let path = std::env::temp_dir().join(format!("copybench-{}", std::process::id()));
        std::fs::write(&path, &owned).expect("write temp source");
        let f = std::fs::File::open(&path).expect("open temp source");
        unsafe extern "C" { fn mmap(a: *mut u8, l: usize, p: i32, f: i32, fd: i32, o: i64) -> *mut u8; }
        use std::os::fd::AsRawFd;
        let p = unsafe { mmap(std::ptr::null_mut(), span, 1, 1, f.as_raw_fd(), 0) };
        assert!(p as isize != -1);
        std::fs::remove_file(&path).expect("remove temp source");
        std::mem::forget(f);
        let s = unsafe { std::slice::from_raw_parts(p, span) };
        let mut sum = 0u64;
        for i in (0..span).step_by(4096) { sum += s[i] as u64 }
        assert!(sum > 0);
        s
    } else {
        &owned
    };
    let mut dst = vec![1u8; span];
    let slots = span / size;
    let f = if a[1] == "word" { word } else { pair };
    let iters = ((1usize << 31) / size).clamp(16, 1 << 22);
    for k in 0..slots.min(iters) { unsafe { f(dst.as_mut_ptr().add(k % slots * size), src.as_ptr().add(k % slots * size), size) } }
    let t = Instant::now();
    for k in 0..iters {
        let o = (k * 7919) % slots * size;
        unsafe { f(dst.as_mut_ptr().add(o), src.as_ptr().add(o), size) }
    }
    let ns = t.elapsed().as_nanos() as f64 / iters as f64;
    assert!(dst[size - 1] == 7);
    println!("{{\"ns_per_copy\": {ns:.1}}}");
}
