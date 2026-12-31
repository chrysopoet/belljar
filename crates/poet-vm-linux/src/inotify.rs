//! inotify: `inotify_init1`, `inotify_add_watch` and `inotify_rm_watch`. A watch names
//! an entry by its number, the image's or the layer's, as Linux names an inode, so it follows a
//! rename. Events come from the world's own changes to its layer, which call [`Sentry::notify`].
//!
//! The watches and the instances' queues are bytes of a block the memory gives
//! ([`Memory::watch_area`]), backed at the first `inotify_init1`; every byte pattern is valid. The
//! instances' lengths and their next `wd` are in the sentry, so `poll` and epoll read them without
//! the block.

use poet_vm_image::Number;

use crate::fd::{O_CLOEXEC, O_NONBLOCK};
use crate::{Memory, Sentry, Slot, Step, errno, nr};

/// The inotify instances a world may have at once.
pub const INOTIFY_INSTANCES: usize = 32;
/// The watches of every instance of a world together, Linux's default for a user.
pub const INOTIFY_WATCHES: usize = 8192;
/// The bytes of events an instance holds before it overflows.
pub const INOTIFY_QUEUE: usize = 32 << 10;
/// One watch in the area: its number, its mask, its `wd`, its instance and whether it is used.
const WATCH_LEN: usize = 16;
/// Where the queues start in the area, after the watches.
const QUEUES: usize = INOTIFY_WATCHES * WATCH_LEN;
/// The bytes [`Memory::watch_area`] gives: the watches, then a queue for each instance.
pub const INOTIFY_AREA: usize = QUEUES + INOTIFY_INSTANCES * INOTIFY_QUEUE;

/// The events and flags of a mask.
pub(crate) const IN_MODIFY: u32 = 0x2;
pub(crate) const IN_ATTRIB: u32 = 0x4;
pub(crate) const IN_CLOSE_WRITE: u32 = 0x8;
pub(crate) const IN_MOVED_FROM: u32 = 0x40;
pub(crate) const IN_MOVED_TO: u32 = 0x80;
pub(crate) const IN_CREATE: u32 = 0x100;
pub(crate) const IN_DELETE: u32 = 0x200;
pub(crate) const IN_DELETE_SELF: u32 = 0x400;
pub(crate) const IN_MOVE_SELF: u32 = 0x800;
const IN_Q_OVERFLOW: u32 = 0x4000;
const IN_IGNORED: u32 = 0x8000;
const IN_ONLYDIR: u32 = 0x0100_0000;
const IN_DONT_FOLLOW: u32 = 0x0200_0000;
const IN_EXCL_UNLINK: u32 = 0x0400_0000;
const IN_MASK_CREATE: u32 = 0x1000_0000;
const IN_MASK_ADD: u32 = 0x2000_0000;
const IN_ISDIR: u32 = 0x4000_0000;
const IN_ONESHOT: u32 = 0x8000_0000;
/// Every event a watch may ask for.
const IN_ALL_EVENTS: u32 = 0xfff;
/// A record's fixed part: `wd`, `mask`, `cookie`, `len`.
const EVENT_LEN: usize = 16;
/// The longest name, as on Linux, and its record padded.
const NAME_MAX: usize = 255;
const RECORD_MAX: usize = EVENT_LEN + (NAME_MAX + 1).next_multiple_of(EVENT_LEN);
/// Too many open files: every instance is in use.
const EMFILE: i64 = 24;
/// `ioctl` on a descriptor that is not a terminal, and the one it answers.
const ENOTTY: i64 = 25;
const FIONREAD: u64 = 0x541B;
/// The bits of the filter of watched numbers.
const FILTER_BITS: usize = 1024;

/// An instance's queue, as the sentry keeps it.
#[derive(Clone, Copy)]
struct Queue {
    /// The bytes of events waiting.
    len: u32,
    /// The offset of the last event not yet read, plus one; 0 for none.
    last: u32,
    /// Moves on with every event, for an edge-triggered epoll entry.
    seq: u32,
    /// The `wd` the next new watch gets.
    next_wd: i32,
}

