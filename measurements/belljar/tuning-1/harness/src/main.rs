//! belljar tuning 1: probes that choose the speed and memory improvements after spike 1 (belljar ADR 0003).
//! Each probe prints one JSON object for ledgerbook.

use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "usage:
  tuning-1 noop                                  return at once: the process's own start
  tuning-1 vm                                    create a VM and a vCPU, then destroy them
  tuning-1 exit                                  run a guest that exits at once
  tuning-1 reuse N                               N worlds in one process: a new VM each, or one VM reset
  tuning-1 calls N                               each way of reaching the host, N times; SMCCC-like x0
  tuning-1 floor N                               an svc answered at the sentry's vector, against no call and getpid
  tuning-1 ring SPIN GAP_US ANSWER N             N ring calls, GAP_US of guest work before each; the host thread
                                                 spins always (SPIN spin) or parks after SPIN us idle; a parked
                                                 thread is woken by hvc, which answers the call (inline) or not
                                                 (wake); lazy answers it and wakes the thread only when the
                                                 last hvc came within SPIN
  tuning-1 touch BACKING STRIDE MIB FREE [AFTER] guest writes over MIB of memory: anon|prefault|wired|host,
                                                 a stride in bytes, then none|reusable|dontneed|free|replace|unmap-reusable,
                                                 or the host touches the guest's pages: host-read|host-write|host-pread,
                                                 each also with -remap, or remap alone; then the guest
                                                 reads|zeroes|writes each page (AFTER read|zero|write, read by default)
  tuning-1 files MODE                            1,000 files of 1 MiB from a 1000 MiB image, read whole twice:
                                                 read (copied into a buffer) or map (summed in place) by the guest,
                                                 host-read or host-map by the host process
  tuning-1 read BACKING MIB                      guest reads an image: file-shared|file-private|anon-copy|host
  tuning-1 clone KIND MIB WRITE_MIB              a copy of MIB, of which the guest writes WRITE_MIB:
                                                 remap|copy|file-private
  tuning-1 files MODE PART_KIB                   as files, reading only the first PART_KIB of each file (whole 4 KiB pages)
  tuning-1 reserve MIB RESERVE_MIB LOOPS         a guest frees and allocates MIB in a loop; the host gives back what
                                                 is above RESERVE_MIB after each loop (whole 2 MiB blocks)
  tuning-1 pool K N                              K processes each make a VM and wait; N worlds run through them in turn
  tuning-1 share K MIB [BACKING]                 K processes, each a VM, read one image of MIB and hold it:
                                                 file-private (the default) or anon-copy (a private copy each)
  tuning-1 pool-serve, share-hold MIB BACKING    the child processes of pool and share; not run by hand

