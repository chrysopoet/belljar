//! The command of carboy spike 0b. Prints one run as JSON on standard output, for ledgerbook.

use std::path::PathBuf;
use std::process::ExitCode;

use carboy_spike_0::Image;

mod index;
mod pack;
mod read;
mod walk;

const USAGE: &str = "usage:
  spike-0b read --variant V --image IMAGE [--threads N]
      V: floor path4 hash4 dirrel4 byid4 fused-path1 fused-hash1 fused-dirrel1 fused-byid1 dirplus
         hash4-sip hash4-fnv-tag hash4-sip-tag hash4-sip-resume hash4-mapped
         byid4-map byid4-map-gaps byid4-map-shuffled
  spike-0b walk --list names|stat|bulk [--split folder|file] [--threads N] [--read] TREE
  spike-0b index --image IMAGE          writes IMAGE.sipidx, the stored table of hash4-mapped
  spike-0b flood --files N --collide K TREE
  spike-0b pack [--threads N] [--align] TREE IMAGE

Each prints one JSON object. Exit codes: 0 done, 1 failed, 2 usage, 3 the checksum is not the image's.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match run(&a) {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err((code, why)) => {
            eprintln!("spike-0b: {why}");
            if code == 2 {
                eprintln!("{USAGE}");
            }
            ExitCode::from(code)
        }
    }
}

fn run(a: &[&str]) -> Result<String, (u8, String)> {
    match a {
        ["read", "--variant", v, "--image", image, rest @ ..] => {
            let threads = match rest {
                [] => 1,
                ["--threads", n] => n.parse().map_err(|_| (2, "--threads N".to_string()))?,
                _ => return Err((2, "unknown option after --image IMAGE".into())),
            };
            let variant = read::Variant::parse(v).ok_or((2, format!("unknown variant {v}")))?;
            let t = std::time::Instant::now();
            let img = Image::open(&PathBuf::from(image)).map_err(|e| (1, e.to_string()))?;
            let open_ms = t.elapsed().as_secs_f64() * 1e3;
            let r = read::run_at(&img, Some(std::path::Path::new(image)), variant, threads)
                .map_err(|e| (1, e))?;
            if r.checksum != img.checksum() {
                return Err((3, "the bytes read are not the image's".into()));
            }
            let (probe_mean, probe_max) = r.probes.map_or((0.0, 0), |p| (p.mean, p.max));
            Ok(format!(
                "{{\"variant\": \"{v}\", \"files\": {}, \"dirs\": {}, \"bytes\": {}, \"calls\": {}, \
                 \"threads\": {threads}, \"open_ms\": {open_ms:.3}, \"index_ms\": {:.3}, \"walk_ms\": {:.3}, \"total_ms\": {:.3}, \"all_ms\": {:.3}, \
                 \"per_file_ns\": {:.1}, \"probe_mean\": {probe_mean:.3}, \"probe_max\": {probe_max}, \
                 \"footprint_mib\": {:.2}, \"checksum\": \"{:016x}\"}}",
                r.files,
                r.dirs,
                r.bytes,
                r.calls,
                r.index_ms,
                r.walk_ms,
                r.total_ms,
                open_ms + r.index_ms + r.total_ms,
                r.total_ms * 1e6 / r.files.max(1) as f64,
                phys_footprint() as f64 / (1024.0 * 1024.0),
                r.checksum
            ))
        }
        ["walk", rest @ ..] => {
            let (mut how, mut threads, mut read, mut tree) = (None, 1usize, false, None);
            let mut split = walk::Split::Folder;
            let mut it = rest.iter();
            while let Some(&x) = it.next() {
                match x {
                    "--list" => {
                        how = Some(match it.next().copied() {
                            Some("names") => walk::List::Names,
                            Some("stat") => walk::List::ReadDirStat,
                            Some("bulk") => walk::List::Bulk,
                            _ => return Err((2, "--list names|stat|bulk".into())),
                        })
                    }
                    "--threads" => {
                        threads = it
                            .next()
                            .and_then(|n| n.parse().ok())
                            .ok_or((2, "--threads N".to_string()))?
                    }
                    "--read" => read = true,
                    "--split" => {
                        split = match it.next().copied() {
                            Some("folder") => walk::Split::Folder,
                            Some("file") => walk::Split::File,
                            _ => return Err((2, "--split folder|file".into())),
                        }
                    }
                    t if !t.starts_with("--") => tree = Some(t),
                    _ => return Err((2, format!("unknown option {x}"))),
                }
            }
            let (how, tree) = how
                .zip(tree)
                .ok_or((2, "walk needs --list and a TREE".to_string()))?;
            let (f, ms) = walk::walk_split(&PathBuf::from(tree), how, split, threads, read)
                .map_err(|e| (1, e))?;
            Ok(format!(
                "{{\"files\": {}, \"dirs\": {}, \"bytes\": {}, \"meta\": \"{:016x}\", \"content\": \"{:016x}\", \"walk_ms\": {ms:.3}}}",
                f.files, f.dirs, f.bytes, f.meta, f.content
            ))
        }
        ["index", "--image", image] => {
            let img = Image::open(&PathBuf::from(image)).map_err(|e| (1, e.to_string()))?;
            let n = read::write_index(&img, std::path::Path::new(image)).map_err(|e| (1, e))?;
            Ok(format!("{{\"index_bytes\": {n}}}"))
        }
        ["flood", "--files", n, "--collide", k, tree] => {
            let n: usize = n.parse().map_err(|_| (2, "--files N".to_string()))?;
            let k: usize = k.parse().map_err(|_| (2, "--collide K".to_string()))?;
            if k > n {
                return Err((2, "--collide is more than --files".into()));
            }
            let slots = index::make_flood(std::path::Path::new(tree), n, k)
                .map_err(|e| (1, e.to_string()))?;
            Ok(format!(
                "{{\"files\": {n}, \"collide\": {k}, \"slots\": {slots}}}"
            ))
        }
        ["pack", rest @ ..] => {
            let (mut threads, mut align, mut pos) = (1usize, false, Vec::new());
            let mut it = rest.iter();
            while let Some(&x) = it.next() {
                match x {
                    "--threads" => {
                        threads = it
                            .next()
                            .and_then(|n| n.parse().ok())
                            .ok_or((2, "--threads N".to_string()))?
                    }
                    "--align" => align = true,
                    p if !p.starts_with("--") => pos.push(p),
                    _ => return Err((2, format!("unknown option {x}"))),
                }
            }
            let [tree, out] = pos[..] else {
                return Err((2, "pack needs TREE and IMAGE".into()));
            };
            let r = pack::pack(
                std::path::Path::new(tree),
                std::path::Path::new(out),
                threads,
                align,
            )
            .map_err(|e| (1, e))?;
            let root: String = r.root.iter().take(8).map(|b| format!("{b:02x}")).collect();
            Ok(format!(
                "{{\"entries\": {}, \"files\": {}, \"threads\": {threads}, \"align\": {align}, \"list_ms\": {:.3}, \"read_ms\": {:.3}, \
                 \"sort_ms\": {:.3}, \"merkle_ms\": {:.3}, \"index_ms\": {:.3}, \"write_ms\": {:.3}, \"sync_ms\": {:.3}, \
                 \"pack_ms\": {:.3}, \"image_bytes\": {}, \"padding_bytes\": {}, \"root\": \"{root}\"}}",
                r.entries,
                r.files,
                r.list_ms,
                r.read_ms,
                r.sort_ms,
                r.merkle_ms,
                r.index_ms,
                r.write_ms,
                r.sync_ms,
                r.pack_ms,
                r.image_bytes,
                r.padding_bytes
            ))
        }
        ["--help"] | ["-h"] => Ok(USAGE.to_string()),
        _ => Err((2, "unknown command".into())),
    }
}

