//! The `belljar` command. It parses its arguments, calls the library, and prints the answer.
//!
//! Standard output carries results only: the program's output, or with `--json` one object.
//! Errors go to standard error as one line, `belljar: <message>`; with `--json` as an object.

use std::fs;
use std::io::{self, Write};
use std::process::ExitCode;

use belljar::{Cancel, Error, Outcome, Platform, World};
use belljar_hvf::{COUNT_NAMES, HvfPlatform};

const USAGE: &str = "\
belljar runs an aarch64 Linux program in a world: its files are a carboy image, read-only
unless the run writes a layer.

Usage:
  belljar preflight [--json] [-- PROGRAM]
  belljar run --image PATH [--base PATH] [--shared PATH]... [--layer PATH | --compact-layer PATH | --resume-layer PATH] [--json | --json-details] -- PROGRAM [ARGS...]
  belljar schema
  belljar --help | --version

  preflight  checks for macOS on Apple silicon and hypervisor access, optionally
             checking an aarch64 Linux ELF without running it or opening an image.
  run     runs PROGRAM with the image as its root. Output is the program's combined output;
          with --json, one object (see `belljar schema`). The program's status is in the output,
          and belljar exits 0 even for a nonzero guest status when delivery succeeds.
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
  schema  prints the JSON Schema of the --json output and of the errors.

Exit codes: 0 done; 1 output delivery failed or the run failed (the program faulted or made a call belljar does not answer,
or the platform failed); 2 the request was wrong or refused (a damaged or missing image, a
program that is missing or is not an aarch64 Linux executable, an image given no base or another, or not its shared images, an interpreter the image lacks, a
layer file that already exists, or one to resume that is not a layer over the image); 130 interrupted by Ctrl-C, which leaves no layer file (a second
Ctrl-C ends belljar at once); 141 the output was closed. `belljar schema` lists every error code.
";

/// The start-here text after the root help: what belljar is for and the commands that begin its
/// task, as written to run. A test checks that each parses.
const START_HERE: &str = "\
Start here: belljar runs an untrusted Linux program with no guest kernel; its files are a carboy
image of the project, and nothing outside the image is reachable.

  belljar run --image project.img -- ./program arg       run it; its output and status come back
  belljar run --json --image project.img -- ./program    the same, as one JSON object
  belljar run --image project.img --layer run.layer -- ./program   its writes kept in a layer
  belljar schema                                         the --json output and the error codes
";

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The JSON Schema of the `run` output and of the errors, as `belljar schema` prints it.
const SCHEMA: &str = r#"{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "belljar",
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
    "run": __RUN__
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

/// The JSON Schema document `belljar schema` prints.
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
            let _ = writeln!(err, "belljar: {detail}");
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
            "belljar: the program exited with status {}",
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

#[derive(Clone, Copy)]
enum LayerMode {
    New,
    Compact,
    Resume,
}

/// What the command was asked to do.
enum Request {
    Preflight {
        program: Option<String>,
        json: bool,
    },
    Run {
        image: String,
        base: Option<String>,
        /// The shared images, in the image's order.
        shared: Vec<String>,
        layer: Option<String>,
        mode: LayerMode,
        format: Format,
        program: String,
        args: Vec<String>,
    },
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
                "schema takes no argument, not `{other}`; try `belljar --help`"
            ))),
        },
        Some("preflight") => {
            let json = args.get(1).is_some_and(|s| s == "--json");
            let program = match &args[1 + usize::from(json)..] {
                [] => None,
                [separator, path] if separator == "--" => Some(path.clone()),
                _ => return Err(Usage("use belljar preflight [--json] [-- PROGRAM]".into())),
            };
            Ok(Request::Preflight { program, json })
        }
        Some("run") => parse_run(&args[1..]),
        Some(other) => Err(Usage(format!(
            "unknown command `{other}`; try `belljar --help`"
        ))),
    }
}

