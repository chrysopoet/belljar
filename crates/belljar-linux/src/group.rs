//! Process groups and sessions (ADR 0062): each process has a group and a session, a child its
//! parent's, PID 1 leads both at the start. `setsid` and `setpgid` follow Linux's rules, and a
//! signal or a wait that names a group finds its processes. No process has a controlling terminal:
//! a world's output is captured.

use crate::proc::{Proc, State};
use crate::{Memory, Sentry, errno};

const EPERM: i64 = 1;
const EACCES: i64 = 13;

impl<'a, M: Memory> Sentry<'a, M> {
    /// The index of the process `pid` names, the calling one for 0; an ended process not yet
    /// reaped is still found, as on Linux.
    fn named_process(&self, pid: i64) -> Option<usize> {
        if pid == 0 {
            return Some(self.procs.cur);
        }
        self.procs
            .procs
            .iter()
            .position(|p| p.state != State::Free && p.pid == pid)
    }

    /// `getpgid(pid)`, or `getsid(pid)` when `session`.
    pub(crate) fn group_of(&self, pid: i64, session: bool) -> i64 {
        match self.named_process(pid) {
            Some(p) if session => self.procs.procs[p].sid,
            Some(p) => self.procs.procs[p].pgid,
            None => -errno::ESRCH,
        }
    }

    /// `setsid()`: the calling process leads a new session and a new group, unless it leads a
    /// group already (`EPERM`), which a session leader does too.
    pub(crate) fn setsid(&mut self) -> i64 {
        let me = self.procs.cur;
        let pid = self.procs.procs[me].pid;
        if self.procs.procs.iter().any(|p| live(p) && p.pgid == pid) {
            return -EPERM;
        }
        let p = &mut self.procs.procs[me];
        p.sid = pid;
        p.pgid = pid;
        pid
    }

    /// `setpgid(pid, pgid)`, with Linux's rules: the calling process or a child of it that has not
    /// called `execve` (`EACCES`) and is in its session (`EPERM`) moves into a group of the
    /// caller's session, or a new one named by its own PID; a session leader stays (`EPERM`).
    pub(crate) fn setpgid(&mut self, pid: i64, pgid: i64) -> i64 {
        let me = self.procs.cur;
        let pid = if pid == 0 {
            self.procs.procs[me].pid
        } else {
            pid
        };
        let pgid = if pgid == 0 { pid } else { pgid };
        if pgid < 0 {
            return -errno::EINVAL;
        }
        let Some(t) = self.named_process(pid) else {
            // A thread's ID names no process: Linux's `EINVAL` for a thread that does not lead.
            return match pid > 0 && self.threads.find(pid).is_some() {
                true => -errno::EINVAL,
                false => -errno::ESRCH,
            };
        };
        let my_sid = self.procs.procs[me].sid;
        let target = self.procs.procs[t];
        if t != me {
            if usize::from(target.parent) != me {
                return -errno::ESRCH;
            }
            if target.sid != my_sid {
                return -EPERM;
            }
            if target.execed {
                return -EACCES;
            }
        }
        if target.sid == target.pid {
            return -EPERM;
        }
        if pgid != pid
            && !self
                .procs
                .procs
                .iter()
                .any(|p| live(p) && p.pgid == pgid && p.sid == my_sid)
        {
            return -EPERM;
        }
        self.procs.procs[t].pgid = pgid;
        0
    }
}

/// Whether a process is still in the table: running, or ended and not yet reaped.
fn live(p: &Proc) -> bool {
    p.state != State::Free
}
