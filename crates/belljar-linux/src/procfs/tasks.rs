//! Process directories use guest PIDs, never table indices. A descriptor held
//! across wait and slot reuse cannot accidentally name the next occupant.

use core::fmt::Write;

use super::{ProcFile, Window};
use crate::proc::State;
use crate::{Memory, Sentry, Slot, dirent_len, errno, write_dirent_kind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Entry {
    Directory,
    Stat,
    Status,
    Comm,
}

const MACHINE: &[(&[u8], ProcFile)] = &[
    (b"stat", ProcFile::Stat),
    (b"cpuinfo", ProcFile::Cpuinfo),
    (b"meminfo", ProcFile::Meminfo),
    (b"uptime", ProcFile::Uptime),
];
const TASK: &[(&[u8], Entry)] = &[
    (b"stat", Entry::Stat),
    (b"status", Entry::Status),
    (b"comm", Entry::Comm),
];

pub(crate) fn comm(path: &[u8]) -> [u8; 16] {
    let name = path.rsplit(|&c| c == b'/').next().unwrap_or_default();
    let mut result = [0; 16];
    let len = name.len().min(15);
    result[..len].copy_from_slice(&name[..len]);
    result
}

impl<M: Memory> Sentry<'_, M> {
    /// Set PID 1's name from argv[0] on the Linux entry stack before the first instruction.
    pub fn initial_program_name(&mut self, sp: u64) {
        let Some(stack) = self.mem.bytes(sp, 16) else {
            return;
        };
        let argv0 = u64::from_le_bytes(stack[8..16].try_into().unwrap_or_default());
        if argv0 != 0
            && let Ok(path) = self.path(argv0)
        {
            self.procs.procs[0].comm = comm(path);
        }
    }

    pub(crate) fn proc_path(&self, dir: u64, address: u64) -> Option<ProcFile> {
        let (base, path) = if self.mem.bytes(address, 5) == Some(b"/proc") {
            let path = self.path(address).ok()?.strip_prefix(b"/proc")?;
            if path.is_empty() || path == b"/" {
                return Some(ProcFile::Root);
            }
            (ProcFile::Root, path.strip_prefix(b"/")?)
        } else {
            let Slot::Proc { file, .. } = self.slot(dir).ok()? else {
                return None;
            };
            (file, self.path(address).ok()?)
        };
        let (pid, leaf) = match base {
            ProcFile::Root => {
                if let Some((_, file)) = MACHINE.iter().find(|(name, _)| *name == path) {
                    return Some(*file);
                }
                let mut parts = path.splitn(2, |&c| c == b'/');
                let pid = match parts.next()? {
                    b"self" => self.pids().0 as u32,
                    name if matches!(name.first(), Some(b'1'..=b'9')) => {
                        core::str::from_utf8(name).ok()?.parse::<u32>().ok()?
                    }
                    _ => return None,
                };
                (pid, parts.next().unwrap_or_default())
            }
            ProcFile::Task(pid, Entry::Directory) if !path.is_empty() => (pid, path),
            _ => return None,
        };
        self.named_process(i64::from(pid))?;
        let entry = if leaf.is_empty() {
            Entry::Directory
        } else {
            TASK.iter().find(|(name, _)| *name == leaf)?.1
        };
        Some(ProcFile::Task(pid, entry))
    }

    pub(super) fn read_task(
        &mut self,
        pid: u32,
        entry: Entry,
        offset: u64,
        buf: u64,
        count: usize,
    ) -> i64 {
        let Some(index) = self.named_process(i64::from(pid)) else {
            return -errno::ESRCH;
        };
        let p = &self.procs.procs[index];
        let state = if p.state == State::Running { 'R' } else { 'Z' };
        let parent = if index == 0 {
            0
        } else {
            self.procs.procs[usize::from(p.parent)].pid
        };
        let threads = self.threads.of_process(index as u8).max(1);
        let len = p.comm.iter().position(|&b| b == 0).unwrap_or(p.comm.len());
        let name = core::str::from_utf8(&p.comm[..len])
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or("program");
        let Some(out) = self.mem.bytes_mut(buf, count) else {
            return -errno::EFAULT;
        };
        let mut w = Window::new(out, offset);
        // Linux stat fields 1-6 identify the process. Report no controlling
        // terminal, default priority and zeroes for unmeasured counters.
        let _ = match entry {
            Entry::Stat => writeln!(
                w,
                "{pid} ({name}) {state} {parent} {} {} 0 -1 0 0 0 0 0 0 0 0 0 20 0 {threads} 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0",
                p.pgid, p.sid
            ),
            Entry::Status => writeln!(
                w,
                "Name:\t{name}\nState:\t{state}\nTgid:\t{pid}\nPid:\t{pid}\nPPid:\t{parent}\nTracerPid:\t0\nUid:\t0\t0\t0\t0\nGid:\t0\t0\t0\t0\nThreads:\t{threads}"
            ),
            Entry::Comm => writeln!(w, "{name}"),
            Entry::Directory => return -errno::EISDIR,
        };
        w.kept() as i64
    }

    pub(super) fn proc_entries(&mut self, file: ProcFile, offset: u64, a: [u64; 6]) -> i64 {
        let Some(out) = self.mem.bytes_mut(a[1], a[2].min(super::READ_MAX) as usize) else {
            return -errno::EFAULT;
        };
        let mut written = 0;
        let mut pos = offset as usize;
        let mut digits = [0; 10];
        loop {
            let (name, child): (&[u8], _) = match (pos, file) {
                (0, _) => (b".", file),
                (1, _) => (b"..", ProcFile::Root),
                (_, ProcFile::Root) => {
                    if let Some(row) = MACHINE.get(pos - 2) {
                        *row
                    } else {
                        let Some(p) = self.procs.procs.get(pos - 2 - MACHINE.len()) else {
                            break;
                        };
                        if p.state == State::Free {
                            pos += 1;
                            continue;
                        }
                        let mut decimal = Window::new(&mut digits, 0);
                        let _ = write!(decimal, "{}", p.pid);
                        let n = decimal.kept();
                        (&digits[..n], ProcFile::Task(p.pid as u32, Entry::Directory))
                    }
                }
                (_, ProcFile::Task(pid, Entry::Directory)) => {
                    let Some(&(name, entry)) = TASK.get(pos - 2) else {
                        break;
                    };
                    (name, ProcFile::Task(pid, entry))
                }
                _ => return -errno::ENOTDIR,
            };
            let len = dirent_len(name.len());
            if len > out.len() - written {
                if written == 0 {
                    return -errno::EINVAL;
                }
                break;
            }
            let kind = if child.is_dir() { 4 } else { 8 };
            write_dirent_kind(
                &mut out[written..],
                child.ino(),
                pos as u64,
                name,
                kind,
                len,
            );
            written += len;
            pos += 1;
        }
        if let Some(Slot::Proc { offset, .. }) = self.slot_mut(a[0]) {
            *offset = pos as u64;
        }
        written as i64
    }
}
