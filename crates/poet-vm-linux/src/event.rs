//! Event counters and epoll sets. An event counter (`eventfd2`) is a 64-bit count a
//! write adds to and a read takes; an epoll set (`epoll_create1`, `epoll_ctl`, `epoll_pwait`,
//! `epoll_pwait2`) is a list of descriptions a program waits on at once. Both are descriptions,
//! so they are shared by duplicates and by `fork`, and closed with their last name.
//!
//! Neither has a wait word of its own: a call that must wait waits on the poll word that any change
//! of a pipe or a counter moves, and asks again.

use crate::fd::{O_CLOEXEC, O_NONBLOCK};
use crate::{FDS, Memory, Sentry, Slot, Step, errno, nr};

/// The event counters a world may have at once.
pub const EVENTFDS: usize = 32;
/// The epoll sets a world may have at once.
pub const EPOLL_SETS: usize = 32;
/// The entries of every epoll set of a world together.
pub const EPOLL_ENTRIES: usize = 256;

/// `EFD_SEMAPHORE`: a read takes 1, not the whole count.
const EFD_SEMAPHORE: u64 = 1;
/// The largest count, `0xffff_ffff_ffff_fffe`: a write that would pass it waits.
const COUNT_MAX: u64 = u64::MAX - 1;
/// Too many open files in the system: every counter or set is in use.
const ENFILE: i64 = 23;
/// `ioctl` on a descriptor that is not a terminal.
const ENOTTY: i64 = 25;
/// `FIONREAD`, which a counter and a set do not answer.
const FIONREAD: u64 = 0x541B;

/// `epoll_ctl` operations.
const EPOLL_CTL_ADD: u64 = 1;
const EPOLL_CTL_DEL: u64 = 2;
const EPOLL_CTL_MOD: u64 = 3;
/// The events a program may ask for, and the flags of an entry.
pub(crate) const EPOLLIN: u32 = 0x1;
const EPOLLPRI: u32 = 0x2;
pub(crate) const EPOLLOUT: u32 = 0x4;
pub(crate) const EPOLLERR: u32 = 0x8;
pub(crate) const EPOLLHUP: u32 = 0x10;
pub(crate) const EPOLLRDNORM: u32 = 0x40;
const EPOLLRDBAND: u32 = 0x80;
pub(crate) const EPOLLWRNORM: u32 = 0x100;
const EPOLLWRBAND: u32 = 0x200;
const EPOLLMSG: u32 = 0x400;
pub(crate) const EPOLLRDHUP: u32 = 0x2000;
const EPOLLEXCLUSIVE: u32 = 1 << 28;
const EPOLLWAKEUP: u32 = 1 << 29;
const EPOLLONESHOT: u32 = 1 << 30;
const EPOLLET: u32 = 1 << 31;
/// Every bit `epoll_ctl` accepts.
const EPOLL_KNOWN: u32 = EPOLLIN
    | EPOLLPRI
    | EPOLLOUT
    | EPOLLERR
    | EPOLLHUP
    | EPOLLRDNORM
    | EPOLLRDBAND
    | EPOLLWRNORM
    | EPOLLWRBAND
    | EPOLLMSG
    | EPOLLRDHUP
    | EPOLLEXCLUSIVE
    | EPOLLWAKEUP
    | EPOLLONESHOT
    | EPOLLET;
/// `struct epoll_event` on aarch64: the events, 4 bytes of padding, the program's data.
const EVENT_SIZE: u64 = 16;
/// The most events one wait reports, Linux's `EP_MAX_EVENTS`.
const MAX_EVENTS: u64 = (i32::MAX as u64) / EVENT_SIZE;
/// One event counter.
#[derive(Clone, Copy, Default)]
struct Counter {
    used: bool,
    count: u64,
    semaphore: bool,
    /// Moves on with every read and write, for an edge-triggered entry.
    seq: u32,
}

/// One entry of an epoll set: a description, the descriptor it was added under, what the program
/// asks for and the data it gets back.
#[derive(Clone, Copy, Default)]
struct Entry {
    used: bool,
    set: u8,
    fd: u16,
    desc: u16,
    events: u32,
    data: u64,
    /// An edge-triggered entry's change counter at its last report, when `reported`.
    seen: u32,
    reported: bool,
    /// What an edge-triggered entry was ready for when last looked at: readiness it did not have
    /// then is a new edge.
    observed: u32,
    /// A one-shot entry that has reported: it reports nothing until `EPOLL_CTL_MOD`.
    spent: bool,
}

