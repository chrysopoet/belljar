//! The `poet-vm` command. It parses its arguments, calls the library, and prints the answer.
//!
//! Standard output carries results only: the program's output, or with `--json` one object.
//! Errors go to standard error as one line, `poet-vm: <message>`; with `--json` as an object.

use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;
use std::str::FromStr;

use poet_vm::{Cancel, Checked, Error, Outcome, Platform, Snapshot, World};
use poet_vm_hvf::{COUNT_NAMES, HvfPlatform};

const USAGE: &str = "\
poet-vm runs an aarch64 Linux program in a world: its files are a carboy image, read-only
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
          --base PATH: the carboy image the image keeps its unchanged files' data in, when carboy
          refreshed it from an earlier one; an image that needs a base is refused without it.
          --shared PATH: a whole carboy image the image keeps files' data in, such as a root or a
          toolchain it places at a path; repeated, in the order the image names them (at most 16).
          --layer PATH: the program's writes go to a new carboy layer file at PATH, over the image,
          written when the program ends; a failed run leaves no file. Without it every write is
          refused (EROFS).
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
Start here: poet-vm runs an untrusted Linux program with no guest kernel; its files are a carboy
image of the project, and nothing outside the image is reachable.

  poet-vm run --image project.img -- ./program arg       run it; its output and status come back
  poet-vm run --json --image project.img -- ./program    the same, as one JSON object
  poet-vm run --image project.img --layer run.layer -- ./program   its writes kept in a layer
  poet-vm snapshot --image project.img --out warm.snap -- ./program   pause at stdin into a snapshot
  poet-vm run --clone warm.snap --image project.img --input hello   resume a clone with its own stdin
  poet-vm schema                                         the --json outputs and the error codes
";

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The JSON Schema of the `run` output and of the errors, as `poet-vm schema` prints it.
const SCHEMA: &str = r#"{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "poet-vm",
  "outputs": {
    "preflight": {
      "type": "object",
      "additionalProperties": false,
      "required": ["host", "guest_format", "program_checked"],
      "properties": {
        "host": {"const": "available"},
        "guest_format": {"const": "aarch64 Linux ELF"},
        "program_checked": {"type": "boolean"}
      }
    },
    "run_details": {
      "type": "object",
      "additionalProperties": false,
      "required": ["guest_success", "output_lossy", "run"],
      "properties": {
        "guest_success": {"type": "boolean", "description": "True when the guest status is zero"},
        "output_lossy": {"type": "boolean", "description": "True when invalid guest bytes were replaced for display"},
        "run": __RUN__
      }
    },
    "run": __RUN__,
    "snapshot": {
      "type": "object",
      "additionalProperties": false,
      "required": ["path", "digest", "checked", "memory_bytes", "output", "output_len"],
      "properties": {
        "path": {"type": "string", "description": "The snapshot file written"},
        "digest": {"type": "string", "pattern": "^[0-9a-f]{64}$", "description": "SHA-256 hex digest of the snapshot file"},
        "checked": {"type": "string", "description": "File identity token accepted by `run --clone --checked`"},
        "memory_bytes": {"type": "integer", "minimum": 0, "description": "Guest memory bytes stored in the snapshot"},
        "output": {"type": "string", "description": "Output the program wrote before waiting for stdin, as UTF-8 with invalid bytes replaced"},
        "output_len": {"type": "integer", "minimum": 0, "description": "Length of that output in bytes"}
      }
    }
  },
  "errors": {
    "type": "object",
    "additionalProperties": false,
    "required": ["code", "message"],
    "properties": {
      "code": {"enum": [__CODES__]},
      "message": {"type": "string"}
    }
  }
}
"#;

const RUN_SCHEMA: &str = r#"{
      "type": "object",
      "additionalProperties": false,
      "required": ["status", "output", "output_len", "exits", "reads", "elapsed_ticks", "frequency_hz", "spills", "spilled_bytes", "peak_memory_bytes"],
      "properties": {
        "status": {"type": "integer", "description": "The status the program ended with"},
        "output": {"type": "string", "description": "The program's standard output, as UTF-8 with invalid bytes replaced"},
        "output_len": {"type": "integer", "minimum": 0, "description": "The output's length in bytes"},
        "exits": {"type": "integer", "minimum": 0, "description": "Calls the sentry forwarded to the host"},
        "reads": {
          "type": "object",
          "additionalProperties": false,
          "required": ["entries", "misses", "incomplete"],
          "properties": {
            "entries": {"type": "integer", "minimum": 0},
            "misses": {"type": "integer", "minimum": 0},
            "incomplete": {"type": "boolean"}
          }
        },
        "elapsed_ticks": {"type": "integer", "minimum": 0, "description": "Ticks of the generic counter from the program's first instruction to its exit"},
        "frequency_hz": {"type": "integer", "minimum": 1, "description": "The counter's frequency"},
        "spills": {"type": "integer", "minimum": 0, "description": "Spills of the layer to its file during the run; 0 without --layer"},
        "spilled_bytes": {"type": "integer", "minimum": 0, "description": "The bytes those spills wrote"},
        "peak_memory_bytes": {"type": "integer", "minimum": 0, "description": "The most memory the world held at once: its pool's 2 MiB blocks in use or kept warm"},
        "counts": {
          "type": "object",
          "additionalProperties": false,
          "description": "The sentry's counts, in a counts build only (`counts` feature, ADR zyq4); absent otherwise",
          "required": [__COUNT_NAMES__],
          "properties": {__COUNT_PROPERTIES__}
        }
      }
    }"#;

