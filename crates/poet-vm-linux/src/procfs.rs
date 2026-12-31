//! The files of `/proc` about the machine and its processes,
//! made by the sentry from the world's own machine (its processors, its memory, its counter and its
//! clock) each time they are read. A read writes the bytes of the asked range only, with no buffer for the whole file.

use core::fmt::{self, Write};

use crate::{Memory, STAT_SIZE, Sentry, Slot, Step, errno, flags, nr, put_u32, put_u64};

mod tasks;
use tasks::Entry;
pub(crate) use tasks::comm;

/// A file of `/proc` the sentry makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcFile {
    Root,
    Uptime,
    Task(u32, Entry),
    /// `/proc/stat`: each processor's time, the world's start, its processes.
    Stat,
    /// `/proc/cpuinfo`: each processor, as the world defines it.
    Cpuinfo,
    /// `/proc/meminfo`: the world's memory and what of it is free, as `sysinfo` gives them.
    Meminfo,
}

impl ProcFile {
    pub(crate) fn is_dir(self) -> bool {
        matches!(self, Self::Root | Self::Task(_, Entry::Directory))
    }

    /// Its inode number in `/proc`, as `fstat` gives it.
    fn ino(self) -> u64 {
        match self {
            ProcFile::Root => 1,
            ProcFile::Uptime => 4026531903,
            ProcFile::Task(pid, entry) => (u64::from(pid) << 32) | entry as u64,
            ProcFile::Stat => 4026531900,
            ProcFile::Cpuinfo => 4026531901,
            ProcFile::Meminfo => 4026531902,
        }
    }
}

/// Linux's `USER_HZ`: the unit of `/proc/stat`'s times.
const USER_HZ: u64 = 100;
/// What `procfs`'s `st_dev` says: a file system of its own.
const PROC_DEV: u64 = 0x16;

/// What the files say about the world when they are read.
#[derive(Clone, Copy)]
pub(crate) struct Machine {
    pub(crate) cpus: u32,
    /// Seconds since the Unix epoch at the world's start.
    pub(crate) boot_secs: u64,
    /// Since the world's start, in `USER_HZ` ticks.
    pub(crate) uptime_ticks: u64,
    /// The processes made since the world's start.
    pub(crate) processes: u64,
    /// The counter's frequency, in ticks per second.
    pub(crate) frequency: u64,
    pub(crate) caps: crate::caps::Caps,
    /// The world's memory and the bytes of it not in use.
    pub(crate) ram: crate::Ram,
}

/// Writes `file`'s text for `machine` to `out`.
pub(crate) fn write_text(file: ProcFile, m: &Machine, out: &mut impl Write) -> fmt::Result {
    match file {
        ProcFile::Uptime => {
            let ticks = m.uptime_ticks;
            let idle = ticks.saturating_mul(u64::from(m.cpus));
            writeln!(
                out,
                "{}.{:02} {}.{:02}",
                ticks / 100,
                ticks % 100,
                idle / 100,
                idle % 100
            )
        }
        ProcFile::Root | ProcFile::Task(..) => Err(fmt::Error),
        ProcFile::Stat => {
            // No processor time is counted: every tick since the start is idle, so a program
            // that works out a use from two reads finds 0%, not a division by zero.
            let idle = m.uptime_ticks;
            writeln!(out, "cpu  0 0 0 {} 0 0 0 0 0 0", idle * u64::from(m.cpus))?;
            for c in 0..m.cpus {
                writeln!(out, "cpu{c} 0 0 0 {idle} 0 0 0 0 0 0")?;
            }
            writeln!(out, "intr 0")?;
            writeln!(out, "ctxt 0")?;
            writeln!(out, "btime {}", m.boot_secs)?;
            writeln!(out, "processes {}", m.processes)?;
            writeln!(out, "procs_running 1")?;
            writeln!(out, "procs_blocked 0")?;
            writeln!(out, "softirq 0 0 0 0 0 0 0 0 0 0 0")
        }
        ProcFile::Cpuinfo => {
            // The processor the world defines: the features `AT_HWCAP` tells of, and no
            // implementer or part of a real one. BogoMIPS is Linux's for the counter.
            let bogo = m.frequency * 2 / 10_000;
            for c in 0..m.cpus {
                writeln!(out, "processor\t: {c}")?;
                writeln!(out, "BogoMIPS\t: {}.{:02}", bogo / 100, bogo % 100)?;
                write!(out, "Features\t:")?;
                for name in m.caps.names() {
                    write!(out, " {name}")?;
                }
                writeln!(out)?;
                writeln!(out, "CPU implementer\t: 0x00")?;
                writeln!(out, "CPU architecture: 8")?;
                writeln!(out, "CPU variant\t: 0x0")?;
                writeln!(out, "CPU part\t: 0x000")?;
                writeln!(out, "CPU revision\t: 0")?;
                writeln!(out)?;
            }
            Ok(())
        }
        ProcFile::Meminfo => {
            // No page cache, buffers or swap: every byte in use is the program's.
            let (total, free) = (m.ram.total >> 10, m.ram.free >> 10);
            for (name, kib) in [
                ("MemTotal:", total),
                ("MemFree:", free),
                ("MemAvailable:", free),
                ("Buffers:", 0),
                ("Cached:", 0),
                ("SwapCached:", 0),
                ("Active:", total - free.min(total)),
                ("Inactive:", 0),
                ("SwapTotal:", 0),
                ("SwapFree:", 0),
                ("Shmem:", 0),
                ("SReclaimable:", 0),
            ] {
                writeln!(out, "{name:<16}{kib:>8} kB")?;
            }
            Ok(())
        }
    }
}

