//! Reusable out-of-process helper runner and macOS hypervisor-entitlement confinement for belljar.
//!
//! On macOS Apple silicon, `Hypervisor.framework` requires the running executable to carry the
//! `com.apple.security.hypervisor` entitlement. Rather than signing an entire host application,
//! downstream projects can ship or stage a signed `belljar-runner` helper binary and talk to it
//! through [`HelperPlatform`], which implements [`belljar::Platform`].
//!
//! # Start here
//!
//! ```no_run
//! use belljar::{Platform, World};
//! use belljar_runner::{entitlement, HelperPlatform};
//!
//! # fn demo(runner_src: &std::path::Path, signed: &std::path::Path, program: Vec<u8>) -> Result<(), Box<dyn std::error::Error>> {
//! entitlement::stage_signed_copy(runner_src, signed)?;
//! let mut platform = HelperPlatform::new(signed)?;
//! let outcome = platform.run(&World::new(program).image("project.img"))?;
//! assert_eq!(outcome.status, 0);
//! # Ok(())
//! # }
//! ```

#![warn(missing_docs)]

pub mod entitlement;
pub mod protocol;

use std::fmt;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

use belljar::{Error, Outcome, Platform, Snapshot, World};
use protocol::{
    EXIT_ENTITLEMENT, EXIT_NO_PLATFORM, EXIT_PROTOCOL, PROTOCOL, Request, Response, decode_request,
    decode_response, encode_request, encode_response, read_frame, write_frame,
};

/// Errors produced when staging, starting, or talking to a helper runner.
#[derive(Debug)]
#[non_exhaustive]
pub enum RunnerError {
    /// This operating system does not support signing or running the helper.
    UnsupportedPlatform,
    /// Staging refused to overwrite an existing destination binary.
    DestinationExists {
        /// The path that already exists.
        path: PathBuf,
    },
    /// `/usr/bin/codesign` failed to sign or verify the helper binary.
    SigningFailed {
        /// The binary path.
        path: PathBuf,
        /// Tool diagnostic.
        detail: String,
    },
    /// The helper binary lacks required macOS entitlements (`com.apple.security.hypervisor` and,
    /// by default, `com.apple.security.app-sandbox`).
    MissingEntitlement {
        /// The helper binary path.
        path: PathBuf,
    },
    /// The helper binary reported that this system has no belljar platform.
    NoPlatform,
    /// The helper binary speaks a different protocol version.
    ProtocolMismatch {
        /// Protocol version expected by the host.
        expected: u32,
        /// Protocol version reported by the helper, if parsed.
        reported: Option<u32>,
    },
    /// The helper process exited unexpectedly.
    RunnerExited {
        /// Exit code if available.
        code: Option<i32>,
        /// Collected stderr message from the helper.
        stderr: String,
    },
    /// Malformed or unexpected frame from the helper.
    Protocol(String),
    /// Underlying I/O error.
    Io {
        /// What operation failed.
        context: String,
        /// OS error.
        source: io::Error,
    },
}

impl fmt::Display for RunnerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunnerError::UnsupportedPlatform => {
                write!(f, "helper signing is only supported on macOS")
            }
            RunnerError::DestinationExists { path } => {
                write!(
                    f,
                    "refusing to overwrite existing runner {}",
                    path.display()
                )
            }
            RunnerError::SigningFailed { path, detail } => {
                write!(f, "codesign failed for {}: {detail}", path.display())
            }
            RunnerError::MissingEntitlement { path } => write!(
                f,
                "runner {} lacks required macOS entitlements (com.apple.security.hypervisor and com.apple.security.app-sandbox)",
                path.display()
            ),
            RunnerError::NoPlatform => write!(f, "no belljar platform on this system"),
            RunnerError::ProtocolMismatch { expected, reported } => match reported {
                Some(got) => write!(
                    f,
                    "runner protocol mismatch: host expects {expected}, runner speaks {got}"
                ),
                None => write!(f, "runner protocol mismatch: host expects {expected}"),
            },
            RunnerError::RunnerExited { code, stderr } => {
                write!(f, "runner exited ({code:?}): {stderr}")
            }
            RunnerError::Protocol(detail) => write!(f, "runner protocol error: {detail}"),
            RunnerError::Io { context, source } => write!(f, "{context}: {source}"),
        }
    }
}

