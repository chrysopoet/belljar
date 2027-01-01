//! Command-line argument parsing and validation for `poet-vm`.

use std::str::FromStr;

use poet_vm::Checked;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Raw,
    Json,
    Details,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LayerMode {
    New,
    Compact,
    Resume,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InputSource {
    Inline(String),
    File(String),
}

/// World-shaping options shared by `run` and `snapshot`.
pub(crate) struct WorldOptions {
    pub image: String,
    pub base: Option<String>,
    /// The shared images, in the image's order.
    pub shared: Vec<String>,
    pub layer: Option<String>,
    pub mode: LayerMode,
    pub deterministic: Option<u64>,
    pub input: Option<InputSource>,
}

pub(crate) struct RunOptions {
    pub world: WorldOptions,
    pub clone: Option<String>,
    pub checked: Option<Checked>,
    pub format: Format,
    pub program: Option<String>,
    pub args: Vec<String>,
}

pub(crate) struct SnapshotOptions {
    pub world: WorldOptions,
    pub out: String,
    pub json: bool,
    pub program: String,
    pub args: Vec<String>,
}

/// What the command was asked to do.
pub(crate) enum Request {
    Preflight { program: Option<String>, json: bool },
    Run(RunOptions),
    Snapshot(SnapshotOptions),
    Schema,
    Help,
    Version,
}

/// A request the command cannot make sense of: usage, with its message.
pub(crate) struct Usage(pub String);

#[derive(Default)]
struct WorldOptionsBuilder {
    image: Option<String>,
    base: Option<String>,
    shared: Vec<String>,
    layer: Option<String>,
    mode: Option<LayerMode>,
    deterministic: Option<u64>,
    input: Option<InputSource>,
}

impl WorldOptionsBuilder {
    /// Parses one flag shared by `run` and `snapshot`. Returns `Ok(true)` if the flag was
    /// consumed (advancing `i` to the flag's value) and `Ok(false)` if the caller should handle it.
    fn parse_flag(
        &mut self,
        args: &[String],
        i: &mut usize,
        allow_resume_layer: bool,
    ) -> Result<bool, Usage> {
        match args[*i].as_str() {
            "--image" => {
                *i += 1;
                self.image = Some(
                    args.get(*i)
                        .ok_or_else(|| Usage("--image needs a path".into()))?
                        .clone(),
                );
            }
            "--base" => {
                *i += 1;
                self.base = Some(
                    args.get(*i)
                        .ok_or_else(|| Usage("--base needs a path".into()))?
                        .clone(),
                );
            }
            "--shared" => {
                *i += 1;
                self.shared.push(
                    args.get(*i)
                        .ok_or_else(|| Usage("--shared needs a path".into()))?
                        .clone(),
                );
            }
            flag @ ("--layer" | "--compact-layer" | "--resume-layer") => {
                if flag == "--resume-layer" && !allow_resume_layer {
                    return Err(Usage(
                        "snapshot cannot resume an existing layer; use --layer or --compact-layer"
                            .into(),
                    ));
                }
                if self.layer.is_some() {
                    let message = if allow_resume_layer {
                        "choose one of --layer, --compact-layer and --resume-layer"
                    } else {
                        "choose one of --layer and --compact-layer"
                    };
                    return Err(Usage(message.into()));
                }
                *i += 1;
                self.layer = Some(
                    args.get(*i)
                        .ok_or_else(|| Usage(format!("{flag} needs a path")))?
                        .clone(),
                );
                self.mode = Some(match flag {
                    "--compact-layer" => LayerMode::Compact,
                    "--resume-layer" => LayerMode::Resume,
                    _ => LayerMode::New,
                });
            }
            "--deterministic" => {
                *i += 1;
                self.deterministic = Some(parse_u64_flag("--deterministic", args.get(*i))?);
            }
            flag @ ("--input" | "--input-file") => {
                *i += 1;
                parse_input_flag(&mut self.input, flag, args.get(*i))?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn finish(self, command: &str) -> Result<WorldOptions, Usage> {
        let image = self.image.ok_or_else(|| {
            Usage(format!(
                "{command} needs --image PATH, the poet-vm image of the project"
            ))
        })?;
        Ok(WorldOptions {
            image,
            base: self.base,
            shared: self.shared,
            layer: self.layer,
            mode: self.mode.unwrap_or(LayerMode::New),
            deterministic: self.deterministic,
            input: self.input,
        })
    }
}

pub(crate) fn parse(args: &[String]) -> Result<Request, Usage> {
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
    let mut world = WorldOptionsBuilder::default();
    let mut clone = None;
    let mut checked = None;
    let mut format = Format::Raw;
    let mut saw_separator = false;
    let mut i = 0;
    while i < args.len() {
        if world.parse_flag(args, &mut i, true)? {
            i += 1;
            continue;
        }
        match args[i].as_str() {
            "--clone" => {
                i += 1;
                clone = Some(
                    args.get(i)
                        .ok_or_else(|| Usage("--clone needs a snapshot path".into()))?
                        .clone(),
                );
            }
            "--checked" => {
                i += 1;
                let token = args
                    .get(i)
                    .ok_or_else(|| Usage("--checked needs a file identity token".into()))?;
                checked = Some(
                    Checked::from_str(token)
                        .map_err(|e| Usage(format!("invalid --checked token: {e}")))?,
                );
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
    let world = world.finish("run")?;
    if checked.is_some() && clone.is_none() {
        return Err(Usage("--checked requires --clone PATH".into()));
    }
    let (program, prog_args) = if clone.is_some() {
        if world.layer.is_some() && world.mode == LayerMode::Resume {
            return Err(Usage(
                "--clone cannot use --resume-layer; use --layer or --compact-layer".into(),
            ));
        }
        if world.deterministic.is_some() {
            return Err(Usage(
                "--clone cannot use --deterministic; determinism is set when taking the snapshot"
                    .into(),
            ));
        }
        if saw_separator || i < args.len() {
            return Err(Usage(
                "--clone takes no PROGRAM; it resumes the snapshot's program".into(),
            ));
        }
        (None, Vec::new())
    } else {
        let program = args
            .get(i)
            .ok_or_else(|| Usage("run needs a PROGRAM after `--`".into()))?
            .clone();
        (Some(program), args[i + 1..].to_vec())
    };
    Ok(Request::Run(RunOptions {
        world,
        clone,
        checked,
        format,
        program,
        args: prog_args,
    }))
}

fn parse_snapshot(args: &[String]) -> Result<Request, Usage> {
    let mut world = WorldOptionsBuilder::default();
    let mut out = None;
    let mut json = false;
    let mut i = 0;
    while i < args.len() {
        if world.parse_flag(args, &mut i, false)? {
            i += 1;
            continue;
        }
        match args[i].as_str() {
            "--out" => {
                i += 1;
                out = Some(
                    args.get(i)
                        .ok_or_else(|| Usage("--out needs a path".into()))?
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
                    "unknown flag `{flag}`; try `poet-vm --help`"
                )));
            }
            _ => break,
        }
        i += 1;
    }
    let world = world.finish("snapshot")?;
    let out = out.ok_or_else(|| {
        Usage("snapshot needs --out PATH, the file to write the snapshot to".into())
    })?;
    let program = args
        .get(i)
        .ok_or_else(|| Usage("snapshot needs a PROGRAM after `--`".into()))?
        .clone();
    Ok(Request::Snapshot(SnapshotOptions {
        world,
        out,
        json,
        program,
        args: args[i + 1..].to_vec(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn compact_layer_is_an_explicit_new_layer_only() {
        assert!(matches!(
            parse_run(&split("--image i --compact-layer l -- tool")),
            Ok(Request::Run(RunOptions {
                world: WorldOptions {
                    mode: LayerMode::Compact,
                    ..
                },
                ..
            }))
        ));
        for flag in ["--layer", "--compact-layer", "--resume-layer"] {
            let line = format!("--image i --compact-layer l {flag} other -- tool");
            assert!(parse_run(&split(&line)).is_err());
        }
    }

    #[test]
    fn snapshot_clone_input_and_deterministic_flags_parse_and_validate() {
        assert!(matches!(
            parse(&split(
                "snapshot --image i --out warm.snap --deterministic 42 --input hi --json -- ./p a"
            )),
            Ok(Request::Snapshot(SnapshotOptions {
                world: WorldOptions {
                    deterministic: Some(42),
                    input: Some(InputSource::Inline(ref t)),
                    ..
                },
                json: true,
                ..
            })) if t == "hi"
        ));
        assert!(matches!(
            parse(&split(
                "run --clone warm.snap --image i --input-file payload.bin --json"
            )),
            Ok(Request::Run(RunOptions {
                world: WorldOptions {
                    input: Some(InputSource::File(ref f)),
                    ..
                },
                clone: Some(ref c),
                program: None,
                ..
            })) if c == "warm.snap" && f == "payload.bin"
        ));
        // Invalid combinations, including `--clone` conflicts with `--resume-layer` and
        // `--deterministic`.
        for bad in [
            "snapshot --image i -- ./p",
            "snapshot --out s -- ./p",
            "snapshot --image i --out s --resume-layer l -- ./p",
            "snapshot --image i --out s --deterministic nope -- ./p",
            "run --image i --checked 1:2:3:4:5:6:7 -- ./p",
            "run --clone s --checked invalid --image i",
            "run --clone s --image i -- ./p",
            "run --clone s --image i --resume-layer l",
            "run --clone s --image i --deterministic 7",
            "run --image i --input a --input-file b -- ./p",
            "run --image i --deterministic -1 -- ./p",
        ] {
            assert!(parse(&split(bad)).is_err(), "expected usage error: {bad}");
        }
    }
}