/// A writer that keeps the bytes from `skip` on, up to its buffer's length, and counts them all.
pub(crate) struct Window<'b> {
    out: &'b mut [u8],
    skip: u64,
    seen: u64,
    kept: usize,
}

impl<'b> Window<'b> {
    pub(crate) fn new(out: &'b mut [u8], skip: u64) -> Window<'b> {
        Window {
            out,
            skip,
            seen: 0,
            kept: 0,
        }
    }

    /// The bytes kept.
    pub(crate) fn kept(&self) -> usize {
        self.kept
    }
}

impl Write for Window<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if self.seen >= self.skip {
                if self.kept == self.out.len() {
                    // Full: nothing more is needed, so the rest is not made.
                    return Err(fmt::Error);
                }
                self.out[self.kept] = b;
                self.kept += 1;
            }
            self.seen += 1;
        }
        Ok(())
    }
}

/// The most a read of one of these files gives at once; a program reads again for more.
const READ_MAX: u64 = 1 << 20;

impl<'a, M: Memory> Sentry<'a, M> {
    /// The world's machine, now.
    fn machine(&self) -> Machine {
        let clock = self.clock;
        let ticks = self.now.saturating_sub(clock.start);
        Machine {
            cpus: self.cpus,
            boot_secs: (clock.epoch_ns.max(0) as u64) / 1_000_000_000,
            uptime_ticks: (u128::from(ticks) * u128::from(USER_HZ)
                / u128::from(clock.frequency.max(1))) as u64,
            // Linux counts every `clone` since its start, threads too: the IDs given so far.
            processes: (self.threads.next_tid - crate::PID) as u64,
            frequency: clock.frequency,
            caps: self.caps,
            ram: self
                .mem
                .measure_ram()
                .unwrap_or(crate::Ram { total: 0, free: 0 }),
        }
    }

    /// `openat` of a file of `/proc` the sentry makes: read-only.
    pub(crate) fn open_proc(&mut self, file: ProcFile, oflags: u64) -> i64 {
        if !file.is_dir() && oflags & flags::DIRECTORY != 0 {
            return -errno::ENOTDIR;
        }
        if oflags & flags::ACCMODE != 0 || oflags & (flags::CREAT | flags::TRUNC) != 0 {
            return -errno::EACCES;
        }
        match self.install(Slot::Proc { file, offset: 0 }) {
            Ok(fd) => fd as i64,
            Err(e) => -e,
        }
    }

    /// A call on a descriptor of `file`, at `offset`.
    pub(crate) fn on_proc(&mut self, file: ProcFile, offset: u64, nr: u64, a: [u64; 6]) -> Step {
        Step::Return(match nr {
            nr::READ => {
                let n = self.read_proc(file, offset, a[1], a[2]);
                if n > 0
                    && let Some(Slot::Proc { offset, .. }) = self.slot_mut(a[0])
                {
                    *offset += n as u64;
                }
                n
            }
            nr::PREAD64 if (a[3] as i64) < 0 => -errno::EINVAL,
            nr::PREAD64 => self.read_proc(file, a[3], a[1], a[2]),
            nr::WRITE | nr::PWRITE64 | nr::WRITEV => -errno::EBADF,
            // Its size is unknown until it is made, as on Linux: only a move from the start is
            // allowed.
            nr::LSEEK => {
                let to = match a[2] {
                    0 => a[1] as i64,
                    1 => (offset as i64).saturating_add(a[1] as i64),
                    _ => return Step::Return(-errno::EINVAL),
                };
                if to < 0 {
                    -errno::EINVAL
                } else {
                    if let Some(Slot::Proc { offset, .. }) = self.slot_mut(a[0]) {
                        *offset = to as u64;
                    }
                    to
                }
            }
            nr::FSTAT => self.write_proc_stat(file, a[1]),
            nr::NEWFSTATAT if self.is_empty_path(a[1]) => self.write_proc_stat(file, a[2]),
            nr::GETDENTS64 if file.is_dir() => self.proc_entries(file, offset, a),
            nr::GETDENTS64 => -errno::ENOTDIR,
            nr::IOCTL => -25,
            _ => return self.syscall_on_slot(nr, a),
        })
    }

