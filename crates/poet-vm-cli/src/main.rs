//! The `poet-vm` command. It parses its arguments, calls the library, and prints the answer.
//!
//! Standard output carries results only: the program's output, or with `--json` one object.
//! Errors go to standard error as one line, `poet-vm: <message>`; with `--json` as an object.

mod args;
mod output;
mod run;

use std::fs;
use std::process::ExitCode;

use poet_vm::Error;
use poet_vm_hvf::HvfPlatform;

use crate::args::{Request, Usage, parse};
use crate::output::{emit, emit_usage, emit_vm_error, schema};

const USAGE: &str = "\
poet-vm runs an aarch64 Linux program in a world: its files are a poet-vm image, read-only
unless the run writes a layer.

Usage:
  poet-vm preflight [--json] [-- PROGRAM]
  poet-vm run --image PATH [--base PATH] [--shared PATH]... [--layer PATH | --compact-layer PATH | --resume-layer PATH] [--deterministic SEED] [--input TEXT | --input-file PATH] [--json | --json-details] -- PROGRAM [ARGS...]
  poet-vm run --clone PATH [--checked TOKEN] --image PATH [--base PATH] [--shared PATH]... [--layer PATH | --compact-layer PATH] [--input TEXT | --input-file PATH] [--json | --json-details]
  poet-vm snapshot --image PATH --out PATH [--base PATH] [--shared PATH]... [--layer PATH | --compact-layer PATH] [--deterministic SEED] [--input TEXT | --input-file PATH] [--json] -- PROGRAM [ARGS...]
  poet-vm schema
  poet-vm --help | --version

  preflight  checks for macOS on Apple silicon and hypervisor access, optionally
             checking an aarch64 Linux ELF without running it or opening an image.
  run     runs PROGRAM with the image as its root, or resumes a saved snapshot with --clone PATH.
          Output is the program's combined output; with --json, one object (see `poet-vm schema`).
          The program's status is in the output, and poet-vm exits 0 even for a nonzero guest
          status when delivery succeeds.
          --json-details wraps the run with guest_success and output_lossy.
          For exact guest bytes use raw mode, without either JSON option.
          A delivery failure after completion reports the guest status on stderr.
          --base PATH: the base poet-vm image this image keeps its unchanged files' data in, when
          refreshed from an earlier image; an image that needs a base is refused without it.
          --shared PATH: a whole poet-vm image the image keeps files' data in, such as a root or a
          toolchain it places at a path; repeated, in the order the image names them (at most 16).
          --layer PATH: the program's writes go to a new poet-vm layer file at PATH, over the
          image, written when the program ends; a failed run leaves no file. Without it every write
          is refused (EROFS).
          --compact-layer PATH creates a smaller build layer with 8192 entries and extents,
              1 MiB of paths, 256 MiB of data, a 4 MiB spill threshold and no warm reserve.
          --resume-layer PATH: the run goes on from the layer file an earlier run wrote at PATH
          over the same image, and adds its writes to it; a failed run leaves it as it was.
          --clone PATH: resumes a world saved by `poet-vm snapshot` at PATH without specifying a
          PROGRAM; pass --input or --input-file to feed its waiting stdin read.
          --checked TOKEN: the `checked` file identity printed by `poet-vm snapshot --json`; skips
          re-hashing the snapshot file while its metadata is unchanged (requires --clone).
          --deterministic SEED: runs with a deterministic single-turn scheduler, virtual clock,
          fixed machine values and seeded PRNG from 64-bit integer SEED.
          --input TEXT: passes UTF-8 TEXT as the program's standard input, followed by EOF.
          --input-file PATH: passes exact bytes from PATH (or `-` for standard input) as stdin.
  snapshot runs PROGRAM until it blocks reading standard input with none left and writes a
          reusable snapshot file to --out PATH; with --json, prints its digest, checked token,
          memory size and output before the pause.
  schema  prints the JSON Schema of the --json outputs and of the errors.

Exit codes: 0 done; 1 output delivery failed or the run failed (the program faulted or made a call poet-vm does not answer,
or the platform failed); 2 the request was wrong or refused (a damaged or missing image, a
program that is missing or is not an aarch64 Linux executable, an image given no base or another, or not its shared images, an interpreter the image lacks, a
layer file that already exists, or one to resume that is not a layer over the image, or a refused, missing, damaged or unpaused snapshot); 130 interrupted by Ctrl-C, which leaves no layer file (a second
Ctrl-C ends poet-vm at once); 141 the output was closed. `poet-vm schema` lists every error code.
";

