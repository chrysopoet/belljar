//! The devices a world has: `/dev/null`, `/dev/zero`, `/dev/full`, `/dev/random` and
//! `/dev/urandom`, the ones a program opens by name whatever the image holds. Each is answered by
//! the sentry, except a read of random bytes, which the host gives.

use crate::{Memory, STAT_SIZE, Sentry, Slot, Step, errno, flags, nr, put_u32, put_u64};

/// A device a descriptor names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Device {
    /// `/dev/null`: reads end at once, writes are dropped.
    Null,
    /// `/dev/zero`: reads give zeros, writes are dropped.
    Zero,
    /// `/dev/full`: reads give zeros, writes are refused with `ENOSPC`.
    Full,
    /// `/dev/random` and `/dev/urandom`: reads give the host's random bytes.
    Random,
}

impl Device {
    /// The device a path names, if it names one. Only the absolute path is a device's name.
    pub fn named(path: &[u8]) -> Option<Device> {
        match path {
            b"/dev/null" => Some(Device::Null),
            b"/dev/zero" => Some(Device::Zero),
            b"/dev/full" => Some(Device::Full),
            b"/dev/random" | b"/dev/urandom" => Some(Device::Random),
            _ => None,
        }
    }

    /// Linux's device numbers: major 1, and the minor of each.
    fn minor(self) -> u64 {
        match self {
            Device::Null => 3,
            Device::Zero => 5,
            Device::Full => 7,
            Device::Random => 9,
        }
    }
}

/// Inappropriate ioctl for device.
const ENOTTY: i64 = 25;
/// The most bytes one read of random bytes asks the host for, as Linux's own limit for one call.
const RANDOM_MAX: u64 = 32 << 20;