/// The event counters and epoll sets of a world.
pub(crate) struct Events {
    counters: [Counter; EVENTFDS],
    /// The sets in use, a bit each.
    sets: u32,
    entries: [Entry; EPOLL_ENTRIES],
    /// The entries in use, so a world with none pays one test when a description closes.
    used: u16,
}

impl Events {
    pub(crate) const fn new() -> Events {
        Events {
            counters: [Counter {
                used: false,
                count: 0,
                semaphore: false,
                seq: 0,
            }; EVENTFDS],
            sets: 0,
            entries: [Entry {
                used: false,
                set: 0,
                fd: 0,
                desc: 0,
                events: 0,
                data: 0,
                seen: 0,
                reported: false,
                observed: 0,
                spent: false,
            }; EPOLL_ENTRIES],
            used: 0,
        }
    }
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// Answers `eventfd2`, `epoll_create1`, `epoll_ctl`, `epoll_pwait`, and `epoll_pwait2`,
    /// or `None` for any other call.
    pub(crate) fn event_call(&mut self, nr: u64, a: [u64; 6]) -> Option<Step> {
        Some(match nr {
            nr::EVENTFD2 => Step::Return(self.eventfd2(a[0] as u32, a[1])),
            nr::EPOLL_CREATE1 => Step::Return(self.epoll_create1(a[0])),
            nr::EPOLL_CTL => Step::Return(self.epoll_ctl(a[0], a[1], a[2], a[3])),
            // The limit is an `int` of milliseconds; a negative one is none.
            nr::EPOLL_PWAIT => {
                let ms = a[3] as i32;
                let limit = Ok((ms >= 0).then(|| ms as u64 * 1_000_000));
                self.with_wait_mask(a[4], a[5], |s| s.epoll_pwait(a[0], a[1], a[2], limit))
            }
            nr::EPOLL_PWAIT2 => {
                let limit = match a[3] {
                    0 => Ok(None),
                    at => self.timeout(at, false, 1).map(Some),
                };
                self.with_wait_mask(a[4], a[5], |s| s.epoll_pwait(a[0], a[1], a[2], limit))
            }
            _ => return None,
        })
    }

    /// `eventfd2`: a counter that starts at `initval`.
    fn eventfd2(&mut self, initval: u32, efd_flags: u64) -> i64 {
        if efd_flags & !(O_CLOEXEC | O_NONBLOCK | EFD_SEMAPHORE) != 0 {
            return -errno::EINVAL;
        }
        let Some(c) = self.events.counters.iter().position(|c| !c.used) else {
            return -ENFILE;
        };
        let fd = match self.install(Slot::Event(c as u8)) {
            Ok(fd) => fd,
            Err(e) => return -e,
        };
        let seq = self.events.counters[c].seq;
        self.events.counters[c] = Counter {
            used: true,
            count: u64::from(initval),
            semaphore: efd_flags & EFD_SEMAPHORE != 0,
            seq: seq.wrapping_add(1),
        };
        self.set_status(fd, efd_flags);
        fd as i64
    }

    /// `epoll_create1`: an empty set.
    fn epoll_create1(&mut self, epoll_flags: u64) -> i64 {
        if epoll_flags & !O_CLOEXEC != 0 {
            return -errno::EINVAL;
        }
        let free = !self.events.sets;
        if free == 0 {
            return -ENFILE;
        }
        let s = free.trailing_zeros() as usize;
        let fd = match self.install(Slot::Epoll(s as u8)) {
            Ok(fd) => fd,
            Err(e) => return -e,
        };
        self.events.sets |= 1 << s;
        self.set_status(fd, epoll_flags);
        fd as i64
    }

    /// Sets the close-on-exec mark and `O_NONBLOCK` of a new descriptor from its flags.
    fn set_status(&mut self, fd: usize, new_flags: u64) {
        if new_flags & O_NONBLOCK != 0
            && let Some(d) = self.desc_index(fd as u64)
            && let Some(desc) = self.desc_at_mut(d)
        {
            desc.nonblock = true;
        }
        self.mark_cloexec(fd as i64, new_flags & O_CLOEXEC != 0);
    }