/// The sentry's part of inotify: which instances are used, their queues, and what is watched.
pub(crate) struct Inotify {
    /// The instances in use, a bit each.
    used: u32,
    queues: [Queue; INOTIFY_INSTANCES],
    /// The watches in use, so a world with none pays one test for a change.
    watches: u32,
    /// One past the highest watch in use: a scan stops there.
    top: u32,
    /// A bit for each watched number modulo [`FILTER_BITS`]: a change whose numbers have no bit
    /// set looks at no watch. Bits are cleared only when no watch is left.
    filter: [u64; FILTER_BITS / 64],
    /// The cookie of the last rename.
    cookie: u32,
}

impl Inotify {
    pub(crate) const fn new() -> Inotify {
        Inotify {
            used: 0,
            queues: [Queue {
                len: 0,
                last: 0,
                seq: 0,
                next_wd: 1,
            }; INOTIFY_INSTANCES],
            watches: 0,
            top: 0,
            filter: [0; FILTER_BITS / 64],
            cookie: 0,
        }
    }

    fn filter_holds(&self, number: Number) -> bool {
        let bit = number as usize % FILTER_BITS;
        self.filter[bit / 64] & (1 << (bit % 64)) != 0
    }

    fn filter_add(&mut self, number: Number) {
        let bit = number as usize % FILTER_BITS;
        self.filter[bit / 64] |= 1 << (bit % 64);
    }
}

/// One watch, read from the area.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Watch {
    number: Number,
    mask: u32,
    wd: i32,
    inst: u8,
    used: bool,
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn watch_at(area: &[u8], i: usize) -> Watch {
    let at = i * WATCH_LEN;
    Watch {
        number: u32_at(area, at),
        mask: u32_at(area, at + 4),
        wd: u32_at(area, at + 8) as i32,
        inst: area[at + 12],
        used: area[at + 13] != 0,
    }
}

fn put_watch(area: &mut [u8], i: usize, w: Watch) {
    let at = i * WATCH_LEN;
    area[at..at + 4].copy_from_slice(&w.number.to_le_bytes());
    area[at + 4..at + 8].copy_from_slice(&w.mask.to_le_bytes());
    area[at + 8..at + 12].copy_from_slice(&w.wd.to_le_bytes());
    area[at + 12] = w.inst;
    area[at + 13] = u8::from(w.used);
}

/// The record of one event into `out`; gives its length.
fn record(out: &mut [u8; RECORD_MAX], wd: i32, mask: u32, cookie: u32, name: &[u8]) -> usize {
    let len = if name.is_empty() {
        0
    } else {
        (name.len() + 1).next_multiple_of(EVENT_LEN)
    };
    out[..4].copy_from_slice(&wd.to_le_bytes());
    out[4..8].copy_from_slice(&mask.to_le_bytes());
    out[8..12].copy_from_slice(&cookie.to_le_bytes());
    out[12..16].copy_from_slice(&(len as u32).to_le_bytes());
    out[EVENT_LEN..EVENT_LEN + len].fill(0);
    out[EVENT_LEN..EVENT_LEN + name.len()].copy_from_slice(name);
    EVENT_LEN + len
}

