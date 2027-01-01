//! Loading the sentry, page tables, ELF segments, initial stack, and image path lookups.

use poet_vm::{Error, World};

use super::ffi::{
    BLOCK, CONTROL_DIR, CONTROL_MEMORY_OUT, MAGIC_CONTROL, SENTRY, getrandom, host_wrote_code,
};
use super::region::Region;
use crate::elf;
use crate::layout::{CONTROL, IMAGE_BASE, REGION_BASE, SEGMENTS_TABLE, STACK_END, Tables};

/// Copies `bytes` to the program's address `va`, backing each block it covers. With
/// `code`, the copy is made visible to instruction fetches.
fn poke(
    tables: &mut Tables<'_>,
    pool: &mut [u8],
    va: u64,
    bytes: &[u8],
    code: bool,
) -> Result<(), Error> {
    let mut done = 0usize;
    while done < bytes.len() {
        let at = va + done as u64;
        let n = ((BLOCK - at % BLOCK) as usize).min(bytes.len() - done);
        let off = (tables.back(at)? + at % BLOCK) as usize;
        pool[off..off + n].copy_from_slice(&bytes[done..done + n]);
        if code {
            host_wrote_code(&mut pool[off..off + n]);
        }
        done += n;
    }
    Ok(())
}

/// What the first program starts with: its arguments, its environment and its working folder.
#[derive(Clone, Copy)]
pub(super) struct FirstStart<'a> {
    pub(super) args: &'a [Vec<u8>],
    pub(super) env: &'a [Vec<u8>],
    pub(super) dir: Option<&'a [u8]>,
}

/// Puts the sentry, the control block, the tables, the program and its stack in the region; gives
/// the program's stack pointer. The program's blocks are backed by the pool's first blocks, and
/// the control block says how many, and how many tables are written.
pub(super) fn load_region(
    region: &mut Region,
    file: &[u8],
    interp: Option<&[u8]>,
    program: &elf::Program,
    FirstStart { args, env, dir }: FirstStart<'_>,
    image_len: u64,
    layer_len: u64,
) -> Result<(u64, u64), Error> {
    if SENTRY.len() > (CONTROL - REGION_BASE) as usize {
        return Err(Error::Host {
            call: "the sentry does not fit its block",
        });
    }
    let pool_blocks = region.pool_blocks();
    let Region { block, pool, .. } = region;
    let block = block.bytes_mut();
    let pool = pool.bytes_mut();
    block[..SENTRY.len()].copy_from_slice(SENTRY);
    host_wrote_code(&mut block[..SENTRY.len()]);
    let control = (CONTROL - REGION_BASE) as usize;
    block[control..control + 24].copy_from_slice(
        &[
            MAGIC_CONTROL.to_le_bytes(),
            IMAGE_BASE.to_le_bytes(),
            image_len.to_le_bytes(),
        ]
        .concat(),
    );
    // No layer unless the platform writes its words after this.
    block[control + 64..control + 104].fill(0);
    // The wall clock at the run's start, which every clock the program reads counts from.
    let epoch_ns = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos().min(i64::MAX as u128) as u64);
    block[control + 56..control + 64].copy_from_slice(&epoch_ns.to_le_bytes());
    let mut tables = Tables::write(block, image_len, layer_len, pool_blocks)?;
    for seg in &program.segments {
        let source = match seg.from {
            elf::From::Program => file,
            elf::From::Interpreter => interp.ok_or(Error::Host {
                call: "a segment of an interpreter that was not read",
            })?,
        };
        let from = seg.offset as usize;
        let end = seg
            .vaddr
            .checked_add(seg.memsz)
            .ok_or(Error::SegmentOutside)?;
        if seg.vaddr < program.range.0 || end > program.range.1 {
            return Err(Error::SegmentOutside);
        }
        // Every block of the segment is backed, its zero-filled tail too.
        let mut at = seg.vaddr / BLOCK * BLOCK;
        while at < end {
            // The segment's own address in its first block, which may start below the program's
            // memory: a program at 0x10000 is in the first block.
            tables.back(at.max(seg.vaddr))?;
            at += BLOCK;
        }
        poke(
            &mut tables,
            pool,
            seg.vaddr,
            &source[from..from + seg.filesz as usize],
            true,
        )?;
    }
    let default_args = [b"program".to_vec()];
    let args = if args.is_empty() {
        &default_args[..]
    } else {
        args
    };
    let (sp, random_at, dir_at) = write_stack(
        &mut tables,
        pool,
        FirstStart { args, env, dir },
        &program.aux,
    )?;
    let (loaded, used) = (tables.loaded(), tables.used() as u64);
    if program.segments.len() > 32 {
        return Err(Error::Host {
            call: "too many ELF segments",
        });
    }
    let seg_base = (SEGMENTS_TABLE - REGION_BASE) as usize;
    block[seg_base..seg_base + 8].copy_from_slice(&(program.segments.len() as u64).to_le_bytes());
    for (i, seg) in program.segments.iter().enumerate() {
        let row = seg_base + 8 + i * 24;
        block[row..row + 24].copy_from_slice(
            &[seg.vaddr, seg.memsz, seg.prot()]
                .map(u64::to_le_bytes)
                .concat(),
        );
    }
    block[control + 104..control + 120]
        .copy_from_slice(&[loaded, used].map(u64::to_le_bytes).concat());
    let at = (CONTROL_DIR - REGION_BASE) as usize;
    let dir_len = dir.map_or(0, |d| d.len() as u64);
    block[at..at + 16].copy_from_slice(&[dir_at, dir_len].map(u64::to_le_bytes).concat());
    Ok((sp, random_at))
}