    /// `epoll_ctl`: adds, changes or removes the entry of `fd` in the set `epfd` names.
    fn epoll_ctl(&mut self, epfd: u64, op: u64, fd: u64, event: u64) -> i64 {
        let s = match self.slot(epfd) {
            Ok(Slot::Epoll(s)) => s,
            Ok(_) => return -errno::EINVAL,
            Err(e) => return -e,
        };
        let Some(d) = self.desc_index(fd) else {
            return -errno::EBADF;
        };
        let (events, data) = if op == EPOLL_CTL_DEL {
            (0, 0)
        } else {
            match self.mem.bytes(event, EVENT_SIZE as usize) {
                Some(b) => (
                    u32::from_le_bytes(b[..4].try_into().unwrap_or_default()),
                    u64::from_le_bytes(b[8..].try_into().unwrap_or_default()),
                ),
                None => return -errno::EFAULT,
            }
        };
        if fd == epfd {
            return -errno::EINVAL;
        }
        // Only what can change can be waited on: a file, a folder and a device are refused, as
        // Linux refuses a file with no poll. A set in a set is not carried.
        match self.desc_at(d).map(|desc| desc.slot) {
            Some(
                Slot::Stream(_)
                | Slot::Pipe { .. }
                | Slot::Socket { .. }
                | Slot::Link { .. }
                | Slot::Event(_)
                | Slot::Inotify(_)
                | Slot::Pty { .. },
            ) => {}
            Some(Slot::Epoll(_)) => return -errno::EINVAL,
            _ => return -errno::EPERM,
        }
        if events & !EPOLL_KNOWN != 0 {
            return -errno::EINVAL;
        }
        let found = self.events.entries.iter().position(|e| {
            e.used
                && usize::from(e.set) == usize::from(s)
                && u64::from(e.fd) == fd
                && usize::from(e.desc) == d
        });
        match (op, found) {
            (EPOLL_CTL_ADD, Some(_)) => -errno::EEXIST,
            (EPOLL_CTL_ADD, None) => {
                let Some(i) = self.events.entries.iter().position(|e| !e.used) else {
                    return -errno::ENOSPC;
                };
                self.events.entries[i] = Entry {
                    used: true,
                    set: s,
                    fd: fd as u16,
                    desc: d as u16,
                    events,
                    data,
                    ..Entry::default()
                };
                self.events.used += 1;
                // A thread that waits on the set looks again, as Linux wakes it for an entry
                // that is ready when added.
                self.any_changed();
                0
            }
            (EPOLL_CTL_MOD, Some(i)) => {
                if events & EPOLLEXCLUSIVE != 0
                    || self.events.entries[i].events & EPOLLEXCLUSIVE != 0
                {
                    return -errno::EINVAL;
                }
                let e = &mut self.events.entries[i];
                e.events = events;
                e.data = data;
                e.reported = false;
                e.spent = false;
                self.any_changed();
                0
            }
            (EPOLL_CTL_DEL, Some(i)) => {
                self.events.entries[i].used = false;
                self.events.used -= 1;
                0
            }
            (EPOLL_CTL_MOD | EPOLL_CTL_DEL, None) => -errno::ENOENT,
            _ => -errno::EINVAL,
        }
    }

    /// `epoll_pwait` and `epoll_pwait2`: writes the entries of the set that are ready, up to
    /// `max`, or waits for a change until `limit`. The signal mask is not applied, as
    /// for `ppoll`.
    fn epoll_pwait(
        &mut self,
        epfd: u64,
        out: u64,
        max: u64,
        limit: Result<Option<u64>, i64>,
    ) -> Step {
        let s = match self.slot(epfd) {
            Ok(Slot::Epoll(s)) => s,
            Ok(_) => return Step::Return(-errno::EINVAL),
            Err(e) => return Step::Return(-e),
        };
        if max == 0 || max > MAX_EVENTS {
            return Step::Return(-errno::EINVAL);
        }
        let mut n = 0u64;
        for i in 0..EPOLL_ENTRIES {
            if n == max {
                break;
            }
            let e = self.events.entries[i];
            if !e.used || e.set != s || e.spent {
                continue;
            }
            let Some(slot) = self.desc_at(usize::from(e.desc)).map(|d| d.slot) else {
                continue;
            };
            let ready = self.poll_events(slot, e.events);
            let seq = self.change_seq(slot);
            if e.events & EPOLLET != 0 {
                // An edge: the first report, a change the counter shows, or readiness that is new
                // since the entry was last looked at, as data that arrives on a link.
                let edge = !e.reported || e.seen != seq || ready & !e.observed != 0;
                self.events.entries[i].observed = ready;
                if ready != 0 && !edge {
                    // A wait watches the link only for what it is not ready for yet.
                    if let Slot::Link { id, .. } = slot {
                        self.link_quiet(id, ready);
                    }
                    continue;
                }
            }
            if ready == 0 {
                continue;
            }
            let Some(at) = self
                .mem
                .bytes_mut(out + n * EVENT_SIZE, EVENT_SIZE as usize)
            else {
                return Step::Return(if n > 0 { n as i64 } else { -errno::EFAULT });
            };
            at[..4].copy_from_slice(&ready.to_le_bytes());
            at[4..8].fill(0);
            at[8..].copy_from_slice(&e.data.to_le_bytes());
            let entry = &mut self.events.entries[i];
            entry.seen = seq;
            entry.reported = true;
            entry.spent = e.events & EPOLLONESHOT != 0;
            n += 1;
        }
        self.poll_answer(n as i64, limit)
    }

