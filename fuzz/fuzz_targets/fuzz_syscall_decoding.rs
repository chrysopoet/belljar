#![no_main]

use std::sync::atomic::AtomicU64;

use belljar_image::build::{Sink, Source, snapshot};
use belljar_image::{DEFAULT_MISSES, Image, ReadSet};
use belljar_linux::{PIPE_SIZE, PIPES, Processes, Sentry, SliceMemory, Step};
use libfuzzer_sys::fuzz_target;

const PROGRAM_BASE: u64 = 0x4020_0000;
const IMAGE_BASE: u64 = 0x8000_0000;

struct EmptySource;

impl Source for EmptySource {
    type Error = core::convert::Infallible;

    fn list(
        &self,
        _folder: &[u8],
        _f: &mut dyn FnMut(&[u8], belljar_image::Kind, u32, u64, (i64, u32), u64, (i64, u32)),
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    fn read_file(&self, _path: &[u8], _out: &mut Vec<u8>) -> Result<(), Self::Error> {
        Ok(())
    }

    fn read_link(&self, _path: &[u8]) -> Result<Vec<u8>, Self::Error> {
        Ok(Vec::new())
    }
}

struct VecSink(std::cell::RefCell<Vec<u8>>);

impl Sink for VecSink {
    type Error = core::convert::Infallible;

    fn write(&self, bytes: &[u8]) -> Result<(), Self::Error> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(())
    }
}

fn minimal_image() -> Vec<u8> {
    let sink = VecSink(std::cell::RefCell::new(Vec::new()));
    snapshot(&EmptySource, &sink, 1).expect("empty image builds");
    sink.0.into_inner()
}

fn take_u64(rest: &mut &[u8]) -> Option<u64> {
    if rest.len() < 8 {
        return None;
    }
    let (head, tail) = rest.split_at(8);
    *rest = tail;
    Some(u64::from_le_bytes(head.try_into().ok()?))
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 16 {
        return;
    }
    static IMAGE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let image_bytes = IMAGE.get_or_init(minimal_image);
    let image = Image::open(image_bytes).expect("minimal image");
    let bits: Vec<AtomicU64> = (0..ReadSet::words_for(image.number_space()).max(1))
        .map(|_| AtomicU64::new(0))
        .collect();
    let misses: Vec<AtomicU64> = (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect();
    let mut table = Box::new(Processes::NEW);
    let mut program = vec![0u8; 1 << 16];
    let split = (data.len() / 2).min(program.len());
    program[..split].copy_from_slice(&data[..split]);
    let mut pipes = vec![0u8; PIPES * PIPE_SIZE];
    let mut watches = vec![0u8; belljar_linux::inotify::INOTIFY_AREA];
    let mut sentry = Sentry::new(
        image,
        SliceMemory::new(PROGRAM_BASE, &mut program, IMAGE_BASE, image_bytes)
            .with_pipes(&mut pipes)
            .with_watch_area(&mut watches),
        ReadSet::new(&bits, &misses),
        &mut table,
    );
    let mut rest = &data[split..];
    for _ in 0..64 {
        let Some(nr) = take_u64(&mut rest) else {
            break;
        };
        let mut args = [0u64; 6];
        for arg in &mut args {
            *arg = take_u64(&mut rest).unwrap_or(0);
        }
        let step = sentry.syscall(nr, args);
        if let Step::Return(v) = step {
            assert!(v >= 0 || (-v) <= 133);
        }
    }
});
