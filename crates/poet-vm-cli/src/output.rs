//! Output formatting, error-code mapping, and JSON Schema for `poet-vm`.

use std::io::{self, Write};
use std::process::ExitCode;

use poet_vm::{Error, Outcome, Snapshot};
use poet_vm_hvf::COUNT_NAMES;

use crate::args::Format;

include!("../../../shared/error_codes.rs");

/// Every CLI error, with its stable `--json` code and exit status generated from one table.
pub(crate) enum CliError {
    Usage,
    Vm(Error),
}

error_codes! {
    CliError with exit;
    CliError::Usage => "usage", 2, CliError::Usage;
    CliError::Vm(Error::ImageDamaged { .. }) => "image_damaged", 2, CliError::Vm(Error::ImageDamaged { path: std::path::PathBuf::new(), reason: String::new() });
    CliError::Vm(Error::ImageUnreadable { .. }) => "image_unreadable", 2, CliError::Vm(Error::ImageUnreadable { path: std::path::PathBuf::new() });
    CliError::Vm(Error::ImageTooLarge { .. }) => "image_too_large", 2, CliError::Vm(Error::ImageTooLarge { len: 0 });
    CliError::Vm(Error::ImageBaseMismatch { .. }) => "image_base_mismatch", 2, CliError::Vm(Error::ImageBaseMismatch { path: std::path::PathBuf::new() });
    CliError::Vm(Error::ImageSharedMismatch { .. }) => "image_shared_mismatch", 2, CliError::Vm(Error::ImageSharedMismatch { path: std::path::PathBuf::new() });
    CliError::Vm(Error::LayerUnwritable { .. }) => "layer_unwritable", 1, CliError::Vm(Error::LayerUnwritable { path: std::path::PathBuf::new() });
    CliError::Vm(Error::LayerExists { .. }) => "layer_exists", 2, CliError::Vm(Error::LayerExists { path: std::path::PathBuf::new() });
    CliError::Vm(Error::LayerRefused { .. }) => "layer_refused", 2, CliError::Vm(Error::LayerRefused { path: std::path::PathBuf::new() });
    CliError::Vm(Error::ProgramUnreadable { .. }) => "program_unreadable", 2, CliError::Vm(Error::ProgramUnreadable { path: std::path::PathBuf::new() });
    CliError::Vm(Error::NotAarch64Program { .. }) => "not_aarch64_program", 2, CliError::Vm(Error::NotAarch64Program { reason: "" });
    CliError::Vm(Error::InterpreterNotFound { .. }) => "interpreter_not_found", 2, CliError::Vm(Error::InterpreterNotFound { path: String::new() });
    CliError::Vm(Error::ProgramNotFound { .. }) => "program_not_found", 2, CliError::Vm(Error::ProgramNotFound { path: String::new() });
    CliError::Vm(Error::SegmentOutside) => "segment_outside", 2, CliError::Vm(Error::SegmentOutside);
    CliError::Vm(Error::FolderNotFound { .. }) => "folder_not_found", 2, CliError::Vm(Error::FolderNotFound { path: String::new() });
    CliError::Vm(Error::ReadOnlyPathRefused { .. }) => "read_only_path_refused", 2, CliError::Vm(Error::ReadOnlyPathRefused { path: String::new() });
    CliError::Vm(Error::OutOfMemory { .. }) => "out_of_memory", 1, CliError::Vm(Error::OutOfMemory { limit: 0 });
    CliError::Vm(Error::StreamUnusable { .. }) => "stream_unusable", 2, CliError::Vm(Error::StreamUnusable { stream: 0 });
    CliError::Vm(Error::UnknownCall { .. }) => "unknown_call", 1, CliError::Vm(Error::UnknownCall { nr: 0 });
    CliError::Vm(Error::GuestFault { .. }) => "guest_fault", 1, CliError::Vm(Error::GuestFault { syndrome: 0, far: 0 });
    CliError::Vm(Error::Hypervisor { .. }) => "hypervisor", 1, CliError::Vm(Error::Hypervisor { call: "", code: 0 });
    CliError::Vm(Error::Cancelled) => "cancelled", 130, CliError::Vm(Error::Cancelled);
    CliError::Vm(Error::NoPlatform) => "no_platform", 1, CliError::Vm(Error::NoPlatform);
    CliError::Vm(Error::Host { .. }) => "host", 1, CliError::Vm(Error::Host { call: "" });
    CliError::Vm(Error::NotPaused { .. }) => "not_paused", 2, CliError::Vm(Error::NotPaused { status: 0 });
    CliError::Vm(Error::SnapshotRefused { .. }) => "snapshot_refused", 2, CliError::Vm(Error::SnapshotRefused { reason: "" });
    CliError::Vm(Error::SnapshotUnwritable { .. }) => "snapshot_unwritable", 1, CliError::Vm(Error::SnapshotUnwritable { path: std::path::PathBuf::new() });
    CliError::Vm(Error::SnapshotUnreadable { .. }) => "snapshot_unreadable", 2, CliError::Vm(Error::SnapshotUnreadable { path: std::path::PathBuf::new() });
    CliError::Vm(Error::SnapshotDamaged { .. }) => "snapshot_damaged", 2, CliError::Vm(Error::SnapshotDamaged { path: std::path::PathBuf::new(), reason: String::new() });
    CliError::Vm(Error::SnapshotMismatch { .. }) => "snapshot_mismatch", 2, CliError::Vm(Error::SnapshotMismatch { what: "" });
    CliError::Vm(Error::SnapshotOutdated { .. }) => "snapshot_outdated", 2, CliError::Vm(Error::SnapshotOutdated { what: "" });
}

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