    /// Whether any entry of set `s` is ready, for a poll of the set itself.
    pub(crate) fn epoll_ready(&self, s: u8) -> bool {
        self.events.entries.iter().any(|e| {
            e.used
                && e.set == s
                && !e.spent
                && self
                    .desc_at(usize::from(e.desc))
                    .is_some_and(|d| self.poll_events(d.slot, e.events) != 0)
        })
    }

    /// What `slot` is ready for, of `asked` (`poll`'s and epoll's bits are the same): an error and
    /// a hang-up whether asked or not.
    pub(crate) fn poll_events(&self, slot: Slot, asked: u32) -> u32 {
        let read = asked & (EPOLLIN | EPOLLRDNORM);
        let write = asked & (EPOLLOUT | EPOLLWRNORM);
        match slot {
            Slot::Stream(0) => EPOLLHUP,
            Slot::Stream(_) => write,
            // A FIFO opened `O_RDWR` is both ends, so it is never hung up or in error.
            Slot::Pipe {
                pipe,
                read: true,
                write: true,
            } => {
                let (readable, ..) = self.pipe_events(usize::from(pipe), false);
                let (_, writable, _) = self.pipe_events(usize::from(pipe), true);
                (if readable { read } else { 0 }) | if writable { write } else { 0 }
            }
            Slot::Pipe { pipe, write: w, .. } => {
                let (readable, writable, broken) = self.pipe_events(usize::from(pipe), w);
                let mut r = 0;
                if readable {
                    r |= read;
                }
                if writable {
                    r |= write;
                }
                match (broken, w) {
                    (true, true) => r | EPOLLERR,
                    (true, false) => r | EPOLLHUP,
                    _ => r,
                }
            }
            Slot::Socket { rx, tx, shut, .. } => {
                let (readable, writable, hung_up) =
                    self.socket_events(usize::from(rx), usize::from(tx), shut);
                let mut r = 0;
                if readable {
                    r |= read;
                }
                if writable {
                    r |= write;
                }
                if hung_up {
                    r |= EPOLLHUP | (asked & EPOLLRDHUP);
                }
                r
            }
            Slot::Event(c) => {
                let count = self.events.counters[usize::from(c)].count;
                let mut r = 0;
                if count > 0 {
                    r |= read;
                }
                if count < COUNT_MAX {
                    r |= write;
                }
                r
            }
            Slot::Epoll(s) => match self.epoll_ready(s) {
                true => read,
                false => 0,
            },
            Slot::Inotify(i) => match self.inotify_ready(i) {
                true => read,
                false => 0,
            },
            Slot::Link {
                id,
                connected,
                shut,
                ..
            } => match self.unix[id as usize].pending() {
                Some(true) => read,
                Some(false) => 0,
                None => self.link_events(id, connected, shut, asked),
            },
            Slot::Pty { pty, master } => self.pty_poll_events(pty, master, asked),
            // A file, a folder or a device reads and writes at once.
            _ => read | write,
        }
    }

    /// A number that moves on with every change of `slot`, for an edge-triggered entry.
    fn change_seq(&self, slot: Slot) -> u32 {
        match slot {
            Slot::Pipe { pipe, .. } => self.pipe_seq(usize::from(pipe)),
            Slot::Socket { rx, tx, .. } => self
                .pipe_seq(usize::from(rx))
                .wrapping_add(self.pipe_seq(usize::from(tx))),
            Slot::Event(c) => self.events.counters[usize::from(c)].seq,
            Slot::Inotify(i) => self.inotify_seq(i),
            Slot::Link { id, .. } => self.link_seq(id),
            Slot::Pty { pty, master } => {
                let (rx, tx) = self.pty_pipes(pty, master);
                self.pipe_seq(rx).wrapping_add(self.pipe_seq(tx))
            }
            _ => 0,
        }
    }

    /// A call on an event counter.
    pub(crate) fn on_counter(
        &mut self,
        c: usize,
        nonblock: bool,
        nr: u64,
        a: [u64; 6],
    ) -> Option<Step> {
        Some(match nr {
            nr::READ => self.counter_read(c, nonblock, a[1], a[2]),
            nr::WRITE => self.counter_write(c, nonblock, a[1], a[2]),
            nr::WRITEV | nr::RECVFROM | nr::SENDTO => Step::Return(-errno::EINVAL),
            nr::RECVMSG | nr::SENDMSG => Step::Return(-errno::ENOTSOCK),
            _ => return self.on_anon(nr, a),
        })
    }