    /// Writes up to `count` bytes of `file` from `offset` at `buf`; gives the bytes written.
    fn read_proc(&mut self, file: ProcFile, offset: u64, buf: u64, count: u64) -> i64 {
        if file.is_dir() {
            return -errno::EISDIR;
        }
        if let ProcFile::Task(pid, entry) = file {
            return self.read_task(pid, entry, offset, buf, count.min(READ_MAX) as usize);
        }
        let machine = self.machine();
        let count = count.min(READ_MAX) as usize;
        let Some(out) = self.mem.bytes_mut(buf, count) else {
            return -errno::EFAULT;
        };
        let mut window = Window::new(out, offset);
        // A full window ends the text early, which is not an error.
        let _ = write_text(file, &machine, &mut window);
        window.kept() as i64
    }

    /// Writes `struct stat` of `file` at `buf`: a regular file of size 0, read-only, as on Linux.
    pub(crate) fn write_proc_stat(&mut self, file: ProcFile, buf: u64) -> i64 {
        let Some(out) = self.mem.bytes_mut(buf, STAT_SIZE) else {
            return -errno::EFAULT;
        };
        out.fill(0);
        put_u64(out, 0, PROC_DEV); // st_dev
        put_u64(out, 8, file.ino()); // st_ino
        put_u32(out, 16, if file.is_dir() { 0o40555 } else { 0o100444 });
        put_u32(out, 20, if file.is_dir() { 2 } else { 1 });
        put_u32(out, 56, 1024); // st_blksize
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Text(std::string::String);
    impl Write for Text {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            self.0.push_str(s);
            Ok(())
        }
    }

    const M: Machine = Machine {
        cpus: 2,
        boot_secs: 1_700_000_000,
        uptime_ticks: 250,
        processes: 3,
        frequency: 24_000_000,
        caps: crate::caps::Caps {
            hwcap: 0b1_0000_0011,
            hwcap2: 0,
        },
        ram: crate::Ram {
            total: 256 << 20,
            free: 200 << 20,
        },
    };

    fn text(file: ProcFile) -> std::string::String {
        let mut t = Text(std::string::String::new());
        write_text(file, &M, &mut t).unwrap();
        t.0
    }

    #[test]
    fn proc_stat_has_a_line_for_each_processor_in_linuxs_format() {
        let t = text(ProcFile::Stat);
        let lines: std::vec::Vec<&str> = t.lines().collect();
        assert_eq!(lines[0], "cpu  0 0 0 500 0 0 0 0 0 0");
        assert_eq!(lines[1], "cpu0 0 0 0 250 0 0 0 0 0 0");
        assert_eq!(lines[2], "cpu1 0 0 0 250 0 0 0 0 0 0");
        assert!(t.contains("\nbtime 1700000000\n"));
        assert!(t.contains("\nprocesses 3\n"));
    }

    #[test]
    fn proc_cpuinfo_has_a_block_for_each_processor() {
        let t = text(ProcFile::Cpuinfo);
        assert_eq!(t.matches("processor\t: ").count(), 2);
        assert!(t.starts_with("processor\t: 0\nBogoMIPS\t: 48.00\n"));
        assert!(t.contains("\n\nprocessor\t: 1\n"));
        assert!(t.ends_with("CPU revision\t: 0\n\n"));
    }

    #[test]
    fn proc_cpuinfo_names_the_features_the_world_tells_of() {
        let t = text(ProcFile::Cpuinfo);
        assert_eq!(t.matches("\nFeatures\t: fp asimd atomics\n").count(), 2);
        let none = Machine {
            caps: crate::caps::Caps::default(),
            ..M
        };
        let mut t = Text(std::string::String::new());
        write_text(ProcFile::Cpuinfo, &none, &mut t).unwrap();
        assert!(t.0.contains("\nFeatures\t:\n"), "{}", t.0);
    }

    #[test]
    fn proc_meminfo_gives_the_worlds_memory_in_linuxs_format() {
        let t = text(ProcFile::Meminfo);
        let lines: std::vec::Vec<&str> = t.lines().collect();
        assert_eq!(lines[0], "MemTotal:         262144 kB");
        assert_eq!(lines[1], "MemFree:          204800 kB");
        assert_eq!(lines[2], "MemAvailable:     204800 kB");
        assert!(t.contains("\nActive:            57344 kB\n"), "{t}");
        assert!(t.contains("\nSwapTotal:             0 kB\n"), "{t}");
    }

    #[test]
    fn a_window_keeps_the_asked_range_of_the_text() {
        let whole = text(ProcFile::Cpuinfo);
        for (skip, len) in [
            (0, 5),
            (7, 30),
            (whole.len() as u64 - 3, 10),
            (whole.len() as u64 + 1, 4),
        ] {
            let mut buf = [0u8; 64];
            let mut w = Window::new(&mut buf[..len], skip);
            let _ = write_text(ProcFile::Cpuinfo, &M, &mut w);
            let kept = w.kept();
            let start = (skip as usize).min(whole.len());
            let end = (start + len).min(whole.len());
            assert_eq!(
                &buf[..kept],
                &whole.as_bytes()[start..end],
                "skip {skip} len {len}"
            );
        }
    }
}