/// The start-here text after the root help: what poet-vm is for and the commands that begin its
/// task, as written to run. A test checks that each parses.
const START_HERE: &str = "\
Start here: poet-vm runs an untrusted Linux program with no guest kernel; its files are a poet-vm
image of the project, and nothing outside the image is reachable.

  poet-vm run --image project.img -- ./program arg       run it; its output and status come back
  poet-vm run --json --image project.img -- ./program    the same, as one JSON object
  poet-vm run --image project.img --layer run.layer -- ./program   its writes kept in a layer
  poet-vm snapshot --image project.img --out warm.snap -- ./program   pause at stdin into a snapshot
  poet-vm run --clone warm.snap --image project.img --input hello   resume a clone with its own stdin
  poet-vm schema                                         the --json outputs and the error codes
";

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let json_requested = args
        .iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--json" || a == "--json-details");
    match parse(&args) {
        Ok(Request::Help) => emit(&format!("{USAGE}\n{START_HERE}")),
        Ok(Request::Version) => emit(&format!("poet-vm {VERSION}")),
        Ok(Request::Schema) => emit(schema().trim_end()),
        Ok(Request::Preflight { program, json }) => {
            preflight(program.as_deref(), json, HvfPlatform::new().map(drop))
        }
        Ok(Request::Run(opts)) => run::run(opts),
        Ok(Request::Snapshot(opts)) => run::snapshot(opts),
        Err(Usage(message)) => emit_usage(&message, json_requested),
    }
}

fn preflight(program: Option<&str>, json: bool, host: Result<(), Error>) -> ExitCode {
    let result = host.and_then(|()| {
        if let Some(path) = program {
            let bytes =
                fs::read(path).map_err(|_| Error::ProgramUnreadable { path: path.into() })?;
            poet_vm_hvf::elf::check(&bytes)?;
        }
        Ok(())
    });
    if let Err(error) = result {
        let advice = match error {
            Error::NoPlatform => "Use macOS on Apple silicon.",
            Error::Hypervisor { .. } => "Check the hypervisor entitlement and host availability.",
            Error::ProgramUnreadable { .. } => "Check the program path and read permissions.",
            _ => "Supply an aarch64 Linux ELF executable.",
        };
        let message = format!("{error}. {advice}");
        return emit_vm_error(error, Some(&message), json);
    }
    let checked = program.is_some();
    if json {
        emit(&format!(
            "{{\"host\":\"available\",\"guest_format\":\"aarch64 Linux ELF\",\"program_checked\":{checked}}}"
        ))
    } else {
        emit(&format!(
            "Hypervisor available. Guest format: aarch64 Linux ELF. Program checked: {checked}."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_reports_host_failures_before_reading_any_guest() {
        for error in [
            Error::NoPlatform,
            Error::Hypervisor {
                call: "hv_vm_create",
                code: 1,
            },
        ] {
            assert_eq!(
                preflight(Some("absent"), true, Err(error)),
                ExitCode::from(1)
            );
        }
        assert_eq!(preflight(Some("absent"), false, Ok(())), ExitCode::from(2));
    }

    #[test]
    fn every_command_of_the_start_here_text_parses() {
        let commands: Vec<Vec<String>> = START_HERE
            .lines()
            .filter_map(|l| l.trim_start().strip_prefix("poet-vm "))
            .map(|l| {
                // The command is what comes before the comment's wide gap.
                let command = l.split("   ").next().unwrap_or(l);
                command.split_whitespace().map(String::from).collect()
            })
            .collect();
        assert_eq!(commands.len(), 6, "the start-here text names six commands");
        for args in commands {
            match parse(&args) {
                Ok(Request::Run { .. }) | Ok(Request::Snapshot(_)) | Ok(Request::Schema) => {}
                Ok(_) => panic!("`poet-vm {}` is not a command", args.join(" ")),
                Err(Usage(m)) => panic!("`poet-vm {}` does not parse: {m}", args.join(" ")),
            }
        }
    }
}
