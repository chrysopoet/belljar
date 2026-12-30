//! Framed binary wire protocol between [`crate::HelperPlatform`] and the `belljar-runner` helper
//! process.
//!
//! Each frame is a 4-byte little-endian length followed by that many payload bytes, capped at
//! [`MAX_FRAME_LEN`].

use std::io::{self, Read, Write};
use std::num::NonZeroU32;
use std::path::PathBuf;

use belljar::{Checked, Count, Counts, Error, Outcome, Priority, ReadSummary, Snapshot, World};

/// Current protocol version spoken by `belljar-runner` and [`crate::HelperPlatform`].
pub const PROTOCOL: u32 = 1;

/// Maximum payload length of a single frame (64 MiB).
pub const MAX_FRAME_LEN: usize = 64 * 1024 * 1024;

/// Runner exit code for a general runtime or platform failure.
pub const EXIT_FAILED: i32 = 1;
/// Runner exit code for invalid command-line arguments.
pub const EXIT_USAGE: i32 = 2;
/// Runner exit code when `--protocol N` does not match [`PROTOCOL`].
pub const EXIT_PROTOCOL: i32 = 3;
/// Runner exit code when the host has no belljar platform (off macOS Apple silicon).
pub const EXIT_NO_PLATFORM: i32 = 4;
/// Runner exit code when the macOS binary lacks `com.apple.security.hypervisor`.
pub const EXIT_ENTITLEMENT: i32 = 5;

const REQ_PING: u8 = 1;
const REQ_RUN: u8 = 2;
const REQ_SNAPSHOT: u8 = 3;

const RES_PONG: u8 = 1;
const RES_RUN_OK: u8 = 2;
const RES_RUN_ERR: u8 = 3;
const RES_SNAPSHOT_OK: u8 = 4;
const RES_SNAPSHOT_ERR: u8 = 5;

/// A decoded request sent by the host to the helper process.
#[derive(Debug)]
pub enum Request {
    /// Liveness check sent immediately after spawning the helper.
    Ping,
    /// Run a world to completion.
    Run(World),
    /// Run a world until it waits for input and save a snapshot at `path`.
    Snapshot {
        /// The world to snapshot.
        world: World,
        /// Where to write the snapshot file.
        path: PathBuf,
    },
}

/// A decoded response sent by the helper process back to the host.
#[derive(Debug)]
pub enum Response {
    /// Reply to [`Request::Ping`].
    Pong,
    /// Reply to [`Request::Run`].
    Ran(Result<Outcome, Error>),
    /// Reply to [`Request::Snapshot`].
    Snapshotted(Result<Snapshot, Error>),
}

/// Writes one length-prefixed frame to `writer`.
pub fn write_frame<W: Write>(writer: &mut W, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "frame length {} exceeds limit {}",
                payload.len(),
                MAX_FRAME_LEN
            ),
        ));
    }
    let len = payload.len() as u32;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(payload)?;
    writer.flush()
}

/// Reads one length-prefixed frame from `reader`. Returns `Ok(None)` on clean EOF at a frame
/// boundary.
pub fn read_frame<R: Read>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut header = [0u8; 4];
    match reader.read_exact(&mut header) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(header) as usize;
    if len > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame length {len} exceeds limit {MAX_FRAME_LEN}"),
        ));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    Ok(Some(buf))
}

/// Encodes a [`Request`] into bytes.
pub fn encode_request(req: &Request) -> Vec<u8> {
    let mut enc = Encoder::new();
    match req {
        Request::Ping => enc.u8(REQ_PING),
        Request::Run(world) => {
            enc.u8(REQ_RUN);
            encode_world(&mut enc, world);
        }
        Request::Snapshot { world, path } => {
            enc.u8(REQ_SNAPSHOT);
            encode_world(&mut enc, world);
            enc.path(path);
        }
    }
    enc.buf
}

/// Decodes a [`Request`] from frame bytes.
pub fn decode_request(bytes: &[u8]) -> io::Result<Request> {
    let mut dec = Decoder::new(bytes);
    let tag = dec.u8()?;
    let req = match tag {
        REQ_PING => Request::Ping,
        REQ_RUN => Request::Run(decode_world(&mut dec)?),
        REQ_SNAPSHOT => {
            let world = decode_world(&mut dec)?;
            let path = dec.path()?;
            Request::Snapshot { world, path }
        }
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown request tag {other}"),
            ));
        }
    };
    dec.finish()?;
    Ok(req)
}