/// One row for each error the command reports: its stable code and its exit code (2 when the
/// request was wrong or refused, 1 when the run failed for a reason outside it, 130 when Ctrl-C
/// cancelled it). The match is exhaustive, so an error without a row does not compile; `CODES`
/// and the schema's list come from the same rows ([general 0005](../../../../docs/principles/general/0005-coding-style.md)).
fn row(e: &Error) -> (&'static str, u8) {
    match e {
        Error::ImageDamaged { .. } => ("image_damaged", 2),
        Error::ImageUnreadable { .. } => ("image_unreadable", 2),
        Error::ImageTooLarge { .. } => ("image_too_large", 2),
        Error::ImageBaseMismatch { .. } => ("image_base_mismatch", 2),
        Error::ImageSharedMismatch { .. } => ("image_shared_mismatch", 2),
        Error::LayerUnwritable { .. } => ("layer_unwritable", 1),
        Error::LayerExists { .. } => ("layer_exists", 2),
        Error::LayerRefused { .. } => ("layer_refused", 2),
        Error::ProgramUnreadable { .. } => ("program_unreadable", 2),
        Error::NotAarch64Program { .. } => ("not_aarch64_program", 2),
        Error::InterpreterNotFound { .. } => ("interpreter_not_found", 2),
        Error::ProgramNotFound { .. } => ("program_not_found", 2),
        Error::SegmentOutside => ("segment_outside", 2),
        Error::FolderNotFound { .. } => ("folder_not_found", 2),
        Error::ReadOnlyPathRefused { .. } => ("read_only_path_refused", 2),
        Error::OutOfMemory { .. } => ("out_of_memory", 1),
        Error::StreamUnusable { .. } => ("stream_unusable", 2),
        Error::UnknownCall { .. } => ("unknown_call", 1),
        Error::GuestFault { .. } => ("guest_fault", 1),
        Error::Hypervisor { .. } => ("hypervisor", 1),
        Error::Cancelled => ("cancelled", 130),
        Error::NoPlatform => ("no_platform", 1),
        Error::Host { .. } => ("host", 1),
        Error::NotPaused { .. } => ("not_paused", 2),
        Error::SnapshotRefused { .. } => ("snapshot_refused", 2),
        Error::SnapshotUnwritable { .. } => ("snapshot_unwritable", 1),
        Error::SnapshotUnreadable { .. } => ("snapshot_unreadable", 2),
        Error::SnapshotDamaged { .. } => ("snapshot_damaged", 2),
        Error::SnapshotMismatch { .. } => ("snapshot_mismatch", 2),
        Error::SnapshotOutdated { .. } => ("snapshot_outdated", 2),
    }
}

/// Every code an error can carry, the usage error's first: the list `schema` prints.
const CODES: [&str; 31] = [
    "usage",
    "image_damaged",
    "image_unreadable",
    "image_too_large",
    "image_base_mismatch",
    "image_shared_mismatch",
    "layer_unwritable",
    "layer_exists",
    "layer_refused",
    "program_unreadable",
    "not_aarch64_program",
    "interpreter_not_found",
    "program_not_found",
    "segment_outside",
    "folder_not_found",
    "read_only_path_refused",
    "out_of_memory",
    "stream_unusable",
    "unknown_call",
    "guest_fault",
    "hypervisor",
    "cancelled",
    "no_platform",
    "host",
    "not_paused",
    "snapshot_refused",
    "snapshot_unwritable",
    "snapshot_unreadable",
    "snapshot_damaged",
    "snapshot_mismatch",
    "snapshot_outdated",
];

/// The JSON Schema document `poet-vm schema` prints.
fn schema() -> String {
    let codes: Vec<String> = CODES.iter().map(|c| format!("\"{c}\"")).collect();
    let names: Vec<String> = COUNT_NAMES
        .iter()
        .map(|c| format!("\"{}\"", c.name))
        .collect();
    let props: Vec<String> = COUNT_NAMES
        .iter()
        .map(|c| {
            format!(
                "\"{}\": {{\"type\": \"integer\", \"minimum\": 0, \"description\": \"{}\"}}",
                c.name, c.unit
            )
        })
        .collect();
    SCHEMA
        .replace("__RUN__", RUN_SCHEMA)
        .replace("__CODES__", &codes.join(", "))
        .replace("__COUNT_NAMES__", &names.join(", "))
        .replace("__COUNT_PROPERTIES__", &props.join(", "))
}