impl<'a, M: Memory> Sentry<'a, M> {
    /// The device a call names, by its path or its descriptor, answered; `None` when the call names
    /// no device.
    pub(crate) fn device_call(&mut self, nr: u64, a: [u64; 6]) -> Option<Step> {
        // Every device's name starts with `/dev/`: five bytes looked at in place, so the path of
        // any other file is filled once, by the call that answers it.
        let by_path = |s: &Self, at: u64| {
            if s.mem.bytes(at, 5) != Some(&b"/dev/"[..]) {
                return None;
            }
            s.path(at).ok().and_then(Device::named)
        };
        // The terminal's names, `/dev/pts/0` and `/dev/tty`, while the process has it (ADR peee).
        if matches!(
            nr,
            nr::OPENAT | nr::NEWFSTATAT | nr::FACCESSAT | nr::FACCESSAT2
        ) && self.mem.bytes(a[1], 5) == Some(&b"/dev/"[..])
            && let Some(answer) = self.terminal_by_name(nr, a)
        {
            return Some(Step::Return(answer));
        }
        // Guest pseudo-terminals: `/dev/ptmx`, `/dev/pts`, and `/dev/pts/1..=MAX_PTYS`.
        if matches!(
            nr,
            nr::OPENAT
                | nr::NEWFSTATAT
                | nr::FACCESSAT
                | nr::FACCESSAT2
                | nr::STATFS
                | nr::FCHMODAT
                | nr::FCHOWNAT
        ) && let Some(answer) = self.pty_by_name(nr, a)
        {
            return Some(Step::Return(answer));
        }
        match nr {
            nr::OPENAT => {
                if let Some(file) = self.proc_path(a[0], a[1]) {
                    return Some(Step::Return(self.open_proc(file, a[2])));
                }
                let device = by_path(self, a[1])?;
                Some(Step::Return(self.open_device(device, a[2])))
            }
            nr::NEWFSTATAT if a[3] & flags::AT_EMPTY_PATH == 0 || !self.is_empty_path(a[1]) => {
                if let Some(file) = self.proc_path(a[0], a[1]) {
                    return Some(Step::Return(self.write_proc_stat(file, a[2])));
                }
                let device = by_path(self, a[1])?;
                Some(Step::Return(self.write_device_stat(device, a[2])))
            }
            nr::FACCESSAT | nr::FACCESSAT2 => {
                if let Some(file) = self.proc_path(a[0], a[1]) {
                    let denied = if file.is_dir() { 2 } else { 3 };
                    return Some(Step::Return(if a[2] & denied != 0 {
                        -errno::EACCES
                    } else {
                        0
                    }));
                }
                by_path(self, a[1])?;
                Some(Step::Return(if a[2] & 1 != 0 { -errno::EACCES } else { 0 }))
            }
            // Only a call whose first argument is a descriptor is a call on a device: `mmap` and
            // `brk` start with an address, which is 0 as often as not.
            nr::READ
            | nr::PREAD64
            | nr::WRITE
            | nr::PWRITE64
            | nr::WRITEV
            | nr::LSEEK
            | nr::FSTAT
            | nr::NEWFSTATAT
            | nr::GETDENTS64
            | nr::IOCTL => {
                // The slot's kind is looked at in place, so a call on any other descriptor goes on
                // with nothing copied.
                let d = self.desc_index(a[0])?;
                match self.desc_at(d) {
                    Some(crate::fd::Desc {
                        slot: Slot::Device { device, .. },
                        ..
                    }) => Some(self.on_device(device, nr, a)),
                    Some(crate::fd::Desc {
                        slot: Slot::Proc { file, offset },
                        ..
                    }) => Some(self.on_proc(file, offset, nr, a)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn open_device(&mut self, device: Device, oflags: u64) -> i64 {
        if oflags & flags::DIRECTORY != 0 {
            return -errno::ENOTDIR;
        }
        let write = matches!(oflags & 3, 1 | 2);
        match self.install(Slot::Device { device, write }) {
            Ok(fd) => fd as i64,
            Err(e) => -e,
        }
    }

    /// A call on a descriptor of `device`.
    fn on_device(&mut self, device: Device, nr: u64, a: [u64; 6]) -> Step {
        Step::Return(match nr {
            nr::READ | nr::PREAD64 => match device {
                Device::Null => 0,
                Device::Zero | Device::Full => match self.mem.bytes_mut(a[1], a[2] as usize) {
                    Some(out) => {
                        out.fill(0);
                        a[2] as i64
                    }
                    None => -errno::EFAULT,
                },
                Device::Random => {
                    return Step::Forward {
                        nr: nr::GETRANDOM,
                        args: [a[1], a[2].min(RANDOM_MAX), 0, 0, 0, 0],
                    };
                }
            },
            nr::WRITE | nr::PWRITE64 => match device {
                Device::Full => -errno::ENOSPC,
                _ => a[2] as i64,
            },
            nr::FSTAT => self.write_device_stat(device, a[1]),
            nr::NEWFSTATAT if self.is_empty_path(a[1]) => self.write_device_stat(device, a[2]),
            nr::LSEEK => 0,
            nr::GETDENTS64 => -errno::ENOTDIR,
            // None of the devices is a terminal.
            nr::IOCTL => -ENOTTY,
            // Anything else on a device descriptor is the ordinary call: `close`, `fcntl`, ...
            _ => return self.syscall_on_slot(nr, a),
        })
    }

    /// Writes `struct stat` of `device` at `buf`: a character device anyone may read and write.
    fn write_device_stat(&mut self, device: Device, buf: u64) -> i64 {
        let Some(out) = self.mem.bytes_mut(buf, STAT_SIZE) else {
            return -errno::EFAULT;
        };
        out.fill(0);
        put_u64(out, 0, 6); // st_dev: devtmpfs
        put_u64(out, 8, device.minor()); // st_ino
        put_u32(out, 16, 0o020000 | 0o666); // st_mode: a character device
        put_u32(out, 20, 1); // st_nlink
        put_u64(out, 32, (1 << 8) | device.minor()); // st_rdev
        put_u32(out, 56, 4096); // st_blksize
        0
    }
}