/// This process's physical footprint, in bytes: what macOS charges it, without the clean pages of
/// a mapped file. Zero elsewhere.
#[cfg(target_os = "macos")]
fn phys_footprint() -> u64 {
    #[repr(C)]
    #[derive(Default)]
    struct TaskVmInfo {
        virtual_size: u64,
        region_count: i32,
        page_size: i32,
        resident_size: u64,
        resident_size_peak: u64,
        device: u64,
        device_peak: u64,
        internal: u64,
        internal_peak: u64,
        external: u64,
        external_peak: u64,
        reusable: u64,
        reusable_peak: u64,
        purgeable_volatile_pmap: u64,
        purgeable_volatile_resident: u64,
        purgeable_volatile_virtual: u64,
        compressed: u64,
        compressed_peak: u64,
        compressed_lifetime: u64,
        phys_footprint: u64,
    }
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn task_info(task: u32, flavor: i32, info: *mut TaskVmInfo, count: *mut u32) -> i32;
    }
    const TASK_VM_INFO: i32 = 22;
    let mut info = TaskVmInfo::default();
    let mut count = (std::mem::size_of::<TaskVmInfo>() / 4) as u32;
    // SAFETY: `info` is a live struct of `count` 32-bit words, the layout of the first fields of
    // task_vm_info_data_t; the kernel writes at most `count` words.
    let rc = unsafe { task_info(mach_task_self_, TASK_VM_INFO, &mut info, &mut count) };
    if rc == 0 { info.phys_footprint } else { 0 }
}

#[cfg(not(target_os = "macos"))]
fn phys_footprint() -> u64 {
    0
}
