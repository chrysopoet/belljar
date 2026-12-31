//! Signals: the actions a process sets, the masks and pending signals, `kill`,
//! `tkill` and `tgkill`, and a handler's frame, built when a call returns and read back by
//! `rt_sigreturn`. [`Sentry::interrupt_due`] also names computing threads to interrupt.

use crate::proc::State;
use crate::{Memory, ProcessExit, Sentry, Step, errno, nr, put_u32, put_u64};

/// The signals a process has: 1 to 64.
pub const NSIG: usize = 64;
const SIGKILL: u64 = 9;
pub(crate) const SIGPIPE: u64 = 13;
const SIGCHLD: u64 = 17;
const SIGCONT: u64 = 18;
const SIGSTOP: u64 = 19;
const SIGTSTP: u64 = 20;
const SIGTTIN: u64 = 21;
const SIGTTOU: u64 = 22;
const SIGURG: u64 = 23;
const SIGWINCH: u64 = 28;
const SIGSEGV: u64 = 11;
const SIG_DFL: u64 = 0;
const SIG_IGN: u64 = 1;
/// `SA_RESTART`, `SA_NODEFER`, `SA_RESETHAND`, `SA_ONSTACK`: what delivery reads of the flags.
const SA_ONSTACK: u64 = 0x0800_0000;
const SA_RESTART: u64 = 0x1000_0000;
const SA_NODEFER: u64 = 0x4000_0000;
const SA_RESETHAND: u64 = 0x8000_0000;
const SS_ONSTACK: u32 = 1;
const SS_DISABLE: u32 = 2;
/// Linux's `MINSIGSTKSZ` on aarch64.
const MINSIGSTKSZ: u64 = 5120;
const SIGSET_SIZE: u64 = 8;
const SI_USER: i32 = 0;
const SI_TKILL: i32 = -6;
/// The code of a POSIX timer's signal.
const SI_TIMER: i32 = -2;
/// `CLD_EXITED` and `CLD_KILLED`.
const CLD_EXITED: i32 = 1;
const CLD_KILLED: i32 = 2;
/// `SEGV_MAPERR` and `SEGV_ACCERR`: fault codes in `siginfo.si_code` for synchronous `SIGSEGV`.
const SEGV_MAPERR: i32 = 1;
const SEGV_ACCERR: i32 = 2;
/// Linux arm64 places fpsimd_context at the start of sigcontext.__reserved.
pub const FPSIMD_OFFSET: usize = MCONTEXT + 288;
/// Header, FPSR and FPCR followed by the 32 128-bit vector registers.
pub const FPSIMD_SIZE: usize = 16 + 32 * 16;
/// Allow the end record after the vector state, rounded to 16 bytes.
const FRAME_SIZE: u64 = (FPSIMD_OFFSET + FPSIMD_SIZE + 16) as u64;
/// `mov x8, #139` and `svc #0`: `rt_sigreturn`, the kernel's own return from a handler.
const SIGRETURN_CODE: [u32; 2] = [0xd280_1168, 0xd400_0001];
const UC: usize = 128;
const MCONTEXT: usize = UC + 176;
/// Where a pending signal's mask bits are never kept: `SIGKILL` and `SIGSTOP` cannot be blocked.
const UNBLOCKABLE: u64 = 1 << (SIGKILL - 1) | 1 << (SIGSTOP - 1);

/// What a process does on one signal.
#[derive(Clone, Copy)]
pub(crate) struct Action {
    handler: u64,
    flags: u64,
    restorer: u64,
    mask: u64,
}

impl Action {
    const DEFAULT: Action = Action {
        handler: SIG_DFL,
        flags: 0,
        restorer: 0,
        mask: 0,
    };
}

/// Who sent a pending signal and how: the last send's, as a standard signal does not queue. The
/// words of `siginfo` after the code: `pid` at 16 (a timer's ID for `SI_TIMER`), `extra` at 20 (a
/// timer's overrun) and `value` at 24 (a child's status, or a timer's `sigval`).
#[derive(Clone, Copy)]
struct Info {
    code: i32,
    pid: i32,
    extra: i32,
    value: u64,
}

impl Info {
    fn write(self, sig: u64, out: &mut [u8]) {
        put_u32(out, 0, sig as u32);
        put_u32(out, 8, self.code as u32);
        put_u32(out, 16, self.pid as u32);
        put_u32(out, 20, self.extra as u32);
        put_u64(out, 24, self.value);
    }

    const NONE: Info = Info::new(0, 0);

    const fn new(code: i32, pid: i32) -> Info {
        Info {
            code,
            pid,
            extra: 0,
            value: 0,
        }
    }
}

/// The signals of a process: its actions, and what is pending for it as a whole.
#[derive(Clone, Copy)]
pub(crate) struct Signals {
    actions: [Action; NSIG],
    pending: u64,
    info: [Info; NSIG],
    /// The process's real-time timer, which `fork` does not copy and `execve` keeps.
    pub(crate) alarm: crate::timer::Alarm,
    /// The process's POSIX timers, by ID, which neither `fork` nor `execve` keeps.
    pub(crate) timers: [crate::timer::PosixTimer; crate::timer::TIMERS],
}