    /// A call on an epoll set: it is neither read nor written.
    pub(crate) fn on_epoll(&mut self, nr: u64, a: [u64; 6]) -> Option<Step> {
        Some(match nr {
            nr::READ | nr::WRITE | nr::WRITEV | nr::RECVFROM | nr::SENDTO => {
                Step::Return(-errno::EINVAL)
            }
            nr::RECVMSG | nr::SENDMSG => Step::Return(-errno::ENOTSOCK),
            _ => return self.on_anon(nr, a),
        })
    }

    /// The calls a counter and a set answer alike, as files with no name: a stat of mode 0600,
    /// no seek, and the `ioctl`s of every file but `FIONREAD`.
    fn on_anon(&mut self, nr: u64, a: [u64; 6]) -> Option<Step> {
        match nr {
            nr::GETSOCKNAME | nr::GETPEERNAME => Some(Step::Return(-errno::ENOTSOCK)),
            nr::IOCTL if a[1] == FIONREAD => Some(Step::Return(-ENOTTY)),
            _ => self.on_fifo(nr, a, 0, 0o600),
        }
    }

    /// Reads counter `c` into the 8 bytes at `buf`: the whole count, or 1 for a semaphore.
    fn counter_read(&mut self, c: usize, nonblock: bool, buf: u64, len: u64) -> Step {
        if len < 8 {
            return Step::Return(-errno::EINVAL);
        }
        let counter = self.events.counters[c];
        if counter.count == 0 {
            return match nonblock {
                true => Step::Return(-errno::EAGAIN),
                false => self.poll_wait(None),
            };
        }
        let value = if counter.semaphore { 1 } else { counter.count };
        match self.mem.bytes_mut(buf, 8) {
            Some(out) => out.copy_from_slice(&value.to_le_bytes()),
            None => return Step::Return(-errno::EFAULT),
        }
        self.events.counters[c].count -= value;
        self.counter_changed(c);
        Step::Return(8)
    }

    /// Adds the 8 bytes at `buf` to counter `c`.
    fn counter_write(&mut self, c: usize, nonblock: bool, buf: u64, len: u64) -> Step {
        if len < 8 {
            return Step::Return(-errno::EINVAL);
        }
        let Some(b) = self.mem.bytes(buf, 8) else {
            return Step::Return(-errno::EFAULT);
        };
        let value = u64::from_le_bytes(b.try_into().unwrap_or_default());
        if value == u64::MAX {
            return Step::Return(-errno::EINVAL);
        }
        let count = self.events.counters[c].count;
        if value > COUNT_MAX - count {
            return match nonblock {
                true => Step::Return(-errno::EAGAIN),
                false => self.poll_wait(None),
            };
        }
        self.events.counters[c].count = count + value;
        self.counter_changed(c);
        Step::Return(8)
    }

    /// Counter `c` changed: its edge moves on, and a poll that waits is woken.
    fn counter_changed(&mut self, c: usize) {
        let counter = &mut self.events.counters[c];
        counter.seq = counter.seq.wrapping_add(1);
        self.any_changed();
    }

    /// Whether any epoll set holds an entry.
    #[inline(always)]
    pub(crate) fn has_events(&self) -> bool {
        self.events.used != 0
    }

    /// Description `d` closed for the last time: its entries go from every set, and a counter or
    /// a set it was is free again.
    pub(crate) fn event_desc_closed(&mut self, d: usize, slot: Slot) {
        match slot {
            Slot::Event(c) => self.events.counters[usize::from(c)].used = false,
            Slot::Epoll(s) => {
                self.events.sets &= !(1 << s);
                self.drop_entries(|e| e.set == s);
            }
            _ => {}
        }
        self.drop_entries(|e| usize::from(e.desc) == d);
    }

    /// Removes the entries `which` picks.
    fn drop_entries(&mut self, which: impl Fn(&Entry) -> bool) {
        if self.events.used == 0 {
            return;
        }
        for e in self.events.entries.iter_mut() {
            if e.used && which(e) {
                e.used = false;
                self.events.used -= 1;
            }
        }
    }
}

const _: () = assert!(FDS <= 1 << 16, "an entry keeps its descriptor in a u16");
const _: () = assert!(EPOLL_SETS <= 32, "the sets in use are the bits of a u32");
const _: () = assert!(EPOLL_ENTRIES < u16::MAX as usize);