/// The stable code of an error: what a script matches, never the message.
fn code(e: &Error) -> &'static str {
    row(e).0
}

/// The exit code of an error.
fn exit_of(e: &Error) -> u8 {
    row(e).1
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Raw,
    Json,
    Details,
}

fn emit(text: &str) -> ExitCode {
    deliver(
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
        text.as_bytes(),
        true,
        false,
        None,
    )
}

fn deliver(
    out: &mut impl Write,
    err: &mut impl Write,
    bytes: &[u8],
    newline: bool,
    json: bool,
    status: Option<i32>,
) -> ExitCode {
    let result = out
        .write_all(bytes)
        .and_then(|()| {
            if newline {
                out.write_all(b"\n")
            } else {
                Ok(())
            }
        })
        .and_then(|()| out.flush());
    if let Err(error) = result {
        let detail = match status {
            Some(code) => format!(
                "guest completed with status {code}. Output delivery failed. Check saved results before retrying. {error}"
            ),
            None => format!("output delivery failed. {error}"),
        };
        if json {
            let _ = writeln!(
                err,
                "{{\"code\":\"host\",\"message\":{}}}",
                json_string(&detail)
            );
        } else {
            let _ = writeln!(err, "poet-vm: {detail}");
        }
        return ExitCode::from(if error.kind() == io::ErrorKind::BrokenPipe {
            141
        } else {
            1
        });
    }
    ExitCode::SUCCESS
}

fn report(
    out: &mut impl Write,
    err: &mut impl Write,
    outcome: &Outcome,
    format: Format,
) -> ExitCode {
    let text;
    let bytes = match format {
        Format::Raw => outcome.output.as_slice(),
        Format::Json | Format::Details => {
            text = if format == Format::Details {
                format!(
                    "{{\"guest_success\":{},\"output_lossy\":{},\"run\":{}}}",
                    outcome.status == 0,
                    std::str::from_utf8(&outcome.output).is_err(),
                    run_json(outcome),
                )
            } else {
                run_json(outcome)
            };
            text.as_bytes()
        }
    };
    let json = format != Format::Raw;
    let exit = deliver(out, err, bytes, json, json, Some(outcome.status));
    if !json && exit == ExitCode::SUCCESS {
        let _ = writeln!(
            err,
            "poet-vm: the program exited with status {}",
            outcome.status
        );
    }
    exit
}

/// A JSON string literal with the escapes JSON needs.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn run_json(outcome: &Outcome) -> String {
    let mut out = format!(
        "{{\"status\":{},\"output\":{},\"output_len\":{},\"exits\":{},\"reads\":{{\"entries\":{},\"misses\":{},\"incomplete\":{}}},\"elapsed_ticks\":{},\"frequency_hz\":{},\"spills\":{},\"spilled_bytes\":{},\"peak_memory_bytes\":{}",
        outcome.status,
        json_string(&String::from_utf8_lossy(&outcome.output)),
        outcome.output.len(),
        outcome.exits,
        outcome.reads.entries,
        outcome.reads.misses,
        outcome.reads.incomplete,
        outcome.elapsed_ticks,
        outcome.frequency_hz,
        outcome.spills,
        outcome.spilled_bytes,
        outcome.peak_memory,
    );
    if let Some(counts) = &outcome.counts {
        let values: Vec<String> = counts
            .counters
            .iter()
            .map(|c| format!("\"{}\":{}", c.name, c.value))
            .collect();
        out.push_str(&format!(",\"counts\":{{{}}}", values.join(",")));
    }
    out.push('}');
    out
}

