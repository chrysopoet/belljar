//! The EROFS metadata of one image: every entry's place, its inode, its directory blocks and the
//! blocks of bytes copied into the metadata. Offsets are in the sidecar's blocks, which are 4 KiB.

use poet_vm_image::{Entry, Error as ImageError, Holder, Image, Kind, Part};

use crate::{Error, Stats};

/// The size of an EROFS block.
pub(crate) const BLK: u64 = 4096;
/// The size of a compact inode, a row of the inode area.
const INODE: u64 = 32;
/// The longest tail that fits in a block with its inode.
const MAX_INLINE: u64 = BLK - INODE;
/// From this size carboy aligns a file to 16 KiB and zeros its last 4 KiB (ADR k7qa).
const ALIGNED: u64 = 16384;

/// The superblock's magic number.
pub(crate) const MAGIC: u32 = 0xE0F5_E1E2;
/// The incompatible feature of an extra device table.
pub(crate) const INCOMPAT_DEVICE_TABLE: u32 = 0x8;
/// A compact inode whose data is whole blocks, and the same with a tail inline after the inode.
const FLAT_PLAIN: u16 = 0;
const FLAT_INLINE: u16 = 2;
/// The block address of a file with no data.
pub(crate) const NULL_ADDR: u32 = u32::MAX;
const FT_REG: u8 = 1;
const FT_DIR: u8 = 2;
const FT_FIFO: u8 = 5;
const FT_SOCK: u8 = 6;
const FT_SYMLINK: u8 = 7;
/// The size of a directory entry's fixed part.
const DIRENT: u64 = 12;

/// The place of one entry's bytes.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// No bytes: an empty file.
    Empty,
    /// In carboy's data, at this offset of the image.
    Refer(u64),
    /// Whole blocks copied into the metadata (`copied` of them), and a tail inline.
    Copy { copied: u64, inline: u64 },
}

struct Node<'a> {
    entry: Entry<'a>,
    parent: usize,
    children: Vec<usize>,
    len: u64,
    place: Place,
    nid: u64,
    copy_blk: u64,
}

/// Every entry of an image, breadth first, with its size, its place and its inode number.
pub(crate) struct Plan<'i, 'a> {
    image: &'i Image<'a>,
    nodes: Vec<Node<'a>>,
    /// Bytes of the inode area, from the metadata's start.
    inode_area: u64,
    copy_blocks: u64,
    epoch: i64,
}

impl<'i, 'a> Plan<'i, 'a> {
    /// Places every entry of `image`. Fails on a damaged image, on a file the layout cannot
    /// describe, and on an image whose data is in a base.
    pub(crate) fn new(image: &'i Image<'a>) -> Result<Plan<'i, 'a>, Error> {
        let root = image.root()?;
        let mut nodes = vec![Node {
            entry: root,
            parent: 0,
            children: Vec::new(),
            len: 0,
            place: Place::Empty,
            nid: 0,
            copy_blk: 0,
        }];
        let mut i = 0;
        while i < nodes.len() {
            if nodes[i].entry.kind() == Kind::Folder {
                let folder = nodes[i].entry;
                for child in image.list(&folder)? {
                    let child = child?;
                    let n = nodes.len();
                    nodes[i].children.push(n);
                    nodes.push(Node {
                        entry: child,
                        parent: i,
                        children: Vec::new(),
                        len: 0,
                        place: Place::Empty,
                        nid: 0,
                        copy_blk: 0,
                    });
                }
            }
            i += 1;
        }
        let epoch = nodes
            .iter()
            .map(|n| n.entry.modified().0)
            .min()
            .unwrap_or(0);
        let mut inode_area = 0u64;
        let mut copy_blocks = 0u64;
        for i in 0..nodes.len() {
            let e = nodes[i].entry;
            let len = match e.kind() {
                Kind::Folder => dir_len(&dir_names(&nodes, i)),
                _ => e.size(),
            };
            if len > u64::from(u32::MAX) {
                return Err(Error::TooLarge);
            }
            let place = if e.kind() == Kind::File && len >= ALIGNED {
                let (holder, off, _) = image.data_range(&e).ok_or(damaged(Part::Data))?;
                match holder {
                    Holder::Image => {}
                    Holder::Base => {
                        return Err(Error::NeedsBase {
                            digest: image.base().unwrap_or([0; 32]),
                        });
                    }
                    Holder::Shared(k) => {
                        return Err(Error::NeedsShared {
                            digest: image.shared_digest(k).unwrap_or([0; 32]),
                        });
                    }
                }
                if off % BLK != 0 {
                    return Err(damaged(Part::Data));
                }
                Place::Refer(off)
            } else if len == 0 {
                Place::Empty
            } else {
                let blocks = len.div_ceil(BLK);
                let tail = len - (blocks - 1) * BLK;
                if tail <= MAX_INLINE {
                    Place::Copy {
                        copied: blocks - 1,
                        inline: tail,
                    }
                } else {
                    Place::Copy {
                        copied: blocks,
                        inline: 0,
                    }
                }
            };
            let inline = match place {
                Place::Copy { inline, .. } => inline,
                _ => 0,
            };
            // An inode and its tail lie in one block.
            if inode_area % BLK + INODE + inline > BLK {
                inode_area = inode_area.next_multiple_of(BLK);
            }
            nodes[i].nid = inode_area / INODE;
            inode_area = (inode_area + INODE + inline).next_multiple_of(INODE);
            if let Place::Copy { copied, .. } = place {
                nodes[i].copy_blk = copy_blocks;
                copy_blocks += copied;
            }
            nodes[i].len = len;
            nodes[i].place = place;
        }
        if nodes[0].nid >= 1 << 16 {
            return Err(Error::TooLarge);
        }
        Ok(Plan {
            image,
            nodes,
            inode_area,
            copy_blocks,
            epoch,
        })
    }

