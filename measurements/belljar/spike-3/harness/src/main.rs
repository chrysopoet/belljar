//! The command of belljar spike 3 (ADR 0006, step 3 of ADR 0001). `spike-3 probe --row NAME` runs the guest
//! under the sentry with one row's ID-register mask set on the vCPU, and prints one JSON object.

use std::process::ExitCode;

const USAGE: &str = "usage:
  spike-3 probe --row NAME   run the guest with the mask of row NAME set, and print its outcome
  spike-3 start [--guest 4k|16k] [--ipa default|4k|16k] [--json]
                             run the guest that exits at once; with --json, print the setup and the
                             process's own peak footprint (ri_lifetime_max_phys_footprint), in MiB
  spike-3 pages --guest 4k|16k --ipa default|4k|16k
                             map a 4 KiB page at a 4 KiB boundary, with the guest's tables in that
                             granule and the VM's stage 2 in that one, and print what the guest saw
  spike-3 touch --ipa default|4k|16k --stride 4k|16k
                             write one byte every stride over 64 MiB of new guest memory, and print
                             the run's time per write and the process's peak footprint
  spike-3 keep --enable yes|no
                             enter streaming SVE mode, make 1000 calls the host answers, and print
                             whether streaming mode and Z0 were kept

Rows: baseline (no mask); atomics, crc32, aes, sha2 (one ID_AA64ISAR0 field cleared each); sve
(ID_AA64PFR0 SVE cleared); sve-claim (ID_AA64PFR0 SVE set to 1); sme (ID_AA64PFR1 SME cleared). The binary must be signed with the entitlement
com.apple.security.hypervisor. Exit codes: 0 done, 1 the hypervisor or the guest failed, 2 usage.";

/// ID_AA64PFR0_EL1, ID_AA64PFR1_EL1, ID_AA64ISAR0_EL1 in Hypervisor.framework's encoding.
const PFR0: u16 = 0xc020;
const PFR1: u16 = 0xc021;
const ISAR0: u16 = 0xc030;