Each prints one JSON object. The binary must be signed with com.apple.security.hypervisor.
Exit codes: 0 done, 1 the hypervisor or the guest failed, 2 usage.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    if matches!(a.as_slice(), ["--help"] | ["-h"]) {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if a.as_slice() == ["noop"] {
        return ExitCode::SUCCESS;
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        let r = probes::dispatch(&a);
        match r {
            Some(Ok(json)) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Some(Err(e)) => {
                eprintln!("tuning-1: {e}");
                ExitCode::from(1)
            }
            None => {
                eprintln!("tuning-1: unknown command\n{USAGE}");
                ExitCode::from(2)
            }
        }
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        let _ = (a, Instant::now());
        eprintln!("tuning-1: needs Hypervisor.framework, on macOS on Apple silicon");
        ExitCode::from(1)
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod probes {
    use super::*;
    use belljar_spike_1::{Error, SIZE};
    use belljar_tuning_1::hv::*;
    use std::os::fd::AsRawFd;

    const MIB: f64 = 1048576.0;
    const PAGE: usize = 16384;

    pub fn dispatch(a: &[&str]) -> Option<Result<String, Error>> {
        let n = |s: &str| s.parse::<u64>().ok();
        Some(match a {
            ["vm"] => vm(),
            ["exit"] => exit(),
            ["reuse", k] => reuse(n(k)?),
            ["calls", k] => calls(n(k)?),
            ["floor", k] => floor(n(k)?),
            ["ring", sp, g, ans, k] => ring(sp, n(g)?, ans, n(k)?)?,
            ["touch", b, s, m, f] => touch(b, n(s)?, n(m)?, f, "read")?,
            ["touch", b, s, m, f, after] => touch(b, n(s)?, n(m)?, f, after)?,
            ["files", mode] => files(mode, 0)?,
            ["files", mode, part] => files(mode, n(part)?.checked_mul(1024)?)?,
            ["reserve", m, r, l] => reserve(n(m)?, n(r)?, n(l)?)?,
            ["pool", k, w] => pool(n(k)?, n(w)?)?,
            ["pool-serve"] => pool_serve(),
            ["share", k, m] => share(n(k)?, n(m)?)?,
            ["share", k, m, b] => share_with(n(k)?, n(m)?, b)?,
            ["share-hold", m, b] => share_hold(n(m)?, b)?,
            ["read", b, m] => read(b, n(m)?)?,
            ["clone", k, m, w] => clone(k, n(m)?, n(w)?)?,
            _ => return None,
        })
    }

    /// Every world's `mem` is region A from `map_anon`, and results are read after its run.
    fn unsafe_result(mem: *mut u8, i: usize) -> u64 {
        // SAFETY: as above.
        unsafe { result(mem, i) }
    }

    fn us(t: Instant) -> f64 {
        t.elapsed().as_secs_f64() * 1e6
    }

    fn vm() -> Result<String, Error> {
        let t = Instant::now();
        let mem = map_anon(SIZE);
        vm_create()?;
        vm_map(mem, belljar_spike_1::BASE, SIZE, HV_RWX)?;
        let w = World::new(mem)?;
        let setup = us(t);
        w.destroy();
        vm_destroy();
        Ok(format!(
            "{{\"setup_us\": {setup:.1}, \"total_us\": {:.1}}}",
            us(t)
        ))
    }

    /// Creates a VM with region A and the extras, and a reset vCPU, ready to run.
    fn world(extras: &[(Extra, *mut u8, u64)], mode: u64, args: &[u64]) -> Result<World, Error> {
        let mem = map_anon(SIZE);
        let xs: Vec<Extra> = extras.iter().map(|e| e.0).collect();
        // SAFETY: `mem` is region A from `map_anon`, and no vCPU runs yet.
        let (start, entry) = unsafe { prepare(mem, &xs, mode, args) }?;
        vm_create()?;
        vm_map(mem, belljar_spike_1::BASE, SIZE, HV_RWX)?;
        for (x, p, flags) in extras {
            vm_map(*p, x.ipa, x.size, *flags)?;
        }
        let mut w = World::new(mem)?;
        w.reset(start, entry)?;
        Ok(w)
    }

    fn exit() -> Result<String, Error> {
        let t = Instant::now();
        let mut w = world(&[], 1, &[])?;
        let setup = us(t);
        let s = w.run(&mut |_| {})?;
        Ok(format!(
            "{{\"setup_us\": {setup:.1}, \"run_us\": {:.1}, \"total_us\": {:.1}, \"exits\": {}}}",
            s.run_us,
            us(t),
            s.exits
        ))
    }

    fn median(mut v: Vec<f64>) -> f64 {
        v.sort_by(|a, b| a.partial_cmp(b).expect("finite f64"));
        v[v.len() / 2]
    }

    /// The per-world cost when a process is kept: a new VM for each world, or one VM whose memory and vCPU are reset.
    fn reuse(n: u64) -> Result<String, Error> {
        let mut fresh = Vec::new();
        for _ in 0..n {
            let t = Instant::now();
            let mut w = world(&[], 1, &[])?;
            w.run(&mut |_| {})?;
            w.destroy();
            vm_destroy();
            fresh.push(us(t));
        }
        let mem = map_anon(SIZE);
        vm_create()?;
        vm_map(mem, belljar_spike_1::BASE, SIZE, HV_RWX)?;
        let mut w = World::new(mem)?;
        let mut kept = Vec::new();
        for _ in 0..n {
            let t = Instant::now();
            // SAFETY: `mem` is region A from `map_anon`, and no vCPU runs yet.
            let (start, entry) = unsafe { prepare(mem, &[], 1, &[]) }?;
            w.reset(start, entry)?;
            w.run(&mut |_| {})?;
            kept.push(us(t));
        }
        w.destroy();
        vm_destroy();
        Ok(format!(
            "{{\"fresh_vm_us\": {:.1}, \"first_vm_us\": {:.1}, \"kept_vm_us\": {:.1}}}",
            median(fresh.clone()),
            fresh[0],
            median(kept)
        ))
    }

    fn calls(n: u64) -> Result<String, Error> {
        let mut w = world(&[], 2, &[n])?;
        let poller = Poller::start(w.mem);
        let s = w.run(&mut |_| {})?;
        let answered = poller.stop().answered;
        let f = unsafe_result(w.mem, 0) as f64;
        let per = |i: usize, calls: u64| unsafe_result(w.mem, i) as f64 * 1e9 / f / calls as f64;
        Ok(format!(
            "{{\"getpid_ns\": {:.1}, \"hvc_regs_ns\": {:.1}, \"hvc_mailbox_ns\": {:.1}, \"hvc_null_ns\": {:.1}, \
             \"ring_ns\": {:.1}, \"ring_wrong\": {}, \"ring_answered\": {}, \"smccc_regs_return\": {}, \
             \"smccc_null_return\": {}, \"smccc_version_return\": {}, \"smccc_seen_by_host\": {}, \"exits\": {}, \
             \"guest_loops_us\": {:.1}, \"run_us\": {:.1}}}",
            per(1, n * 10),
            per(2, n),
            per(3, n),
            per(4, n),
            per(5, n),
            unsafe_result(w.mem, 6),
            answered,
            unsafe_result(w.mem, 7),
            unsafe_result(w.mem, 8),
            unsafe_result(w.mem, 9),
            s.smccc_seen,
            s.exits,
            (1..=5).map(|i| unsafe_result(w.mem, i)).sum::<u64>() as f64 * 1e6 / f,
            s.run_us
        ))
    }

    fn floor(n: u64) -> Result<String, Error> {
        let mut w = world(&[], 5, &[n])?;
        let s = w.run(&mut |_| {})?;
        let f = unsafe_result(w.mem, 0) as f64;
        let per = |i: usize| unsafe_result(w.mem, i) as f64 * 1e9 / f / n as f64;
        Ok(format!(
            "{{\"loop_ns\": {:.2}, \"floor_ns\": {:.2}, \"getpid_ns\": {:.2}, \"exits\": {}}}",
            per(1),
            per(2),
            per(3),
            s.exits
        ))
    }

    /// The ring with guest work between calls, and a host thread that spins, or parks after `spin` idle.
    fn ring(spin: &str, gap_us: u64, answer: &str, n: u64) -> Option<Result<String, Error>> {
        let limit = match spin {
            "spin" => None,
            us => Some(std::time::Duration::from_micros(us.parse().ok()?)),
        };
        let answer = match answer {
            "inline" => Answer::Inline,
            "wake" => Answer::Wake,
            "lazy" => Answer::Lazy,
            _ => return None,
        };
        // About two seconds of calls at most, and at least 200.
        let n = n.min((2_000_000 / (gap_us + 1)).max(200));
        let freq = counter_frequency();
        let gap = gap_us * freq / 1_000_000;
        let slow = freq / 1_000_000;
        Some((|| {
            let mut w = world(&[], 6, &[n, gap, slow])?;
            let poller = Poller::start_with(w.mem, limit, answer);
            w.ring = Some(poller.host.clone());
            let s = w.run(&mut |_| {})?;
            w.ring = None;
            let p = poller.stop();
            let f = unsafe_result(w.mem, 0) as f64;
            Ok(format!(
                "{{\"calls\": {n}, \"call_ns\": {:.1}, \"slow_pct\": {:.2}, \"ring_wrong\": {}, \"ring_answered\": {}, \
                 \"parks\": {}, \"wakes\": {}, \"poller_cpu_pct\": {:.1}, \"poller_cpu_us\": {:.1}, \"run_us\": {:.1}}}",
                unsafe_result(w.mem, 1) as f64 * 1e9 / f / n as f64,
                unsafe_result(w.mem, 3) as f64 * 100.0 / n as f64,
                unsafe_result(w.mem, 2),
                p.answered,
                p.parks,
                s.exits - 1,
                p.cpu_ns as f64 * 100.0 / p.wall_ns as f64,
                p.cpu_ns as f64 / 1e3,
                s.run_us
            ))
        })())
    }

    /// 1,000 files of 1 MiB read whole, twice: copied into a buffer as `read` would, or summed where they are
    /// mapped; by the guest, or by the host process with no VM.
    /// `part` bytes of each file from its start, or the whole file when 0. A part is whole 4 KiB pages.
    fn files(mode: &str, part: u64) -> Option<Result<String, Error>> {
        if !matches!(mode, "read" | "map" | "host-read" | "host-map") {
            return None;
        }
        const FILES: u64 = 1000;
        const FILE: usize = 1 << 20;
        if !part.is_multiple_of(4096) || part > FILE as u64 {
            return None;
        }
        let read = if part == 0 { FILE } else { part as usize };
        let size = FILES as usize * FILE;
        let file = image_file(FILES);
        let pages_per_file = FILE as u64 / 4096;
        let expected = (0..FILES).fold(0u64, |a, f| {
            (0..read as u64 / 4096).fold(a, |a, j| {
                let i = f * pages_per_file + j;
                a.wrapping_add((pattern(i) as u64 * 0x0101_0101_0101_0101).wrapping_mul(512))
            })
        });
        if mode.starts_with("host") {
            return Some(Ok(host_files(
                &file,
                mode == "host-map",
                FILES,
                FILE,
                read,
                expected,
            )));
        }
        Some((|| {
            let fp0 = footprint();
            let image = map_file(file.as_raw_fd(), size, PROT_READ | PROT_WRITE, MAP_PRIVATE);
            let buf = map_anon(2 << 20);
            let buf_ipa = REGION_B + size as u64;
            let xs = [
                (
                    Extra {
                        ipa: REGION_B,
                        size,
                        read_only: true,
                    },
                    image,
                    HV_READ,
                ),
                (
                    Extra {
                        ipa: buf_ipa,
                        size: 2 << 20,
                        read_only: false,
                    },
                    buf,
                    HV_RW,
                ),
            ];
            let mapped = (mode == "map") as u64;
            let mut w = world(
                &xs,
                7,
                &[REGION_B, FILES, FILE as u64, mapped, buf_ipa, part],
            )?;
            let mut fp = [0u64; 3];
            w.run(&mut |phase| fp[phase as usize] = footprint())?;
            let f = unsafe_result(w.mem, 0) as f64;
            let ms = |i: usize| unsafe_result(w.mem, i) as f64 * 1e3 / f;
            let ok = unsafe_result(w.mem, 2) == expected && unsafe_result(w.mem, 4) == expected;
            Ok(format!(
                "{{\"part_bytes\": {read}, \"first_ms\": {:.2}, \"warm_ms\": {:.2}, \"fp_read_mib\": {:.2}, \"sum_ok\": {ok}}}",
                ms(1),
                ms(3),
                mib(fp[2].saturating_sub(fp0))
            ))
        })())
    }

    fn host_sum(p: *const u8, bytes: usize) -> u64 {
        let w = p.cast::<u64>();
        let mut s = 0u64;
        for i in (0..bytes / 8).step_by(4) {
            // SAFETY: inside the range; the same four-word loop as the guest's.
            unsafe {
                s = s
                    .wrapping_add(w.add(i).read_volatile())
                    .wrapping_add(w.add(i + 1).read_volatile())
                    .wrapping_add(w.add(i + 2).read_volatile())
                    .wrapping_add(w.add(i + 3).read_volatile());
            }
        }
        s
    }

    fn host_files(
        file: &std::fs::File,
        mapped: bool,
        n: u64,
        size: usize,
        read: usize,
        expected: u64,
    ) -> String {
        use std::os::unix::fs::FileExt;
        let fp0 = footprint();
        let image = if mapped {
            map_file(file.as_raw_fd(), n as usize * size, PROT_READ, MAP_PRIVATE)
        } else {
            std::ptr::null_mut()
        };
        let mut buf = vec![0u8; read];
        let mut pass = || {
            let t = Instant::now();
            let mut sum = 0u64;
            for f in 0..n as usize {
                if mapped {
                    sum = sum.wrapping_add(host_sum(image.wrapping_add(f * size), read));
                } else {
                    file.read_exact_at(&mut buf, (f * size) as u64).expect("read fixture file");
                    sum = sum.wrapping_add(host_sum(buf.as_ptr(), read));
                }
            }
            (t.elapsed().as_secs_f64() * 1e3, sum)
        };
        let (first, s1) = pass();
        let (warm, s2) = pass();
        format!(
            "{{\"part_bytes\": {read}, \"first_ms\": {first:.2}, \"warm_ms\": {warm:.2}, \"fp_read_mib\": {:.2}, \"sum_ok\": {}}}",
            mib(footprint().saturating_sub(fp0)),
            s1 == expected && s2 == expected
        )
    }

    fn mib(bytes: u64) -> f64 {
        bytes as f64 / MIB
    }

    /// How the host frees the region, or touches the guest's pages, at the guest's third checkpoint.
    #[derive(Clone, Copy, PartialEq)]
    enum Free {
        None,
        Advise(i32),
        Replace,
        UnmapReusable,
        /// The host reads (0), writes (1) or `pread`s a file into (2) every page, then maybe remaps the range
        /// onto itself.
        Host(u8, bool),
        Remap,
    }

    fn touch(
        backing: &str,
        stride: u64,
        mibs: u64,
        free: &str,
        after: &str,
    ) -> Option<Result<String, Error>> {
        let size = (mibs as usize) << 20;
        let after = match after {
            "read" => 0,
            "zero" => 1,
            "write" => 2,
            _ => return None,
        };
        let free = match free {
            "none" => Free::None,
            "reusable" => Free::Advise(MADV_FREE_REUSABLE),
            "dontneed" => Free::Advise(MADV_DONTNEED),
            "free" => Free::Advise(MADV_FREE),
            "replace" => Free::Replace,
            "unmap-reusable" => Free::UnmapReusable,
            "remap" => Free::Remap,
            f => {
                let (kind, remap) = match f.strip_suffix("-remap") {
                    Some(k) => (k, true),
                    None => (f, false),
                };
                match kind {
                    "host-read" => Free::Host(0, remap),
                    "host-write" => Free::Host(1, remap),
                    "host-pread" => Free::Host(2, remap),
                    _ => return None,
                }
            }
        };
        let p = map_anon(size);
        match backing {
            "anon" | "host" => {}
            "wired" => mlock_range(p, size),
            "prefault" => {
                for i in (0..size).step_by(PAGE) {
                    // SAFETY: inside the mapping.
                    unsafe { p.add(i).write_volatile(0) };
                }
            }
            _ => return None,
        }
        if backing == "host" {
            let advice = match free {
                Free::None => None,
                Free::Advise(a) => Some(a),
                Free::Replace => Some(-1),
                Free::UnmapReusable => Some(-2),
                _ => return None,
            };
            if after != 0 {
                return None;
            }
            return Some(Ok(host_touch(p, size, stride, advice)));
        }
        let file = matches!(free, Free::Host(2, _)).then(|| image_file(mibs));
        let mut free_us = 0.0;
        let mut remap_us = 0.0;
        Some((|| {
            let x = Extra {
                ipa: REGION_B,
                size,
                read_only: false,
            };
            let mut w = world(&[(x, p, HV_RW)], 3, &[REGION_B, size as u64, stride, after])?;
            let mut fp = [0u64; 5];
            let pp = p as usize;
            let s = w.run(&mut |phase| {
                fp[phase as usize] = footprint();
                if phase == 3 && free != Free::None {
                    // The footprint just after the free, before the pages are taken back for reuse.
                    let t = Instant::now();
                    let q = pp as *mut u8;
                    match free {
                        Free::Replace => {
                            vm_unmap(REGION_B, size).expect("vm_unmap");
                            replace_anon(q, size);
                            vm_map(q, REGION_B, size, HV_RW).expect("vm_map");
                        }
                        Free::UnmapReusable => {
                            vm_unmap(REGION_B, size).expect("vm_unmap");
                            advise(q, size, MADV_FREE_REUSABLE);
                            vm_map(q, REGION_B, size, HV_RW).expect("vm_map");
                        }
                        Free::Advise(a) => advise(q, size, a),
                        Free::Host(kind, remap) => {
                            match kind {
                                0 => {
                                    let mut sum = 0u64;
                                    for i in (0..size).step_by(stride as usize) {
                                        // SAFETY: inside the mapping; the vCPU is stopped.
                                        sum += unsafe { q.add(i).read_volatile() } as u64;
                                    }
                                    std::hint::black_box(sum);
                                }
                                1 => {
                                    for i in (0..size).step_by(stride as usize) {
                                        // SAFETY: as above. The guest wrote 2 there, and reads it next.
                                        unsafe { q.add(i).write_volatile(2) };
                                    }
                                }
                                _ => {
                                    use std::os::unix::fs::FileExt;
                                    // SAFETY: the mapping is `size` bytes; the vCPU is stopped.
                                    let buf = unsafe { std::slice::from_raw_parts_mut(q, size) };
                                    file.as_ref().expect("backing file").read_exact_at(buf, 0).expect("read backing file");
                                }
                            }
                            if remap {
                                let r = Instant::now();
                                remap_self(q, size);
                                remap_us = us(r);
                            }
                        }
                        Free::Remap => remap_self(q, size),
                        Free::None => {}
                    }
                    free_us = us(t);
                    fp[3] = footprint();
                    if matches!(free, Free::Advise(MADV_FREE_REUSABLE) | Free::UnmapReusable) {
                        advise(q, size, MADV_FREE_REUSE);
                    }
                }
            })?;
            // The host's view of what the guest wrote last.
            let n = size as u64 / stride;
            let ok = (0..n).all(|i| {
                // SAFETY: inside the mapping.
                unsafe { *p.add((i * stride) as usize) == 3 }
            });
            let f = unsafe_result(w.mem, 0) as f64;
            let per = |i: usize| unsafe_result(w.mem, i) as f64 * 1e9 / f / n as f64;
            Ok(format!(
                "{{\"pages\": {n}, \"free_us\": {free_us:.1}, \"remap_us\": {remap_us:.1}, \"first_touch_ns\": {:.1}, \"warm_touch_ns\": {:.1}, \
                 \"after_free_read_ns\": {:.1}, \"retouch_ns\": {:.1}, \"fp_touched_mib\": {:.2}, \"fp_freed_mib\": {:.2}, \
                 \"fp_retouched_mib\": {:.2}, \"nonzero_after_free\": {}, \"host_sees_writes\": {ok}, \"exits\": {}}}",
                per(1),
                per(2),
                per(4),
                per(5),
                mib(fp[2].saturating_sub(fp[1])),
                mib(fp[3].saturating_sub(fp[1])),
                mib(fp[4].saturating_sub(fp[1])),
                unsafe_result(w.mem, 3),
                s.exits
            ))
        })())
    }

    /// The same phases as the guest's, run by the host process on its own memory: the host's figures.
    fn host_touch(p: *mut u8, size: usize, stride: u64, advice: Option<i32>) -> String {
        let n = size as u64 / stride;
        let at = |i: u64| p.wrapping_add((i * stride) as usize);
        let pass = |value: u8| {
            let t = Instant::now();
            // SAFETY: inside the mapping.
            (0..n).for_each(|i| unsafe { at(i).write_volatile(value) });
            t.elapsed().as_secs_f64() * 1e9 / n as f64
        };
        let fp1 = footprint();
        let first = pass(1);
        let fp2 = footprint();
        let warm = pass(2);
        let t = Instant::now();
        match advice {
            Some(-1) => replace_anon(p, size),
            Some(-2) => advise(p, size, MADV_FREE_REUSABLE),
            Some(a) => advise(p, size, a),
            None => {}
        }
        let free_us = if advice.is_some() { us(t) } else { 0.0 };
        let fp3 = footprint();
        if matches!(advice, Some(MADV_FREE_REUSABLE) | Some(-2)) {
            advise(p, size, MADV_FREE_REUSE);
        }
        let t = Instant::now();
        // SAFETY: inside the mapping.
        let nonzero = (0..n)
            .filter(|&i| unsafe { at(i).read_volatile() } != 0)
            .count();
        let after_free = t.elapsed().as_secs_f64() * 1e9 / n as f64;
        let retouch = pass(3);
        let fp4 = footprint();
        format!(
            "{{\"pages\": {n}, \"free_us\": {free_us:.1}, \"first_touch_ns\": {first:.1}, \"warm_touch_ns\": {warm:.1}, \
             \"after_free_read_ns\": {after_free:.1}, \"retouch_ns\": {retouch:.1}, \"fp_touched_mib\": {:.2}, \
             \"fp_freed_mib\": {:.2}, \"fp_retouched_mib\": {:.2}, \"nonzero_after_free\": {nonzero}, \
             \"host_sees_writes\": true, \"exits\": 0}}",
            mib(fp2.saturating_sub(fp1)),
            mib(fp3.saturating_sub(fp1)),
            mib(fp4.saturating_sub(fp1))
        )
    }

    /// The host process reads the image through a private mapping of its file: the host's figures.
    fn host_read(file: &std::fs::File, size: usize) -> String {
        let fp0 = footprint();
        let t = Instant::now();
        let p = map_file(file.as_raw_fd(), size, PROT_READ | PROT_WRITE, MAP_PRIVATE);
        let load_us = us(t);
        let fp1 = footprint();
        let n = size as u64 / 4096;
        let pass = || {
            let t = Instant::now();
            // SAFETY: inside the mapping.
            let sum: u64 = (0..n)
                .map(|i| unsafe { p.add(i as usize * 4096).read_volatile() } as u64)
                .sum();
            (sum, t.elapsed().as_secs_f64() * 1e9 / n as f64)
        };
        let (sum, first) = pass();
        let (_, warm) = pass();
        let fp2 = footprint();
        let expected: u64 = (0..n).map(|i| pattern(i) as u64).sum();
        format!(
            "{{\"load_us\": {load_us:.1}, \"first_read_ns\": {first:.1}, \"warm_read_ns\": {warm:.1}, \
             \"fp_loaded_mib\": {:.2}, \"fp_read_mib\": {:.2}, \"fp_remapped_mib\": {:.2}, \"sum_ok\": {}}}",
            mib(fp1.saturating_sub(fp0)),
            mib(fp2.saturating_sub(fp0)),
            mib(fp2.saturating_sub(fp0)),
            sum == expected
        )
    }

    fn image_file(mibs: u64) -> std::fs::File {
        use std::io::Write;
        let dir = std::path::Path::new("/tmp/belljar-tuning-1");
        std::fs::create_dir_all(dir).expect("create temp dir");
        let path = dir.join(format!("image-{mibs}.bin"));
        let size = mibs << 20;
        if std::fs::metadata(&path).map(|m| m.len()).ok() != Some(size) {
            let mut f = std::fs::File::create(&path).expect("create image file");
            let mut page = vec![0u8; 4096];
            for i in 0..size / 4096 {
                page.fill(pattern(i));
                f.write_all(&page).expect("write image page");
            }
        }
        std::fs::OpenOptions::new().read(true).open(&path).expect("open image file")
    }

    fn pattern(page4k: u64) -> u8 {
        ((page4k & 0x7f) | 1) as u8
    }

    fn read(backing: &str, mibs: u64) -> Option<Result<String, Error>> {
        if !matches!(
            backing,
            "file-shared" | "file-private" | "anon-copy" | "host"
        ) {
            return None;
        }
        let size = (mibs as usize) << 20;
        let file = image_file(mibs);
        if backing == "host" {
            return Some(Ok(host_read(&file, size)));
        }
        Some((|| {
            let fp0 = footprint();
            let t = Instant::now();
            let (p, flags, ro) = match backing {
                "file-shared" => (
                    map_file(file.as_raw_fd(), size, PROT_READ, MAP_SHARED),
                    HV_READ,
                    true,
                ),
                "file-private" => (
                    map_file(file.as_raw_fd(), size, PROT_READ | PROT_WRITE, MAP_PRIVATE),
                    HV_READ,
                    true,
                ),
                "anon-copy" => {
                    use std::io::Read;
                    let p = map_anon(size);
                    // SAFETY: the mapping is `size` bytes.
                    let buf = unsafe { std::slice::from_raw_parts_mut(p, size) };
                    (&file).read_exact(buf).expect("read image into anon copy");
                    (p, HV_RW, false)
                }
                _ => panic!("checked below"),
            };
            let load_us = us(t);
            let x = Extra {
                ipa: REGION_B,
                size,
                read_only: ro,
            };
            let mut w = world(&[(x, p, flags)], 4, &[REGION_B, size as u64, 4096])?;
            let mut fp = [0u64; 4];
            let pp = p as usize;
            w.run(&mut |phase| {
                fp[phase as usize] = footprint();
                if phase == 2 {
                    remap_self(pp as *mut u8, size);
                    fp[3] = footprint();
                }
            })?;
            let n = size as u64 / 4096;
            let expected: u64 = (0..n).map(|i| pattern(i) as u64).sum();
            let f = unsafe_result(w.mem, 0) as f64;
            let per = |i: usize| unsafe_result(w.mem, i) as f64 * 1e9 / f / n as f64;
            Ok(format!(
                "{{\"load_us\": {load_us:.1}, \"first_read_ns\": {:.1}, \"warm_read_ns\": {:.1}, \"fp_loaded_mib\": {:.2}, \
                 \"fp_read_mib\": {:.2}, \"fp_remapped_mib\": {:.2}, \"sum_ok\": {}}}",
                per(1),
                per(3),
                mib(fp[1].saturating_sub(fp0)),
                mib(fp[2].saturating_sub(fp0)),
                mib(fp[3].saturating_sub(fp0)),
                unsafe_result(w.mem, 2) == expected
            ))
        })())
    }

    /// ADR 0004, decision 5's warm reserve: a guest that frees and allocates MIB in a loop. After each loop the
    /// host gives back what is above RESERVE_MIB (out of the VM, MADV_FREE_REUSABLE, back in), so those pages
    /// fault in again; the reserve stays mapped. Both sizes are whole 2 MiB blocks.
    fn reserve(mibs: u64, reserve_mibs: u64, loops: u64) -> Option<Result<String, Error>> {
        if mibs == 0
            || !mibs.is_multiple_of(2)
            || !reserve_mibs.is_multiple_of(2)
            || reserve_mibs > mibs
            || loops == 0
        {
            return None;
        }
        let size = (mibs as usize) << 20;
        let keep = (reserve_mibs as usize) << 20;
        Some((|| {
            let p = map_anon(size);
            let x = Extra {
                ipa: REGION_B,
                size,
                read_only: false,
            };
            let fp0 = footprint();
            let mut w = world(
                &[(x, p, HV_RW)],
                8,
                &[REGION_B, size as u64, PAGE as u64, loops],
            )?;
            let pp = p as usize;
            let mut used = Vec::new();
            let mut held = Vec::new();
            let mut give_us = Vec::new();
            w.run(&mut |_| {
                used.push(footprint());
                if keep < size {
                    let q = (pp + keep) as *mut u8;
                    let t = Instant::now();
                    vm_unmap(REGION_B + keep as u64, size - keep)
                        .expect("unmap the part above the reserve");
                    advise(q, size - keep, MADV_FREE_REUSABLE);
                    vm_map(q, REGION_B + keep as u64, size - keep, HV_RW)
                        .expect("map the part back");
                    give_us.push(us(t));
                    held.push(footprint());
                    advise(q, size - keep, MADV_FREE_REUSE);
                } else {
                    held.push(footprint());
                }
            })?;
            let f = unsafe_result(w.mem, 0) as f64;
            let loop_ms = unsafe_result(w.mem, 1) as f64 * 1e3 / f / loops as f64;
            let mibs_of = |v: &[u64]| mib(v.iter().copied().max().unwrap_or(0).saturating_sub(fp0));
            let give = if give_us.is_empty() {
                0.0
            } else {
                median(give_us)
            };
            Ok(format!(
                "{{\"loop_ms\": {loop_ms:.3}, \"give_back_us\": {give:.1}, \"fp_used_mib\": {:.2}, \"fp_held_mib\": {:.2}, \
                 \"nonzero\": {}}}",
                mibs_of(&used),
                mibs_of(&held),
                unsafe_result(w.mem, 2)
            ))
        })())
    }

    /// ADR 0004, a pool of started processes: K processes each create their VM and wait, then N worlds run
    /// through them in turn. A world's time is the round trip from the request to the answer, so it includes
    /// the pipe both ways.
    fn pool(k: u64, worlds: u64) -> Option<Result<String, Error>> {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::process::{Command, Stdio};
        if k == 0 || worlds == 0 {
            return None;
        }
        let me = std::env::current_exe().expect("the probe's own path");
        let t = Instant::now();
        let mut kids: Vec<_> = (0..k)
            .map(|_| {
                let mut c = Command::new(&me)
                    .arg("pool-serve")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .expect("start a pool process");
                let out = BufReader::new(c.stdout.take().expect("its output"));
                (c, out)
            })
            .collect();
        let mut line = String::new();
        let mut idle = Vec::new();
        for (_, out) in kids.iter_mut() {
            line.clear();
            out.read_line(&mut line)
                .expect("a pool process's ready line");
            idle.push(field(&line, "ready"));
        }
        let ready_ms = t.elapsed().as_secs_f64() * 1e3;
        let mut trips = Vec::new();
        let mut after = vec![0u64; k as usize];
        for i in 0..worlds {
            let j = (i % k) as usize;
            let (c, out) = &mut kids[j];
            let t = Instant::now();
            c.stdin
                .as_mut()
                .expect("its input")
                .write_all(b"go\n")
                .expect("ask for a world");
            line.clear();
            out.read_line(&mut line).expect("the world's answer");
            trips.push(us(t));
            after[j] = field(&line, "done");
        }
        for (mut c, mut out) in kids {
            drop(c.stdin.take());
            let mut rest = String::new();
            out.read_to_string(&mut rest)
                .expect("the pool process's last line");
            assert!(
                c.wait().expect("the pool process ends").success(),
                "a pool process failed"
            );
        }
        let mean = |v: &[u64]| mib(v.iter().sum::<u64>() / v.len() as u64);
        let first = trips[0];
        Some(Ok(format!(
            "{{\"processes\": {k}, \"ready_ms\": {ready_ms:.2}, \"first_world_us\": {first:.1}, \"world_us\": {:.1}, \
             \"fp_idle_mib\": {:.2}, \"fp_after_mib\": {:.2}}}",
            median(trips),
            mean(&idle),
            mean(&after)
        )))
    }

    /// A number after a word, on one line from a child: `ready 123`.
    fn field(line: &str, word: &str) -> u64 {
        line.trim()
            .strip_prefix(word)
            .and_then(|r| r.trim().split(' ').next())
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| panic!("expected `{word} N`, got {line:?}"))
    }

    /// One process of the pool: its VM made, it says `ready FOOTPRINT`, then runs a world for each line it
    /// reads and answers `done FOOTPRINT`, until its input ends.
    fn pool_serve() -> Result<String, Error> {
        use std::io::{BufRead, Write};
        let mem = map_anon(SIZE);
        vm_create()?;
        vm_map(mem, belljar_spike_1::BASE, SIZE, HV_RWX)?;
        let mut w = World::new(mem)?;
        let mut out = std::io::stdout();
        writeln!(out, "ready {}", footprint()).expect("say ready");
        out.flush().expect("say ready");
        let mut worlds = 0u64;
        for line in std::io::stdin().lock().lines() {
            if line.is_err() {
                break;
            }
            // SAFETY: `mem` is region A from `map_anon`, and no vCPU runs.
            let (start, entry) = unsafe { prepare(mem, &[], 1, &[]) }?;
            w.reset(start, entry)?;
            w.run(&mut |_| {})?;
            worlds += 1;
            writeln!(out, "done {}", footprint()).expect("answer");
            out.flush().expect("answer");
        }
        w.destroy();
        vm_destroy();
        Ok(format!("{{\"worlds\": {worlds}}}"))
    }

    /// ADR 0004, many worlds as processes mapping one image: K processes, each its own VM, each maps the same
    /// image file of MIB (file-private) or a private copy of it (anon-copy, the control), reads it all, and holds
    /// it until all have. Each process's footprint is what the image costs it.
    fn share(k: u64, mibs: u64) -> Option<Result<String, Error>> {
        share_with(k, mibs, "file-private")
    }

    fn share_with(k: u64, mibs: u64, backing: &str) -> Option<Result<String, Error>> {
        use std::io::{BufRead, BufReader, Read};
        use std::process::{Command, Stdio};
        if k == 0 || mibs == 0 || !matches!(backing, "file-private" | "anon-copy") {
            return None;
        }
        // Made and read once here, so the children find it whole and in the page cache.
        let file = image_file(mibs);
        let mut warm = Vec::new();
        (&file).read_to_end(&mut warm).expect("read the image once");
        drop(warm);
        let me = std::env::current_exe().expect("the probe's own path");
        let mut kids: Vec<_> = (0..k)
            .map(|_| {
                let mut c = Command::new(&me)
                    .args(["share-hold", &mibs.to_string(), backing])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .expect("start a holding process");
                let out = BufReader::new(c.stdout.take().expect("its output"));
                (c, out)
            })
            .collect();
        let mut fps = Vec::new();
        let mut firsts = Vec::new();
        let mut ok = true;
        let mut line = String::new();
        for (_, out) in kids.iter_mut() {
            line.clear();
            out.read_line(&mut line).expect("a holding process's line");
            let parts: Vec<&str> = line.split_whitespace().collect();
            assert!(
                parts.len() == 4 && parts[0] == "held",
                "expected `held FP NS OK`, got {line:?}"
            );
            fps.push(parts[1].parse::<u64>().expect("a footprint"));
            firsts.push(parts[2].parse::<f64>().expect("a time"));
            ok &= parts[3] == "true";
        }
        for (mut c, mut out) in kids {
            drop(c.stdin.take());
            let mut rest = String::new();
            out.read_to_string(&mut rest)
                .expect("the holding process's last line");
            assert!(
                c.wait().expect("the holding process ends").success(),
                "a holding process failed"
            );
        }
        Some(Ok(format!(
            "{{\"processes\": {k}, \"image_mib\": {mibs}, \"backing\": \"{backing}\", \
             \"fp_per_process_mib\": {:.2}, \"fp_total_mib\": {:.2}, \"first_read_ns\": {:.1}, \"sum_ok\": {ok}}}",
            mib(fps.iter().sum::<u64>() / k),
            mib(fps.iter().sum::<u64>()),
            median(firsts)
        )))
    }

    /// One holding process of `share`: maps the image as its parent says, reads it in its VM, says
    /// `held FOOTPRINT FIRST_READ_NS SUM_OK`, and holds until its input ends.
    fn share_hold(mibs: u64, backing: &str) -> Option<Result<String, Error>> {
        use std::io::{Read, Write};
        if !matches!(backing, "file-private" | "anon-copy") {
            return None;
        }
        let size = (mibs as usize) << 20;
        let file = image_file(mibs);
        Some((|| {
            let fp0 = footprint();
            let (p, flags, ro) = match backing {
                "file-private" => (
                    map_file(file.as_raw_fd(), size, PROT_READ | PROT_WRITE, MAP_PRIVATE),
                    HV_READ,
                    true,
                ),
                _ => {
                    let p = map_anon(size);
                    // SAFETY: the mapping is `size` bytes.
                    let buf = unsafe { std::slice::from_raw_parts_mut(p, size) };
                    (&file).read_exact(buf).expect("copy the image");
                    (p, HV_RW, false)
                }
            };
            let x = Extra {
                ipa: REGION_B,
                size,
                read_only: ro,
            };
            let mut w = world(&[(x, p, flags)], 4, &[REGION_B, size as u64, 4096])?;
            w.run(&mut |_| {})?;
            let n = size as u64 / 4096;
            let expected: u64 = (0..n).map(|i| pattern(i) as u64).sum();
            let ok = unsafe_result(w.mem, 2) == expected;
            let f = unsafe_result(w.mem, 0) as f64;
            let first_ns = unsafe_result(w.mem, 1) as f64 * 1e9 / f / n as f64;
            let mut out = std::io::stdout();
            writeln!(
                out,
                "held {} {first_ns:.1} {ok}",
                footprint().saturating_sub(fp0)
            )
            .expect("say held");
            out.flush().expect("say held");
            let mut rest = Vec::new();
            std::io::stdin()
                .read_to_end(&mut rest)
                .expect("hold until the parent is done");
            w.destroy();
            vm_destroy();
            Ok(String::from("{}"))
        })())
    }

    fn clone(kind: &str, mibs: u64, write_mibs: u64) -> Option<Result<String, Error>> {
        if !matches!(kind, "remap" | "copy" | "file-private") || write_mibs > mibs {
            return None;
        }
        let size = (mibs as usize) << 20;
        let wsize = (write_mibs as usize) << 20;
        let file = image_file(mibs);
        Some((|| {
            // The source: a warm world's memory, every page written.
            let src = if kind == "file-private" {
                std::ptr::null_mut()
            } else {
                let s = map_anon(size);
                for i in 0..size / 4096 {
                    // SAFETY: inside the mapping.
                    unsafe { std::ptr::write_bytes(s.add(i * 4096), pattern(i as u64), 4096) };
                }
                s
            };
            let fp0 = footprint();
            let t = Instant::now();
            let p = match kind {
                "remap" => remap_copy(src, size),
                "copy" => {
                    let d = map_anon(size);
                    // SAFETY: both are `size` bytes and do not overlap.
                    unsafe { std::ptr::copy_nonoverlapping(src, d, size) };
                    d
                }
                _ => map_file(file.as_raw_fd(), size, PROT_READ | PROT_WRITE, MAP_PRIVATE),
            };
            let clone_us = us(t);
            let fp_cloned = footprint();
            let x = Extra {
                ipa: REGION_C,
                size,
                read_only: false,
            };
            let mut w = world(&[(x, p, HV_RW)], 3, &[REGION_C, wsize as u64, PAGE as u64])?;
            let mut fp = [0u64; 5];
            w.run(&mut |phase| fp[phase as usize] = footprint())?;
            let n = wsize / PAGE;
            let clone_ok = (0..n).all(|i| {
                // SAFETY: inside the mapping.
                unsafe { *p.add(i * PAGE) == 3 }
            });
            let source_ok = if kind == "file-private" {
                use std::io::Read;
                let mut b = vec![0u8; wsize];
                (&file).read_exact(&mut b).expect("read image bytes");
                (0..n).all(|i| b[i * PAGE] == pattern((i * PAGE / 4096) as u64))
            } else {
                // SAFETY: inside the source.
                (0..n).all(|i| unsafe { *src.add(i * PAGE) } == pattern((i * PAGE / 4096) as u64))
            };
            let f = unsafe_result(w.mem, 0) as f64;
            let per = |i: usize| unsafe_result(w.mem, i) as f64 * 1e9 / f / n as f64;
            Ok(format!(
                "{{\"clone_us\": {clone_us:.1}, \"fp_cloned_mib\": {:.2}, \"fp_written_mib\": {:.2}, \
                 \"first_write_ns\": {:.1}, \"warm_write_ns\": {:.1}, \"clone_sees_writes\": {clone_ok}, \
                 \"source_unchanged\": {source_ok}}}",
                mib(fp_cloned.saturating_sub(fp0)),
                mib(fp[4].saturating_sub(fp0)),
                per(1),
                per(2)
            ))
        })())
    }
}