fn hex_digest(bytes: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn snapshot_json(snap: &Snapshot) -> String {
    format!(
        "{{\"path\":{},\"digest\":{},\"checked\":{},\"memory_bytes\":{},\"output\":{},\"output_len\":{}}}",
        json_string(&snap.path.to_string_lossy()),
        json_string(&hex_digest(&snap.digest)),
        json_string(&snap.checked.to_string()),
        snap.memory,
        json_string(&String::from_utf8_lossy(&snap.output)),
        snap.output.len(),
    )
}

fn report_snapshot(
    out: &mut impl Write,
    err: &mut impl Write,
    snap: &Snapshot,
    json: bool,
) -> ExitCode {
    let text;
    let bytes = if json {
        text = snapshot_json(snap);
        text.as_bytes()
    } else {
        snap.output.as_slice()
    };
    let exit = deliver(out, err, bytes, json, json, None);
    if !json && exit == ExitCode::SUCCESS {
        let _ = writeln!(
            err,
            "poet-vm: snapshot written to {} ({} bytes)",
            snap.path.display(),
            snap.memory
        );
    }
    exit
}

#[derive(Clone, Copy)]
enum LayerMode {
    New,
    Compact,
    Resume,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum InputSource {
    Inline(String),
    File(String),
}

struct RunOptions {
    image: String,
    base: Option<String>,
    /// The shared images, in the image's order.
    shared: Vec<String>,
    layer: Option<String>,
    mode: LayerMode,
    clone: Option<String>,
    checked: Option<Checked>,
    deterministic: Option<u64>,
    input: Option<InputSource>,
    format: Format,
    program: Option<String>,
    args: Vec<String>,
}

struct SnapshotOptions {
    image: String,
    out: String,
    base: Option<String>,
    shared: Vec<String>,
    layer: Option<String>,
    mode: LayerMode,
    deterministic: Option<u64>,
    input: Option<InputSource>,
    json: bool,
    program: String,
    args: Vec<String>,
}

/// What the command was asked to do.
enum Request {
    Preflight { program: Option<String>, json: bool },
    Run(RunOptions),
    Snapshot(SnapshotOptions),
    Schema,
    Help,
    Version,
}

/// A request the command cannot make sense of: usage, with its message.
struct Usage(String);

fn parse(args: &[String]) -> Result<Request, Usage> {
    // `--help`/`-h` and `--version`/`-V` before a command's own `--` answer for every command (the
    // root help covers each one); after `--` they are the program's.
    for a in args.iter().take_while(|a| *a != "--").skip(1) {
        match a.as_str() {
            "--help" | "-h" => return Ok(Request::Help),
            "--version" | "-V" => return Ok(Request::Version),
            _ => {}
        }
    }
    match args.first().map(String::as_str) {
        None | Some("--help") | Some("-h") => Ok(Request::Help),
        Some("--version") | Some("-V") => Ok(Request::Version),
        // The schema is always JSON, so `--json` is accepted and changes nothing.
        Some("schema") => match args[1..].iter().find(|a| *a != "--json") {
            None => Ok(Request::Schema),
            Some(other) => Err(Usage(format!(
                "schema takes no argument, not `{other}`; try `poet-vm --help`"
            ))),
        },
        Some("preflight") => {
            let json = args.get(1).is_some_and(|s| s == "--json");
            let program = match &args[1 + usize::from(json)..] {
                [] => None,
                [separator, path] if separator == "--" => Some(path.clone()),
                _ => return Err(Usage("use poet-vm preflight [--json] [-- PROGRAM]".into())),
            };
            Ok(Request::Preflight { program, json })
        }
        Some("run") => parse_run(&args[1..]),
        Some("snapshot") => parse_snapshot(&args[1..]),
        Some(other) => Err(Usage(format!(
            "unknown command `{other}`; try `poet-vm --help`"
        ))),
    }
}

fn parse_u64_flag(flag: &str, value: Option<&String>) -> Result<u64, Usage> {
    let raw = value.ok_or_else(|| Usage(format!("{flag} needs an integer seed")))?;
    raw.parse::<u64>().map_err(|_| {
        Usage(format!(
            "{flag} expects a non-negative 64-bit integer, not `{raw}`"
        ))
    })
}

fn parse_input_flag(
    input: &mut Option<InputSource>,
    flag: &str,
    value: Option<&String>,
) -> Result<(), Usage> {
    if input.is_some() {
        return Err(Usage("choose one of --input and --input-file".into()));
    }
    let raw = value
        .ok_or_else(|| Usage(format!("{flag} needs a value")))?
        .clone();
    *input = Some(match flag {
        "--input" => InputSource::Inline(raw),
        _ => InputSource::File(raw),
    });
    Ok(())
}

fn parse_run(args: &[String]) -> Result<Request, Usage> {
    let mut image = None;
    let mut base = None;
    let mut shared = Vec::new();
    let mut layer = None;
    let mut mode = LayerMode::New;
    let mut clone = None;
    let mut checked = None;
    let mut deterministic = None;
    let mut input = None;
    let mut format = Format::Raw;
    let mut saw_separator = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--image" => {
                i += 1;
                image = Some(
                    args.get(i)
                        .ok_or(Usage("--image needs a path".into()))?
                        .clone(),
                );
            }
            "--base" => {
                i += 1;
                base = Some(
                    args.get(i)
                        .ok_or(Usage("--base needs a path".into()))?
                        .clone(),
                );
            }
            "--shared" => {
                i += 1;
                shared.push(
                    args.get(i)
                        .ok_or(Usage("--shared needs a path".into()))?
                        .clone(),
                );
            }
            flag @ ("--layer" | "--compact-layer" | "--resume-layer") => {
                if layer.is_some() {
                    return Err(Usage(
                        "choose one of --layer, --compact-layer and --resume-layer".into(),
                    ));
                }
                i += 1;
                layer = Some(
                    args.get(i)
                        .ok_or(Usage(format!("{flag} needs a path")))?
                        .clone(),
                );
                mode = match flag {
                    "--compact-layer" => LayerMode::Compact,
                    "--resume-layer" => LayerMode::Resume,
                    _ => LayerMode::New,
                };
            }
            "--clone" => {
                i += 1;
                clone = Some(
                    args.get(i)
                        .ok_or(Usage("--clone needs a snapshot path".into()))?
                        .clone(),
                );
            }
            "--checked" => {
                i += 1;
                let token = args
                    .get(i)
                    .ok_or(Usage("--checked needs a file identity token".into()))?;
                checked = Some(
                    Checked::from_str(token)
                        .map_err(|e| Usage(format!("invalid --checked token: {e}")))?,
                );
            }
            "--deterministic" => {
                i += 1;
                deterministic = Some(parse_u64_flag("--deterministic", args.get(i))?);
            }
            flag @ ("--input" | "--input-file") => {
                i += 1;
                parse_input_flag(&mut input, flag, args.get(i))?;
            }
            "--json" if format != Format::Details => format = Format::Json,
            "--json-details" if format != Format::Json => format = Format::Details,
            "--json" | "--json-details" => return Err(Usage("choose one JSON format".into())),
            "--" => {
                saw_separator = true;
                i += 1;
                break;
            }
            flag if flag.starts_with('-') => {
                return Err(Usage(format!(
                    "unknown flag `{flag}`; try `poet-vm --help`"
                )));
            }
            _ => break,
        }
        i += 1;
    }
    let image = image.ok_or(Usage(
        "run needs --image PATH, the carboy image of the project".into(),
    ))?;
    if checked.is_some() && clone.is_none() {
        return Err(Usage("--checked requires --clone PATH".into()));
    }
    let (program, prog_args) = if clone.is_some() {
        if saw_separator || i < args.len() {
            return Err(Usage(
                "--clone takes no PROGRAM; it resumes the snapshot's program".into(),
            ));
        }
        (None, Vec::new())
    } else {
        let program = args
            .get(i)
            .ok_or(Usage("run needs a PROGRAM after `--`".into()))?
            .clone();
        (Some(program), args[i + 1..].to_vec())
    };
    Ok(Request::Run(RunOptions {
        image,
        base,
        shared,
        layer,
        mode,
        clone,
        checked,
        deterministic,
        input,
        format,
        program,
        args: prog_args,
    }))
}