/// The pool blocks a world may use: the region's, or fewer for its memory ceiling (ADR 2qux).
pub(super) fn world_blocks(world: &World, region_blocks: u64) -> u64 {
    world
        .memory
        .map_or(region_blocks, |bytes| (bytes / BLOCK).min(region_blocks))
}

/// The memory the world may use, when the sentry found none left for it (ADR 2qux).
pub(super) fn out_of_memory(region: &Region) -> Option<u64> {
    let block = region.block.bytes();
    let word = |addr: u64| {
        let at = (addr - REGION_BASE) as usize;
        u64::from_le_bytes(block[at..at + 8].try_into().expect("8 bytes"))
    };
    (word(CONTROL_MEMORY_OUT) != 0).then(|| word(CONTROL + 32) * BLOCK)
}

/// Writes the world's paths that take no write into `out`, the sentry's area for them (ADR rncn).
pub(super) fn read_only_list(world: &World, out: &mut [u8]) -> Result<(), Error> {
    use poet_vm_linux::read_only::{Refused, encode};
    for path in &world.read_only {
        if encode([path.as_slice()], out) == Err(Refused::NotAbsolute) {
            return Err(Error::ReadOnlyPathRefused {
                path: String::from_utf8_lossy(path).into_owned(),
            });
        }
    }
    encode(world.read_only.iter().map(Vec::as_slice), out)
        .map(drop)
        .map_err(|_| Error::ReadOnlyPathRefused {
            path: String::new(),
        })
}

/// The control word of the world's standard streams (ADR hf8d): a bit for each of descriptors 0 to
/// 2 the caller gave a stream, and in the next byte a bit for each that is a socket.
pub(super) fn standard_streams(world: &World) -> Result<u64, Error> {
    let mut word = 0u64;
    for n in 0..3u8 {
        let Some(stream) = world.streams.as_ref().and_then(|s| s.of(n)) else {
            continue;
        };
        let kind =
            crate::links::stream_kind(stream.as_fd()).ok_or(Error::StreamUnusable { stream: n })?;
        let socket = kind == crate::links::StreamKind::Socket;
        let terminal = kind == crate::links::StreamKind::Terminal;
        word |= 1 << n | u64::from(socket) << (8 + n) | u64::from(terminal) << (16 + n);
    }
    Ok(word)
}

/// The most symbolic links followed to find an interpreter, as Linux's own limit.
const MAX_LINKS: usize = 40;

/// The bytes of the interpreter at `path` in the image.
pub(super) fn interpreter_in<'a>(
    image: &poet_vm_image::Image<'a>,
    path: &[u8],
) -> Result<&'a [u8], Error> {
    let missing = || Error::InterpreterNotFound {
        path: String::from_utf8_lossy(path).into_owned(),
    };
    let file = entry_in(image, path).ok_or_else(missing)?;
    if file.kind() != poet_vm_image::Kind::File {
        return Err(missing());
    }
    image.content(&file).map_err(|_| missing())
}