/// Encodes a [`Response`] into bytes.
pub fn encode_response(res: &Response) -> Vec<u8> {
    let mut enc = Encoder::new();
    match res {
        Response::Pong => enc.u8(RES_PONG),
        Response::Ran(Ok(outcome)) => {
            enc.u8(RES_RUN_OK);
            encode_outcome(&mut enc, outcome);
        }
        Response::Ran(Err(error)) => {
            enc.u8(RES_RUN_ERR);
            encode_error(&mut enc, error);
        }
        Response::Snapshotted(Ok(snapshot)) => {
            enc.u8(RES_SNAPSHOT_OK);
            encode_snapshot(&mut enc, snapshot);
        }
        Response::Snapshotted(Err(error)) => {
            enc.u8(RES_SNAPSHOT_ERR);
            encode_error(&mut enc, error);
        }
    }
    enc.buf
}

/// Decodes a [`Response`] from frame bytes.
pub fn decode_response(bytes: &[u8]) -> io::Result<Response> {
    let mut dec = Decoder::new(bytes);
    let tag = dec.u8()?;
    let res = match tag {
        RES_PONG => Response::Pong,
        RES_RUN_OK => Response::Ran(Ok(decode_outcome(&mut dec)?)),
        RES_RUN_ERR => Response::Ran(Err(decode_error(&mut dec)?)),
        RES_SNAPSHOT_OK => Response::Snapshotted(Ok(decode_snapshot(&mut dec)?)),
        RES_SNAPSHOT_ERR => Response::Snapshotted(Err(decode_error(&mut dec)?)),
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown response tag {other}"),
            ));
        }
    };
    dec.finish()?;
    Ok(res)
}

fn encode_world(enc: &mut Encoder, w: &World) {
    enc.bytes(&w.program);
    enc.opt_bytes(w.program_at.as_deref());
    enc.bytes_vec(&w.args);
    enc.opt_path(w.image.as_deref());
    enc.opt_path(w.base.as_deref());
    enc.u32(w.shared.len() as u32);
    for p in &w.shared {
        enc.path(p);
    }
    enc.opt_path(w.layer.as_deref());
    enc.bool(w.resume_layer);
    enc.bytes(&w.input);
    enc.bytes_vec(&w.env);
    enc.opt_bytes(w.dir.as_deref());
    enc.opt_u64(w.memory);
    enc.opt_u32(w.cpus.map(NonZeroU32::get));
    enc.bytes_vec(&w.read_only);
    enc.opt_path(w.clone_of.as_deref());
    match w.checked {
        Some(c) => {
            enc.bool(true);
            for word in c.words() {
                enc.u64(word);
            }
        }
        None => enc.bool(false),
    }
    enc.opt_u64(w.deterministic);
    enc.u8(match w.priority {
        Priority::Normal => 0,
        Priority::Utility => 1,
        Priority::Background => 2,
    });
}

fn decode_world(dec: &mut Decoder<'_>) -> io::Result<World> {
    let program = dec.bytes()?;
    let program_at = dec.opt_bytes()?;
    let args = dec.bytes_vec()?;
    let image = dec.opt_path()?;
    let base = dec.opt_path()?;
    let shared_len = dec.u32()? as usize;
    let mut shared = Vec::with_capacity(shared_len.min(64));
    for _ in 0..shared_len {
        shared.push(dec.path()?);
    }
    let layer = dec.opt_path()?;
    let resume_layer = dec.bool()?;
    let input = dec.bytes()?;
    let env = dec.bytes_vec()?;
    let dir = dec.opt_bytes()?;
    let memory = dec.opt_u64()?;
    let cpus =
        match dec.opt_u32()? {
            Some(n) => Some(NonZeroU32::new(n).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "cpus must be non-zero")
            })?),
            None => None,
        };
    let read_only = dec.bytes_vec()?;
    let clone_of = dec.opt_path()?;
    let checked = if dec.bool()? {
        let mut words = [0u64; 7];
        for w in &mut words {
            *w = dec.u64()?;
        }
        Some(Checked::from_words(words))
    } else {
        None
    };
    let deterministic = dec.opt_u64()?;
    let priority = match dec.u8()? {
        0 => Priority::Normal,
        1 => Priority::Utility,
        2 => Priority::Background,
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown priority {other}"),
            ));
        }
    };
    let mut world = World::new(program);
    world.program_at = program_at;
    world.args = args;
    world.image = image;
    world.base = base;
    world.shared = shared;
    world.layer = layer;
    world.resume_layer = resume_layer;
    world.input = input;
    world.env = env;
    world.dir = dir;
    world.memory = memory;
    world.cpus = cpus;
    world.read_only = read_only;
    world.clone_of = clone_of;
    world.checked = checked;
    world.deterministic = deterministic;
    world.priority = priority;
    Ok(world)
}