impl Signals {
    pub(crate) const NEW: Signals = Signals {
        actions: [Action::DEFAULT; NSIG],
        pending: 0,
        info: [Info::NONE; NSIG],
        alarm: crate::timer::Alarm { at: 0, every: 0 },
        timers: [crate::timer::PosixTimer::FREE; crate::timer::TIMERS],
    };

    /// A new process's: the parent's actions, nothing pending and no timer.
    pub(crate) fn inherited(&self) -> Signals {
        Signals {
            pending: 0,
            alarm: crate::timer::Alarm::default(),
            timers: [crate::timer::PosixTimer::FREE; crate::timer::TIMERS],
            ..*self
        }
    }

    /// After `execve`: a caught signal is the default again, an ignored one stays ignored. The
    /// POSIX timers are deleted, as on Linux.
    fn exec(&mut self) {
        for a in self.actions.iter_mut() {
            if a.handler != SIG_IGN {
                *a = Action::DEFAULT;
            }
        }
        self.timers = [crate::timer::PosixTimer::FREE; crate::timer::TIMERS];
    }
}

/// The signals of a thread: its mask, what is pending for it, and its alternate stack.
#[derive(Clone, Copy)]
pub(crate) struct ThreadSignals {
    /// Signals that wake this thread for consumption even while blocked.
    waiting_for: u64,
    pub(crate) mask: u64,
    pub(crate) pending: u64,
    alt_sp: u64,
    alt_size: u64,
    alt_flags: u32,
    /// The thread's own mask while a call waits with a mask of its own (`rt_sigsuspend`, the
    /// mask of `ppoll` or `epoll_pwait`), given back when the call returns, or kept in the frame
    /// of the handler of the signal that ended it.
    saved: Option<u64>,
}

impl ThreadSignals {
    pub(crate) const NEW: ThreadSignals = ThreadSignals::inheriting(0);

    /// A new thread's: its creator's mask, no alternate stack, nothing pending.
    pub(crate) const fn inheriting(mask: u64) -> ThreadSignals {
        ThreadSignals {
            waiting_for: 0,
            mask,
            pending: 0,
            alt_sp: 0,
            alt_size: 0,
            alt_flags: SS_DISABLE,
            saved: None,
        }
    }
}

/// The registers of a program that a handler's frame saves and restores.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Regs {
    /// `x0` to `x30`.
    pub x: [u64; 31],
    /// The program's stack pointer.
    pub sp: u64,
    /// The program counter: where it runs next.
    pub pc: u64,
    /// The processor state (`SPSR_EL1`).
    pub pstate: u64,
}

/// What [`Sentry::deliver`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// No signal was due: the registers are as they were.
    None,
    /// A handler will run: the registers are its entry, with its frame on the stack.
    Handled,
    /// The signal's action ends the process, or the frame could not be written: the caller carries
    /// out this step instead of returning to the program.
    Fatal(Step),
}

/// Whether the default action of `sig` does nothing: it is ignored, or it stops a process, which
/// a world cannot (no job control).
fn default_ignored(sig: u64) -> bool {
    matches!(
        sig,
        SIGCHLD | SIGCONT | SIGSTOP | SIGTSTP | SIGTTIN | SIGTTOU | SIGURG | SIGWINCH
    )
}

/// Whether `sig` is a signal a program may name.
fn valid(sig: u64) -> bool {
    (1..=NSIG as u64).contains(&sig)
}

const fn bit(sig: u64) -> u64 {
    1 << (sig - 1)
}

/// The calls that restart after a handler when it has `SA_RESTART`.
fn restartable(call: u64) -> bool {
    matches!(
        call,
        nr::READ | nr::WRITE | nr::WRITEV | nr::WAIT4 | nr::FLOCK | nr::FCNTL
    )
}

/// Whether `nr` may be a call about signals: the test every call passes.
#[inline(always)]
pub(crate) fn is_signal_call(nr: u64) -> bool {
    (nr::KILL..=nr::RT_SIGTIMEDWAIT).contains(&nr)
}

impl<'a, M: Memory> Sentry<'a, M> {
    fn signals(&mut self) -> &mut Signals {
        &mut self.sigs[self.procs.cur]
    }

    /// Answers a call about signals, or `None` when `nr` is not one.
    pub(crate) fn signal_call(&mut self, nr: u64, a: [u64; 6]) -> Option<Step> {
        Some(match nr {
            nr::RT_SIGACTION => Step::Return(self.sigaction(a[0], a[1], a[2], a[3])),
            nr::RT_SIGPROCMASK => Step::Return(self.sigprocmask(a[0], a[1], a[2], a[3])),
            nr::SIGALTSTACK => Step::Return(self.sigaltstack(a[0], a[1])),
            nr::RT_SIGPENDING => Step::Return(self.sigpending(a[0], a[1])),
            nr::RT_SIGTIMEDWAIT => self.timed_wait(a[0], a[1], a[2], a[3]),
            // Waits, with `mask` for the wait, until a signal ends it: its answer is `EINTR`.
            nr::RT_SIGSUSPEND => self.with_wait_mask(a[0], a[1], |s| s.poll_wait(None)),
            nr::KILL => self.kill(a[0] as i64, a[1]),
            nr::TKILL => self.tgkill(0, a[0] as i64, a[1]),
            nr::TGKILL => self.tgkill(a[0] as i64, a[1] as i64, a[2]),
            _ => return None,
        })
    }