    /// The number of blocks of metadata: the inodes, then the copied data.
    pub(crate) fn meta_blocks(&self) -> u64 {
        self.inode_area.div_ceil(BLK) + self.copy_blocks
    }

    /// The metadata's bytes, for metadata that starts at block `meta_blk`, and the image that
    /// starts at block `image_blk` of the device.
    pub(crate) fn write(&self, meta_blk: u64, image_blk: u64) -> Result<(Vec<u8>, Stats), Error> {
        let image = self.image;
        let copy_at = self.inode_area.div_ceil(BLK);
        let mut meta = vec![0u8; (self.meta_blocks() * BLK) as usize];
        let mut stats = Stats {
            len: 0,
            inodes: self.nodes.len() as u64,
            inline_bytes: 0,
            copied_bytes: 0,
            referenced_bytes: 0,
            meta_bytes: 0,
        };
        for (i, n) in self.nodes.iter().enumerate() {
            let e = &n.entry;
            let content: Vec<u8> = match e.kind() {
                Kind::Folder => self.dirents(i),
                Kind::Symlink => image.link_target(e)?.to_vec(),
                Kind::File => match n.place {
                    Place::Copy { .. } => image.content(e)?.to_vec(),
                    _ => Vec::new(),
                },
                Kind::Fifo | Kind::Socket => Vec::new(),
            };
            let (layout, startblk) = match n.place {
                Place::Empty => (FLAT_PLAIN, NULL_ADDR),
                Place::Refer(off) => {
                    stats.referenced_bytes += n.len;
                    (FLAT_PLAIN, (image_blk + off / BLK) as u32)
                }
                Place::Copy { copied, inline } => {
                    let at = ((copy_at + n.copy_blk) * BLK) as usize;
                    let whole = (copied * BLK).min(n.len) as usize;
                    meta[at..at + whole].copy_from_slice(&content[..whole]);
                    let tail_at = (n.nid * INODE + INODE) as usize;
                    meta[tail_at..tail_at + inline as usize].copy_from_slice(&content[whole..]);
                    if e.kind() == Kind::File {
                        stats.copied_bytes += whole as u64;
                        stats.inline_bytes += inline;
                    }
                    let start = if copied == 0 {
                        NULL_ADDR
                    } else {
                        (meta_blk + copy_at + n.copy_blk) as u32
                    };
                    (if inline > 0 { FLAT_INLINE } else { FLAT_PLAIN }, start)
                }
            };
            let (ftype, nlink) = match e.kind() {
                Kind::Folder => (
                    0o040000,
                    2 + n
                        .children
                        .iter()
                        .filter(|&&c| self.nodes[c].entry.kind() == Kind::Folder)
                        .count() as u16,
                ),
                Kind::File => (0o100000, 1),
                Kind::Symlink => (0o120000, 1),
                Kind::Fifo => (0o010000, 1),
                Kind::Socket => (0o140000, 1),
            };
            // A node's inode holds its device number where a file holds its first block: 0.
            let startblk = if e.kind().is_node() { 0 } else { startblk };
            let at = (n.nid * INODE) as usize;
            let ino = &mut meta[at..at + INODE as usize];
            put16(ino, 0, layout << 1); // compact inode
            put16(ino, 4, (ftype | (e.mode() & 0o7777)) as u16);
            put16(ino, 6, nlink);
            put32(ino, 8, n.len as u32);
            let mtime = (e.modified().0 - self.epoch).clamp(0, u32::MAX as i64);
            put32(ino, 12, mtime as u32);
            put32(ino, 16, startblk);
            put32(ino, 20, i as u32 + 1);
        }
        stats.meta_bytes = meta.len() as u64 - stats.inline_bytes - stats.copied_bytes;
        Ok((meta, stats))
    }

