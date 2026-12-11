//! A process's working folder and `umask` (ADR 0042). Each process has its own, copied by
//! `fork` and `vfork` and kept by `execve`, and swapped in with its descriptors.
//!
//! The working folder is an open description of a folder, which no descriptor names. So the paths
//! of the layer, its place in the pool and its end with the last name are the descriptions' own,
//! and a relative path is resolved from it as from a `dirfd`.

use crate::layer::{PathBuf, image_path};
use crate::{Memory, Number, Sentry, Slot, errno, flags, nr};

/// The permission bits a new file or folder does not get at a world's start, Linux's usual.
pub(crate) const DEFAULT_UMASK: u32 = 0o022;
/// The bits of a mode that `umask` keeps.
const UMASK_BITS: u64 = 0o777;

impl<'a, M: Memory> Sentry<'a, M> {
    /// The image's folder the working folder is, for a path resolved in the image: the root
    /// until a `chdir`.
    pub(crate) fn cwd_number(&self) -> Result<Number, i64> {
        let Some(d) = self.cwd else {
            return Ok(self.root);
        };
        match self.desc_at(usize::from(d)).map(|d| d.slot) {
            Some(Slot::Folder { number, .. }) => Ok(number),
            // While the layer has no change, its folders are the image's.
            Some(Slot::Node {
                folder: true,
                number,
                ..
            }) if self.changes == 0 => Ok(number),
            _ => Err(errno::ENOENT),
        }
    }

    /// The working folder as a path from the root into `out`, which is empty for the root.
    pub(crate) fn cwd_path(&self, out: &mut PathBuf) -> Result<(), i64> {
        let Some(d) = self.cwd else {
            out.clear();
            return Ok(());
        };
        match self.desc_at(usize::from(d)).map(|d| d.slot) {
            Some(Slot::Folder { number, .. }) => image_path(&self.image, number, out),
            Some(Slot::Node {
                path,
                number,
                folder: true,
                ..
            }) => {
                if path == crate::layer::PATH_UNKNOWN {
                    image_path(&self.image, number, out)
                } else {
                    self.desc_path(usize::from(d), path, out)
                }
            }
            _ => Err(errno::ENOENT),
        }
    }

    /// `getcwd`: the working folder's path and its end, in `buf` of `size` bytes; the answer is
    /// the bytes written, the end included.
    pub(crate) fn getcwd(&mut self, buf: u64, size: u64) -> i64 {
        let mut path = PathBuf::root();
        if let Err(e) = self.cwd_path(&mut path) {
            return -e;
        }
        let path = path.as_bytes();
        // A path is `/`, then its names, then the end; the root is `/` alone.
        let need = path.len() as u64 + 2;
        if size < need {
            return -errno::ERANGE;
        }
        let Some(out) = self.mem.bytes_mut(buf, need as usize) else {
            return -errno::EFAULT;
        };
        out[0] = b'/';
        out[1..need as usize - 1].copy_from_slice(path);
        out[need as usize - 1] = 0;
        need as i64
    }

    /// `chdir`: the folder at `path_addr` becomes the working folder.
    pub(crate) fn chdir(&mut self, path_addr: u64) -> i64 {
        // The folder is opened as any open does it, and its description is taken from the
        // descriptor, which goes at once.
        let step = self.syscall_on_slot(
            nr::OPENAT,
            [flags::AT_FDCWD, path_addr, flags::DIRECTORY, 0, 0, 0],
        );
        let crate::Step::Return(fd) = step else {
            return -errno::ENOSYS;
        };
        if fd < 0 {
            return fd;
        }
        let Some(d) = crate::fd::named(core::mem::take(&mut self.fds_mut()[fd as usize])) else {
            return -errno::EBADF;
        };
        self.mark_cloexec(fd, false);
        self.set_cwd(d as u16);
        0
    }

    /// `fchdir`: the folder `fd` names becomes the working folder.
    pub(crate) fn fchdir(&mut self, fd: u64) -> i64 {
        let Some(d) = self.desc_index(fd) else {
            return -errno::EBADF;
        };
        let is_folder = matches!(
            self.desc_at(d).map(|d| d.slot),
            Some(Slot::Folder { .. } | Slot::Node { folder: true, .. })
        );
        if !is_folder {
            return -errno::ENOTDIR;
        }
        if let Some(desc) = self.desc_at_mut(d) {
            desc.refs += 1;
        }
        self.set_cwd(d as u16);
        0
    }

    /// Makes description `d`, which the working folder now owns one name of, the working folder;
    /// the one before it loses its name.
    fn set_cwd(&mut self, d: u16) {
        if let Some(old) = self.cwd.replace(d) {
            self.release_desc(usize::from(old));
        }
    }

    /// `umask`: the process's mask becomes `mask`'s permission bits; the answer is the old one.
    pub(crate) fn set_umask(&mut self, mask: u64) -> i64 {
        let old = self.umask;
        self.umask = (mask & UMASK_BITS) as u32;
        i64::from(old)
    }
}