fn parse_snapshot(args: &[String]) -> Result<Request, Usage> {
    let mut image = None;
    let mut out = None;
    let mut base = None;
    let mut shared = Vec::new();
    let mut layer = None;
    let mut mode = LayerMode::New;
    let mut deterministic = None;
    let mut input = None;
    let mut json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--image" => {
                i += 1;
                image = Some(
                    args.get(i)
                        .ok_or(Usage("--image needs a path".into()))?
                        .clone(),
                );
            }
            "--out" => {
                i += 1;
                out = Some(
                    args.get(i)
                        .ok_or(Usage("--out needs a path".into()))?
                        .clone(),
                );
            }
            "--base" => {
                i += 1;
                base = Some(
                    args.get(i)
                        .ok_or(Usage("--base needs a path".into()))?
                        .clone(),
                );
            }
            "--shared" => {
                i += 1;
                shared.push(
                    args.get(i)
                        .ok_or(Usage("--shared needs a path".into()))?
                        .clone(),
                );
            }
            flag @ ("--layer" | "--compact-layer") => {
                if layer.is_some() {
                    return Err(Usage("choose one of --layer and --compact-layer".into()));
                }
                i += 1;
                layer = Some(
                    args.get(i)
                        .ok_or(Usage(format!("{flag} needs a path")))?
                        .clone(),
                );
                mode = if flag == "--compact-layer" {
                    LayerMode::Compact
                } else {
                    LayerMode::New
                };
            }
            "--resume-layer" => {
                return Err(Usage(
                    "snapshot cannot resume an existing layer; use --layer or --compact-layer"
                        .into(),
                ));
            }
            "--deterministic" => {
                i += 1;
                deterministic = Some(parse_u64_flag("--deterministic", args.get(i))?);
            }
            flag @ ("--input" | "--input-file") => {
                i += 1;
                parse_input_flag(&mut input, flag, args.get(i))?;
            }
            "--json" => json = true,
            "--" => {
                i += 1;
                break;
            }
            flag if flag.starts_with('-') => {
                return Err(Usage(format!(
                    "unknown flag `{flag}`; try `poet-vm --help`"
                )));
            }
            _ => break,
        }
        i += 1;
    }
    let image = image.ok_or(Usage(
        "snapshot needs --image PATH, the carboy image of the project".into(),
    ))?;
    let out = out.ok_or(Usage(
        "snapshot needs --out PATH, the file to write the snapshot to".into(),
    ))?;
    let program = args
        .get(i)
        .ok_or(Usage("snapshot needs a PROGRAM after `--`".into()))?
        .clone();
    Ok(Request::Snapshot(SnapshotOptions {
        image,
        out,
        base,
        shared,
        layer,
        mode,
        deterministic,
        input,
        json,
        program,
        args: args[i + 1..].to_vec(),
    }))
}