fn encode_outcome(enc: &mut Encoder, o: &Outcome) {
    enc.i32(o.status);
    enc.bytes(&o.output);
    enc.u64(o.exits);
    enc.u64(o.reads.entries);
    enc.u64(o.reads.misses);
    enc.bool(o.reads.incomplete);
    enc.u64(o.elapsed_ticks);
    enc.u64(o.frequency_hz);
    enc.u64(o.spills);
    enc.u64(o.spilled_bytes);
    enc.u64(o.peak_memory);
    match &o.counts {
        Some(counts) => {
            enc.bool(true);
            enc.u32(counts.counters.len() as u32);
            for c in &counts.counters {
                enc.str(c.name);
                enc.str(c.unit);
                enc.u64(c.value);
            }
        }
        None => enc.bool(false),
    }
}

fn decode_outcome(dec: &mut Decoder<'_>) -> io::Result<Outcome> {
    let status = dec.i32()?;
    let output = dec.bytes()?;
    let exits = dec.u64()?;
    let reads = ReadSummary {
        entries: dec.u64()?,
        misses: dec.u64()?,
        incomplete: dec.bool()?,
    };
    let elapsed_ticks = dec.u64()?;
    let frequency_hz = dec.u64()?;
    let spills = dec.u64()?;
    let spilled_bytes = dec.u64()?;
    let peak_memory = dec.u64()?;
    let counts = if dec.bool()? {
        let len = dec.u32()? as usize;
        let mut counters = Vec::with_capacity(len.min(128));
        for _ in 0..len {
            let name = dec.string()?;
            let unit = dec.string()?;
            let value = dec.u64()?;
            if let Some(counter) = belljar_hvf::COUNT_NAMES
                .iter()
                .find(|c| c.name == name && c.unit == unit)
            {
                counters.push(Count {
                    name: counter.name,
                    unit: counter.unit,
                    value,
                });
            }
        }
        Some(Counts { counters })
    } else {
        None
    };
    Ok(Outcome {
        status,
        output,
        exits,
        reads,
        elapsed_ticks,
        frequency_hz,
        spills,
        spilled_bytes,
        peak_memory,
        counts,
    })
}

fn encode_snapshot(enc: &mut Encoder, s: &Snapshot) {
    enc.path(&s.path);
    enc.raw(&s.digest);
    for w in s.checked.words() {
        enc.u64(w);
    }
    enc.u64(s.memory);
    enc.bytes(&s.output);
}

fn decode_snapshot(dec: &mut Decoder<'_>) -> io::Result<Snapshot> {
    let path = dec.path()?;
    let digest = dec.array::<32>()?;
    let mut words = [0u64; 7];
    for w in &mut words {
        *w = dec.u64()?;
    }
    let memory = dec.u64()?;
    let output = dec.bytes()?;
    Ok(Snapshot {
        path,
        digest,
        checked: Checked::from_words(words),
        memory,
        output,
    })
}

fn encode_error(enc: &mut Encoder, e: &Error) {
    match e {
        Error::ImageDamaged { path, reason } => {
            enc.u8(1);
            enc.path(path);
            enc.str(reason);
        }
        Error::ImageBaseMismatch { path } => {
            enc.u8(2);
            enc.path(path);
        }
        Error::ImageSharedMismatch { path } => {
            enc.u8(3);
            enc.path(path);
        }
        Error::ImageTooLarge { len } => {
            enc.u8(4);
            enc.u64(*len);
        }
        Error::ImageUnreadable { path } => {
            enc.u8(5);
            enc.path(path);
        }
        Error::LayerUnwritable { path } => {
            enc.u8(6);
            enc.path(path);
        }
        Error::LayerExists { path } => {
            enc.u8(7);
            enc.path(path);
        }
        Error::LayerRefused { path } => {
            enc.u8(8);
            enc.path(path);
        }
        Error::ProgramUnreadable { path } => {
            enc.u8(9);
            enc.path(path);
        }
        Error::NotAarch64Program { reason } => {
            enc.u8(10);
            enc.str(reason);
        }
        Error::InterpreterNotFound { path } => {
            enc.u8(11);
            enc.str(path);
        }
        Error::ProgramNotFound { path } => {
            enc.u8(12);
            enc.str(path);
        }
        Error::SegmentOutside => enc.u8(13),
        Error::FolderNotFound { path } => {
            enc.u8(14);
            enc.str(path);
        }
        Error::OutOfMemory { limit } => {
            enc.u8(15);
            enc.u64(*limit);
        }
        Error::ReadOnlyPathRefused { path } => {
            enc.u8(16);
            enc.str(path);
        }
        Error::StreamUnusable { stream } => {
            enc.u8(17);
            enc.u8(*stream);
        }
        Error::UnknownCall { nr } => {
            enc.u8(18);
            enc.u64(*nr);
        }
        Error::GuestFault { syndrome, far } => {
            enc.u8(19);
            enc.u64(*syndrome);
            enc.u64(*far);
        }
        Error::Hypervisor { call, code } => {
            enc.u8(20);
            enc.str(call);
            enc.i32(*code);
        }
        Error::Cancelled => enc.u8(21),
        Error::NoPlatform => enc.u8(22),
        Error::NotPaused { status } => {
            enc.u8(23);
            enc.i32(*status);
        }
        Error::SnapshotRefused { reason } => {
            enc.u8(24);
            enc.str(reason);
        }
        Error::SnapshotUnwritable { path } => {
            enc.u8(25);
            enc.path(path);
        }
        Error::SnapshotUnreadable { path } => {
            enc.u8(26);
            enc.path(path);
        }
        Error::SnapshotDamaged { path, reason } => {
            enc.u8(27);
            enc.path(path);
            enc.str(reason);
        }
        Error::SnapshotMismatch { what } => {
            enc.u8(28);
            enc.str(what);
        }
        Error::SnapshotOutdated { what } => {
            enc.u8(29);
            enc.str(what);
        }
        Error::Host { call } => {
            enc.u8(30);
            enc.str(call);
        }
    }
}