    /// `rt_sigaction`: the action of `sig` is read back into `old` and set from `new`.
    fn sigaction(&mut self, sig: u64, new: u64, old: u64, size: u64) -> i64 {
        if size != SIGSET_SIZE || !valid(sig) || (new != 0 && (sig == SIGKILL || sig == SIGSTOP)) {
            return -errno::EINVAL;
        }
        let set = if new == 0 {
            None
        } else {
            match self.mem.bytes(new, 32) {
                Some(b) => {
                    let w = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap_or([0; 8]));
                    Some(Action {
                        handler: w(0),
                        flags: w(8),
                        restorer: w(16),
                        mask: w(24) & !UNBLOCKABLE,
                    })
                }
                None => return -errno::EFAULT,
            }
        };
        let current = self.signals().actions[sig as usize - 1];
        if old != 0 {
            let Some(out) = self.mem.bytes_mut(old, 32) else {
                return -errno::EFAULT;
            };
            put_u64(out, 0, current.handler);
            put_u64(out, 8, current.flags);
            put_u64(out, 16, current.restorer);
            put_u64(out, 24, current.mask);
        }
        if let Some(action) = set {
            self.signals().actions[sig as usize - 1] = action;
            // A signal that is now ignored is discarded wherever it waits.
            if action.handler == SIG_IGN || (action.handler == SIG_DFL && default_ignored(sig)) {
                self.discard(sig);
            }
        }
        0
    }

    /// Drops signal `sig` from what is pending for the calling process and its threads.
    fn discard(&mut self, sig: u64) {
        self.signals().pending &= !bit(sig);
        let p = self.procs.cur as u8;
        let slots = self.threads.slots_of(p);
        for slot in 0..crate::thread::MAX_THREADS {
            if slots & (1 << slot) != 0
                && let Some(t) = self.threads.sig(slot)
            {
                t.pending &= !bit(sig);
            }
        }
    }

    /// Runs a call that waits with the mask at `set` in place of the thread's own: the
    /// thread's mask is kept while the call waits, and given back when it returns with no signal
    /// due; with one due, the handler's frame keeps it, and `rt_sigreturn` gives it back. A `set`
    /// of 0 changes nothing.
    pub(crate) fn with_wait_mask(
        &mut self,
        set: u64,
        size: u64,
        call: impl FnOnce(&mut Self) -> Step,
    ) -> Step {
        if set == 0 {
            return call(self);
        }
        if size != SIGSET_SIZE {
            return Step::Return(-errno::EINVAL);
        }
        let Some(mask) = self
            .mem
            .bytes(set, 8)
            .map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])) & !UNBLOCKABLE)
        else {
            return Step::Return(-errno::EFAULT);
        };
        let Some(t) = self.threads.sig_now() else {
            return Step::Return(-errno::ESRCH);
        };
        // Asked again after a wake, the call finds the thread's own mask kept already.
        t.saved = t.saved.or(Some(t.mask));
        t.mask = mask;
        self.check_signals(self.threads.slot());
        let step = call(self);
        if !matches!(step, Step::Block(_)) && !self.signal_due() {
            self.give_back_mask();
        }
        step
    }

    /// The thread's own mask comes back, after a call that waited with a mask of its own.
    fn give_back_mask(&mut self) {
        if let Some(t) = self.threads.sig_now()
            && let Some(mask) = t.saved.take()
        {
            t.mask = mask;
            self.check_signals(self.threads.slot());
        }
    }

    // Keep the normal mask while asleep. A matching blocked signal wakes the wait
    // without first running a handler or triggering a default fatal disposition.
    fn timed_wait(&mut self, set: u64, out: u64, timeout: u64, size: u64) -> Step {
        let step = self.try_wait_signal(set, out, timeout, size);
        if !matches!(step, Step::Block(_)) {
            if let Some(t) = self.threads.sig_now() {
                t.waiting_for = 0;
            }
            self.set_poll_until(0);
        }
        step
    }

    fn try_wait_signal(&mut self, set: u64, out: u64, timeout: u64, size: u64) -> Step {
        if size != SIGSET_SIZE {
            return Step::Return(-errno::EINVAL);
        }
        let Some(bytes) = self.mem.bytes(set, 8) else {
            return Step::Return(-errno::EFAULT);
        };
        let mask = u64::from_le_bytes(bytes.try_into().unwrap_or_default()) & !UNBLOCKABLE;
        let limit = if timeout == 0 {
            None
        } else {
            match self.timeout(timeout, false, 1) {
                Ok(ns) => Some(ns),
                Err(e) => return Step::Return(-e),
            }
        };
        let Some(t) = self.threads.sig_now() else {
            return Step::Return(-errno::ESRCH);
        };
        let signals = &mut self.sigs[self.procs.cur];
        let pending = if t.pending & mask != 0 {
            &mut t.pending
        } else {
            &mut signals.pending
        };
        let bits = *pending & mask;
        if bits == 0 {
            t.waiting_for = mask;
            return match self.poll_answer(0, Ok(limit)) {
                Step::Return(0) => Step::Return(-errno::EAGAIN),
                step => step,
            };
        }
        let index = bits.trailing_zeros();
        *pending &= !(1u64 << index);
        let sig = u64::from(index) + 1;
        if out != 0 {
            let Some(dest) = self.mem.bytes_mut(out, 128) else {
                return Step::Return(-errno::EFAULT);
            };
            dest.fill(0);
            signals.info[index as usize].write(sig, dest);
        }
        Step::Return(sig as i64)
    }

    /// `rt_sigprocmask`: the thread's mask is read back into `old` and changed by `set`.
    fn sigprocmask(&mut self, how: u64, set: u64, old: u64, size: u64) -> i64 {
        if size != SIGSET_SIZE || (set != 0 && how > 2) {
            return -errno::EINVAL;
        }
        let new = if set == 0 {
            None
        } else {
            match self.mem.bytes(set, 8) {
                Some(b) => Some(u64::from_le_bytes(b.try_into().unwrap_or([0; 8]))),
                None => return -errno::EFAULT,
            }
        };
        let Some(current) = self.threads.sig_now().map(|t| t.mask) else {
            return -errno::ESRCH;
        };
        if old != 0 {
            let Some(out) = self.mem.bytes_mut(old, 8) else {
                return -errno::EFAULT;
            };
            put_u64(out, 0, current);
        }
        if let Some(set) = new {
            let mask = match how {
                0 => current | set,
                1 => current & !set,
                _ => set,
            } & !UNBLOCKABLE;
            if let Some(t) = self.threads.sig_now() {
                t.mask = mask;
            }
            self.check_signals(self.threads.slot());
        }
        0
    }

    /// `sigaltstack`: the thread's alternate stack is read back into `old` and set from `new`.
    fn sigaltstack(&mut self, new: u64, old: u64) -> i64 {
        let set = if new == 0 {
            None
        } else {
            match self.mem.bytes(new, 24) {
                Some(b) => {
                    let sp = u64::from_le_bytes(b[0..8].try_into().unwrap_or([0; 8]));
                    let flags = u32::from_le_bytes(b[8..12].try_into().unwrap_or([0; 4]));
                    let size = u64::from_le_bytes(b[16..24].try_into().unwrap_or([0; 8]));
                    if flags & !(SS_DISABLE | 1 << 31) != 0 {
                        return -errno::EINVAL;
                    }
                    if flags & SS_DISABLE == 0 && size < MINSIGSTKSZ {
                        return -errno::ENOMEM;
                    }
                    Some((sp, size, flags & SS_DISABLE))
                }
                None => return -errno::EFAULT,
            }
        };
        let Some(t) = self.threads.sig_now() else {
            return -errno::ESRCH;
        };
        let (sp, size, flags) = (t.alt_sp, t.alt_size, t.alt_flags);
        if old != 0 {
            let Some(out) = self.mem.bytes_mut(old, 24) else {
                return -errno::EFAULT;
            };
            put_u64(out, 0, sp);
            put_u32(out, 8, flags);
            put_u32(out, 12, 0);
            put_u64(out, 16, size);
        }
        if let Some((sp, size, flags)) = set
            && let Some(t) = self.threads.sig_now()
        {
            t.alt_sp = sp;
            t.alt_size = size;
            t.alt_flags = flags;
        }
        0
    }

    /// `rt_sigpending`: the signals pending for the thread and its process.
    fn sigpending(&mut self, out: u64, size: u64) -> i64 {
        if size != SIGSET_SIZE {
            return -errno::EINVAL;
        }
        let mine = self.threads.sig_now().map_or(0, |t| t.pending);
        let all = mine | self.signals().pending;
        match self.mem.bytes_mut(out, 8) {
            Some(b) => {
                put_u64(b, 0, all);
                0
            }
            None => -errno::EFAULT,
        }
    }

    /// `kill`: a signal to a process, or to every process of the world's one group.
    fn kill(&mut self, pid: i64, sig: u64) -> Step {
        if sig != 0 && !valid(sig) {
            return Step::Return(-errno::EINVAL);
        }
        let me = self.procs.cur;
        let live = |p: &crate::proc::Proc| p.state == State::Running;
        // 0 names the caller's group, below -1 the group of that number.
        let group = self.procs.procs[me].pgid;
        let mut targets = 0u64;
        for (i, p) in self.procs.procs.iter().enumerate() {
            let named = match pid {
                0 => live(p) && p.pgid == group,
                i64::MIN..=-2 => live(p) && p.pgid == pid.wrapping_neg(),
                -1 => live(p) && i != 0 && i != me,
                _ => live(p) && p.pid == pid,
            };
            if named {
                targets |= 1 << i;
            }
        }
        if targets == 0 {
            return Step::Return(-errno::ESRCH);
        }
        let info = Info::new(SI_USER, self.procs.procs[me].pid as i32);
        self.send_to(targets, None, sig, info)
    }

    /// `tkill` and `tgkill`: a signal to one thread. A `tgid` of 0 names no process.
    fn tgkill(&mut self, tgid: i64, tid: i64, sig: u64) -> Step {
        if tid <= 0 || (sig != 0 && !valid(sig)) {
            return Step::Return(-errno::EINVAL);
        }
        let Some(slot) = self.threads.find(tid) else {
            return Step::Return(-errno::ESRCH);
        };
        let Some(p) = self.threads.process_of(slot) else {
            return Step::Return(-errno::ESRCH);
        };
        if tgid != 0 && self.procs.procs[usize::from(p)].pid != tgid {
            return Step::Return(-errno::ESRCH);
        }
        let info = Info::new(SI_TKILL, self.procs.procs[self.procs.cur].pid as i32);
        self.send_to(1 << p, Some(slot), sig, info)
    }

    /// Sends `sig` to each process in `targets`, a bit each, or to the thread `thread` of the one.
    /// A process the signal ends is ended here, the caller's last: the step says what the caller
    /// carries out.
    fn send_to(&mut self, targets: u64, thread: Option<usize>, sig: u64, info: Info) -> Step {
        if sig == 0 {
            return Step::Return(0);
        }
        let me = self.procs.cur;
        let mut stop = 0u64;
        let mut own = false;
        for p in 0..crate::proc::MAX_PROCS {
            if targets & (1 << p) == 0 {
                continue;
            }
            if self.generate(p, thread, sig, info) {
                if p == 0 {
                    return self.world_ends(sig);
                }
                if p == me {
                    own = true;
                } else {
                    stop |= self.end_process_of(p, 0, signal_status(sig));
                }
            }
        }
        if own {
            return self.end_for_signal(sig, stop);
        }
        match stop {
            0 => Step::Return(0),
            stop => Step::Stop(stop),
        }
    }

    /// The step that ends the world because `sig` ended its first process.
    fn world_ends(&self, sig: u64) -> Step {
        Step::Forward {
            nr: nr::EXIT_GROUP,
            args: [128 + sig, 0, 0, 0, 0, 0],
        }
    }

    /// The calling process ends because of `sig`.
    fn end_for_signal(&mut self, sig: u64, stop: u64) -> Step {
        if self.procs.cur == 0 {
            return self.world_ends(sig);
        }
        match self.exit_process_as(signal_status(sig), 128 + sig as i32) {
            Step::ExitProcess(e) => Step::ExitProcess(ProcessExit {
                stop: e.stop | stop,
                ..e
            }),
            other => other,
        }
    }

    /// Makes `sig` pending for process `p`, or for its thread `thread`, if its action does not
    /// ignore it. Gives whether the action ends the process, now (the default of most signals,
    /// when a thread does not block it).
    fn generate(&mut self, p: usize, thread: Option<usize>, sig: u64, info: Info) -> bool {
        let action = self.sigs[p].actions[sig as usize - 1];
        let ignored =
            action.handler == SIG_IGN || (action.handler == SIG_DFL && default_ignored(sig));
        let slots = self.threads.slots_of(p as u8);
        // The thread that takes the signal: the one named, or the first that does not block it.
        let mut target = thread;
        if target.is_none() {
            for slot in 0..crate::thread::MAX_THREADS {
                if slots & (1 << slot) != 0
                    && self
                        .threads
                        .sig(slot)
                        .is_some_and(|t| t.mask & bit(sig) == 0)
                {
                    target = Some(slot);
                    break;
                }
            }
        }
        let blocked = target
            .is_none_or(|s| self.threads.sig(s).is_none_or(|t| t.mask & bit(sig) != 0))
            && sig != SIGKILL;
        if ignored && !blocked {
            return false;
        }
        self.sigs[p].info[sig as usize - 1] = info;
        match target {
            Some(s) if thread.is_some() || !blocked => {
                if let Some(t) = self.threads.sig(s) {
                    t.pending |= bit(sig);
                }
                self.check_signals(s);
            }
            _ => self.sigs[p].pending |= bit(sig),
        }
        if blocked {
            let mut sleepers = self.waiting & slots;
            if let Some(s) = thread {
                sleepers &= 1 << s;
            }
            while sleepers != 0 {
                let slot = sleepers.trailing_zeros() as usize;
                sleepers &= sleepers - 1;
                if self
                    .threads
                    .sig(slot)
                    .is_some_and(|t| t.waiting_for & bit(sig) != 0)
                {
                    self.interrupts |= 1 << slot;
                    self.active = true;
                    break;
                }
            }
            return false;
        }
        if action.handler == SIG_DFL && !default_ignored(sig) {
            // Ends the process, whatever its threads do: the pending bit goes with it.
            return true;
        }
        if let Some(s) = target
            && (s != self.threads.slot() || self.waiting & (1 << s) != 0)
        {
            self.interrupts |= 1 << s;
            self.active = true;
        }
        false
    }

    /// A signal from the sentry itself to the calling thread or process: `SIGPIPE` to a writer,
    /// which the write's answer then delivers.
    pub(crate) fn raise(&mut self, sig: u64) -> Option<Step> {
        let info = Info::new(SI_USER, self.procs.procs[self.procs.cur].pid as i32);
        let me = self.threads.slot();
        if self.generate(self.procs.cur, Some(me), sig, info) {
            return Some(self.end_for_signal(sig, 0));
        }
        None
    }

    /// `sig` from the sentry to process `p`, with `code` and no sender: a timer's `SIGALRM`. It
    /// ends no process here: a waiting thread of the process is cut short, and the thread that
    /// takes it carries out its action when its call returns, a fatal one too.
    pub(crate) fn post(&mut self, p: usize, sig: u64, code: i32) {
        self.post_info(p, None, sig, Info::new(code, 0));
    }

    /// The signal of POSIX timer `id` of process `p`, posted as [`Sentry::post`] posts, to the
    /// process or to its thread in `thread`, with `SI_TIMER`, the timer's ID, its overrun and its
    /// `sigval`.
    pub(crate) fn post_timer(
        &mut self,
        p: usize,
        thread: Option<usize>,
        sig: u64,
        id: i32,
        overrun: i32,
        value: u64,
    ) {
        let info = Info {
            code: SI_TIMER,
            pid: id,
            extra: overrun,
            value,
        };
        self.post_info(p, thread, sig, info);
    }

    /// When `sig` from POSIX timer `id` is still pending for process `p` or one of its threads,
    /// adds `expiries` to the overrun it carries, at most `i32::MAX` (`DELAYTIMER_MAX`), and gives
    /// the new overrun: the signal is not sent again, as a timer's signal is queued once.
    pub(crate) fn add_overrun(
        &mut self,
        p: usize,
        sig: u64,
        id: i32,
        expiries: u64,
    ) -> Option<i32> {
        let info = self.sigs[p].info[sig as usize - 1];
        if info.code != SI_TIMER || info.pid != id {
            return None;
        }
        let mut pending = self.sigs[p].pending;
        let slots = self.threads.slots_of(p as u8);
        for slot in 0..crate::thread::MAX_THREADS {
            if slots & (1 << slot) != 0 {
                pending |= self.threads.sig(slot).map_or(0, |t| t.pending);
            }
        }
        if pending & bit(sig) == 0 {
            return None;
        }
        let overrun = (i64::from(info.extra) + expiries.min(i32::MAX as u64) as i64)
            .min(i64::from(i32::MAX)) as i32;
        self.sigs[p].info[sig as usize - 1].extra = overrun;
        Some(overrun)
    }

    fn post_info(&mut self, p: usize, thread: Option<usize>, sig: u64, info: Info) {
        if self.generate(p, thread, sig, info) {
            let waiting = self.threads.slots_of(p as u8) & self.waiting;
            if waiting != 0 {
                self.interrupts |= waiting;
                self.active = true;
            }
        }
    }

    /// `SIGCHLD` to the parent of process `child`, which has ended with `status` (a wait status).
    pub(crate) fn raise_child(&mut self, child: usize, status: i32) {
        let parent = usize::from(self.procs.procs[child].parent);
        let (code, value) = if status & 0x7f == 0 {
            (CLD_EXITED, (status >> 8) & 0xff)
        } else {
            (CLD_KILLED, status & 0x7f)
        };
        let info = Info {
            value: value as u64,
            ..Info::new(code, self.procs.procs[child].pid as i32)
        };
        // `SIGCHLD`'s default ends nothing, so no process ends here.
        let _ = self.generate(parent, None, SIGCHLD, info);
    }

    /// The next thread whose wait or computation must be interrupted.
    #[inline]
    pub fn interrupt_due(&mut self) -> Option<u32> {
        if self.interrupts == 0 {
            return None;
        }
        let slot = self.interrupts.trailing_zeros();
        self.interrupts &= !(1 << slot);
        Some(slot)
    }

    /// Whether any signal work may be due: the test a call with no signals passes, and no more.
    /// When it is false, [`Sentry::interrupt_due`] and [`Sentry::signal_due`] have nothing to give.
    #[inline(always)]
    pub fn signals_active(&self) -> bool {
        self.active
    }

    /// Whether a signal is due for the thread whose call is answered, so its wait is not begun and
    /// its call returns through [`Sentry::deliver`]. A thread that nothing was sent to, and whose
    /// mask did not change, costs one test.
    #[inline]
    pub fn signal_due(&mut self) -> bool {
        if !self.active || self.sig_check & (1 << self.threads.slot()) == 0 {
            return false;
        }
        self.signal_due_slow()
    }

    fn signal_due_slow(&mut self) -> bool {
        let slot = self.threads.slot();
        // A thread of a process that ended takes no signal: it stops, and the process it belonged
        // to is not the one loaded.
        if self.thread_ending(slot as u32) {
            return false;
        }
        let (pending, mask) = self
            .threads
            .sig_now()
            .map_or((0, 0), |t| (t.pending, t.mask));
        let due = (pending | self.sigs[self.procs.cur].pending) & !mask != 0;
        if !due {
            self.set_sig_check(self.sig_check & !(1 << slot));
            self.active = self.sig_check != 0 || self.interrupts != 0;
        }
        due
    }

    /// Sets the slots that may have a signal due, and the caller's word of them.
    fn set_sig_check(&mut self, slots: u64) {
        self.sig_check = slots;
        if let Some(word) = self.sig_word {
            word.store(slots, core::sync::atomic::Ordering::Release);
        }
    }

    /// A call that would wait: `step` is carried out, unless a signal is due for the thread, which
    /// ends the call as `EINTR` before it waits. A thread that waits is recorded, so a signal sent
    /// meanwhile cuts the wait short.
    pub(crate) fn waits(&mut self, step: Step) -> Step {
        self.not_waiting_for_lock(self.threads.slot());
        if self.signal_due() {
            return Step::Return(-errno::EINTR);
        }
        self.waiting |= 1 << self.threads.slot();
        step
    }

    /// The thread in `slot` may have a signal due: a signal was sent to it, or its mask changed.
    fn check_signals(&mut self, slot: usize) {
        self.set_sig_check(self.sig_check | 1 << slot);
        self.active = true;
    }

    /// After `execve`: the process's caught signals are the default.
    pub(crate) fn signals_exec(&mut self) {
        self.signals().exec();
        if let Some(t) = self.threads.sig_now() {
            t.alt_sp = 0;
            t.alt_size = 0;
            t.alt_flags = SS_DISABLE;
        }
    }

    /// Delivers the first signal that is due to the thread whose call was just answered: `regs`
    /// are its registers with the answer in `x0`, `call` the call's number and `orig_x0` its first
    /// argument. A handler's frame is written on the stack and `regs` become the handler's entry;
    /// an action that ends the process is a [`Delivery::Fatal`] step.
    pub fn deliver(&mut self, regs: &mut Regs, call: u64, orig_x0: u64) -> Delivery {
        loop {
            let me = self.procs.cur;
            let Some(t) = self.threads.sig_now() else {
                return Delivery::None;
            };
            let mask = t.mask;
            let own = t.pending & !mask;
            let sig = if own != 0 {
                let sig = u64::from(own.trailing_zeros()) + 1;
                t.pending &= !bit(sig);
                sig
            } else {
                let shared = self.sigs[me].pending & !mask;
                if shared == 0 {
                    self.give_back_mask();
                    return Delivery::None;
                }
                let sig = u64::from(shared.trailing_zeros()) + 1;
                self.sigs[me].pending &= !bit(sig);
                sig
            };
            let action = self.sigs[me].actions[sig as usize - 1];
            if action.handler == SIG_IGN || (action.handler == SIG_DFL && default_ignored(sig)) {
                continue;
            }
            if action.handler == SIG_DFL {
                return Delivery::Fatal(self.end_for_signal(sig, 0));
            }
            return match self.push_frame(regs, sig, action, call, orig_x0, 0) {
                true => Delivery::Handled,
                false => Delivery::Fatal(self.end_for_signal(SIGSEGV, 0)),
            };
        }
    }

    /// Delivers a synchronous `SIGSEGV` for a hardware memory fault at `far` when the current
    /// process has installed a non-default, non-ignored, unmasked handler for `SIGSEGV`.
    /// Returns `true` when `regs` were rewritten to enter the handler, or `false` to leave the
    /// fault unhandled.
    pub fn deliver_sigsegv(&mut self, regs: &mut Regs, far: u64, accerr: bool) -> bool {
        let me = self.procs.cur;
        let action = self.sigs[me].actions[SIGSEGV as usize - 1];
        if action.handler == SIG_DFL || action.handler == SIG_IGN {
            return false;
        }
        let Some(t) = self.threads.sig_now() else {
            return false;
        };
        if t.mask & bit(SIGSEGV) != 0 {
            return false;
        }
        self.sigs[me].info[SIGSEGV as usize - 1] = Info {
            code: if accerr { SEGV_ACCERR } else { SEGV_MAPERR },
            pid: far as u32 as i32,
            extra: (far >> 32) as u32 as i32,
            value: 0,
        };
        self.push_frame(regs, SIGSEGV, action, 0, 0, far)
    }

    /// Writes the frame of a handler for `sig` below the program's stack, and points `regs` at the
    /// handler. Gives false when the stack is not the program's memory.
    fn push_frame(
        &mut self,
        regs: &mut Regs,
        sig: u64,
        action: Action,
        call: u64,
        orig_x0: u64,
        fault_addr: u64,
    ) -> bool {
        // A call cut short restarts after the handler when it asked to (`SA_RESTART`).
        if regs.x[0] as i64 == -errno::EINTR && action.flags & SA_RESTART != 0 && restartable(call)
        {
            regs.pc = regs.pc.wrapping_sub(4);
            regs.x[0] = orig_x0;
        }
        let info = self.sigs[self.procs.cur].info[sig as usize - 1];
        let Some(t) = self.threads.sig_now() else {
            return false;
        };
        // The mask the handler's return gives back: the thread's own, not the one a call waited
        // with.
        let (mask_now, old_mask) = (t.mask, t.saved.take().unwrap_or(t.mask));
        let (alt_sp, alt_size, alt_flags) = (t.alt_sp, t.alt_size, t.alt_flags);
        let on_alt = alt_flags & SS_DISABLE == 0 && regs.sp.wrapping_sub(alt_sp) < alt_size;
        let top = if action.flags & SA_ONSTACK != 0 && alt_flags & SS_DISABLE == 0 && !on_alt {
            alt_sp.wrapping_add(alt_size)
        } else {
            regs.sp
        };
        // Above the frame record is the code that returns from the handler: arm64 has the kernel's
        // own, never the program's `sa_restorer`.
        let tramp = top.wrapping_sub(16) & !15;
        let record = tramp.wrapping_sub(16);
        let frame = record.wrapping_sub(FRAME_SIZE) & !15;
        let total = (tramp + 16 - frame) as usize;
        let fixed_tramp = self.mem.sigreturn_trampoline();
        let Some(out) = self.mem.bytes_mut(frame, total) else {
            return false;
        };
        out.fill(0);
        info.write(sig, out);
        // ucontext: the alternate stack, the mask, and the registers.
        put_u64(out, UC + 16, alt_sp);
        put_u32(
            out,
            UC + 24,
            if on_alt {
                alt_flags | SS_ONSTACK
            } else {
                alt_flags
            },
        );
        put_u64(out, UC + 32, alt_size);
        put_u64(out, UC + 40, old_mask);
        put_u64(out, MCONTEXT, fault_addr);
        for (i, x) in regs.x.iter().enumerate() {
            put_u64(out, MCONTEXT + 8 + i * 8, *x);
        }
        put_u64(out, MCONTEXT + 256, regs.sp);
        put_u64(out, MCONTEXT + 264, regs.pc);
        put_u64(out, MCONTEXT + 272, regs.pstate);
        put_u32(out, FPSIMD_OFFSET, 0x4650_8001);
        put_u32(out, FPSIMD_OFFSET + 4, FPSIMD_SIZE as u32);
        // The frame record, for a backtrace through the handler.
        let at = (record - frame) as usize;
        put_u64(out, at, regs.x[29]);
        put_u64(out, at + 8, regs.pc);
        let code = at + 16;
        let return_to = if let Some(va) = fixed_tramp {
            va
        } else {
            put_u32(out, code, SIGRETURN_CODE[0]);
            put_u32(out, code + 4, SIGRETURN_CODE[1]);
            // The program runs what was written as data.
            self.mem.sync_code(tramp, 8);
            tramp
        };
        regs.x[29] = record;
        regs.x[30] = return_to;
        regs.x[0] = sig;
        regs.x[1] = frame;
        regs.x[2] = frame + UC as u64;
        regs.sp = frame;
        regs.pc = action.handler;
        // The handler runs with the mask of the moment, the call's if it waited with one, as on
        // Linux.
        let mut mask = mask_now | action.mask;
        if action.flags & SA_NODEFER == 0 {
            mask |= bit(sig);
        }
        if let Some(t) = self.threads.sig_now() {
            t.mask = mask & !UNBLOCKABLE;
        }
        if action.flags & SA_RESETHAND != 0 {
            self.signals().actions[sig as usize - 1] = Action::DEFAULT;
        }
        true
    }

    /// `rt_sigreturn`: the registers and the mask come back from the frame at the stack pointer.
    /// Only the condition flags of the saved processor state return: a frame cannot put the program
    /// anywhere but where it runs. Gives false when there is no frame.
    pub fn sigreturn(&mut self, regs: &mut Regs) -> bool {
        let frame = regs.sp;
        if !frame.is_multiple_of(16) {
            return false;
        }
        let Some(b) = self.mem.bytes(frame, FRAME_SIZE as usize) else {
            return false;
        };
        let w = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap_or([0; 8]));
        let mask = w(UC + 40) & !UNBLOCKABLE;
        let mut saved = Regs {
            sp: w(MCONTEXT + 256),
            pc: w(MCONTEXT + 264),
            pstate: (regs.pstate & !0xf000_0000) | (w(MCONTEXT + 272) & 0xf000_0000),
            x: [0; 31],
        };
        for (i, x) in saved.x.iter_mut().enumerate() {
            *x = w(MCONTEXT + 8 + i * 8);
        }
        *regs = saved;
        if let Some(t) = self.threads.sig_now() {
            t.mask = mask;
        }
        self.check_signals(self.threads.slot());
        true
    }
}

/// The wait status of a process a signal ended: the signal's number in the low bits.
fn signal_status(sig: u64) -> i32 {
    sig as i32 & 0x7f
}