/// The masks of each row. A row that the host already has, such as SVE here, is a no-op.
fn row(name: &str) -> Option<Vec<belljar_spike_3::vm::Mask>> {
    use belljar_spike_3::vm::Mask;
    let clear = |reg, shift: u32| Mask {
        reg,
        and: !(0xf_u64 << shift),
        or: 0,
    };
    Some(match name {
        "baseline" => vec![],
        "atomics" => vec![clear(ISAR0, 20)],
        "crc32" => vec![clear(ISAR0, 16)],
        "aes" => vec![clear(ISAR0, 4)],
        "sha2" => vec![clear(ISAR0, 12)],
        "sve" => vec![clear(PFR0, 32)],
        "sme" => vec![clear(PFR1, 24)],
        "sve-claim" => vec![Mask {
            reg: PFR0,
            and: !0,
            or: 1 << 32,
        }],
        _ => return None,
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["--help"] | ["-h"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        ["probe", "--row", name] => match row(name) {
            Some(masks) => probe(name, &masks),
            None => {
                eprintln!("spike-3: no row named {name}\n{USAGE}");
                ExitCode::from(2)
            }
        },
        ["start", rest @ ..] => match start_args(rest) {
            Some((granule, ipa, json)) => start(granule, ipa, json),
            None => {
                eprintln!(
                    "spike-3: start takes [--guest 4k|16k] [--ipa default|4k|16k] [--json]\n{USAGE}"
                );
                ExitCode::from(2)
            }
        },
        ["pages", "--guest", g, "--ipa", i] => match (granule_arg(g), ipa_arg(i)) {
            (Some(g), Some(i)) => pages(g, i),
            _ => {
                eprintln!("spike-3: pages takes --guest 4k|16k --ipa default|4k|16k\n{USAGE}");
                ExitCode::from(2)
            }
        },
        ["pages", ..] => {
            eprintln!("spike-3: pages takes --guest 4k|16k --ipa default|4k|16k\n{USAGE}");
            ExitCode::from(2)
        }
        ["touch", "--ipa", i, "--stride", st @ ("4k" | "16k")] => match ipa_arg(i) {
            Some(i) => touch(i, if *st == "4k" { 0x1000 } else { 0x4000 }),
            None => {
                eprintln!("spike-3: touch takes --ipa default|4k|16k --stride 4k|16k\n{USAGE}");
                ExitCode::from(2)
            }
        },
        ["touch", ..] => {
            eprintln!("spike-3: touch takes --ipa default|4k|16k --stride 4k|16k\n{USAGE}");
            ExitCode::from(2)
        }
        ["keep", "--enable", enable @ ("yes" | "no")] => keep(*enable == "yes"),
        ["keep", ..] => {
            eprintln!("spike-3: keep takes --enable yes|no\n{USAGE}");
            ExitCode::from(2)
        }
        [
            "sve",
            "--claim",
            claim @ ("yes" | "no"),
            "--enable",
            enable @ ("yes" | "no"),
        ] => sve(*claim == "yes", *enable == "yes"),
        ["control", "--enable", enable @ ("yes" | "no")] => control(*enable == "yes"),
        ["control", ..] => {
            eprintln!("spike-3: control takes --enable yes|no\n{USAGE}");
            ExitCode::from(2)
        }
        ["sme", "--enable", enable @ ("yes" | "no")] => sme(*enable == "yes"),
        ["sme-insn", "--enable", enable @ ("yes" | "no")] => sme_insn(*enable == "yes"),
        ["sme-insn", ..] => {
            eprintln!("spike-3: sme-insn takes --enable yes|no\n{USAGE}");
            ExitCode::from(2)
        }
        ["sme-stream", "--enable", enable @ ("yes" | "no")] => sme_stream(*enable == "yes"),
        ["sme-stream", ..] => {
            eprintln!("spike-3: sme-stream takes --enable yes|no\n{USAGE}");
            ExitCode::from(2)
        }
        ["sme", ..] => {
            eprintln!("spike-3: sme takes --enable yes|no\n{USAGE}");
            ExitCode::from(2)
        }
        ["sve", ..] => {
            eprintln!("spike-3: sve takes --claim yes|no --enable yes|no\n{USAGE}");
            ExitCode::from(2)
        }
        ["probe", ..] => {
            eprintln!("spike-3: probe takes --row NAME\n{USAGE}");
            ExitCode::from(2)
        }
        _ => {
            eprintln!("spike-3: unknown command\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
unsafe extern "C" {
    fn getpagesize() -> i32;
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn probe(name: &str, masks: &[belljar_spike_3::vm::Mask]) -> ExitCode {
    use belljar_spike_3::{SIZE, vm};
    let (run, sets) = match vm::run_with(belljar_spike_3::PROGRAM, masks) {
        Ok(ok) => ok,
        Err(e) => {
            eprintln!("spike-3: {e}");
            return ExitCode::from(1);
        }
    };
    let text = match String::from_utf8(run.output.clone()) {
        Ok(text) => text,
        Err(_) => {
            eprintln!("spike-3: the guest wrote something that is not text");
            return ExitCode::from(1);
        }
    };
    let guest = |key: &str| -> Option<u64> {
        text.lines().find_map(|line| {
            let (k, v) = line.split_once(' ')?;
            (k == key).then(|| u64::from_str_radix(v.trim_start_matches("0x"), 16).ok())?
        })
    };
    let (Some(pfr0), Some(pfr1), Some(isar0), Some(mmfr0)) =
        (guest("pfr0"), guest("pfr1"), guest("isar0"), guest("mmfr0"))
    else {
        eprintln!("spike-3: the guest did not print its ID registers: {text:?}");
        return ExitCode::from(1);
    };
    // Each mask's wanted value must be what the guest reads back, and every set must succeed.
    let mut allowed = true;
    let mut set_text = Vec::new();
    for s in &sets {
        let seen = match s.reg {
            PFR0 => pfr0,
            PFR1 => pfr1,
            ISAR0 => isar0,
            _ => 0,
        };
        let ok = s.status == 0 && seen == s.wanted;
        allowed &= ok;
        set_text.push(format!(
            "{}:status {:#x}, host {:#x}, wanted {:#x}, guest {:#x}",
            match s.reg {
                PFR0 => "pfr0",
                PFR1 => "pfr1",
                _ => "isar0",
            },
            s.status,
            s.before,
            s.wanted,
            seen
        ));
    }
    // 4 KiB pages: TGran4 in ID_AA64MMFR0_EL1 bits 31:28 is 0 when the guest may use 4 KiB granules.
    let granule_4k = (mmfr0 >> 28) & 0xf == 0;
    let row = name;
    // The host's page size: the granule of the host's own mappings, which the guest memory is made of.
    // SAFETY: getpagesize has no arguments and cannot fail.
    let host_page_size = unsafe { getpagesize() };
    println!(
        "{{\"row\": \"{row}\", \"allowed\": {allowed}, \"granule_4k\": {granule_4k}, \
         \"host_page_size\": {host_page_size}, \"tgran4\": \"{:#x}\", \"tgran16\": \"{:#x}\", \"tgran64\": \"{:#x}\", \
         \"guest_pfr0\": \"{pfr0:#x}\", \"guest_pfr1\": \"{pfr1:#x}\", \"guest_isar0\": \"{isar0:#x}\", \"guest_mmfr0\": \"{mmfr0:#x}\", \
         \"sets\": \"{}\", \"guest_mem_bytes\": {SIZE}, \"exits\": {}}}",
        (mmfr0 >> 28) & 0xf,
        (mmfr0 >> 20) & 0xf,
        (mmfr0 >> 24) & 0xf,
        set_text.join("; "),
        run.exits
    );
    ExitCode::SUCCESS
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn probe(_name: &str, _masks: &[belljar_spike_3::vm::Mask]) -> ExitCode {
    eprintln!("spike-3: probe needs Hypervisor.framework, on macOS on Apple silicon");
    ExitCode::from(1)
}

/// The granule a flag names.
fn granule_arg(v: &str) -> Option<belljar_spike_3::Granule> {
    use belljar_spike_3::Granule;
    match v {
        "4k" => Some(Granule::K4),
        "16k" => Some(Granule::K16),
        _ => None,
    }
}

/// The stage-2 granule a flag names.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn ipa_arg(v: &str) -> Option<belljar_spike_3::vm::Ipa> {
    use belljar_spike_3::vm::Ipa;
    match v {
        "default" => Some(Ipa::Default),
        "4k" => Some(Ipa::K4),
        "16k" => Some(Ipa::K16),
        _ => None,
    }
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn ipa_arg(v: &str) -> Option<()> {
    matches!(v, "default" | "4k" | "16k").then_some(())
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
type IpaArg = belljar_spike_3::vm::Ipa;
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
type IpaArg = ();

/// The flags of `start`, each at most once: the guest's granule, the stage-2 granule and `--json`.
fn start_args(rest: &[&str]) -> Option<(belljar_spike_3::Granule, IpaArg, bool)> {
    let mut granule = None;
    let mut ipa = None;
    let mut json = false;
    let mut it = rest.iter();
    while let Some(flag) = it.next() {
        match *flag {
            "--guest" if granule.is_none() => granule = Some(granule_arg(it.next()?)?),
            "--ipa" if ipa.is_none() => ipa = Some(ipa_arg(it.next()?)?),
            "--json" if !json => json = true,
            _ => return None,
        }
    }
    Some((
        granule.unwrap_or(belljar_spike_3::Granule::K4),
        ipa.or_else(|| ipa_arg("default"))?,
        json,
    ))
}

fn granule_name(g: belljar_spike_3::Granule) -> &'static str {
    match g {
        belljar_spike_3::Granule::K4 => "4k",
        belljar_spike_3::Granule::K16 => "16k",
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn ipa_name(i: belljar_spike_3::vm::Ipa) -> &'static str {
    use belljar_spike_3::vm::Ipa;
    match i {
        Ipa::Default => "default",
        Ipa::K4 => "4k",
        Ipa::K16 => "16k",
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
unsafe extern "C" {
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
    fn getpid() -> i32;
}

/// The process's own peak physical footprint over its life, in bytes: `ri_lifetime_max_phys_footprint`
/// of `rusage_info_v4`, which the kernel keeps exactly, not by sampling.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn lifetime_peak_footprint() -> Option<u64> {
    // rusage_info_v4: a 16-byte uuid, then 36 u64 fields; ri_lifetime_max_phys_footprint is the 29th.
    let mut buf = [0u64; 2 + 36];
    // SAFETY: the buffer is at least the size of rusage_info_v4 (flavor 4).
    let rc = unsafe { proc_pid_rusage(getpid(), 4, buf.as_mut_ptr()) };
    (rc == 0).then_some(buf[2 + 28])
}

/// A hypervisor status as text: `"0x0"` for success, `"0xfae94003"` for HV_BAD_ARGUMENT, `"none"` for
/// a call not made.
fn status_text(v: Option<i32>) -> String {
    v.map_or_else(|| "none".into(), |v| format!("{:#x}", v as u32))
}

fn opt<T: std::fmt::Display>(v: Option<T>) -> String {
    v.map_or_else(|| "null".into(), |v| v.to_string())
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn start(granule: belljar_spike_3::Granule, ipa: belljar_spike_3::vm::Ipa, json: bool) -> ExitCode {
    use belljar_spike_3::{EXIT_PROGRAM, vm};
    let opts = vm::Options {
        granule,
        ipa,
        ..vm::Options::default()
    };
    let (result, setup) = vm::run_opts(EXIT_PROGRAM, &[], opts);
    match result {
        Ok((run, _)) if run.status == 0 => {
            if json {
                let Some(peak) = lifetime_peak_footprint() else {
                    eprintln!("spike-3: proc_pid_rusage refused");
                    return ExitCode::from(1);
                };
                println!(
                    "{{\"guest\": \"{}\", \"ipa\": \"{}\", \"set_ipa\": {}, \"setup_us\": {:.1}, \"run_us\": {:.1}, \
                     \"self_peak_footprint\": {:.3}}}",
                    granule_name(granule),
                    ipa_name(ipa),
                    opt(setup.set_ipa),
                    run.setup_us,
                    run.run_us,
                    peak as f64 / (1024.0 * 1024.0)
                );
            }
            ExitCode::SUCCESS
        }
        Ok((run, _)) => {
            eprintln!("spike-3: the guest ended with status {}", run.status);
            ExitCode::from(1)
        }
        Err(e) => {
            eprintln!("spike-3: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn start(_granule: belljar_spike_3::Granule, _ipa: (), _json: bool) -> ExitCode {
    eprintln!("spike-3: start needs Hypervisor.framework, on macOS on Apple silicon");
    ExitCode::from(1)
}

/// The page check (ADR 0006, open question 1): one 4 KiB page at a 4 KiB boundary, with the guest's
/// tables in `granule` and the VM's stage 2 in `ipa`. Prints one JSON object: what each setup call
/// returned, how the guest ended, and what the host read back from the page.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn pages(granule: belljar_spike_3::Granule, ipa: belljar_spike_3::vm::Ipa) -> ExitCode {
    use belljar_spike_3::{Error, MAGIC, PAGE_PROGRAM, vm};
    let opts = vm::Options {
        granule,
        ipa,
        extra: true,
        ..vm::Options::default()
    };
    let head = format!(
        "\"guest\": \"{}\", \"ipa\": \"{}\"",
        granule_name(granule),
        ipa_name(ipa)
    );
    let (result, setup) = vm::run_opts(PAGE_PROGRAM, &[], opts);
    let (outcome, status, by, class) = match result {
        Ok((run, _)) => ("exited", run.status.to_string(), "none", "none".to_string()),
        Err(Error::GuestFault { kind, esr, .. }) if kind <= 2 => (
            "fault",
            "null".into(),
            "sentry",
            format!("{:#x}", esr >> 26),
        ),
        // Any exit other than the sentry's hvc: the hypervisor's syndrome, such as a stage-2 abort.
        Err(Error::GuestFault { kind, .. }) => (
            "fault",
            "null".into(),
            "hypervisor",
            format!("{:#x}", kind >> 26),
        ),
        Err(e) => {
            eprintln!("spike-3: {e}");
            return ExitCode::from(1);
        }
    };
    let works = outcome == "exited" && status == "0" && setup.extra_back == Some(MAGIC + 1);
    println!(
        "{{{head}, \"default_ipa\": {}, \"set_ipa\": {}, \"config_ipa\": {}, \"extra_map\": \"{}\", \
         \"outcome\": \"{outcome}\", \"status\": {status}, \"fault_by\": \"{by}\", \"fault_class\": \"{class}\", \
         \"page_works\": {works}}}",
        setup.default_ipa,
        opt(setup.set_ipa),
        opt(setup.config_ipa),
        status_text(setup.extra_map),
    );
    ExitCode::SUCCESS
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn pages(_granule: belljar_spike_3::Granule, _ipa: ()) -> ExitCode {
    eprintln!("spike-3: pages needs Hypervisor.framework, on macOS on Apple silicon");
    ExitCode::from(1)
}

/// The touch probe (ADR 0006, open question 1): a first write every `stride` bytes over 64 MiB of new
/// guest memory, with the VM's stage 2 in `ipa`. Prints the time of the run per write, and the
/// process's own peak footprint.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn touch(ipa: belljar_spike_3::vm::Ipa, stride: u64) -> ExitCode {
    use belljar_spike_3::{BIG_SIZE, TOUCH_PROGRAM, vm};
    let opts = vm::Options {
        ipa,
        big: Some(stride),
        ..vm::Options::default()
    };
    let (result, setup) = vm::run_opts(TOUCH_PROGRAM, &[], opts);
    match result {
        Ok((run, _)) if run.status == 0 => {
            let Some(peak) = lifetime_peak_footprint() else {
                eprintln!("spike-3: proc_pid_rusage refused");
                return ExitCode::from(1);
            };
            let writes = BIG_SIZE as u64 / stride;
            println!(
                "{{\"ipa\": \"{}\", \"set_ipa\": \"{}\", \"stride\": {stride}, \"writes\": {writes}, \"run_us\": {:.1}, \
                 \"ns_per_write\": {:.1}, \"ns_per_16k\": {:.1}, \"self_peak_footprint\": {:.3}}}",
                ipa_name(ipa),
                status_text(setup.set_ipa),
                run.run_us,
                run.run_us * 1000.0 / writes as f64,
                run.run_us * 1000.0 / (BIG_SIZE as f64 / 16384.0),
                peak as f64 / (1024.0 * 1024.0)
            );
            ExitCode::SUCCESS
        }
        Ok((run, _)) => {
            eprintln!("spike-3: the guest ended with status {}", run.status);
            ExitCode::from(1)
        }
        Err(e) => {
            eprintln!("spike-3: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn touch(_ipa: (), _stride: u64) -> ExitCode {
    eprintln!("spike-3: touch needs Hypervisor.framework, on macOS on Apple silicon");
    ExitCode::from(1)
}

/// The streaming-state check (ADR 0006, the SVE question): streaming mode and Z0 across 1000 calls the
/// host answers, with SVE and SME access enabled or not.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn keep(enable: bool) -> ExitCode {
    report(
        belljar_spike_3::KEEP_PROGRAM,
        &[],
        enable,
        "\"insn\": \"smstart; dup z0; 1000 getppid; str z0; smstop\", ",
    )
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn keep(_enable: bool) -> ExitCode {
    eprintln!("spike-3: keep needs Hypervisor.framework, on macOS on Apple silicon");
    ExitCode::from(1)
}

/// Runs one SVE instruction in the guest, with the SVE claim set or not, and prints what happened:
/// the guest exited (with its status), or the sentry reported a fault (with the exception class).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn sve(claim: bool, enable: bool) -> ExitCode {
    let masks = if claim {
        row("sve-claim").unwrap_or_default()
    } else {
        vec![]
    };
    report(
        belljar_spike_3::SVE_PROGRAM,
        &masks,
        enable,
        &format!("\"claim\": {claim}, "),
    )
}

/// The control: the same run with an undefined instruction in place of the SVE one.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn control(enable: bool) -> ExitCode {
    report(belljar_spike_3::UNDEF_PROGRAM, &[], enable, "")
}

/// Runs `program` with FP, SVE (ZEN) and SME (SMEN) access enabled when asked, and prints the outcome
/// as one JSON object. The enable is CPACR_EL1 bits 17:16 (ZEN) and 25:24 (SMEN): with SMEN clear, the
/// trap is reported as SME (EC 0x1d), not SVE (EC 0x19), so both are set together.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn report(
    program: &[u8],
    masks: &[belljar_spike_3::vm::Mask],
    enable: bool,
    label: &str,
) -> ExitCode {
    use belljar_spike_3::{Error, vm};
    let cpacr = (3 << 20) | if enable { (3 << 16) | (3 << 24) } else { 0 };
    let outcome = match vm::run_with_cpacr(program, masks, cpacr) {
        Ok((run, _)) => format!(
            "\"outcome\": \"exited\", \"status\": {}, \"esr_class\": \"none\"",
            run.status
        ),
        Err(Error::GuestFault { esr, elr, far, .. }) => format!(
            "\"outcome\": \"fault\", \"status\": null, \"esr_class\": \"{:#x}\", \"elr\": \"{elr:#x}\", \"far\": \"{far:#x}\"",
            esr >> 26
        ),
        Err(e) => {
            eprintln!("spike-3: {e}");
            return ExitCode::from(1);
        }
    };
    println!("{{{label}\"enable\": {enable}, {outcome}}}");
    ExitCode::SUCCESS
}

/// The SME check (ADR 0006): the host's ID_AA64PFR1_EL1 SME field (bits 27:24), and CPACR_EL1 as set and
/// read back, with SVE and SME access enabled or not. No program runs.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn sme(enable: bool) -> ExitCode {
    use belljar_spike_3::vm;
    let cpacr = (3 << 20) | if enable { (3 << 16) | (3 << 24) } else { 0 };
    match vm::read_back(cpacr) {
        Ok(r) => {
            println!(
                "{{\"enable\": {enable}, \"pfr1\": \"{:#x}\", \"sme_field\": \"{:#x}\", \"cpacr_set\": \"{:#x}\", \"cpacr_read\": \"{:#x}\", \"cpacr_stuck\": {}, \"max_svl\": \"{}\"}}",
                r.pfr1,
                (r.pfr1 >> 24) & 0xf,
                r.cpacr_set,
                r.cpacr_read,
                r.cpacr_set == r.cpacr_read,
                r.max_svl
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("spike-3: {e}");
            ExitCode::from(1)
        }
    }
}

/// One plain SME instruction (RDSVL), with SVE and SME access enabled or not, as the EL2 question of
/// ADR 0006 asks: a trap that CPACR_EL1 does not clear shows the same class whatever the enable.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn sme_insn(enable: bool) -> ExitCode {
    report(
        belljar_spike_3::SME_INSN_PROGRAM,
        &[],
        enable,
        "\"insn\": \"rdsvl\", ",
    )
}

/// RDVL run inside streaming SVE mode (SMSTART first), with SME access enabled or not.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn sme_stream(enable: bool) -> ExitCode {
    report(
        belljar_spike_3::STREAM_PROGRAM,
        &[],
        enable,
        "\"insn\": \"smstart; rdvl; smstop\", ",
    )
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn sme_stream(_enable: bool) -> ExitCode {
    eprintln!("spike-3: sme-stream needs Hypervisor.framework, on macOS on Apple silicon");
    ExitCode::from(1)
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn sme_insn(_enable: bool) -> ExitCode {
    eprintln!("spike-3: sme-insn needs Hypervisor.framework, on macOS on Apple silicon");
    ExitCode::from(1)
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn sme(_enable: bool) -> ExitCode {
    eprintln!("spike-3: sme needs Hypervisor.framework, on macOS on Apple silicon");
    ExitCode::from(1)
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn control(_enable: bool) -> ExitCode {
    eprintln!("spike-3: control needs Hypervisor.framework, on macOS on Apple silicon");
    ExitCode::from(1)
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn sve(_claim: bool, _enable: bool) -> ExitCode {
    eprintln!("spike-3: sve needs Hypervisor.framework, on macOS on Apple silicon");
    ExitCode::from(1)
}