fn decode_error(dec: &mut Decoder<'_>) -> io::Result<Error> {
    let tag = dec.u8()?;
    Ok(match tag {
        1 => Error::ImageDamaged {
            path: dec.path()?,
            reason: dec.string()?,
        },
        2 => Error::ImageBaseMismatch { path: dec.path()? },
        3 => Error::ImageSharedMismatch { path: dec.path()? },
        4 => Error::ImageTooLarge { len: dec.u64()? },
        5 => Error::ImageUnreadable { path: dec.path()? },
        6 => Error::LayerUnwritable { path: dec.path()? },
        7 => Error::LayerExists { path: dec.path()? },
        8 => Error::LayerRefused { path: dec.path()? },
        9 => Error::ProgramUnreadable { path: dec.path()? },
        10 => Error::NotAarch64Program {
            reason: intern_static(&dec.string()?, "not a supported aarch64 Linux ELF"),
        },
        11 => Error::InterpreterNotFound {
            path: dec.string()?,
        },
        12 => Error::ProgramNotFound {
            path: dec.string()?,
        },
        13 => Error::SegmentOutside,
        14 => Error::FolderNotFound {
            path: dec.string()?,
        },
        15 => Error::OutOfMemory { limit: dec.u64()? },
        16 => Error::ReadOnlyPathRefused {
            path: dec.string()?,
        },
        17 => Error::StreamUnusable { stream: dec.u8()? },
        18 => Error::UnknownCall { nr: dec.u64()? },
        19 => Error::GuestFault {
            syndrome: dec.u64()?,
            far: dec.u64()?,
        },
        20 => Error::Hypervisor {
            call: intern_static(&dec.string()?, "hypervisor"),
            code: dec.i32()?,
        },
        21 => Error::Cancelled,
        22 => Error::NoPlatform,
        23 => Error::NotPaused { status: dec.i32()? },
        24 => Error::SnapshotRefused {
            reason: intern_static(&dec.string()?, "snapshot refused by runner"),
        },
        25 => Error::SnapshotUnwritable { path: dec.path()? },
        26 => Error::SnapshotUnreadable { path: dec.path()? },
        27 => Error::SnapshotDamaged {
            path: dec.path()?,
            reason: dec.string()?,
        },
        28 => Error::SnapshotMismatch {
            what: intern_static(&dec.string()?, "snapshot mismatch"),
        },
        29 => Error::SnapshotOutdated {
            what: intern_static(&dec.string()?, "snapshot outdated"),
        },
        30 => Error::Host {
            call: intern_static(&dec.string()?, "runner host call"),
        },
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown error tag {other}"),
            ));
        }
    })
}

