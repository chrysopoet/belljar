//! The processes of a world: `vfork`, `wait4`, a process's `exit_group`, and the
//! address spaces they run in. Each process has its own descriptor table; each address space its
//! own record of the program's memory (a [`Heap`]). A process shares its parent's space after
//! `vfork` and gets one of its own at `execve`.

use crate::thread::NewThread;
use crate::{FDS, Heap, Memory, PIPES, Sentry, Step, Wait, errno, nr};

/// The most processes a world has at once: as many as thread slots, as each process holds one at
/// least.
pub const MAX_PROCS: usize = 64;
// A process is a bit of a `u64` (its waiters to wake, a signal's targets) and an index in a `u8`.
const _: () = assert!(MAX_PROCS <= 64 && MAX_PROCS <= crate::MAX_THREADS);
/// The words a wait may be on: one for each pipe, then one for each process, then the word a
/// lock waits on, then the word a `poll` waits on.
pub const WAIT_WORDS: usize = PIPES + MAX_PROCS + 2;

const CLONE_VM: u64 = 0x100;
const CLONE_VFORK: u64 = 0x4000;
const CLONE_SETTLS: u64 = 0x8_0000;
const CLONE_PARENT_SETTID: u64 = 0x10_0000;
const CLONE_CHILD_CLEARTID: u64 = 0x20_0000;
const CLONE_CHILD_SETTID: u64 = 0x100_0000;
/// What a `fork` may ask besides its exit signal: the options glibc's `fork` gives.
const FORK_OPTIONS: u64 =
    CLONE_SETTLS | CLONE_PARENT_SETTID | CLONE_CHILD_CLEARTID | CLONE_CHILD_SETTID;
const SIGCHLD: u64 = 17;
const WNOHANG: u64 = 1;
/// The options `wait4` accepts: `WNOHANG`, `WUNTRACED`, `WCONTINUED`, `__WNOTHREAD`, `__WALL`
/// and `__WCLONE`. No child stops or continues, as a world has no job control.
const WAIT_OPTIONS: u64 = 1 | 2 | 8 | 0x2000_0000 | 0x4000_0000 | 0x8000_0000;
/// `waitid`'s `which` values, and its options beyond `wait4`'s: `WEXITED` and `WNOWAIT`.
const P_ALL: u64 = 0;
const P_PID: u64 = 1;
const P_PGID: u64 = 2;
const WSTOPPED: u64 = 2;
const WEXITED: u64 = 4;
const WCONTINUED: u64 = 8;
const WNOWAIT: u64 = 0x0100_0000;
/// The options `waitid` accepts: `WNOHANG`, `WSTOPPED`, `WEXITED`, `WCONTINUED`, `WNOWAIT`, and
/// the thread and clone flags `wait4` accepts.
const WAITID_OPTIONS: u64 =
    WNOHANG | WSTOPPED | WEXITED | WCONTINUED | WNOWAIT | (0x2000_0000 | 0x4000_0000 | 0x8000_0000);
/// `siginfo_t` on aarch64, and the `si_code` values of an exited and a killed child.
const SIGINFO_SIZE: usize = 128;
const CLD_EXITED: i32 = 1;
const CLD_KILLED: i32 = 2;
const SIGCHLD_NUM: i32 = 17;
/// No child to wait for.
const ECHILD: i64 = 10;
/// `struct rusage` on aarch64.
const RUSAGE_SIZE: usize = 144;

/// A process's state. `Free` is the tag 0, so a table of zeroes is a table of free entries
/// ([`Processes::NEW`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum State {
    Free,
    Running,
    /// Ended with this wait status (`exit_group`'s argument shifted up a byte, or the number of the
    /// signal that ended it), until its parent reaps it.
    Ended(i32),
    /// Ended, but threads of it still run until the host stops them: its memory is
    /// still in use, and its parent does not see it end yet. It becomes `Ended` with this status.
    Ending(i32),
}

