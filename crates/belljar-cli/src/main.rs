//! The `belljar` command. It parses its arguments, calls the library, and prints the answer.
//!
//! Standard output carries results only: the program's output, or with `--json` one object.
//! Errors go to standard error as one line, `belljar: <message>`; with `--json` as an object.

use std::fs;
use std::io::{self, Write};
use std::process::ExitCode;

use belljar::{Error, Outcome, Platform, World};
use belljar_hvf::HvfPlatform;

const USAGE: &str = "\
belljar runs an aarch64 Linux program in a world: its files are a carboy image, read-only
unless the run writes a layer.

Usage:
  belljar run --image PATH [--layer PATH] [--json] -- PROGRAM [ARGS...]
  belljar schema
  belljar --help | --version

  run     runs PROGRAM with the image as its root. Output is the program's standard output;
          with --json, one object (see `belljar schema`). The program's status is in the output,
          and belljar exits 0 when the run completed.
          --layer PATH: the program's writes go to a new carboy layer file at PATH, over the image,
          written when the program ends; a failed run leaves no file. Without it every write is
          refused (EROFS).
  schema  prints the JSON Schema of the --json output and of the errors.

Exit codes: 0 done; 1 the run failed (the program faulted or made a call belljar does not answer,
or the platform failed); 2 the request was wrong (a damaged or missing image, a program that is
not an aarch64 Linux executable, or an interpreter the image lacks).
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
    "run": {
      "type": "object",
      "required": ["status", "output", "output_len", "exits", "reads", "elapsed_ticks", "frequency_hz", "spills", "spilled_bytes"],
      "properties": {
        "status": {"type": "integer", "description": "The status the program ended with"},
        "output": {"type": "string", "description": "The program's standard output, as UTF-8 with invalid bytes replaced"},
        "output_len": {"type": "integer", "minimum": 0, "description": "The output's length in bytes"},
        "exits": {"type": "integer", "minimum": 0, "description": "Calls the sentry forwarded to the host"},
        "reads": {
          "type": "object",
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
        "spilled_bytes": {"type": "integer", "minimum": 0, "description": "The bytes those spills wrote"}
      }
    }
  },
  "errors": {
    "type": "object",
    "required": ["code", "message"],
    "properties": {
      "code": {"enum": ["usage", "image_damaged", "image_unreadable", "image_too_large", "layer_unwritable", "not_aarch64_program", "interpreter_not_found", "segment_outside", "unknown_call", "guest_fault", "hypervisor", "no_platform", "host"]},
      "message": {"type": "string"}
    }
  }
}
"#;

/// The stable code of an error: what a script matches, never the message.
fn code(e: &Error) -> &'static str {
    match e {
        Error::ImageDamaged { .. } => "image_damaged",
        Error::ImageUnreadable { .. } => "image_unreadable",
        Error::ImageTooLarge { .. } => "image_too_large",
        Error::LayerUnwritable { .. } => "layer_unwritable",
        Error::NotAarch64Program { .. } => "not_aarch64_program",
        Error::InterpreterNotFound { .. } => "interpreter_not_found",
        Error::SegmentOutside => "segment_outside",
        Error::UnknownCall { .. } => "unknown_call",
        Error::GuestFault { .. } => "guest_fault",
        Error::Hypervisor { .. } => "hypervisor",
        Error::NoPlatform => "no_platform",
        Error::Host { .. } => "host",
    }
}

/// The exit code of an error: 2 when the request was wrong, 1 when the run failed.
fn exit_of(e: &Error) -> u8 {
    match e {
        Error::ImageDamaged { .. }
        | Error::ImageUnreadable { .. }
        | Error::ImageTooLarge { .. }
        | Error::NotAarch64Program { .. }
        | Error::InterpreterNotFound { .. }
        | Error::SegmentOutside => 2,
        _ => 1,
    }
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
    format!(
        "{{\"status\":{},\"output\":{},\"output_len\":{},\"exits\":{},\"reads\":{{\"entries\":{},\"misses\":{},\"incomplete\":{}}},\"elapsed_ticks\":{},\"frequency_hz\":{},\"spills\":{},\"spilled_bytes\":{}}}",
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
    )
}

/// What the command was asked to do.
enum Request {
    Run {
        image: String,
        layer: Option<String>,
        json: bool,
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
    // `--help` and `-h` before a command's own `--` give the help, for every command (the root
    // help covers each one; a command's help is not kept apart).
    let before_separator = args.iter().take_while(|a| *a != "--");
    if before_separator
        .clone()
        .skip(1)
        .any(|a| a == "--help" || a == "-h")
    {
        return Ok(Request::Help);
    }
    match args.first().map(String::as_str) {
        None | Some("--help") | Some("-h") => Ok(Request::Help),
        Some("--version") | Some("-V") => Ok(Request::Version),
        Some("schema") => Ok(Request::Schema),
        Some("run") => parse_run(&args[1..]),
        Some(other) => Err(Usage(format!(
            "unknown command `{other}`; try `belljar --help`"
        ))),
    }
}

fn parse_run(args: &[String]) -> Result<Request, Usage> {
    let mut image = None;
    let mut layer = None;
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
            "--layer" => {
                i += 1;
                layer = Some(
                    args.get(i)
                        .ok_or(Usage("--layer needs a path".into()))?
                        .clone(),
                );
            }
            "--json" => json = true,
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
        layer,
        json,
        program,
        args: args[i + 1..].to_vec(),
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let json_requested = args
        .iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--json");
    match parse(&args) {
        Ok(Request::Help) => {
            println!("{USAGE}\n{START_HERE}");
            ExitCode::SUCCESS
        }
        Ok(Request::Version) => {
            println!("belljar {VERSION}");
            ExitCode::SUCCESS
        }
        Ok(Request::Schema) => {
            print!("{SCHEMA}");
            ExitCode::SUCCESS
        }
        Ok(Request::Run {
            image,
            layer,
            json,
            program,
            args,
        }) => run(&image, layer.as_deref(), json, &program, args),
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

fn run(
    image: &str,
    layer: Option<&str>,
    json: bool,
    program_path: &str,
    args: Vec<String>,
) -> ExitCode {
    let fail = |e: Error| {
        if json {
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
            let e = Error::NotAarch64Program {
                reason: "the program file cannot be read",
            };
            return fail(e);
        }
    };
    let mut argv = vec![program_path.as_bytes().to_vec()];
    argv.extend(args.into_iter().map(String::into_bytes));
    let mut world = World::new(program).image(image).args(argv);
    if let Some(layer) = layer {
        world = world.layer(layer);
    }
    let mut platform = match HvfPlatform::new() {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    let outcome = match platform.run(&world) {
        Ok(o) => o,
        Err(e) => return fail(e),
    };
    if json {
        println!("{}", run_json(&outcome));
    } else {
        let mut stdout = io::stdout().lock();
        if stdout
            .write_all(&outcome.output)
            .and_then(|()| stdout.flush())
            .is_err()
        {
            return ExitCode::from(141);
        }
        eprintln!("belljar: the program exited with status {}", outcome.status);
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every command in the start-here text parses as written, so a renamed command or flag
    /// fails here and not for a reader.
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