    /// A folder's directory blocks: `.` and `..` among them, in byte order of the names, packed
    /// into blocks, the last one cut at its last name.
    fn dirents(&self, i: usize) -> Vec<u8> {
        let names = dir_names(&self.nodes, i);
        let mut out = Vec::new();
        for block in pack(&names) {
            let start = out.len();
            let heads = DIRENT * block.len() as u64;
            let mut nameoff = heads;
            for &(name, which) in &block {
                let node = &self.nodes[match which {
                    Who::Me => i,
                    Who::Parent => self.nodes[i].parent,
                    Who::Child(c) => c,
                }];
                let ft = match (which, node.entry.kind()) {
                    (Who::Me | Who::Parent, _) | (_, Kind::Folder) => FT_DIR,
                    (_, Kind::File) => FT_REG,
                    (_, Kind::Symlink) => FT_SYMLINK,
                    (_, Kind::Fifo) => FT_FIFO,
                    (_, Kind::Socket) => FT_SOCK,
                };
                out.extend_from_slice(&node.nid.to_le_bytes());
                out.extend_from_slice(&(nameoff as u16).to_le_bytes());
                out.push(ft);
                out.push(0);
                nameoff += name.len() as u64;
            }
            for &(name, _) in &block {
                out.extend_from_slice(name);
            }
            // Every block but the last is whole, its free bytes zero.
            out.resize(start + BLK as usize, 0);
        }
        out.truncate(dir_len(&names) as usize);
        out
    }

    /// The image's root entry's inode number, for the superblock.
    pub(crate) fn root_nid(&self) -> u64 {
        self.nodes[0].nid
    }

    /// The number of inodes, for the superblock.
    pub(crate) fn inode_count(&self) -> u64 {
        self.nodes.len() as u64
    }

    /// The image's modification epoch, for the superblock.
    pub(crate) fn epoch(&self) -> i64 {
        self.epoch
    }
}

fn damaged(part: Part) -> Error {
    Error::Image(ImageError::Damaged { part })
}

pub(crate) fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

pub(crate) fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

pub(crate) fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

#[derive(Clone, Copy)]
enum Who {
    Me,
    Parent,
    Child(usize),
}

fn dir_names<'a>(nodes: &[Node<'a>], i: usize) -> Vec<(&'a [u8], Who)> {
    let mut names: Vec<(&'a [u8], Who)> = vec![(b".", Who::Me), (b"..", Who::Parent)];
    names.extend(
        nodes[i]
            .children
            .iter()
            .map(|&c| (nodes[c].entry.name(), Who::Child(c))),
    );
    names.sort_by(|a, b| a.0.cmp(b.0));
    names
}

/// The names, cut into blocks of dirents and names, in order.
fn pack<'a>(names: &[(&'a [u8], Who)]) -> Vec<Vec<(&'a [u8], Who)>> {
    let mut blocks = vec![Vec::new()];
    let mut used = 0u64;
    for &(name, who) in names {
        let need = DIRENT + name.len() as u64;
        if used + need > BLK {
            blocks.push(Vec::new());
            used = 0;
        }
        blocks.last_mut().expect("a block").push((name, who));
        used += need;
    }
    blocks
}

/// A folder's size: whole blocks, then the last block up to its last name.
fn dir_len(names: &[(&[u8], Who)]) -> u64 {
    let blocks = pack(names);
    let last: u64 = blocks
        .last()
        .expect("a block")
        .iter()
        .map(|(n, _)| DIRENT + n.len() as u64)
        .sum();
    (blocks.len() as u64 - 1) * BLK + last
}