impl std::error::Error for RunnerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            RunnerError::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Runs the helper-side request loop over `reader` and `writer`, forwarding each request to
/// `platform` until clean EOF on `reader`.
pub fn serve<R: Read, W: Write>(
    reader: R,
    writer: W,
    platform: &mut dyn Platform,
) -> Result<(), RunnerError> {
    let mut reader = BufReader::new(reader);
    let mut writer = BufWriter::new(writer);
    while let Some(frame) = read_frame(&mut reader).map_err(|source| RunnerError::Io {
        context: "read runner request".to_string(),
        source,
    })? {
        let req = decode_request(&frame).map_err(|e| RunnerError::Protocol(e.to_string()))?;
        let res = match req {
            Request::Ping => Response::Pong,
            Request::Run(world) => Response::Ran(platform.run(&world)),
            Request::Snapshot { world, path } => {
                Response::Snapshotted(platform.snapshot(&world, &path))
            }
        };
        let encoded = encode_response(&res);
        write_frame(&mut writer, &encoded).map_err(|source| RunnerError::Io {
            context: "write runner response".to_string(),
            source,
        })?;
    }
    Ok(())
}

/// Runs [`serve`] on this process's standard input and standard output.
pub fn serve_stdio(platform: &mut dyn Platform) -> Result<(), RunnerError> {
    let stdin = io::stdin().lock();
    let stdout = io::stdout().lock();
    serve(stdin, stdout, platform)
}

struct LiveChild {
    child: Arc<Mutex<Option<Child>>>,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl Drop for LiveChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// A [`belljar::Platform`] backed by a dedicated out-of-process `belljar-runner` helper binary.
///
/// The host process itself needs no macOS hypervisor entitlement; only the helper binary at
/// `runner` needs `com.apple.security.hypervisor`.
pub struct HelperPlatform {
    runner: PathBuf,
    live: Option<LiveChild>,
}

impl HelperPlatform {
    /// Spawns `runner` and verifies protocol liveness with a `Ping` handshake.
    pub fn new(runner: impl Into<PathBuf>) -> Result<Self, RunnerError> {
        let mut helper = Self {
            runner: runner.into(),
            live: None,
        };
        helper.ensure_live()?;
        Ok(helper)
    }

    /// Returns the path of the helper binary this platform spawns.
    pub fn runner_path(&self) -> &Path {
        &self.runner
    }

    fn ensure_live(&mut self) -> Result<&mut LiveChild, RunnerError> {
        match self.live {
            Some(ref mut live) => Ok(live),
            None => Ok(self.live.insert(spawn_live(&self.runner)?)),
        }
    }

    fn exchange(&mut self, world: &World, req: &Request) -> Result<Response, Error> {
        if world.streams.is_some() {
            return Err(Error::Host {
                call: "helper runner does not forward host streams",
            });
        }
        if world.signals.is_some() {
            return Err(Error::Host {
                call: "helper runner does not forward terminal signals",
            });
        }
        if world
            .cancel
            .as_ref()
            .is_some_and(belljar::Cancel::is_cancelled)
        {
            return Err(Error::Cancelled);
        }
        let remove_layer_on_cancel = !world.resume_layer
            && world
                .layer
                .as_ref()
                .is_some_and(|p| p.symlink_metadata().is_err());

        let live = self.ensure_live().map_err(map_runner_error)?;
        let child_handle = Arc::clone(&live.child);
        let _watch = world.cancel.as_ref().map(|cancel| {
            cancel.watch(move || {
                if let Some(child) = child_handle
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_mut()
                {
                    let _ = child.kill();
                }
            })
        });

        let payload = encode_request(req);
        let io_result = write_frame(&mut live.stdin, &payload)
            .and_then(|()| read_frame(&mut live.stdout))
            .and_then(|opt| {
                opt.ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "runner exited"))
            });