fn read_input(source: Option<&InputSource>) -> Result<Vec<u8>, Usage> {
    match source {
        None => Ok(Vec::new()),
        Some(InputSource::Inline(text)) => Ok(text.as_bytes().to_vec()),
        Some(InputSource::File(path)) if path == "-" => {
            let mut bytes = Vec::new();
            io::stdin()
                .read_to_end(&mut bytes)
                .map_err(|e| Usage(format!("cannot read stdin for --input-file -: {e}")))?;
            Ok(bytes)
        }
        Some(InputSource::File(path)) => {
            fs::read(path).map_err(|e| Usage(format!("cannot read --input-file `{path}`: {e}")))
        }
    }
}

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
        Ok(Request::Run(opts)) => run(opts),
        Ok(Request::Snapshot(opts)) => snapshot(opts),
        Err(Usage(message)) => emit_usage(&message, json_requested),
    }
}

fn emit_usage(message: &str, json: bool) -> ExitCode {
    if json {
        eprintln!(
            "{{\"code\":\"usage\",\"message\":{}}}",
            json_string(message)
        );
    } else {
        eprintln!("poet-vm: {message}");
    }
    ExitCode::from(2)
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
        if json {
            eprintln!(
                "{{\"code\":\"{}\",\"message\":{}}}",
                code(&error),
                json_string(&message)
            );
        } else {
            eprintln!("poet-vm: {message}");
        }
        return ExitCode::from(exit_of(&error));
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

/// Run a fresh program or a clone from a snapshot over the selected image, base and optional layer.
fn run(opts: RunOptions) -> ExitCode {
    let json = opts.format != Format::Raw;
    let fail = |e: Error| {
        if json {
            eprintln!(
                "{{\"code\":\"{}\",\"message\":{}}}",
                code(&e),
                json_string(&e.to_string())
            );
        } else {
            eprintln!("poet-vm: {e}");
        }
        ExitCode::from(exit_of(&e))
    };
    let input_bytes = match read_input(opts.input.as_ref()) {
        Ok(bytes) => bytes,
        Err(Usage(message)) => return emit_usage(&message, json),
    };
    // Ctrl-C cancels the run, which then leaves no layer file.
    let cancel = Cancel::new();
    if ctrl_c::cancel_on(&cancel).is_err() {
        return fail(Error::Host {
            call: "the Ctrl-C handler",
        });
    }
    let mut world = if let Some(snapshot_path) = opts.clone.as_deref() {
        let mut w = World::clone_of(snapshot_path);
        if let Some(checked) = opts.checked {
            w = w.checked(checked);
        }
        w
    } else {
        let program_path = opts.program.as_deref().expect("validated by parse_run");
        let program = match fs::read(program_path) {
            Ok(bytes) => bytes,
            Err(_) => {
                return fail(Error::ProgramUnreadable {
                    path: program_path.into(),
                });
            }
        };
        let mut argv = vec![program_path.as_bytes().to_vec()];
        argv.extend(opts.args.into_iter().map(String::into_bytes));
        World::new(program).args(argv)
    };
    world = world.image(&opts.image).cancelled_by(&cancel);
    if !input_bytes.is_empty() {
        world = world.input(input_bytes);
    }
    if let Some(seed) = opts.deterministic {
        world = world.deterministic(seed);
    }
    if let Some(base) = opts.base.as_deref() {
        world = world.base(base);
    }
    for path in &opts.shared {
        world = world.shared(path);
    }
    world = match opts.layer.as_deref() {
        Some(path) if matches!(opts.mode, LayerMode::Resume) => world.resume_layer(path),
        Some(path) => world.layer(path),
        None => world,
    };
    let mut platform = match HvfPlatform::new() {
        Ok(p) if opts.layer.is_some() && matches!(opts.mode, LayerMode::Compact) => {
            p.with_compact_build()
        }
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    let outcome = match platform.run(&world) {
        Ok(o) => o,
        Err(e) => return fail(e),
    };
    report(
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
        &outcome,
        opts.format,
    )
}

/// Run a program until it pauses on stdin and save a reusable snapshot file.
fn snapshot(opts: SnapshotOptions) -> ExitCode {
    let fail = |e: Error| {
        if opts.json {
            eprintln!(
                "{{\"code\":\"{}\",\"message\":{}}}",
                code(&e),
                json_string(&e.to_string())
            );
        } else {
            eprintln!("poet-vm: {e}");
        }
        ExitCode::from(exit_of(&e))
    };
    let input_bytes = match read_input(opts.input.as_ref()) {
        Ok(bytes) => bytes,
        Err(Usage(message)) => return emit_usage(&message, opts.json),
    };
    let program = match fs::read(&opts.program) {
        Ok(bytes) => bytes,
        Err(_) => {
            return fail(Error::ProgramUnreadable {
                path: opts.program.into(),
            });
        }
    };
    let mut argv = vec![opts.program.into_bytes()];
    argv.extend(opts.args.into_iter().map(String::into_bytes));
    let cancel = Cancel::new();
    if ctrl_c::cancel_on(&cancel).is_err() {
        return fail(Error::Host {
            call: "the Ctrl-C handler",
        });
    }
    let mut world = World::new(program)
        .image(&opts.image)
        .args(argv)
        .cancelled_by(&cancel);
    if !input_bytes.is_empty() {
        world = world.input(input_bytes);
    }
    if let Some(seed) = opts.deterministic {
        world = world.deterministic(seed);
    }
    if let Some(base) = opts.base.as_deref() {
        world = world.base(base);
    }
    for path in &opts.shared {
        world = world.shared(path);
    }
    if let Some(path) = opts.layer.as_deref() {
        world = world.layer(path);
    }
    let mut platform = match HvfPlatform::new() {
        Ok(p) if opts.layer.is_some() && matches!(opts.mode, LayerMode::Compact) => {
            p.with_compact_build()
        }
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    let snap = match platform.snapshot(&world, Path::new(&opts.out)) {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    report_snapshot(
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
        &snap,
        opts.json,
    )
}

/// Ctrl-C, as a cancel of the run. The signal handler writes a byte to a
/// pipe, which is all a handler may safely do; a thread reads it and cancels. The handler is reset
/// after the first signal, so a second Ctrl-C ends the command at once, as by default.
#[cfg(unix)]
mod ctrl_c {
    use std::fs::File;
    use std::io::{self, Read};
    use std::os::fd::FromRawFd;
    use std::sync::atomic::{AtomicI32, Ordering};

    use poet_vm::Cancel;

    /// The pipe's end the handler writes to; -1 until it is made.
    static WAKE: AtomicI32 = AtomicI32::new(-1);

    extern "C" fn on_signal(_: libc::c_int) {
        let fd = WAKE.load(Ordering::Relaxed);
        if fd >= 0 {
            // SAFETY: `write` is async-signal-safe; the byte is a static.
            unsafe { libc::write(fd, b"i".as_ptr().cast(), 1) };
        }
    }

    /// Cancels `cancel` on the first `SIGINT`.
    pub fn cancel_on(cancel: &Cancel) -> io::Result<()> {
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: `fds` has room for the two descriptors `pipe` writes.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `pipe` gave this descriptor, and nothing else owns it.
        let mut wake = unsafe { File::from_raw_fd(fds[0]) };
        WAKE.store(fds[1], Ordering::Relaxed);
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            let mut byte = [0u8; 1];
            if wake.read_exact(&mut byte).is_ok() {
                cancel.cancel();
            }
        });
        // SAFETY: a zeroed `sigaction` is valid; the fields set are the handler, its flags and an
        // empty mask, and the handler only writes to a pipe.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
            action.sa_flags = libc::SA_RESETHAND | libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

/// No run is made on a system without a Unix signal, so Ctrl-C ends the command by default there.
#[cfg(not(unix))]
mod ctrl_c {
    /// Does nothing: see the module.
    pub fn cancel_on(_: &poet_vm::Cancel) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_layer_is_an_explicit_new_layer_only() {
        let args = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert!(matches!(
            parse_run(&args("--image i --compact-layer l -- tool")),
            Ok(Request::Run(RunOptions {
                mode: LayerMode::Compact,
                ..
            }))
        ));
        for flag in ["--layer", "--compact-layer", "--resume-layer"] {
            let line = format!("--image i --compact-layer l {flag} other -- tool");
            assert!(parse_run(&args(&line)).is_err());
        }
    }

    #[test]
    fn snapshot_clone_input_and_deterministic_flags_parse_and_validate() {
        let args = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert!(matches!(
            parse(&args(
                "snapshot --image i --out warm.snap --deterministic 42 --input hi --json -- ./p a"
            )),
            Ok(Request::Snapshot(SnapshotOptions {
                deterministic: Some(42),
                input: Some(InputSource::Inline(ref t)),
                json: true,
                ..
            })) if t == "hi"
        ));
        assert!(matches!(
            parse(&args(
                "run --clone warm.snap --image i --input-file payload.bin --json"
            )),
            Ok(Request::Run(RunOptions {
                clone: Some(ref c),
                input: Some(InputSource::File(ref f)),
                program: None,
                ..
            })) if c == "warm.snap" && f == "payload.bin"
        ));
        // Invalid combinations.
        for bad in [
            "snapshot --image i -- ./p",
            "snapshot --out s -- ./p",
            "snapshot --image i --out s --resume-layer l -- ./p",
            "snapshot --image i --out s --deterministic nope -- ./p",
            "run --image i --checked 1:2:3:4:5:6:7 -- ./p",
            "run --clone s --checked invalid --image i",
            "run --clone s --image i -- ./p",
            "run --image i --input a --input-file b -- ./p",
            "run --image i --deterministic -1 -- ./p",
        ] {
            assert!(parse(&args(bad)).is_err(), "expected usage error: {bad}");
        }
    }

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

    fn completed(output: &[u8]) -> Outcome {
        Outcome {
            status: 42,
            output: output.to_vec(),
            exits: 1,
            reads: Default::default(),
            elapsed_ticks: 0,
            frequency_hz: 1,
            spills: 0,
            spilled_bytes: 0,
            peak_memory: 0,
            counts: None,
        }
    }

    #[test]
    fn display_loss_is_independent_of_character_count_and_guest_success() {
        let document: serde_json::Value = serde_json::from_str(&schema()).unwrap();
        let validator = jsonschema::validator_for(&document["outputs"]["run_details"]).unwrap();
        for bytes in ["é".as_bytes(), b"\xff", b"\0", b"", "�".as_bytes()] {
            let mut outcome = completed(bytes);
            if bytes.is_empty() {
                outcome.status = 0;
            }
            let mut raw = Vec::new();
            let mut text = Vec::new();
            assert_eq!(
                report(&mut raw, &mut io::sink(), &outcome, Format::Raw),
                ExitCode::SUCCESS
            );
            assert_eq!(raw, bytes);
            assert_eq!(
                report(&mut text, &mut io::sink(), &outcome, Format::Details),
                ExitCode::SUCCESS
            );
            let details: serde_json::Value = serde_json::from_slice(&text).unwrap();
            assert!(validator.is_valid(&details));
            assert_eq!(details["guest_success"], bytes.is_empty());
            assert_eq!(details["output_lossy"], bytes == b"\xff");
            assert_eq!(details["run"]["output_len"], bytes.len());
            assert_eq!(
                details["run"]["output"],
                String::from_utf8_lossy(bytes).as_ref()
            );
        }
    }

    struct Broken {
        flush_only: bool,
        kind: io::ErrorKind,
    }

    impl Write for Broken {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if self.flush_only {
                Ok(data.len())
            } else {
                Err(self.kind.into())
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(self.kind.into())
        }
    }

    #[test]
    fn delivery_errors_keep_the_completed_guest_status() {
        for format in [Format::Raw, Format::Json, Format::Details] {
            for flush_only in [true, false] {
                for (kind, exit) in [
                    (io::ErrorKind::BrokenPipe, 141),
                    (io::ErrorKind::PermissionDenied, 1),
                ] {
                    let mut writer = Broken { flush_only, kind };
                    let mut err = Vec::new();
                    let result = report(&mut writer, &mut err, &completed(b"ok"), format);
                    assert_eq!(result, ExitCode::from(exit));
                    assert!(String::from_utf8_lossy(&err).contains("completed with status 42"));
                    if format != Format::Raw {
                        let error: serde_json::Value = serde_json::from_slice(&err).unwrap();
                        assert_eq!(error["code"], "host");
                    }
                }
            }
        }
    }

    /// Every command in the start-here text parses as written, so a renamed command or flag
    /// fails here and not for a reader.
    /// One example of each error: the codes the command reports are the schema's list, and each
    /// error's exit code is 1 or 2, or 130 for a cancel.
    #[test]
    fn the_codes_of_the_table_are_the_schemas_list() {
        let path = std::path::PathBuf::new;
        let examples = [
            Error::ImageDamaged {
                path: path(),
                reason: String::new(),
            },
            Error::ImageUnreadable { path: path() },
            Error::ImageTooLarge { len: 0 },
            Error::ImageBaseMismatch { path: path() },
            Error::ImageSharedMismatch { path: path() },
            Error::LayerUnwritable { path: path() },
            Error::LayerExists { path: path() },
            Error::LayerRefused { path: path() },
            Error::ProgramUnreadable { path: path() },
            Error::NotAarch64Program { reason: "" },
            Error::InterpreterNotFound {
                path: String::new(),
            },
            Error::ProgramNotFound {
                path: String::new(),
            },
            Error::SegmentOutside,
            Error::FolderNotFound {
                path: String::new(),
            },
            Error::ReadOnlyPathRefused {
                path: String::new(),
            },
            Error::OutOfMemory { limit: 0 },
            Error::StreamUnusable { stream: 0 },
            Error::UnknownCall { nr: 0 },
            Error::GuestFault {
                syndrome: 0,
                far: 0,
            },
            Error::Hypervisor { call: "", code: 0 },
            Error::Cancelled,
            Error::NoPlatform,
            Error::Host { call: "" },
            Error::NotPaused { status: 0 },
            Error::SnapshotRefused { reason: "" },
            Error::SnapshotUnwritable { path: path() },
            Error::SnapshotUnreadable { path: path() },
            Error::SnapshotDamaged {
                path: path(),
                reason: String::new(),
            },
            Error::SnapshotMismatch { what: "" },
            Error::SnapshotOutdated { what: "" },
        ];
        let mut seen: Vec<&str> = examples.iter().map(code).collect();
        seen.insert(0, "usage");
        assert_eq!(
            seen, CODES,
            "a code is missing from CODES or out of its order"
        );
        assert!(examples.iter().all(|e| match e {
            Error::Cancelled => exit_of(e) == 130,
            _ => matches!(exit_of(e), 1 | 2),
        }));
        let schema: serde_json::Value = serde_json::from_str(&schema()).unwrap();
        let listed: Vec<&str> = schema["errors"]["properties"]["code"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap())
            .collect();
        assert_eq!(listed, CODES);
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