/// What the path of an event names: its folder's path and its own name.
fn split(path: &[u8]) -> (&[u8], &[u8]) {
    match path.iter().rposition(|&b| b == b'/') {
        Some(i) => (&path[..i], &path[i + 1..]),
        None => (&[], path),
    }
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// Answers `inotify_init1`, `inotify_add_watch` and `inotify_rm_watch`, or `None` for any
    /// other call.
    pub(crate) fn inotify_call(&mut self, nr: u64, a: [u64; 6]) -> Option<Step> {
        Some(Step::Return(match nr {
            nr::INOTIFY_INIT1 => self.inotify_init1(a[0]),
            nr::INOTIFY_ADD_WATCH => self.inotify_add_watch(a[0], a[1], a[2] as u32),
            nr::INOTIFY_RM_WATCH => self.inotify_rm_watch(a[0], a[1] as i32),
            _ => return None,
        }))
    }

    /// Whether any watch is in use: a change notifies only then.
    #[inline(always)]
    pub(crate) fn watching(&self) -> bool {
        self.inotify.watches != 0
    }

    fn inotify_init1(&mut self, init_flags: u64) -> i64 {
        if init_flags & !(O_NONBLOCK | O_CLOEXEC) != 0 {
            return -errno::EINVAL;
        }
        let free = !self.inotify.used;
        if free == 0 {
            return -EMFILE;
        }
        if self.mem.watch_area().is_none() {
            return -errno::ENOMEM;
        }
        let i = free.trailing_zeros() as usize;
        let fd = match self.install(Slot::Inotify(i as u8)) {
            Ok(fd) => fd,
            Err(e) => return -e,
        };
        self.inotify.used |= 1 << i;
        let seq = self.inotify.queues[i].seq;
        self.inotify.queues[i] = Queue {
            len: 0,
            last: 0,
            seq: seq.wrapping_add(1),
            next_wd: 1,
        };
        if init_flags & O_NONBLOCK != 0
            && let Some(d) = self.desc_index(fd as u64)
            && let Some(desc) = self.desc_at_mut(d)
        {
            desc.nonblock = true;
        }
        self.mark_cloexec(fd as i64, init_flags & O_CLOEXEC != 0);
        fd as i64
    }

    /// The instance `fd` names, `EBADF` for no descriptor and `EINVAL` for another kind.
    fn instance(&self, fd: u64) -> Result<usize, i64> {
        match self.slot(fd)? {
            Slot::Inotify(i) => Ok(usize::from(i)),
            _ => Err(errno::EINVAL),
        }
    }

    /// The number of the entry at the program's path `addr`, from the working folder, and
    /// whether it is a folder.
    fn watched_entry(&self, addr: u64, follow: bool) -> Result<(Number, bool), i64> {
        if self.layer.is_some() {
            let mut path = crate::layer::PathBuf::root();
            let raw = self.path(addr)?;
            let found = self.lookup_raw_in_layer(crate::flags::AT_FDCWD, raw, follow, &mut path)?;
            let st = found.stat.ok_or(errno::ENOENT)?;
            return Ok((st.number, st.kind == poet_vm_image::Kind::Folder));
        }
        let raw = self.path(addr)?;
        let from = self.cwd_number()?;
        let last = if follow {
            poet_vm_image::Last::Follow
        } else {
            poet_vm_image::Last::NoFollow
        };
        let entry = self.lookup(from, raw, last)?;
        Ok((entry.number(), entry.kind() == poet_vm_image::Kind::Folder))
    }

    fn inotify_add_watch(&mut self, fd: u64, addr: u64, mask: u32) -> i64 {
        let inst = match self.instance(fd) {
            Ok(i) => i,
            Err(e) => return -e,
        };
        if mask & IN_ALL_EVENTS == 0
            || mask & (IN_MASK_ADD | IN_MASK_CREATE) == IN_MASK_ADD | IN_MASK_CREATE
        {
            return -errno::EINVAL;
        }
        let (number, folder) = match self.watched_entry(addr, mask & IN_DONT_FOLLOW == 0) {
            Ok(found) => found,
            Err(e) => return -e,
        };
        if mask & IN_ONLYDIR != 0 && !folder {
            return -errno::ENOTDIR;
        }
        let kept = mask & (IN_ALL_EVENTS | IN_ONESHOT | IN_EXCL_UNLINK);
        let top = self.inotify.top as usize;
        let Some(area) = self.mem.watch_area() else {
            return -errno::ENOMEM;
        };
        let mut free = None;
        for i in 0..top {
            let w = watch_at(area, i);
            if !w.used {
                free = free.or(Some(i));
                continue;
            }
            if usize::from(w.inst) == inst && w.number == number {
                if mask & IN_MASK_CREATE != 0 {
                    return -errno::EEXIST;
                }
                let mask = if mask & IN_MASK_ADD != 0 {
                    w.mask | kept
                } else {
                    kept
                };
                put_watch(area, i, Watch { mask, ..w });
                return i64::from(w.wd);
            }
        }
        let i = match free {
            Some(i) => i,
            None if top < INOTIFY_WATCHES => top,
            None => return -errno::ENOSPC,
        };
        let wd = self.inotify.queues[inst].next_wd;
        put_watch(
            area,
            i,
            Watch {
                number,
                mask: kept,
                wd,
                inst: inst as u8,
                used: true,
            },
        );
        self.inotify.queues[inst].next_wd = wd.checked_add(1).unwrap_or(1);
        self.inotify.watches += 1;
        self.inotify.top = self.inotify.top.max(i as u32 + 1);
        self.inotify.filter_add(number);
        i64::from(wd)
    }

    fn inotify_rm_watch(&mut self, fd: u64, wd: i32) -> i64 {
        let inst = match self.instance(fd) {
            Ok(i) => i,
            Err(e) => return -e,
        };
        let top = self.inotify.top as usize;
        let Some(area) = self.mem.watch_area() else {
            return -errno::EINVAL;
        };
        let found = (0..top).find(|&i| {
            let w = watch_at(area, i);
            w.used && usize::from(w.inst) == inst && w.wd == wd
        });
        match found {
            Some(i) => {
                self.end_watch(i, true);
                0
            }
            None => -errno::EINVAL,
        }
    }

    /// Ends watch `i`, with `IN_IGNORED` to its instance when `tell`.
    fn end_watch(&mut self, i: usize, tell: bool) {
        let Some(area) = self.mem.watch_area() else {
            return;
        };
        let w = watch_at(area, i);
        put_watch(area, i, Watch { used: false, ..w });
        self.inotify.watches -= 1;
        if self.inotify.watches == 0 {
            self.inotify.top = 0;
            self.inotify.filter = [0; FILTER_BITS / 64];
        }
        if tell {
            self.queue_event(usize::from(w.inst), w.wd, IN_IGNORED, 0, &[]);
        }
    }

    /// A change of the entry at `path` (the layer's path), whose number is `number`: `child` goes
    /// to a watch on its folder, with its name, and `own` to a watch on the entry itself. An
    /// `own` of `IN_DELETE_SELF` ends the entry's watches with `IN_IGNORED`.
    pub(crate) fn notify(
        &mut self,
        path: &[u8],
        number: Number,
        folder: bool,
        child: u32,
        own: u32,
        cookie: u32,
    ) {
        if !self.watching() {
            return;
        }
        let (parent_path, name) = split(path);
        let parent = if child != 0 && !path.is_empty() {
            self.layer_stat(parent_path).map(|st| st.number)
        } else {
            None
        };
        let parent = parent.filter(|&p| self.inotify.filter_holds(p));
        let own_watched = own != 0 && self.inotify.filter_holds(number);
        if parent.is_none() && !own_watched {
            return;
        }
        let isdir = if folder { IN_ISDIR } else { 0 };
        let top = self.inotify.top as usize;
        for i in 0..top {
            let Some(area) = self.mem.watch_area() else {
                return;
            };
            let w = watch_at(area, i);
            if !w.used {
                continue;
            }
            // Only a rename's two events about a name carry its cookie.
            let (event, event_cookie, event_name) =
                if Some(w.number) == parent && w.mask & child != 0 {
                    (child | isdir, cookie, name)
                } else if own_watched && w.number == number && w.mask & own != 0 {
                    let dir = if own & (IN_DELETE_SELF | IN_MOVE_SELF) != 0 {
                        0
                    } else {
                        isdir
                    };
                    (own | dir, 0, &[][..])
                } else {
                    continue;
                };
            self.queue_event(usize::from(w.inst), w.wd, event, event_cookie, event_name);
            if w.mask & IN_ONESHOT != 0 {
                self.end_watch(i, true);
            }
        }
        if own & IN_DELETE_SELF != 0 && own_watched {
            self.end_watches_of(number);
        }
    }

    /// The entry `number` is gone: each watch on it ends with `IN_IGNORED`, whether or not it
    /// asked for `IN_DELETE_SELF`.
    fn end_watches_of(&mut self, number: Number) {
        let top = self.inotify.top as usize;
        for i in 0..top {
            let Some(area) = self.mem.watch_area() else {
                return;
            };
            let w = watch_at(area, i);
            if w.used && w.number == number {
                self.end_watch(i, true);
            }
        }
    }

    /// The cookie that ties a rename's two events.
    pub(crate) fn next_cookie(&mut self) -> u32 {
        self.inotify.cookie = self.inotify.cookie.wrapping_add(1).max(1);
        self.inotify.cookie
    }

    /// Queues one event for instance `inst`: merged with the last one not yet read when equal, and
    /// an overflow when the queue is full.
    fn queue_event(&mut self, inst: usize, wd: i32, mask: u32, cookie: u32, name: &[u8]) {
        let mut buf = [0u8; RECORD_MAX];
        let n = record(
            &mut buf,
            wd,
            mask,
            cookie,
            &name[..name.len().min(NAME_MAX)],
        );
        let q = self.inotify.queues[inst];
        let base = QUEUES + inst * INOTIFY_QUEUE;
        let Some(area) = self.mem.watch_area() else {
            return;
        };
        let queue = &mut area[base..base + INOTIFY_QUEUE];
        let last = (q.last as usize).checked_sub(1);
        let same = |queue: &[u8], at: usize, rec: &[u8]| queue.get(at..at + rec.len()) == Some(rec);
        if let Some(at) = last
            && same(queue, at, &buf[..n])
        {
            return;
        }
        let len = q.len as usize;
        let (rec, n) = if len + n + EVENT_LEN <= INOTIFY_QUEUE {
            (buf, n)
        } else {
            // Full: one overflow, kept as the last event so another merges with it.
            let mut over = [0u8; RECORD_MAX];
            let m = record(&mut over, -1, IN_Q_OVERFLOW, 0, &[]);
            if last.is_some_and(|at| same(queue, at, &over[..m])) || len + m > INOTIFY_QUEUE {
                return;
            }
            (over, m)
        };
        queue[len..len + n].copy_from_slice(&rec[..n]);
        let q = &mut self.inotify.queues[inst];
        q.last = len as u32 + 1;
        q.len = (len + n) as u32;
        q.seq = q.seq.wrapping_add(1);
        self.any_changed();
    }

    /// Whether instance `inst` holds an event, for `poll` and epoll.
    pub(crate) fn inotify_ready(&self, inst: u8) -> bool {
        self.inotify.queues[usize::from(inst)].len != 0
    }

    /// Instance `inst`'s change counter, for an edge-triggered epoll entry.
    pub(crate) fn inotify_seq(&self, inst: u8) -> u32 {
        self.inotify.queues[usize::from(inst)].seq
    }

    /// A call on an inotify instance.
    pub(crate) fn on_inotify(
        &mut self,
        inst: usize,
        nonblock: bool,
        nr: u64,
        a: [u64; 6],
    ) -> Option<Step> {
        Some(match nr {
            nr::READ => self.inotify_read(inst, nonblock, a[1], a[2]),
            nr::IOCTL if a[1] == FIONREAD => {
                let len = self.inotify.queues[inst].len;
                match self.mem.bytes_mut(a[2], 4) {
                    Some(out) => {
                        out.copy_from_slice(&len.to_le_bytes());
                        Step::Return(0)
                    }
                    None => Step::Return(-errno::EFAULT),
                }
            }
            nr::IOCTL => Step::Return(-ENOTTY),
            nr::WRITE | nr::WRITEV | nr::RECVFROM | nr::SENDTO => Step::Return(-errno::EINVAL),
            nr::RECVMSG | nr::SENDMSG => Step::Return(-errno::ENOTSOCK),
            nr::GETSOCKNAME | nr::GETPEERNAME => Step::Return(-errno::ENOTSOCK),
            _ => return self.on_fifo(nr, a, 0, 0o600),
        })
    }

    /// Reads whole events of instance `inst` into `buf`, at most `count` bytes.
    fn inotify_read(&mut self, inst: usize, nonblock: bool, buf: u64, count: u64) -> Step {
        let q = self.inotify.queues[inst];
        if q.len == 0 {
            return match nonblock {
                true => Step::Return(-errno::EAGAIN),
                false => self.poll_wait(None),
            };
        }
        let base = QUEUES + inst * INOTIFY_QUEUE;
        let mut done = 0usize;
        let mut rec = [0u8; RECORD_MAX];
        while done < q.len as usize {
            let Some(area) = self.mem.watch_area() else {
                return Step::Return(-errno::EIO);
            };
            let at = base + done;
            let n = EVENT_LEN + u32_at(area, at + 12) as usize;
            if done as u64 + n as u64 > count {
                break;
            }
            rec[..n].copy_from_slice(&area[at..at + n]);
            let Some(out) = self.mem.bytes_mut(buf + done as u64, n) else {
                return Step::Return(if done > 0 {
                    done as i64
                } else {
                    -errno::EFAULT
                });
            };
            out.copy_from_slice(&rec[..n]);
            done += n;
        }
        if done == 0 {
            return Step::Return(-errno::EINVAL);
        }
        let len = q.len as usize;
        if let Some(area) = self.mem.watch_area() {
            area[base..base + len].copy_within(done..len, 0);
        }
        let q = &mut self.inotify.queues[inst];
        q.len = (len - done) as u32;
        q.last = match (q.last as usize).checked_sub(1) {
            Some(at) if at >= done => (at - done + 1) as u32,
            _ => 0,
        };
        Step::Return(done as i64)
    }

    /// Instance `inst` closed for the last time: its watches end, with no event, and it is free.
    pub(crate) fn inotify_closed(&mut self, inst: u8) {
        let inst = usize::from(inst);
        self.inotify.used &= !(1 << inst);
        self.inotify.queues[inst].len = 0;
        self.inotify.queues[inst].last = 0;
        let top = self.inotify.top as usize;
        for i in 0..top {
            let Some(area) = self.mem.watch_area() else {
                return;
            };
            let w = watch_at(area, i);
            if w.used && usize::from(w.inst) == inst {
                self.end_watch(i, false);
            }
        }
    }
}