        drop(_watch);

        match io_result {
            Ok(bytes) => decode_response(&bytes).map_err(|_| Error::Host {
                call: "invalid runner response",
            }),
            Err(_) => {
                // Tear down and reap the dead child so subsequent calls respawn cleanly.
                self.live = None;
                if world
                    .cancel
                    .as_ref()
                    .is_some_and(belljar::Cancel::is_cancelled)
                {
                    if remove_layer_on_cancel && let Some(layer) = &world.layer {
                        let _ = std::fs::remove_file(layer);
                    }
                    Err(Error::Cancelled)
                } else {
                    Err(Error::Host {
                        call: "runner connection lost",
                    })
                }
            }
        }
    }
}

impl Platform for HelperPlatform {
    fn run(&mut self, world: &World) -> Result<Outcome, Error> {
        let req = Request::Run(world.clone());
        match self.exchange(world, &req)? {
            Response::Ran(result) => result,
            _ => Err(Error::Host {
                call: "unexpected runner response",
            }),
        }
    }

    fn snapshot(&mut self, world: &World, path: &Path) -> Result<Snapshot, Error> {
        let req = Request::Snapshot {
            world: world.clone(),
            path: path.to_path_buf(),
        };
        match self.exchange(world, &req)? {
            Response::Snapshotted(result) => result,
            _ => Err(Error::Host {
                call: "unexpected runner response",
            }),
        }
    }
}

fn spawn_live(runner: &Path) -> Result<LiveChild, RunnerError> {
    let mut child = Command::new(runner)
        .args(["--protocol", &PROTOCOL.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| RunnerError::Io {
            context: format!("spawn runner {}", runner.display()),
            source,
        })?;

    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| RunnerError::Protocol("helper stdin pipe unavailable".to_string()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| RunnerError::Protocol("helper stdout pipe unavailable".to_string()))?;

    let mut live = LiveChild {
        child: Arc::new(Mutex::new(Some(child))),
        stdin: BufWriter::new(stdin),
        stdout: BufReader::new(stdout),
    };

    let ping = encode_request(&Request::Ping);
    let handshake = write_frame(&mut live.stdin, &ping)
        .and_then(|()| read_frame(&mut live.stdout))
        .and_then(|opt| {
            opt.ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "runner exited"))
        });

    match handshake {
        Ok(bytes) => {
            let res = decode_response(&bytes).map_err(|e| RunnerError::Protocol(e.to_string()))?;
            if !matches!(res, Response::Pong) {
                return Err(RunnerError::Protocol(
                    "expected Pong during runner handshake".to_string(),
                ));
            }
            Ok(live)
        }
        Err(_) => Err(classify_exit(runner, live)),
    }
}

fn map_runner_error(err: RunnerError) -> Error {
    match err {
        RunnerError::NoPlatform | RunnerError::UnsupportedPlatform => Error::NoPlatform,
        _ => Error::Host {
            call: "helper runner unavailable",
        },
    }
}

fn classify_exit(runner: &Path, live: LiveChild) -> RunnerError {
    let mut stderr = String::new();
    let code = if let Some(mut child) = live.child.lock().unwrap_or_else(|e| e.into_inner()).take()
    {
        if let Some(mut err) = child.stderr.take() {
            let _ = err.read_to_string(&mut stderr);
        }
        child.wait().ok().and_then(|s| s.code())
    } else {
        None
    };
    let trimmed = stderr.trim().to_string();
    match code {
        Some(EXIT_ENTITLEMENT) => RunnerError::MissingEntitlement {
            path: runner.to_path_buf(),
        },
        Some(EXIT_NO_PLATFORM) => RunnerError::NoPlatform,
        Some(EXIT_PROTOCOL) => RunnerError::ProtocolMismatch {
            expected: PROTOCOL,
            reported: trimmed.parse::<u32>().ok(),
        },
        other => RunnerError::RunnerExited {
            code: other,
            stderr: trimmed,
        },
    }
}