/// Whether `path`, an absolute path, is a folder of the image.
pub(super) fn is_folder_in(image: &poet_vm_image::Image<'_>, path: &[u8]) -> bool {
    path.first() == Some(&b'/')
        && entry_in(image, path).is_some_and(|e| e.kind() == poet_vm_image::Kind::Folder)
}

/// The entry at `path` in the image, following its symbolic links as Linux does: a link's target
/// is taken from the root when absolute, from the link's folder otherwise.
pub(super) fn entry_in<'a>(
    image: &poet_vm_image::Image<'a>,
    path: &[u8],
) -> Option<poet_vm_image::Entry<'a>> {
    // The folders walked so far, as entries from the root; a file ends the walk.
    let root = image.root().ok()?;
    let mut stack = vec![root];
    let mut rest: Vec<Vec<u8>> = path
        .split(|b| *b == b'/')
        .filter(|p| !p.is_empty())
        .rev()
        .map(<[u8]>::to_vec)
        .collect();
    let mut links = 0;
    while let Some(name) = rest.pop() {
        match name.as_slice() {
            b"." => continue,
            b".." => {
                if stack.len() > 1 {
                    stack.pop();
                }
                continue;
            }
            _ => {}
        }
        let folder = stack.last()?;
        if folder.kind() != poet_vm_image::Kind::Folder {
            return None;
        }
        let entry = image.find_child(folder, &name).ok()??;
        match entry.kind() {
            poet_vm_image::Kind::Symlink => {
                links += 1;
                if links > MAX_LINKS {
                    return None;
                }
                let target = image.link_target(&entry).ok()?;
                if target.first() == Some(&b'/') {
                    stack.truncate(1);
                }
                rest.extend(
                    target
                        .split(|b| *b == b'/')
                        .filter(|p| !p.is_empty())
                        .rev()
                        .map(<[u8]>::to_vec),
                );
            }
            _ => stack.push(entry),
        }
    }
    stack.pop()
}

/// Writes the program's arguments and its initial stack at the top of its stack, the way Linux
/// lays out `argc`, `argv`, `envp` and `auxv` (`poet_vm_linux::elf::write_stack`, which the
/// sentry's `execve` uses too), with the world's environment (ADR hf8d). The working folder's
/// path, when there is one, is above it, ended by a zero, where the sentry reads it to change to
/// it before the program runs. Gives the stack pointer, where `AT_RANDOM`'s bytes are, and where
/// the folder's path is (0 for none). The stack's top block is backed here; the rest is backed
/// when the program touches it.
fn write_stack(
    tables: &mut Tables<'_>,
    pool: &mut [u8],
    FirstStart { args, env, dir }: FirstStart<'_>,
    aux: &elf::Aux,
) -> Result<(u64, u64, u64), Error> {
    let mut top = STACK_END - 64;
    let mut dir_at = 0;
    if let Some(dir) = dir {
        let room = (dir.len() as u64 + 1).next_multiple_of(16);
        if room > BLOCK / 4 {
            return Err(Error::SegmentOutside);
        }
        top -= room;
        let mut bytes = dir.to_vec();
        bytes.push(0);
        poke(tables, pool, top, &bytes, false)?;
        dir_at = top;
    }
    // AT_RANDOM's 16 bytes, which the C library seeds its stack guard and pointer guard from.
    let mut random = [0u8; 16];
    getrandom(&mut random)?;
    let strings = || args.iter().map(Vec::as_slice);
    let vars = || env.iter().map(Vec::as_slice);
    let execfn = args.first().map_or(&b""[..], Vec::as_slice);
    let len = poet_vm_linux::elf::stack_len(strings(), vars(), execfn);
    // The arguments, the environment and the folder's path fit the stack's top block.
    if len as u64 > top - (STACK_END - BLOCK) {
        return Err(Error::SegmentOutside);
    }
    let mut out = vec![0u8; len];
    let stack =
        poet_vm_linux::elf::write_stack(&mut out, top, strings(), vars(), execfn, aux, random)
            .map_err(|_| Error::SegmentOutside)?;
    let floor = top - len as u64;
    poke(
        tables,
        pool,
        stack.sp,
        &out[(stack.sp - floor) as usize..],
        false,
    )?;
    Ok((stack.sp, stack.random_at, dir_at))
}