/// One process.
#[derive(Clone, Copy)]
pub(crate) struct Proc {
    pub(crate) state: State,
    pub(crate) pid: i64,
    /// The program name visible in the guest's process table, limited to 15 bytes.
    pub(crate) comm: [u8; 16],
    pub(crate) parent: u8,
    /// Its process group and its session; a child starts in its parent's.
    pub(crate) pgid: i64,
    pub(crate) sid: i64,
    /// Whether it has called `execve` since it was made: its parent may no longer move it to
    /// another group.
    pub(crate) execed: bool,
    /// The address space it runs.
    pub(crate) space: u8,
    /// Its descriptors, each naming a description, whether it runs or not.
    pub(crate) fds: [crate::fd::Named; FDS],
    /// Its descriptors marked close-on-exec, a bit each, kept as `fds` is.
    pub(crate) cloexec: [u64; FDS / 64],
    /// Its working folder (a description) and its `umask`, while another process runs; the
    /// running process's are the sentry's own.
    pub(crate) cwd: Option<u16>,
    pub(crate) umask: u32,
    /// The path of the program it runs, which `/proc/self/exe` reads.
    pub(crate) exe: crate::selfinfo::ExePath,
    /// Whether the parent waits for this child's `execve` or end (`CLONE_VFORK`).
    vforked: bool,
    /// A space this process ended in and no other runs, whose tables go when it is reaped.
    drop_space: Option<u8>,
    /// The thread slots of its threads that the host has not stopped yet, a bit each, while it is
    /// `Ending`.
    stopping: u64,
    /// The counter of this process's children's changes, a wait word.
    seq: u32,
    word: u64,
    waiting: bool,
}

impl Proc {
    pub(crate) const FREE: Proc = Proc {
        state: State::Free,
        pid: 0,
        comm: [0; 16],
        parent: 0,
        pgid: 0,
        sid: 0,
        execed: false,
        space: 0,
        fds: [0; FDS],
        cloexec: [0; FDS / 64],
        cwd: None,
        umask: 0,
        exe: crate::selfinfo::ExePath::NONE,
        vforked: false,
        drop_space: None,
        stopping: 0,
        seq: 0,
        word: 0,
        waiting: false,
    };
}

/// The table of a world's processes, which a sentry is given: each process's record
/// and its signals. It lies outside the sentry, so a sentry is small to make, and its first value,
/// [`Processes::NEW`], is all zeroes, so a static of it takes no room in a binary and lies in
/// memory that is zero already. A sentry marks every entry free when it is made, so a table may be
/// given to one sentry after another.
pub struct Processes {
    pub(crate) procs: [Proc; MAX_PROCS],
    pub(crate) sigs: [crate::signal::Signals; MAX_PROCS],
    /// The locks between them.
    pub(crate) locks: crate::lock::Table,
    /// The world's open-file descriptions, which the processes' descriptors name.
    pub(crate) descs: [crate::fd::Desc; FDS],
    /// The world's pipes.
    pub(crate) pipes: [crate::pipe::Pipe; crate::PIPES],
    pub(crate) unix: [crate::unix::Endpoint; crate::link::LINKS],
    pub(crate) peers: [crate::unix::Peer; crate::unix::LOCAL_PEERS],
    pub(crate) ptys: [crate::pty::Pty; crate::pty::MAX_PTYS],
}

impl Processes {
    /// A table of free entries.
    pub const NEW: Processes = Processes {
        procs: [Proc::FREE; MAX_PROCS],
        sigs: [crate::signal::Signals::NEW; MAX_PROCS],
        locks: crate::lock::Table::NEW,
        descs: [crate::fd::Desc::FREE; FDS],
        pipes: [crate::pipe::Pipe::FREE; crate::PIPES],
        unix: [crate::unix::Endpoint::EMPTY; crate::link::LINKS],
        peers: [crate::unix::Peer::EMPTY; crate::unix::LOCAL_PEERS],
        ptys: [crate::pty::Pty::FREE; crate::pty::MAX_PTYS],
    };
}

/// One address space: the processes that run it, and the memory's name for it.
#[derive(Clone, Copy)]
pub(crate) struct Space {
    pub(crate) users: u8,
    pub(crate) id: u32,
}

/// The process table and the address spaces.
pub(crate) struct Procs<'a> {
    pub(crate) procs: &'a mut [Proc; MAX_PROCS],
    /// The process whose call is answered.
    pub(crate) cur: usize,
    pub(crate) spaces: [Space; MAX_PROCS],
    /// The space whose record is the sentry's `heap`; every other's is in the memory's
    /// [`Memory::space_records`].
    pub(crate) loaded: usize,
    /// The processes whose waiters must be woken, a bit each.
    wakes: u64,
    /// Whether a second process was ever started: until then a call needs no process found.
    pub(crate) many: bool,
}

