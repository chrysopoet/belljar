//! macOS: `getattrlistbulk`, many entries of a folder in each call, with every attribute a
//! refresh compares (ADR k7qa).

use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::Path;

use poet_vm_image::Kind;
use poet_vm_image::build::{SourceEntry, SourceError, SourceErrorKind};

use crate::source_error;

#[repr(C)]
struct AttrList {
    bitmapcount: u16,
    reserved: u16,
    commonattr: u32,
    volattr: u32,
    dirattr: u32,
    fileattr: u32,
    forkattr: u32,
}

unsafe extern "C" {
    fn getattrlistbulk(
        dirfd: i32,
        alist: *mut AttrList,
        buf: *mut u8,
        bufsize: usize,
        options: u64,
    ) -> i32;
}

const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;
const ATTR_CMN_NAME: u32 = 0x1;
const ATTR_CMN_OBJTYPE: u32 = 0x8;
const ATTR_CMN_MODTIME: u32 = 0x400;
const ATTR_CMN_CHGTIME: u32 = 0x800;
const ATTR_CMN_ACCESSMASK: u32 = 0x2_0000;
const ATTR_CMN_FILEID: u32 = 0x200_0000;
const ATTR_FILE_DATALENGTH: u32 = 0x200;
const FSOPT_PACK_INVAL_ATTRS: u64 = 0x8;
const VREG: u32 = 1;
const VDIR: u32 = 2;
const VLNK: u32 = 5;
const VSOCK: u32 = 6;
const VFIFO: u32 = 7;

// Where each attribute sits in a record: the length (4 bytes), the returned attribute set (20),
// then the attributes in the order of their bits, each packed as the system packs it.
const NAME: usize = 24;
const OBJTYPE: usize = 32;
const MODTIME: usize = 36;
const CHGTIME: usize = 52;
const ACCESSMASK: usize = 68;
const FILEID: usize = 72;
const DATALENGTH: usize = 80;
const RECORD_MIN: usize = 88;

const BUF: usize = 128 * 1024;

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_ne_bytes(b[at..at + 4].try_into().expect("4 bytes"))
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_ne_bytes(b[at..at + 8].try_into().expect("8 bytes"))
}

fn time_at(b: &[u8], at: usize) -> (i64, u32) {
    (u64_at(b, at) as i64, u64_at(b, at + 8) as u32)
}

fn damaged(detail: &str) -> SourceError {
    SourceError {
        kind: SourceErrorKind::Io,
        detail: format!("getattrlistbulk: {detail}"),
    }
}

pub fn list(dir: &Path) -> Result<Vec<SourceEntry>, SourceError> {
    let f = File::open(dir).map_err(source_error)?;
    let mut al = AttrList {
        bitmapcount: 5,
        reserved: 0,
        commonattr: ATTR_CMN_RETURNED_ATTRS
            | ATTR_CMN_NAME
            | ATTR_CMN_OBJTYPE
            | ATTR_CMN_MODTIME
            | ATTR_CMN_CHGTIME
            | ATTR_CMN_ACCESSMASK
            | ATTR_CMN_FILEID,
        volattr: 0,
        dirattr: 0,
        fileattr: ATTR_FILE_DATALENGTH,
        forkattr: 0,
    };
    let mut buf = vec![0u8; BUF];
    let mut out = Vec::new();
    loop {
        // SAFETY: `buf` is a live buffer of the length given, `al` is a valid attribute list, and
        // the descriptor is open for the whole call.
        let n = unsafe {
            getattrlistbulk(
                f.as_raw_fd(),
                &mut al,
                buf.as_mut_ptr(),
                buf.len(),
                FSOPT_PACK_INVAL_ATTRS,
            )
        };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(source_error(e));
        }
        if n == 0 {
            break;
        }
        let mut at = 0usize;
        for _ in 0..n {
            let rec = buf
                .get(at..)
                .ok_or_else(|| damaged("record past the buffer"))?;
            if rec.len() < 4 {
                return Err(damaged("short record"));
            }
            let len = u32_at(rec, 0) as usize;
            if len < RECORD_MIN || len > rec.len() {
                return Err(damaged("record length"));
            }
            let rec = &rec[..len];
            let off = u32_at(rec, NAME) as i32 as isize;
            let nlen = u32_at(rec, NAME + 4) as usize;
            let start = usize::try_from(NAME as isize + off).map_err(|_| damaged("name"))?;
            let name = rec
                .get(start..start + nlen.saturating_sub(1))
                .ok_or_else(|| damaged("name"))?;
            let ty = u32_at(rec, OBJTYPE);
            let kind = match ty {
                VREG => Some(Kind::File),
                VDIR => Some(Kind::Folder),
                VLNK => Some(Kind::Symlink),
                VFIFO => Some(Kind::Fifo),
                VSOCK => Some(Kind::Socket),
                _ => None,
            };
            out.push(SourceEntry {
                name: name.to_vec(),
                kind,
                mode: u32_at(rec, ACCESSMASK) & 0o7777,
                size: if ty == VREG {
                    u64_at(rec, DATALENGTH)
                } else {
                    0
                },
                modified: time_at(rec, MODTIME),
                changed: time_at(rec, CHGTIME),
                inode: u64_at(rec, FILEID),
            });
            at += len;
        }
    }
    Ok(out)
}