/// The JSON Schema document `poet-vm schema` prints.
pub(crate) fn schema() -> String {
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

pub(crate) fn emit(text: &str) -> ExitCode {
    deliver(
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
        text.as_bytes(),
        true,
        false,
        None,
    )
}

pub(crate) fn emit_usage(message: &str, json: bool) -> ExitCode {
    emit_error(&CliError::Usage, message, json)
}

pub(crate) fn emit_vm_error(error: Error, message: Option<&str>, json: bool) -> ExitCode {
    let default_message;
    let text = match message {
        Some(m) => m,
        None => {
            default_message = error.to_string();
            &default_message
        }
    };
    emit_error(&CliError::Vm(error), text, json)
}

fn emit_error(error: &CliError, message: &str, json: bool) -> ExitCode {
    if json {
        eprintln!(
            "{{\"code\":\"{}\",\"message\":{}}}",
            error.code(),
            json_string(message)
        );
    } else {
        eprintln!("poet-vm: {message}");
    }
    ExitCode::from(error.exit_code())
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

pub(crate) fn report(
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

pub(crate) fn report_snapshot(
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

#[cfg(test)]
mod tests {
    use super::*;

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
        for bytes in ["é".as_bytes(), b"\xff", b"\0", b"", "\u{fffd}".as_bytes()] {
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

    #[test]
    fn the_codes_of_the_table_are_the_schemas_list() {
        let rows = examples();
        let seen: Vec<&str> = rows.iter().map(|(e, _)| e.code()).collect();
        for (error, expected) in &rows {
            assert_eq!(error.code(), *expected);
            assert!(match error {
                CliError::Vm(Error::Cancelled) => error.exit_code() == 130,
                _ => matches!(error.exit_code(), 1 | 2),
            });
        }
        assert_eq!(
            seen, CODES,
            "a code is missing from CODES or out of its order"
        );
        let schema: serde_json::Value = serde_json::from_str(&schema()).unwrap();
        let listed: Vec<&str> = schema["errors"]["properties"]["code"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap())
            .collect();
        assert_eq!(listed, CODES);
    }
}