impl<'a> Procs<'a> {
    /// The first process, PID 1, in the first space, and every other entry of `procs` free; its
    /// descriptors are the sentry's.
    pub(crate) fn new(procs: &'a mut [Proc; MAX_PROCS]) -> Procs<'a> {
        for p in procs.iter_mut() {
            p.state = State::Free;
        }
        procs[0] = Proc {
            state: State::Running,
            pid: crate::process::PID,
            pgid: crate::process::PID,
            sid: crate::process::PID,
            umask: crate::cwd::DEFAULT_UMASK,
            ..Proc::FREE
        };
        let mut spaces = [Space { users: 0, id: 0 }; MAX_PROCS];
        spaces[0].users = 1;
        Procs {
            procs,
            cur: 0,
            spaces,
            loaded: 0,
            wakes: 0,
            many: false,
        }
    }

    /// Whether a process's waiters must be woken.
    #[inline]
    pub(crate) fn waking(&self) -> bool {
        self.wakes != 0
    }
}

/// Whether `nr` may be a call about processes: the test every call passes, kept to a few
/// comparisons.
#[inline(always)]
pub(crate) fn is_proc_call(nr: u64) -> bool {
    matches!(
        nr,
        nr::CLONE | nr::WAIT4 | nr::WAITID | nr::EXIT_GROUP | nr::GETPID | nr::GETPPID
    )
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// The records of the address spaces, from the memory: `None` when it has none,
    /// or fewer than [`MAX_PROCS`], and a world has one address space.
    fn records(&mut self) -> Option<&mut [Heap]> {
        self.mem.space_records().filter(|r| r.len() >= MAX_PROCS)
    }

    /// The process whose call is answered: `p`'s descriptors, and its space's record loaded.
    pub(crate) fn enter_process(&mut self, p: usize) {
        let cur = self.procs.cur;
        if p != cur {
            self.procs.procs[cur].cwd = self.cwd;
            self.procs.procs[cur].umask = self.umask;
            self.procs.procs[cur].exe = self.exe;
            self.cwd = self.procs.procs[p].cwd;
            self.umask = self.procs.procs[p].umask;
            self.exe = self.procs.procs[p].exe;
        }
        self.procs.cur = p;
        let space = usize::from(self.procs.procs[p].space);
        if space != self.procs.loaded {
            let loaded = self.procs.loaded;
            let _span = crate::counts::span(crate::counts::SPACE_SWITCH_TICKS);
            crate::counts::add(crate::counts::SPACE_SWITCHES, 1);
            if let Some(heaps) = self.mem.space_records().filter(|r| r.len() >= MAX_PROCS) {
                // The record of the space left goes back to its place and the one entered comes
                // out of its own, each copying only its spans in use. The copy left in
                // place for the space entered is not read while it is loaded.
                heaps[loaded].copy_from(&self.heap);
                self.heap.copy_from(&heaps[space]);
                self.procs.loaded = space;
            }
        }
    }

    /// The calling process's PID, and its parent's (0 for PID 1).
    pub(crate) fn pids(&self) -> (i64, i64) {
        let p = &self.procs.procs[self.procs.cur];
        let parent = if self.procs.cur == 0 {
            0
        } else {
            self.procs.procs[usize::from(p.parent)].pid
        };
        (p.pid, parent)
    }

    /// Answers a call about processes, or `None` when `nr` is not one.
    pub(crate) fn proc_call(&mut self, nr: u64, a: [u64; 6]) -> Option<Step> {
        Some(match nr {
            nr::CLONE if a[0] & CLONE_VFORK != 0 => self.vfork(a[0], a[1]),
            nr::CLONE if a[0] & CLONE_VM == 0 => self.fork(a[0], a[1], a[2], a[3], a[4]),
            nr::WAIT4 => self.wait4(a[0] as i64, a[1], a[2], a[3]),
            nr::WAITID => self.waitid(a[0], a[1] as i32 as i64, a[2], a[3], a[4]),
            nr::EXIT_GROUP if self.procs.cur != 0 => self.exit_process(a[0] as i32),
            nr::GETPID => Step::Return(self.pids().0),
            nr::GETPPID => Step::Return(self.pids().1),
            _ => return None,
        })
    }

    /// `clone(CLONE_VM | CLONE_VFORK | SIGCHLD)`: a child in this process's space, on a new
    /// vCPU, while this thread waits for its `execve` or its end. Asked again after each wait, the
    /// call finds the child it started and answers its PID once the child has let go.
    fn vfork(&mut self, flags: u64, stack: u64) -> Step {
        let me = self.threads.slot();
        if let Some(child) = self.threads.vfork_child(me) {
            let c = &self.procs.procs[usize::from(child)];
            if c.vforked {
                return self.block_on_process(self.procs.cur);
            }
            self.threads.set_vfork_child(me, None);
            return Step::Return(c.pid);
        }
        let exit_signal = flags & 0xff;
        if flags & !0xff != CLONE_VM | CLONE_VFORK || (exit_signal != SIGCHLD && exit_signal != 0) {
            return Step::Return(-errno::ENOSYS);
        }
        if !stack.is_multiple_of(16) {
            return Step::Return(-errno::EINVAL);
        }
        let Some(child) = self.procs.procs.iter().position(|p| p.state == State::Free) else {
            return Step::Return(-errno::EAGAIN);
        };
        let parent = self.procs.cur;
        let Some((slot, tid)) = self.threads.add(child as u8) else {
            return Step::Return(-errno::EAGAIN);
        };
        // The child's descriptors name the parent's descriptions, and so does its working folder.
        let fds = *self.fds();
        let cloexec = self.procs.procs[parent].cloexec;
        self.name_again_all(&fds);
        let space = self.procs.procs[parent].space;
        self.procs.spaces[usize::from(space)].users += 1;
        let seq = self.procs.procs[child].seq.wrapping_add(1);
        self.procs.procs[child] = Proc {
            state: State::Running,
            pid: tid,
            comm: self.procs.procs[parent].comm,
            parent: parent as u8,
            pgid: self.procs.procs[parent].pgid,
            sid: self.procs.procs[parent].sid,
            execed: false,
            space,
            fds,
            cloexec,
            cwd: self.cwd,
            umask: self.umask,
            exe: self.exe,
            vforked: true,
            drop_space: None,
            stopping: 0,
            seq,
            word: self.mem.set_wait_word(PIPES + child, seq),
            waiting: false,
        };
        self.threads.set_vfork_child(me, Some(child as u8));
        self.sigs[child] = self.sigs[parent].inherited();
        self.procs.many = true;
        Step::Start(NewThread {
            slot,
            tid,
            stack,
            tls: None,
            vfork: true,
            space: None,
        })
    }

    /// `clone` without `CLONE_VM`, the C library's `fork`: a child in a copy of this
    /// process's address space, which shares every block with it until either writes one, on a
    /// vCPU of its own, with this thread's registers, its own PID, a copy of the descriptors and
    /// only this thread. The parent goes on and is answered the child's PID; the child's `x0` is
    /// 0.
    fn fork(&mut self, flags: u64, stack: u64, ptid: u64, tls: u64, ctid: u64) -> Step {
        let exit_signal = flags & 0xff;
        if flags & !0xff & !FORK_OPTIONS != 0 || (exit_signal != SIGCHLD && exit_signal != 0) {
            return Step::Return(-errno::ENOSYS);
        }
        if !stack.is_multiple_of(16) {
            return Step::Return(-errno::EINVAL);
        }
        let Some(child) = self.procs.procs.iter().position(|p| p.state == State::Free) else {
            return Step::Return(-errno::EAGAIN);
        };
        let Some(space) = self.free_space() else {
            return Step::Return(-errno::ENOMEM);
        };
        let Some((slot, tid)) = self.threads.add(child as u8) else {
            return Step::Return(-errno::EAGAIN);
        };
        let parent = self.procs.cur;
        let parent_space = usize::from(self.procs.procs[parent].space);
        let parent_id = self.procs.spaces[parent_space].id;
        let Some(id) = self.mem.fork_space() else {
            self.threads.remove(slot as usize);
            return Step::Return(-errno::ENOMEM);
        };
        // The child's own record of the memory is its parent's, as it is now.
        if let Some(heaps) = self.mem.space_records().filter(|r| r.len() >= MAX_PROCS) {
            heaps[space].copy_from(&self.heap);
        }
        self.procs.spaces[space] = Space { users: 1, id };
        // The child's descriptors name the parent's descriptions, and so does its working folder.
        let fds = *self.fds();
        let cloexec = self.procs.procs[parent].cloexec;
        self.name_again_all(&fds);
        let seq = self.procs.procs[child].seq.wrapping_add(1);
        self.procs.procs[child] = Proc {
            state: State::Running,
            pid: tid,
            comm: self.procs.procs[parent].comm,
            parent: parent as u8,
            pgid: self.procs.procs[parent].pgid,
            sid: self.procs.procs[parent].sid,
            execed: false,
            space: space as u8,
            fds,
            cloexec,
            cwd: self.cwd,
            umask: self.umask,
            exe: self.exe,
            vforked: false,
            drop_space: None,
            stopping: 0,
            seq,
            word: self.mem.set_wait_word(PIPES + child, seq),
            waiting: false,
        };
        self.sigs[child] = self.sigs[parent].inherited();
        self.procs.many = true;
        // The child's ID word is written in the child's memory: the copy, while the processor
        // runs it, and a word the program does not map is not written, as on Linux. The parent's
        // is written in the parent's, after the copy, so the child does not see it.
        if flags & CLONE_CHILD_SETTID != 0 {
            self.mem.enter_space(id);
            if (flags & CLONE_PARENT_SETTID != 0 || !self.mem.defer_child_tid(ctid, tid as u32))
                && let Some(out) = self.mem.bytes_mut(ctid, 4)
            {
                out.copy_from_slice(&(tid as u32).to_le_bytes());
            }
            self.mem.enter_space(parent_id);
        }
        if flags & CLONE_PARENT_SETTID != 0
            && let Some(out) = self.mem.bytes_mut(ptid, 4)
        {
            out.copy_from_slice(&(tid as u32).to_le_bytes());
        }
        if flags & CLONE_CHILD_CLEARTID != 0 {
            self.threads.set_clear_tid(slot as usize, ctid);
        }
        Step::Start(NewThread {
            slot,
            tid,
            stack,
            tls: (flags & CLONE_SETTLS != 0).then_some(tls),
            vfork: false,
            space: Some(id),
        })
    }

    /// A space no process runs, whose record is free for a new process: not one whose last
    /// process ended and has not been reaped yet, which keeps its tables until then,
    /// so a space after one that waits is found as well. `None` when a world has no
    /// record of spaces, or none is free.
    fn free_space(&mut self) -> Option<usize> {
        self.records()?;
        let held = |space: usize| {
            self.procs
                .procs
                .iter()
                .any(|p| p.drop_space == Some(space as u8) && p.state != State::Free)
        };
        (0..MAX_PROCS).find(|&i| self.procs.spaces[i].users == 0 && !held(i))
    }

    /// The host could not start process `p`'s first thread: the process is undone.
    pub(crate) fn process_failed(&mut self, p: usize) {
        let me = self.threads.slot();
        self.threads.set_vfork_child(me, None);
        self.close_all(p);
        let space = usize::from(self.procs.procs[p].space);
        self.procs.spaces[space].users -= 1;
        // A forked process that never ran: its copy of the memory goes.
        if self.procs.spaces[space].users == 0 {
            self.mem.drop_space(self.procs.spaces[space].id);
        }
        self.procs.procs[p].state = State::Free;
    }

    /// Closes every descriptor of process `p`.
    fn close_all(&mut self, p: usize) {
        let other = p != self.procs.cur;
        if other {
            self.swap_tables(p);
        }
        for fd in 0..FDS {
            if self.procs.procs[p].fds[fd] != 0 {
                self.close_as(fd as u64, p);
            }
        }
        if let Some(d) = self.cwd.take() {
            self.release_desc(usize::from(d));
        }
        if self.locks.used != 0 {
            self.process_locks_closed(p);
        }
        if other {
            self.swap_tables(p);
        }
    }

    /// One more name of each description `fds` names, and of the working folder: a child's copy
    /// of its parent's.
    fn name_again_all(&mut self, fds: &[crate::fd::Named; FDS]) {
        let cwd = self.cwd.map(usize::from);
        for d in fds.iter().filter_map(|&f| crate::fd::named(f)).chain(cwd) {
            if let Some(desc) = self.desc_at_mut(d) {
                desc.refs += 1;
            }
        }
    }

    /// Swaps the sentry's working folder, `umask` and program path with process `p`'s.
    fn swap_tables(&mut self, p: usize) {
        core::mem::swap(&mut self.cwd, &mut self.procs.procs[p].cwd);
        core::mem::swap(&mut self.umask, &mut self.procs.procs[p].umask);
        core::mem::swap(&mut self.exe, &mut self.procs.procs[p].exe);
    }

    /// A child that a parent waits for after `vfork` has called `execve` or ended: the parent goes
    /// on.
    pub(crate) fn release_vfork(&mut self, p: usize) {
        if core::mem::take(&mut self.procs.procs[p].vforked) {
            self.process_changed(usize::from(self.procs.procs[p].parent));
        }
    }

    /// The process's children changed: its waiters are woken after the call.
    fn process_changed(&mut self, p: usize) {
        let proc = &mut self.procs.procs[p];
        proc.seq = proc.seq.wrapping_add(1);
        let seq = proc.seq;
        if core::mem::take(&mut proc.waiting) {
            self.procs.wakes |= 1 << p;
        }
        proc.word = self.mem.set_wait_word(PIPES + p, seq);
    }

    /// The thread waits for a change of process `p`'s children.
    fn block_on_process(&mut self, p: usize) -> Step {
        let proc = &mut self.procs.procs[p];
        if proc.word == 0 {
            proc.word = self.mem.set_wait_word(PIPES + p, proc.seq);
        }
        proc.waiting = true;
        let wait = Wait {
            addr: proc.word,
            value: proc.seq,
            bitset: u32::MAX,
            timeout_ns: None,
        };
        self.waits(Step::Block(wait))
    }

    /// The next wake of a process's waiters, after a call.
    pub(crate) fn process_wake_due(&mut self) -> Option<u64> {
        if self.procs.wakes == 0 {
            return None;
        }
        let p = self.procs.wakes.trailing_zeros() as usize;
        self.procs.wakes &= !(1 << p);
        Some(self.procs.procs[p].word)
    }

    /// The end of the calling process, which is not PID 1: its other threads stop, its
    /// descriptors close, its space's memory goes when no other process runs it, and it waits to
    /// be reaped.
    pub(crate) fn exit_process(&mut self, status: i32) -> Step {
        self.exit_process_as((status & 0xff) << 8, status)
    }

    /// The end of the calling process as `wait_status` says to its parent, and `status` to the
    /// host.
    pub(crate) fn exit_process_as(&mut self, wait_status: i32, status: i32) -> Step {
        let p = self.procs.cur;
        let me = self.threads.slot();
        let stop = self.end_process(p, me, wait_status);
        Step::ExitProcess(crate::ProcessExit { status, stop })
    }

    /// The end of process `p`, which is not the calling one and not PID 1, by a signal:
    /// every thread of it stops. Gives them, a bit each.
    pub(crate) fn end_process_of(&mut self, p: usize, me: usize, wait_status: i32) -> u64 {
        let back = self.procs.cur;
        // Its memory is given back in its own space, not the caller's.
        let id = |s: &Self, q: usize| s.procs.spaces[usize::from(s.procs.procs[q].space)].id;
        let (mine, theirs) = (id(self, back), id(self, p));
        self.enter_process(p);
        if mine != theirs {
            self.mem.enter_space(theirs);
        }
        let stop = self.end_process(p, me, wait_status);
        if mine != theirs {
            self.mem.enter_space(mine);
        }
        self.enter_process(back);
        stop
    }

    /// Ends process `p`, which is the one loaded, except for the thread in `me` (a slot no
    /// thread of `p` holds ends them all). Gives the slots of its other threads, which the caller
    /// stops. Its memory goes, and its parent sees it end, once they have stopped
    /// ([`Self::stopped_slots`]): a thread still running would write the memory that
    /// another process was given.
    fn end_process(&mut self, p: usize, me: usize, wait_status: i32) -> u64 {
        let stop = self.threads.remove_process(p as u8, me);
        // A thread that waited to open a FIFO leaves its pipe before the descriptors go.
        self.fifo_threads_stopped(stop);
        self.close_all(p);
        let space = usize::from(self.procs.procs[p].space);
        self.procs.spaces[space].users -= 1;
        if self.procs.spaces[space].users == 0 {
            self.procs.procs[p].drop_space = Some(space as u8);
        }
        // Its children are PID 1's from now on.
        for (q, child) in self.procs.procs.iter_mut().enumerate() {
            if q != p && child.state != State::Free && usize::from(child.parent) == p {
                child.parent = 0;
            }
        }
        self.release_vfork(p);
        self.procs.procs[p].state = State::Ending(wait_status);
        self.procs.procs[p].stopping = stop;
        if stop == 0 {
            self.finish_process(p);
        }
        stop
    }

    /// The host stopped the threads in `slots`, which were ending: their slots are free, and each
    /// process that waited for them ends now.
    pub(crate) fn stopped_slots(&mut self, slots: u64) {
        for p in 0..MAX_PROCS {
            let proc = &mut self.procs.procs[p];
            if matches!(proc.state, State::Ending(_)) && proc.stopping & slots != 0 {
                proc.stopping &= !slots;
                if proc.stopping == 0 {
                    self.finish_process(p);
                }
            }
        }
    }

    /// Process `p`, whose threads have all stopped, ends: its memory goes when no other process
    /// runs its space, and it waits to be reaped.
    fn finish_process(&mut self, p: usize) {
        let State::Ending(wait_status) = self.procs.procs[p].state else {
            return;
        };
        let back = self.procs.cur;
        // Its memory is given back in its own space, not the caller's.
        let id = |s: &Self, q: usize| s.procs.spaces[usize::from(s.procs.procs[q].space)].id;
        let (mine, theirs) = (id(self, back), id(self, p));
        self.enter_process(p);
        if mine != theirs {
            self.mem.enter_space(theirs);
        }
        if self.procs.procs[p].drop_space.is_some() {
            self.forget_shared_space();
            self.heap.release_all(&mut self.mem);
            self.heap = Heap::EMPTY;
        }
        if mine != theirs {
            self.mem.enter_space(mine);
        }
        self.enter_process(back);
        self.procs.procs[p].state = State::Ended(wait_status);
        self.process_changed(usize::from(self.procs.procs[p].parent));
        self.raise_child(p, wait_status);
    }

    /// The first child of the caller that `select` picks and has ended, with its wait status,
    /// and whether any child is picked at all. The children `wait4` and `waitid` look at.
    fn ended_child(
        &self,
        me: usize,
        select: impl Fn(&Proc) -> bool,
    ) -> (bool, Option<(usize, i32)>) {
        let mut any = false;
        for (q, proc) in self.procs.procs.iter().enumerate() {
            if q != me
                && proc.state != State::Free
                && usize::from(proc.parent) == me
                && select(proc)
            {
                any = true;
                if let State::Ended(code) = proc.state {
                    return (true, Some((q, code)));
                }
            }
        }
        (any, None)
    }

    /// Reaps the ended child `q`: its space goes back, and its slot is free. Returns its record.
    fn reap(&mut self, q: usize) -> Proc {
        let reaped = self.procs.procs[q];
        if let Some(space) = reaped.drop_space {
            let id = self.procs.spaces[usize::from(space)].id;
            self.mem.drop_space(id);
        }
        self.procs.procs[q].state = State::Free;
        reaped
    }

    /// Writes `rusage` as zeroes, when the program asked for it.
    fn zero_rusage(&mut self, rusage: u64) -> Option<()> {
        if rusage == 0 {
            return Some(());
        }
        self.mem.bytes_mut(rusage, RUSAGE_SIZE)?.fill(0);
        Some(())
    }

    /// `wait4`: reaps an ended child, or waits for one.
    fn wait4(&mut self, pid: i64, status: u64, options: u64, rusage: u64) -> Step {
        if options & !WAIT_OPTIONS != 0 {
            return Step::Return(-errno::EINVAL);
        }
        let me = self.procs.cur;
        // -1 is any child, 0 a child in the caller's group, below -1 one in that group.
        let group = self.procs.procs[me].pgid;
        let (any, ended) = self.ended_child(me, |q| match pid {
            -1 => true,
            0 => q.pgid == group,
            _ if pid < -1 => q.pgid == -pid,
            _ => q.pid == pid,
        });
        let Some((q, code)) = ended else {
            return match (any, options & WNOHANG != 0) {
                (false, _) => Step::Return(-ECHILD),
                (true, true) => Step::Return(0),
                (true, false) => self.block_on_process(me),
            };
        };
        if status != 0 {
            let Some(out) = self.mem.bytes_mut(status, 4) else {
                return Step::Return(-errno::EFAULT);
            };
            out.copy_from_slice(&(code as u32).to_le_bytes());
        }
        if self.zero_rusage(rusage).is_none() {
            return Step::Return(-errno::EFAULT);
        }
        Step::Return(self.reap(q).pid)
    }

    /// `waitid(which, upid, infop, options, rusage)`: as `wait4`, with the child's end written as
    /// a `siginfo`, and `WNOWAIT` to leave the child to be waited for again.
    fn waitid(&mut self, which: u64, upid: i64, info: u64, options: u64, rusage: u64) -> Step {
        if !matches!(which, P_ALL | P_PID | P_PGID)
            || options & !WAITID_OPTIONS != 0
            || options & (WEXITED | WSTOPPED | WCONTINUED) == 0
        {
            return Step::Return(-errno::EINVAL);
        }
        let me = self.procs.cur;
        // P_PGID with 0 is the caller's group.
        let group = match (which, upid) {
            (P_PGID, 0) => self.procs.procs[me].pgid,
            _ => upid,
        };
        let (any, ended) = self.ended_child(me, |q| match which {
            P_PID => q.pid == upid,
            P_PGID => q.pgid == group,
            _ => true,
        });
        let Some((q, code)) = ended else {
            if !any {
                return Step::Return(-ECHILD);
            }
            if options & WNOHANG == 0 {
                return self.block_on_process(me);
            }
            if info != 0 {
                let Some(out) = self.mem.bytes_mut(info, SIGINFO_SIZE) else {
                    return Step::Return(-errno::EFAULT);
                };
                out.fill(0);
            }
            return Step::Return(0);
        };
        let child = self.procs.procs[q];
        // A status word: an exit's status is in bits 8 to 15, a signal's number in bits 0 to 6.
        let (si_code, si_status) = if code & 0x7f == 0 {
            (CLD_EXITED, (code >> 8) & 0xff)
        } else {
            (CLD_KILLED, code & 0x7f)
        };
        if info != 0 {
            let Some(out) = self.mem.bytes_mut(info, SIGINFO_SIZE) else {
                return Step::Return(-errno::EFAULT);
            };
            out.fill(0);
            let fields = [
                (0, SIGCHLD_NUM),
                (8, si_code),
                (16, child.pid as i32),
                (24, si_status),
            ];
            for (at, value) in fields {
                out[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
        if self.zero_rusage(rusage).is_none() {
            return Step::Return(-errno::EFAULT);
        }
        if options & WNOWAIT == 0 {
            self.reap(q);
        }
        Step::Return(0)
    }

    /// For `execve`: when another process runs this one's space, a new space for it,
    /// made before the point of no return. `Ok(None)` when the space is its own.
    pub(crate) fn exec_space(&mut self) -> Result<Option<(usize, u32)>, i64> {
        let space = usize::from(self.procs.procs[self.procs.cur].space);
        if self.procs.spaces[space].users <= 1 {
            return Ok(None);
        }
        let Some(free) = self.free_space() else {
            return Err(errno::ENOMEM);
        };
        let id = self.mem.new_space().ok_or(errno::ENOMEM)?;
        Ok(Some((free, id)))
    }

    /// Past `execve`'s point of no return: the process leaves the space it shared for `new`,
    /// whose record is `heap`, and its processor runs it from now on.
    pub(crate) fn move_to_space(&mut self, (new, id): (usize, u32), heap: Heap) {
        let old = self.procs.loaded;
        self.procs.spaces[old].users -= 1;
        if let Some(heaps) = self.mem.space_records().filter(|r| r.len() >= MAX_PROCS) {
            heaps[old] = core::mem::replace(&mut self.heap, heap);
        }
        self.procs.spaces[new] = Space { users: 1, id };
        self.procs.procs[self.procs.cur].space = new as u8;
        self.procs.loaded = new;
        self.mem.enter_space(id);
    }
}
