//! The FSEvents calls, through CoreServices and libdispatch, with no crate between.

use std::ffi::c_void;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use poet_vm_image::journal::JournalError;

use crate::{Event, flags};

type CFRef = *const c_void;
type FSEventStreamRef = *mut c_void;
type DispatchQueue = *mut c_void;

#[repr(C)]
struct CFUUIDBytes([u8; 16]);

#[repr(C)]
struct StreamContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}

type Callback = extern "C" fn(
    stream: FSEventStreamRef,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flags: *const u32,
    ids: *const u64,
);

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventsGetCurrentEventId() -> u64;
    fn FSEventsCopyUUIDForDevice(dev: i32) -> CFRef;
    fn FSEventStreamCreate(
        allocator: CFRef,
        callback: Callback,
        context: *mut StreamContext,
        paths: CFRef,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> FSEventStreamRef;
    fn FSEventStreamSetDispatchQueue(stream: FSEventStreamRef, queue: DispatchQueue);
    fn FSEventStreamStart(stream: FSEventStreamRef) -> u8;
    fn FSEventStreamStop(stream: FSEventStreamRef);
    fn FSEventStreamInvalidate(stream: FSEventStreamRef);
    fn FSEventStreamRelease(stream: FSEventStreamRef);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFUUIDGetUUIDBytes(uuid: CFRef) -> CFUUIDBytes;
    fn CFRelease(cf: CFRef);
    fn CFStringCreateWithBytes(
        alloc: CFRef,
        bytes: *const u8,
        len: isize,
        encoding: u32,
        external: u8,
    ) -> CFRef;
    fn CFArrayCreate(
        alloc: CFRef,
        values: *const CFRef,
        n: isize,
        callbacks: *const c_void,
    ) -> CFRef;
    static kCFTypeArrayCallBacks: c_void;
}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const u8, attr: *const c_void) -> DispatchQueue;
    fn dispatch_release(object: *mut c_void);
    fn dispatch_sync_f(
        queue: DispatchQueue,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
}

extern "C" fn nothing(_: *mut c_void) {}

const UTF8: u32 = 0x0800_0100;
const NO_DEFER: u32 = 0x2;

/// The volume's journal UUID and the current event ID, taken in that order.
pub fn now(root: &Path) -> Result<([u8; 16], u64), JournalError> {
    let dev = std::fs::metadata(root)
        .map_err(|e| JournalError {
            detail: format!("{}: {e}", root.display()),
        })?
        .dev() as i32;
    // SAFETY: plain calls; a returned UUID is released once.
    let uuid = unsafe {
        let u = FSEventsCopyUUIDForDevice(dev);
        if u.is_null() {
            return Err(JournalError {
                detail: "the volume keeps no FSEvents journal".into(),
            });
        }
        let bytes = CFUUIDGetUUIDBytes(u).0;
        CFRelease(u);
        bytes
    };
    // SAFETY: a plain call with no arguments.
    let id = unsafe { FSEventsGetCurrentEventId() };
    Ok((uuid, id))
}

struct Collect {
    events: Vec<Event>,
    done: mpsc::Sender<Vec<Event>>,
    finished: bool,
}

extern "C" fn callback(
    _stream: FSEventStreamRef,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flag_list: *const u32,
    _ids: *const u64,
) {
    // SAFETY: `info` is the `Collect` that `replay` owns until the stream is released, and the
    // stream calls back on its one serial queue; `paths` holds `count` C strings and `flag_list`
    // `count` flags, as FSEvents documents for a stream made without CF types.
    unsafe {
        let c = &mut *(info as *mut Collect);
        if c.finished {
            return;
        }
        let paths = paths as *const *const std::ffi::c_char;
        for i in 0..count {
            let path = std::ffi::CStr::from_ptr(*paths.add(i)).to_bytes().to_vec();
            let f = *flag_list.add(i);
            c.events.push(Event { path, flags: f });
            if f & flags::HISTORY_DONE != 0 {
                c.finished = true;
                let _ = c.done.send(std::mem::take(&mut c.events));
                return;
            }
        }
    }
}

/// The events under `root` since the event `since`, up to the end of the history; `None` when the
/// replay does not finish within `limit` or cannot start.
pub fn replay(root: &Path, since: u64, limit: Duration) -> Option<Vec<Event>> {
    let bytes = root.as_os_str().as_bytes();
    let (tx, rx) = mpsc::channel();
    let collect = Box::into_raw(Box::new(Collect {
        events: Vec::new(),
        done: tx,
        finished: false,
    }));
    let mut context = StreamContext {
        version: 0,
        info: collect as *mut c_void,
        retain: std::ptr::null(),
        release: std::ptr::null(),
        copy_description: std::ptr::null(),
    };
    // SAFETY: every object made here is released here, after the stream is stopped and
    // invalidated, so the callback never runs after `collect` is freed.
    unsafe {
        let s = CFStringCreateWithBytes(
            std::ptr::null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            UTF8,
            0,
        );
        if s.is_null() {
            drop(Box::from_raw(collect));
            return None;
        }
        let paths = CFArrayCreate(
            std::ptr::null(),
            &s,
            1,
            &kCFTypeArrayCallBacks as *const c_void,
        );
        CFRelease(s);
        let stream = FSEventStreamCreate(
            std::ptr::null(),
            callback,
            &mut context,
            paths,
            since,
            0.0,
            NO_DEFER,
        );
        CFRelease(paths);
        if stream.is_null() {
            drop(Box::from_raw(collect));
            return None;
        }
        let queue =
            dispatch_queue_create(c"poet-vm-fsevents".as_ptr() as *const u8, std::ptr::null());
        FSEventStreamSetDispatchQueue(stream, queue);
        let started = FSEventStreamStart(stream) != 0;
        // No flush here: FSEventStreamFlushSync blocks until the whole history since `since` is
        // delivered, which took 96 s from event 0, so the limit would never apply (ADR k7qa).
        let got = if started {
            rx.recv_timeout(limit).ok()
        } else {
            None
        };
        if started {
            FSEventStreamStop(stream);
        }
        FSEventStreamInvalidate(stream);
        FSEventStreamRelease(stream);
        // Wait out a callback already running on the queue before `collect` is freed.
        dispatch_sync_f(queue, std::ptr::null_mut(), nothing);
        dispatch_release(queue);
        drop(Box::from_raw(collect));
        got
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A replay from event 0 scans the volume's whole history, which took 21 s on a Mac with three
    /// weeks of it; with a limit of half a second it must answer near the limit, whatever the
    /// history holds. A regression test: the replay once flushed the stream first, which blocked
    /// until the whole history was delivered, so the limit never applied.
    #[test]
    fn a_replay_stops_at_its_limit() {
        let dir =
            std::env::temp_dir().join(format!("poet-vm-fsevents-limit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let t = std::time::Instant::now();
        let _ = replay(&dir, 0, Duration::from_millis(500));
        let took = t.elapsed();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(
            took < Duration::from_secs(3),
            "the replay stopped after {took:?}"
        );
    }
}