const _: () = assert!(
    INOTIFY_INSTANCES <= 32,
    "the instances in use are the bits of a u32"
);
const _: () = assert!(INOTIFY_INSTANCES <= u8::MAX as usize);
const _: () = assert!(
    INOTIFY_AREA <= 2 << 20,
    "the area is one block of the sentry's area"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_pads_its_name_to_16_bytes() {
        let mut buf = [0u8; RECORD_MAX];
        assert_eq!(record(&mut buf, 3, IN_CREATE, 0, b"a.txt"), 32);
        assert_eq!(u32_at(&buf, 12), 16);
        assert_eq!(&buf[16..22], b"a.txt\0");
        assert_eq!(record(&mut buf, 3, IN_CREATE, 0, &[b'x'; 16]), 48);
        assert_eq!(record(&mut buf, 3, IN_IGNORED, 0, &[]), 16);
        assert_eq!(record(&mut buf, 1, 1, 0, &[b'n'; NAME_MAX]), RECORD_MAX);
    }

    #[test]
    fn a_path_splits_into_its_folder_and_its_name() {
        assert_eq!(split(b"a/b/c"), (&b"a/b"[..], &b"c"[..]));
        assert_eq!(split(b"c"), (&b""[..], &b"c"[..]));
    }

    #[test]
    fn a_watch_reads_back_as_written() {
        let mut area = vec![0u8; 4 * WATCH_LEN];
        let w = Watch {
            number: 77,
            mask: IN_MODIFY | IN_ONESHOT,
            wd: 5,
            inst: 31,
            used: true,
        };
        put_watch(&mut area, 2, w);
        assert!(watch_at(&area, 2) == w);
        assert!(!watch_at(&area, 1).used);
    }
}
