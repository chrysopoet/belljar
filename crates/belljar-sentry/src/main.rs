//! belljar's sentry: the guest's kernel privilege. The vectors (`vectors.S`) call in here for each
//! system call the program makes, and `belljar-linux` answers the file calls from the image.
//!
//! The host writes the control block before the run and reads the result block after it. The
//! sentry runs on one vCPU and one thread, so its state is a single static, with no lock.

#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use core::panic::PanicInfo;
use core::sync::atomic::AtomicU64;

use belljar_linux::{nr, Memory, Sentry, Step};
use carboy::{Image, ReadSet, DEFAULT_MISSES};

global_asm!(include_str!("vectors.S"));

/// The program's memory: where it may read and write. Its end is its stack's top.
const PROGRAM: (u64, u64) = (0x4020_0000, 0x4400_0000);
/// Where the host maps the image, read-only.
const IMAGE_BASE: u64 = 0x8000_0000;
/// The control block the host writes: a magic, the image's address and its length.
const CONTROL: u64 = 0x4010_0000;
/// The result block the sentry writes at the end: the magic, the ticks and the read set.
const RESULT: u64 = 0x4010_0100;
const MAGIC_CONTROL: u64 = 0x424a_4354_524c_0001;
const MAGIC_RESULT: u64 = 0x424a_5245_5355_4c54;
/// Bits for the read set: one for each entry of an image of up to 2^20 entries.
const BITS_WORDS: usize = 1 << 14;

static BITS: [AtomicU64; BITS_WORDS] = [const { AtomicU64::new(0) }; BITS_WORDS];
static MISSES: [AtomicU64; DEFAULT_MISSES] = [const { AtomicU64::new(0) }; DEFAULT_MISSES];

/// The guest's memory, as the addresses the host maps for it.
struct GuestMemory {
    image_len: u64,
}

impl GuestMemory {
    fn inside(addr: u64, len: usize, (lo, hi): (u64, u64)) -> bool {
        addr >= lo && addr.checked_add(len as u64).is_some_and(|end| end <= hi)
    }
}

impl Memory for GuestMemory {
    fn bytes(&self, addr: u64, len: usize) -> Option<&[u8]> {
        let image = (IMAGE_BASE, IMAGE_BASE + self.image_len);
        if Self::inside(addr, len, PROGRAM) || Self::inside(addr, len, image) {
            // SAFETY: the range lies in memory the host maps for the guest for the whole run.
            Some(unsafe { core::slice::from_raw_parts(addr as *const u8, len) })
        } else {
            None
        }
    }

    fn bytes_mut(&mut self, addr: u64, len: usize) -> Option<&mut [u8]> {
        if Self::inside(addr, len, PROGRAM) {
            // SAFETY: the range lies in the program's memory, which only the sentry's callers write.
            Some(unsafe { core::slice::from_raw_parts_mut(addr as *mut u8, len) })
        } else {
            None
        }
    }
}

struct State {
    sentry: Option<Sentry<'static, GuestMemory>>,
    start: u64,
    frequency: u64,
}

/// The sentry's state. One vCPU runs one thread, so only the vectors and `start` touch it.
struct Cell(UnsafeCell<State>);
// SAFETY: see the type's doc comment: a single thread of execution, no interrupts taken.
unsafe impl Sync for Cell {}

static STATE: Cell = Cell(UnsafeCell::new(State {
    sentry: None,
    start: 0,
    frequency: 0,
}));

fn read_u64(at: u64) -> u64 {
    // SAFETY: the control block is mapped for the sentry at a fixed address.
    unsafe { core::ptr::read_volatile(at as *const u64) }
}

fn write_u64(at: u64, value: u64) {
    // SAFETY: the result block is mapped for the sentry at a fixed address.
    unsafe { core::ptr::write_volatile(at as *mut u64, value) }
}

fn ticks() -> u64 {
    let v: u64;
    // SAFETY: reading the virtual counter has no effect.
    unsafe { asm!("mrs {}, cntvct_el0", out(reg) v, options(nomem, nostack)) };
    v
}

fn frequency() -> u64 {
    let v: u64;
    // SAFETY: reading the counter frequency has no effect.
    unsafe { asm!("mrs {}, cntfrq_el0", out(reg) v, options(nomem, nostack)) };
    v
}

/// Ends the run with an unexpected condition: the host reports it as a fault.
fn fault() -> ! {
    // SAFETY: `hvc` to the host, which ends the run.
    unsafe { asm!("hvc #2", options(noreturn)) }
}

/// Called by the vectors once, before the program runs: checks the control block, opens the
/// image (the host verified it before mapping it), and records the start tick.
#[unsafe(no_mangle)]
extern "C" fn sentry_start() {
    if read_u64(CONTROL) != MAGIC_CONTROL {
        fault();
    }
    let base = read_u64(CONTROL + 8);
    let len = read_u64(CONTROL + 16);
    if base != IMAGE_BASE || len == 0 || len > (1 << 40) {
        fault();
    }
    // SAFETY: the host maps `len` bytes of the image at IMAGE_BASE, read-only, for the whole run.
    let bytes = unsafe { core::slice::from_raw_parts(IMAGE_BASE as *const u8, len as usize) };
    let Ok(image) = Image::open(bytes) else {
        fault();
    };
    if image.number_space() as usize > BITS_WORDS * 64 {
        fault();
    }
    let reads = ReadSet::new(&BITS, &MISSES);
    let state = STATE.0.get();
    // SAFETY: the single thread of execution owns the state (see `Cell`).
    unsafe {
        (*state).sentry = Some(Sentry::new(image, GuestMemory { image_len: len }, reads));
        (*state).frequency = frequency();
        (*state).start = ticks();
    }
}

/// Writes the result block for the host: the ticks and the read set's counts.
fn write_result(sentry: &Sentry<'static, GuestMemory>, start: u64, frequency: u64) {
    let reads = sentry.reads();
    write_u64(RESULT, MAGIC_RESULT);
    write_u64(RESULT + 8, start);
    write_u64(RESULT + 16, ticks());
    write_u64(RESULT + 24, frequency);
    write_u64(RESULT + 32, reads.numbers().count() as u64);
    write_u64(RESULT + 40, reads.misses().count() as u64);
    write_u64(RESULT + 48, reads.is_incomplete() as u64);
}

/// Answers one system call. `frame` is the vectors' saved registers: x0 to x5 and x8 are the
/// call, and the answer goes in x0. Gives 0 when answered here, 1 when the host must answer.
#[unsafe(no_mangle)]
extern "C" fn sentry_svc(frame: *mut u64) -> u64 {
    // SAFETY: the vectors pass the frame they saved on this thread's stack, 24 slots long.
    let f = unsafe { core::slice::from_raw_parts_mut(frame, 24) };
    let args = [f[0], f[1], f[2], f[3], f[4], f[5]];
    let state = STATE.0.get();
    // SAFETY: the single thread of execution owns the state (see `Cell`).
    let state = unsafe { &mut *state };
    let (start, frequency) = (state.start, state.frequency);
    let Some(sentry) = state.sentry.as_mut() else {
        fault();
    };
    match sentry.syscall(f[8], args) {
        Step::Return(value) => {
            f[0] = value as u64;
            0
        }
        Step::Forward { nr: call, .. } => {
            if call == nr::EXIT_GROUP {
                write_result(sentry, start, frequency);
            }
            1
        }
    }
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    fault()
}