/// Maps well-known static error reasons/calls from `belljar` and `belljar-hvf` back to `&'static str`
/// without leaking memory on arbitrary wire strings.
fn intern_static(value: &str, fallback: &'static str) -> &'static str {
    const KNOWN: &[&str] = &[
        "no image",
        "a clone is not kept again",
        "a snapshot cannot resume an existing layer",
        "a world with streams of its caller",
        "the ring is on",
        "a clone cannot resume an existing layer",
        "a clone goes on with its snapshot's program, streams, environment, folder, memory and processors",
        "a clone inherits its snapshot's mode and random stream",
        "a sibling thread is running",
        "hv_vm_create",
        "hv_vm_map",
        "hv_vm_unmap",
        "hv_vcpu_create",
        "hv_vcpu_run",
        "not an ELF file",
        "not 64-bit little-endian",
        "not aarch64",
        "not executable",
        "the image",
        "the sentry",
        "the snapshot version",
        "the processor features",
        "the pool size",
    ];
    KNOWN
        .iter()
        .copied()
        .find(|&k| k == value)
        .unwrap_or(fallback)
}

struct Encoder {
    buf: Vec<u8>,
}

impl Encoder {
    fn new() -> Self {
        Self { buf: Vec::new() }
    }

    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }

    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn raw(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.u32(bytes.len() as u32);
        self.buf.extend_from_slice(bytes);
    }

    fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }

    fn opt_bytes(&mut self, b: Option<&[u8]>) {
        match b {
            Some(bytes) => {
                self.bool(true);
                self.bytes(bytes);
            }
            None => self.bool(false),
        }
    }

    fn bytes_vec(&mut self, list: &[Vec<u8>]) {
        self.u32(list.len() as u32);
        for item in list {
            self.bytes(item);
        }
    }

    fn opt_u32(&mut self, v: Option<u32>) {
        match v {
            Some(n) => {
                self.bool(true);
                self.u32(n);
            }
            None => self.bool(false),
        }
    }

    fn opt_u64(&mut self, v: Option<u64>) {
        match v {
            Some(n) => {
                self.bool(true);
                self.u64(n);
            }
            None => self.bool(false),
        }
    }

    fn path(&mut self, p: &std::path::Path) {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            self.bytes(p.as_os_str().as_bytes());
        }
        #[cfg(not(unix))]
        {
            self.bytes(p.to_string_lossy().as_bytes());
        }
    }

    fn opt_path(&mut self, p: Option<&std::path::Path>) {
        match p {
            Some(path) => {
                self.bool(true);
                self.path(path);
            }
            None => self.bool(false),
        }
    }
}

struct Decoder<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "frame offset overflow"))?;
        if end > self.buf.len() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated frame",
            ));
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let mut out = [0u8; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn bool(&mut self) -> io::Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid bool {other}"),
            )),
        }
    }

    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.array::<4>()?))
    }

    fn i32(&mut self) -> io::Result<i32> {
        Ok(i32::from_le_bytes(self.array::<4>()?))
    }

    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.array::<8>()?))
    }

    fn bytes(&mut self) -> io::Result<Vec<u8>> {
        let len = self.u32()? as usize;
        Ok(self.take(len)?.to_vec())
    }

    fn string(&mut self) -> io::Result<String> {
        let bytes = self.bytes()?;
        String::from_utf8(bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("invalid UTF-8: {e}")))
    }

    fn opt_bytes(&mut self) -> io::Result<Option<Vec<u8>>> {
        if self.bool()? {
            Ok(Some(self.bytes()?))
        } else {
            Ok(None)
        }
    }

    fn bytes_vec(&mut self) -> io::Result<Vec<Vec<u8>>> {
        let len = self.u32()? as usize;
        let mut out = Vec::with_capacity(len.min(1024));
        for _ in 0..len {
            out.push(self.bytes()?);
        }
        Ok(out)
    }

    fn opt_u32(&mut self) -> io::Result<Option<u32>> {
        if self.bool()? {
            Ok(Some(self.u32()?))
        } else {
            Ok(None)
        }
    }

    fn opt_u64(&mut self) -> io::Result<Option<u64>> {
        if self.bool()? {
            Ok(Some(self.u64()?))
        } else {
            Ok(None)
        }
    }

    fn path(&mut self) -> io::Result<PathBuf> {
        let bytes = self.bytes()?;
        #[cfg(unix)]
        {
            use std::ffi::OsString;
            use std::os::unix::ffi::OsStringExt;
            Ok(PathBuf::from(OsString::from_vec(bytes)))
        }
        #[cfg(not(unix))]
        {
            let text = String::from_utf8(bytes).map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid path UTF-8: {e}"),
                )
            })?;
            Ok(PathBuf::from(text))
        }
    }

    fn opt_path(&mut self) -> io::Result<Option<PathBuf>> {
        if self.bool()? {
            Ok(Some(self.path()?))
        } else {
            Ok(None)
        }
    }

    fn finish(&self) -> io::Result<()> {
        if self.pos != self.buf.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("trailing {} bytes in frame", self.buf.len() - self.pos),
            ));
        }
        Ok(())
    }
}