fn parse_run(args: &[String]) -> Result<Request, Usage> {
    let mut image = None;
    let mut base = None;
    let mut shared = Vec::new();
    let mut layer = None;
    let mut mode = LayerMode::New;
    let mut format = Format::Raw;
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
            "--json" if format != Format::Details => format = Format::Json,
            "--json-details" if format != Format::Json => format = Format::Details,
            "--json" | "--json-details" => return Err(Usage("choose one JSON format".into())),
            "--" => {
                i += 1;
                break;
            }
            flag if flag.starts_with('-') => {
                return Err(Usage(format!(
                    "unknown flag `{flag}`; try `belljar --help`"
                )));
            }
            _ => break,
        }
        i += 1;
    }
    let image = image.ok_or(Usage(
        "run needs --image PATH, the carboy image of the project".into(),
    ))?;
    let program = args
        .get(i)
        .ok_or(Usage("run needs a PROGRAM after `--`".into()))?
        .clone();
    Ok(Request::Run {
        image,
        base,
        shared,
        layer,
        mode,
        format,
        program,
        args: args[i + 1..].to_vec(),
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let json_requested = args
        .iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--json" || a == "--json-details");
    match parse(&args) {
        Ok(Request::Help) => emit(&format!("{USAGE}\n{START_HERE}")),
        Ok(Request::Version) => emit(&format!("belljar {VERSION}")),
        Ok(Request::Schema) => emit(schema().trim_end()),
        Ok(Request::Preflight { program, json }) => {
            preflight(program.as_deref(), json, HvfPlatform::new().map(drop))
        }
        Ok(Request::Run {
            image,
            base,
            shared,
            layer,
            mode,
            format,
            program,
            args,
        }) => run(
            (&image, base.as_deref(), &shared),
            layer.as_deref().map(|l| (l, mode)),
            format,
            &program,
            args,
        ),
        Err(Usage(message)) => {
            if json_requested {
                eprintln!(
                    "{{\"code\":\"usage\",\"message\":{}}}",
                    json_string(&message)
                );
            } else {
                eprintln!("belljar: {message}");
            }
            ExitCode::from(2)
        }
    }
}

fn preflight(program: Option<&str>, json: bool, host: Result<(), Error>) -> ExitCode {
    let result = host.and_then(|()| {
        if let Some(path) = program {
            let bytes =
                fs::read(path).map_err(|_| Error::ProgramUnreadable { path: path.into() })?;
            belljar_hvf::elf::check(&bytes)?;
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
            eprintln!("belljar: {message}");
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

/// Run over the selected image, base and optional layer.
fn run(
    (image, base, shared): (&str, Option<&str>, &[String]),
    layer: Option<(&str, LayerMode)>,
    format: Format,
    program_path: &str,
    args: Vec<String>,
) -> ExitCode {
    let fail = |e: Error| {
        if format != Format::Raw {
            eprintln!(
                "{{\"code\":\"{}\",\"message\":{}}}",
                code(&e),
                json_string(&e.to_string())
            );
        } else {
            eprintln!("belljar: {e}");
        }
        ExitCode::from(exit_of(&e))
    };
    let program = match fs::read(program_path) {
        Ok(bytes) => bytes,
        Err(_) => {
            return fail(Error::ProgramUnreadable {
                path: program_path.into(),
            });
        }
    };
    let mut argv = vec![program_path.as_bytes().to_vec()];
    argv.extend(args.into_iter().map(String::into_bytes));
    // Ctrl-C cancels the run, which then leaves no layer file.
    let cancel = Cancel::new();
    if ctrl_c::cancel_on(&cancel).is_err() {
        return fail(Error::Host {
            call: "the Ctrl-C handler",
        });
    }
    let mut world = World::new(program)
        .image(image)
        .args(argv)
        .cancelled_by(&cancel);
    if let Some(base) = base {
        world = world.base(base);
    }
    for path in shared {
        world = world.shared(path);
    }
    world = match layer {
        Some((path, LayerMode::Resume)) => world.resume_layer(path),
        Some((path, _)) => world.layer(path),
        None => world,
    };
    let mut platform = match HvfPlatform::new() {
        Ok(p) if matches!(layer, Some((_, LayerMode::Compact))) => p.with_compact_build(),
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
        format,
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

    use belljar::Cancel;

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
    pub fn cancel_on(_: &belljar::Cancel) -> std::io::Result<()> {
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
            Ok(Request::Run {
                mode: LayerMode::Compact,
                ..
            })
        ));
        for flag in ["--layer", "--compact-layer", "--resume-layer"] {
            let line = format!("--image i --compact-layer l {flag} other -- tool");
            assert!(parse_run(&args(&line)).is_err());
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
            .filter_map(|l| l.trim_start().strip_prefix("belljar "))
            .map(|l| {
                // The command is what comes before the comment's wide gap.
                let command = l.split("   ").next().unwrap_or(l);
                command.split_whitespace().map(String::from).collect()
            })
            .collect();
        assert_eq!(commands.len(), 4, "the start-here text names four commands");
        for args in commands {
            match parse(&args) {
                Ok(Request::Run { .. }) | Ok(Request::Schema) => {}
                Ok(_) => panic!("`belljar {}` is not a command", args.join(" ")),
                Err(Usage(m)) => panic!("`belljar {}` does not parse: {m}", args.join(" ")),
            }
        }
    }
}
