//! vCPU execution loop, guest thread management, futex/link waits, and program memory access.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use poet_vm::Error;
use poet_vm_linux::nr;

use super::HvfPlatform;
use super::ffi::{
    CLONE_FRAMES, CONTROL_OUTSIDE, CPSR, EAGAIN, EC_HVC64, EC_SHIFT, EFAULT, EINTR, EINVAL,
    ELR_EL1, ESR_EL1, ETIMEDOUT, EXIT_CANCELED, EXIT_EXCEPTION, Ends, ExitInfo, FAR_EL1, FPCR,
    FPSR, MDSCR_EL1, Mode, PC, SP_EL0, SP_EL1, SPSR_EL1, STOP_EVERY, Seeded, TPIDR_EL0, TPIDR_EL1,
    TTBR0_EL1, X0, X30, capture, get, get_simd, get_sys, getrandom, hv, hv_vcpu_run,
    hv_vcpu_set_reg, remap_span, restore, set_irq, set_simd, set_system, step_user, stop, sys,
};
use super::layer_host::{Ended, LayerHost};
use super::load::out_of_memory;
use super::region::{Region, Vcpu, give_back, guest};
use crate::batch::TouchedBatch;
use crate::crew::{Crew, Parked, SleepEnd, WaitEnd};
use crate::layout::{self, REGION_BASE, SENTRY_STACK_TOP, SENTRY_START};
use crate::snapshot::{State, Worker};
use crate::spares::Spares;
use crate::waits::{Cause, Trace};

/// The world's standard input on the host: its bytes, how many were read, and whether a read with
/// none left keeps the world instead of answering its end.
pub(super) struct Input {
    pub(super) workers: Vec<Worker>,
    pub(super) bytes: Vec<u8>,
    pub(super) at: usize,
    pub(super) pause: bool,
}

impl HvfPlatform {
    /// Sets the registers of a world's start: the sentry's entry, which starts the program at
    /// `entry` with its stack at `sp`.
    pub(super) unsafe fn start_registers(
        &mut self,
        entry: u64,
        sp: u64,
        counter_el0: bool,
    ) -> Result<(), Error> {
        let vcpu = self.vcpu;
        // SAFETY: the vCPU belongs to this platform and this thread; the registers are set before
        // the run.
        unsafe {
            set_system(vcpu, self.sctlr, counter_el0)?;
            sys(vcpu, SP_EL1, SENTRY_STACK_TOP)?;
            sys(vcpu, TPIDR_EL1, 0)?;
            sys(vcpu, SP_EL0, sp)?;
            sys(vcpu, ELR_EL1, entry)?;
            sys(vcpu, SPSR_EL1, 0x340)?;
            for r in X0..=X30 {
                hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, r, 0))?;
            }
            hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, PC, SENTRY_START))?;
            hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, CPSR, 0x3c5))
        }
    }

    /// Runs the world's threads until the program ends, from the registers already set: the
    /// first, in thread slot `slot`, on this platform's vCPU, here, and each one the program starts
    /// on a vCPU of its own, on a host thread of its own. A cancel ends the world as a fault does.
    pub(super) fn run_threads(
        &mut self,
        region: &Region,
        layer: Option<&mut LayerHost<'_, '_>>,
        ends: Ends<'_>,
        mut input: Input,
        slot: u32,
        mode: Mode,
    ) -> Result<Ended, Error> {
        let workers = std::mem::take(&mut input.workers);
        let (cancel, boundary) = (ends.cancel, ends.boundary);
        let ring = mode.ring;
        let vcpu = self.vcpu;
        // The world's output, shared with the ring's thread: a write by either goes here in order.
        let out = std::sync::Arc::new(Mutex::new(Vec::new()));
        let image = self
            .image
            .as_ref()
            .map_or((0, 0), |kept| (kept.mapping.ptr as usize, kept.mapping.len));
        let responder = ring.then(|| {
            crate::ring::Responder::start(
                crate::ring::Guest {
                    block: region.block.ptr as usize,
                    pool: region.pool.ptr as usize,
                    pool_len: region.pool.len,
                    image: image.0,
                    image_len: image.1,
                },
                out.clone(),
                self.remap,
            )
        });
        let spares = self.spares.as_ref().ok_or(Error::Host {
            call: "no kept vCPUs",
        })?;
        let shared = Shared {
            journal: self.journal.as_ref(),
            clone_probe: mode.clone_probe,
            spares,
            jobs: std::sync::Arc::default(),
            region,
            image,
            layer: Mutex::new(layer),
            out: out.clone(),
            responder: Mutex::new(responder),
            crew: Arc::default(),
            remap: self.remap,
            probe: self.probe,
            waits: self.waits.as_ref(),
            samples: self.sample_every.map(|_| Arc::default()),
            sample_callers: self.sample_callers.clone(),
            sctlr: self.sctlr,
            exits: AtomicU64::new(0),
            spills: AtomicU64::new(0),
            spilled_bytes: AtomicU64::new(0),
            input: Mutex::new(input),
            links: crate::links::Links::new(boundary.clone(), mode.seed.is_some(), ends.streams)?,
            paused: Mutex::new(None),
            random: mode.seed.map(|seed| Mutex::new(Seeded::new(seed))),
            quantum: mode.seed.and(self.quantum),
            counter_el0: mode.counter_el0(),
        };
        let exit = self.exit;
        if mode.seed.is_some() {
            shared.crew.take_turns();
            if mode.turn_time != 0 {
                shared.crew.restore_time(mode.turn_time);
            }
        }
        shared.crew.join(slot, vcpu);
        // Install the whole queue before any guest can issue a wake.
        let mut gates = Vec::new();
        for worker in workers {
            shared.crew.enqueue_saved(worker.wait);
            let (tx, rx) = std::sync::mpsc::channel();
            if start_thread(ThreadStart::Saved(Box::new(worker), rx), &shared) != 0 {
                finish(
                    &shared,
                    Err(Error::Host {
                        call: "restore a parked worker",
                    }),
                );
                break;
            }
            gates.push(tx);
        }
        for gate in gates {
            if !shared.crew.ending() {
                let _ = gate.send(());
            }
        }
        // From here a cancel ends the world, with every vCPU that runs stopped; one made already
        // ends it before the first instruction.
        let watch = cancel.map(|c| {
            let crew = shared.crew.clone();
            c.watch(move || stop(&crew.finish(Err(Error::Cancelled))))
        });
        // A signal from outside is set in the control block's word, and every wait is cut short so
        // the sentry finds it (ADR hku3).
        let outside = (CONTROL_OUTSIDE - REGION_BASE) as usize;
        let word = region.block.ptr as usize + outside;
        let signal_watch = ends.signals.map(|s| {
            let crew = shared.crew.clone();
            s.watch(move |signal| {
                // SAFETY: the word lies in the sentry's block, mapped until the world ends, which
                // is after this watch is dropped; it is aligned, and the sentry takes it only
                // atomically.
                let word = unsafe { &*(word as *const std::sync::atomic::AtomicU64) };
                word.fetch_or(1 << signal.number(), Ordering::AcqRel);
                crew.interrupt_all();
                crew.request_irq(None, stop);
            })
        });
        // The sampler, on a thread of its own until the world ends.
        let sampler = self
            .sample_every
            .zip(shared.samples.clone())
            .map(|(every, samples)| {
                let crew = shared.crew.clone();
                std::thread::spawn(move || {
                    samples.run(every, || crew.ending(), || crew.running(), stop);
                    samples
                })
            });
        if let Some(mark) = mode.clone_probe {
            mark("enter");
        }
        // SAFETY: this platform's vCPU, on its own thread.
        let left = unsafe { serve(vcpu, slot, exit, &shared) };
        shared.crew.leave(slot);
        finish(&shared, left);
        let end = shared.crew.wait_end(slot, STOP_EVERY, stop);
        drop(signal_watch);
        drop(watch);
        self.last_profile = match (sampler, self.sample_every) {
            (Some(thread), Some(every)) => {
                if let Some(samples) = &shared.samples {
                    samples.end();
                }
                let samples = thread.join().map_err(|_| Error::Host {
                    call: "the sampler",
                })?;
                Some(samples.profile(every))
            }
            _ => None,
        };
        // Every thread has left the world; the kept vCPUs that ran them finish their jobs before
        // `shared`, which the jobs borrow, goes.
        shared.jobs.wait_none();
        // Every thread has ended: stop the ring's thread before the output is taken, as it may
        // still be answering a request whose bytes are in `out`.
        let responder = shared.responder.lock().expect("the responder lock").take();
        self.last_ring = match responder {
            Some(r) => Some(r.finish()?),
            None => None,
        };
        let status = end?;
        let output = std::mem::take(&mut *out.lock().expect("the output lock"));
        let paused = shared.paused.lock().expect("the pause lock").take();
        Ok(Ended {
            status,
            output,
            exits: shared.exits.into_inner(),
            spills: shared.spills.into_inner(),
            spilled_bytes: shared.spilled_bytes.into_inner(),
            paused,
        })
    }
}

/// The jobs given to kept vCPUs in a world and not yet ended. Held by each job, so a
/// job's last use of it outlives the world's `Shared`.
#[derive(Default)]
struct Jobs {
    running: Mutex<usize>,
    ended: std::sync::Condvar,
}

impl Jobs {
    fn begin(&self) {
        *self.running.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    }

    fn end(&self) {
        let mut n = self.running.lock().unwrap_or_else(|e| e.into_inner());
        *n -= 1;
        self.ended.notify_all();
    }

    fn wait_none(&self) {
        let mut n = self.running.lock().unwrap_or_else(|e| e.into_inner());
        while *n > 0 {
            n = self.ended.wait(n).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// Ends a job when dropped, so a job that panics ends too.
struct JobEnd(std::sync::Arc<Jobs>);

impl Drop for JobEnd {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// What the host threads of one world share.
struct Shared<'w, 'l, 'a, 'b> {
    journal: Option<&'w Mutex<crate::journal::Journal>>,
    clone_probe: Option<fn(&'static str)>,
    waits: Option<&'w Trace>,
    spares: &'w Spares<Vcpu>,
    jobs: std::sync::Arc<Jobs>,
    region: &'w Region,
    /// The image's mapping, as its address and length: file pages name it.
    image: (usize, usize),
    layer: Mutex<Option<&'l mut LayerHost<'a, 'b>>>,
    out: std::sync::Arc<Mutex<Vec<u8>>>,
    responder: Mutex<Option<crate::ring::Responder>>,
    crew: Arc<Crew<Error>>,
    remap: bool,
    probe: Option<fn(&'static str, u64)>,
    /// The world's samples, when a profile is asked for.
    samples: Option<Arc<crate::sample::Samples>>,
    sample_callers: Option<std::ops::Range<u64>>,
    sctlr: u64,
    exits: AtomicU64,
    spills: AtomicU64,
    spilled_bytes: AtomicU64,
    /// The world's standard input.
    input: Mutex<Input>,
    /// The world's links, which its boundary port gave (ADR nz4h).
    links: crate::links::Links,
    /// The registers of the thread that waited for input, when the world is kept there.
    paused: Mutex<Option<Paused>>,
    /// The random bytes of a deterministic world, from its seed.
    random: Option<Mutex<Seeded>>,
    quantum: Option<std::num::NonZeroU32>,
    /// Whether the program may read the counter itself (not in a deterministic world).
    counter_el0: bool,
}

// SAFETY: the region's and the layer's raw pointers are to mappings that outlive every host thread
// of the world (they are joined in `step`). The layer is reached only under its mutex. The pool is
// memory the guest's threads share as on any machine, and the host writes only the buffers a
// stopped vCPU named.
unsafe impl Sync for Shared<'_, '_, '_, '_> {}

impl Shared<'_, '_, '_, '_> {
    /// The image, as the VM maps it, read-only.
    fn image(&self) -> &[u8] {
        // SAFETY: the platform keeps the image's mapping for as long as the VM maps it, which
        // outlives every host thread of the world; nothing writes it.
        unsafe { std::slice::from_raw_parts(self.image.0 as *const u8, self.image.1) }
    }
}

/// How one vCPU's loop ended.
enum Leave {
    /// The program ended the world, with this status.
    Group(i32),
    /// This thread ended; the world goes on.
    Thread,
    /// The world is ending: the vCPU was stopped.
    Stopped,
}

/// Ends the world when a vCPU's loop ended it, and stops the vCPUs that still run.
fn finish(shared: &Shared<'_, '_, '_, '_>, left: Result<Leave, Error>) {
    match left {
        Ok(Leave::Group(status)) => stop(&shared.crew.finish(Ok(status))),
        Err(e) => stop(&shared.crew.finish(Err(e))),
        Ok(Leave::Thread | Leave::Stopped) => {}
    }
}

/// A thread the program started, as the parent's vCPU left it at `hvc #5`.
struct Start {
    slot: u32,
    /// The parent's address space, which the thread runs too.
    ttbr0: u64,
    stack: u64,
    tls: u64,
    regs: [u64; 31],
    elr: u64,
    spsr: u64,
    fpcr: u64,
    fpsr: u64,
    /// The parent's SIMD registers, which a thread starts with, as on Linux.
    simd: [[u8; 16]; 32],
}

pub(super) struct Paused {
    pub(super) reader: State,
    pub(super) waits: Vec<Parked>,
    pub(super) registers: Vec<State>,
}

enum ThreadStart {
    New(Box<Start>),
    Saved(Box<Worker>, std::sync::mpsc::Receiver<()>),
}

/// Starts the thread `t` on a kept vCPU, or on a new one when none waits. Gives 0 once
/// it runs, or `-EAGAIN` when no vCPU could be had.
fn start_thread(t: ThreadStart, shared: &Shared<'_, '_, '_, '_>) -> i64 {
    let (tx, rx) = std::sync::mpsc::channel::<bool>();
    let jobs = shared.jobs.clone();
    jobs.begin();
    let ended = JobEnd(jobs);
    let shared_at = shared as *const Shared<'_, '_, '_, '_> as usize;
    // A kept vCPU's thread ran other worlds before: it takes this world's class (ADR 77cj).
    let class = crate::qos::current();
    let job = move |v: &mut Vcpu| {
        let _ended = ended;
        // SAFETY: `step` waits for every job of its world to end (`Jobs::wait_none`) before the
        // world's `Shared` goes, and `_ended` is dropped after this closure's last use of it.
        let shared = unsafe { &*(shared_at as *const Shared<'_, '_, '_, '_>) };
        // SAFETY: the kept vCPU belongs to this host thread, which runs it alone.
        unsafe {
            let (slot, registers) = match &t {
                ThreadStart::New(t) => (
                    t.slot,
                    thread_registers(v.id, t, shared.sctlr, shared.counter_el0),
                ),
                ThreadStart::Saved(worker, _) => (
                    worker.state.slot,
                    restore(v.id, &worker.state, shared.sctlr),
                ),
            };
            if crate::qos::set(class).is_err()
                || registers.is_err()
                || !shared.crew.join(slot, v.id)
            {
                let _ = tx.send(false);
                return;
            }
            let _ = tx.send(true);
            let left = if let ThreadStart::Saved(worker, gate) = t {
                let end = if gate.recv().is_ok() {
                    shared.crew.resume_saved(slot)
                } else {
                    WaitEnd::Ended
                };
                let answer = match end {
                    WaitEnd::Woken => Some(0),
                    WaitEnd::TimedOut if worker.wait.mask == 0 => Some(0),
                    WaitEnd::TimedOut => Some(-ETIMEDOUT),
                    WaitEnd::Interrupted => Some(-EINTR),
                    WaitEnd::Changed => Some(-EAGAIN),
                    WaitEnd::Unmapped => Some(-EFAULT),
                    WaitEnd::Ended => None,
                };
                match answer {
                    None => Ok(Leave::Stopped),
                    Some(n) => hv("hv_vcpu_set_reg", hv_vcpu_set_reg(v.id, X0, n as u64))
                        .and_then(|_| serve(v.id, slot, v.exit, shared)),
                }
            } else {
                serve(v.id, slot, v.exit, shared)
            };
            shared.crew.leave(slot);
            finish(shared, left);
        }
    };
    match shared.spares.run(Box::new(job)) {
        Ok(()) if rx.recv() == Ok(true) => 0,
        _ => -EAGAIN,
    }
}

/// The registers a new thread starts with: the parent's, with `x0` zero, its own stack and thread
/// pointer, and its sentry stack and slot. It starts in the program, where the parent's call
/// returns.
unsafe fn thread_registers(
    vcpu: u64,
    t: &Start,
    sctlr: u64,
    counter_el0: bool,
) -> Result<(), Error> {
    // SAFETY: the caller owns the vCPU, on this thread.
    unsafe {
        set_system(vcpu, sctlr, counter_el0)?;
        sys(vcpu, TTBR0_EL1, t.ttbr0)?;
        sys(vcpu, SP_EL1, layout::thread_stack_top(t.slot))?;
        sys(vcpu, TPIDR_EL1, u64::from(t.slot))?;
        sys(vcpu, SP_EL0, t.stack)?;
        sys(vcpu, TPIDR_EL0, t.tls)?;
        for (r, &v) in (X0..=X30).zip(t.regs.iter()) {
            hv(
                "hv_vcpu_set_reg",
                hv_vcpu_set_reg(vcpu, r, if r == X0 { 0 } else { v }),
            )?;
        }
        hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, FPCR, t.fpcr))?;
        hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, FPSR, t.fpsr))?;
        for (q, v) in (0u32..).zip(t.simd.iter()) {
            set_simd(vcpu, q, v)?;
        }
        hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, PC, t.elr))?;
        hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, CPSR, t.spsr))
    }
}

/// Whether `addr` is a wait word of the sentry's block, which every address space shares.
fn is_wait_word(addr: u64) -> bool {
    (layout::WAIT_WORDS..layout::WAIT_WORDS_END).contains(&addr)
}

/// The key of a futex at `addr` for a vCPU whose `TTBR0_EL1` is `ttbr0`: the address with its
/// space's ASID, so two processes that wait on the same address of their own memory do not meet.
/// A wait word of the sentry's block is the same word in every space.
fn futex_key(addr: u64, ttbr0: u64) -> u64 {
    if is_wait_word(addr) {
        addr
    } else {
        addr | (ttbr0 & layout::ASID_MASK)
    }
}

/// The word a wait the sentry asked for compares: a wait word in the sentry's block, which the
/// program cannot write, or a word of the program's memory, read through the
/// tables of the space `ttbr0` names.
fn wait_word(region: &Region, image: &[u8], ttbr0: u64, addr: u64) -> Option<u32> {
    if !is_wait_word(addr) {
        return program_word(region, image, ttbr0, addr);
    }
    if !addr.is_multiple_of(4) {
        return None;
    }
    let at = (addr - layout::REGION_BASE) as usize;
    // SAFETY: the word lies in the sentry's block, which the host maps for the whole run, and is
    // aligned; the sentry writes it meanwhile, so it is read as an atomic.
    let word = unsafe { &*(region.block.ptr.add(at) as *const std::sync::atomic::AtomicU32) };
    Some(word.load(Ordering::SeqCst))
}

/// The 32-bit word of the program's memory at `addr`, read through the tables, or `None` when it
/// is not backed program memory.
fn program_word(region: &Region, image: &[u8], ttbr0: u64, addr: u64) -> Option<u32> {
    if !addr.is_multiple_of(4) {
        return None;
    }
    let (source, at, _) = layout::translate(&guest(region, image), ttbr0, addr, false)?;
    let at = at as usize;
    if source == layout::Source::Image {
        // The image is read-only for the whole run: a plain read.
        return Some(u32::from_le_bytes(image.get(at..at + 4)?.try_into().ok()?));
    }
    if at + 4 > region.pool.len {
        return None;
    }
    // SAFETY: the word lies in the pool and is aligned; another vCPU may write it meanwhile, so it
    // is read as an atomic.
    let word = unsafe { &*(region.pool.ptr.add(at) as *const std::sync::atomic::AtomicU32) };
    Some(word.load(Ordering::SeqCst))
}

/// Runs one vCPU of the world until its thread ends, the world ends, or a fault.
unsafe fn serve(
    vcpu: u64,
    slot: u32,
    exit: *const ExitInfo,
    shared: &Shared<'_, '_, '_, '_>,
) -> Result<Leave, Error> {
    let region = shared.region;
    let image = shared.image();
    let (remap, probe) = (shared.remap, shared.probe);
    let set_x0 = |v: u64| -> Result<(), Error> {
        // SAFETY: the caller's vCPU, stopped on this thread.
        hv("hv_vcpu_set_reg", unsafe { hv_vcpu_set_reg(vcpu, X0, v) })
    };
    // The vCPU's own writes, remapped in batches.
    let mut batch = TouchedBatch::default();
    // SAFETY: only the owner changes debug state, including on a reused vCPU.
    unsafe {
        sys(vcpu, MDSCR_EL1, 0)?;
    }
    let mut stepping = false;
    // HVF clears the virtual level on each exit. Reassert it until the vector acknowledges it.
    let mut irq = false;
    let left = 'run: loop {
        if shared.crew.ending() {
            break Ok(Leave::Stopped);
        }
        // A thread whose process ended leaves when it runs the program, never inside the sentry,
        // which may hold the sentry's lock; there it is stopped again later.
        // SAFETY: the caller's vCPU, stopped on this thread.
        if shared.crew.stopped(slot) && unsafe { get(vcpu, CPSR) } & 0xf == 0 {
            break Ok(Leave::Thread);
        }
        // In a deterministic world, a thread runs only in its turn.
        shared.crew.take_turn(slot);
        if shared.crew.ending() {
            break Ok(Leave::Stopped);
        }
        let contended = shared.quantum.is_some() && shared.crew.contended(slot);
        if stepping != contended {
            // SAFETY: this vCPU is stopped on its owner thread.
            unsafe { sys(vcpu, MDSCR_EL1, u64::from(contended))? };
            stepping = contended;
        }
        if stepping {
            step_user(vcpu)?;
        }
        irq |= shared.crew.take_irq(slot);
        if irq {
            set_irq(vcpu, true)?;
        }
        if let Some(samples) = &shared.samples {
            samples.enter(slot);
        }
        // SAFETY: the caller's vCPU, on this thread; the exit information is read after the run.
        let ran = hv("hv_vcpu_run", unsafe { hv_vcpu_run(vcpu) });
        // Discard a real stopped vCPU's exit as if the framework had returned an error.
        #[cfg(test)]
        let ran = ran.and_then(|()| {
            super::tests::recovery::check(&super::tests::recovery::RUN, "hv_vcpu_run")
        });
        if let Some(samples) = &shared.samples {
            samples.leave(slot);
        }
        ran?;
        let previous = shared.exits.fetch_add(1, Ordering::Relaxed);
        if let Some(mark) = shared.clone_probe.filter(|_| previous == 0) {
            mark("exit");
        }
        // SAFETY: Hypervisor.framework keeps the exit information valid for the vCPU's life.
        let info = unsafe { &*exit };
        if info.reason == EXIT_CANCELED {
            // A stop the sampler asked for is a sample: where the vCPU was.
            if let Some(samples) = shared.samples.as_ref().filter(|s| s.take_asked(slot)) {
                // SAFETY: the caller's vCPU, stopped on this thread.
                let (pc, cpsr) = unsafe { (get(vcpu, PC), get(vcpu, CPSR)) };
                let el = ((cpsr >> 2) & 3) as u8;
                if let Some(leaf) = &shared.sample_callers {
                    if el == 1 && leaf.contains(&pc) {
                        // SAFETY: this vCPU is stopped on the owning thread.
                        let link = unsafe { get(vcpu, X30) };
                        if let Some(caller) = link.checked_sub(4) {
                            samples.record(caller, el);
                        }
                    }
                } else {
                    samples.record(pc, el);
                }
            }
            continue;
        }
        let ec = info.syndrome >> EC_SHIFT;
        if info.reason != EXIT_EXCEPTION || ec != EC_HVC64 {
            let syndrome = if info.reason != EXIT_EXCEPTION {
                info.reason as u64
            } else {
                info.syndrome
            };
            break Err(Error::GuestFault {
                syndrome,
                far: info.virtual_address,
            });
        }
        // SAFETY: the caller's vCPU, stopped on this thread.
        let reg = |r: u32| unsafe { get(vcpu, r) };
        let imm = info.syndrome & 0xffff;
        if imm == 9
            && let Some(quantum) = shared.quantum
        {
            if shared.crew.stopped(slot) {
                break Ok(Leave::Thread);
            }
            shared.crew.stepped(slot, quantum.get());
            continue;
        }
        match imm {
            8 => {
                // Only the EL0 IRQ vector acknowledges the level, even if a run ended in EL1.
                irq = false;
                continue;
            }
            3 => {
                // The sentry gives a block of the arena back to the host.
                let fresh = reg(2) == 1;
                give_back(region, reg(0), reg(1), fresh)?;
                set_x0(u64::from(fresh))?;
                continue;
            }
            4 => {
                // The layer asks for a spill. A world without a layer cannot ask.
                let mut layer = shared.layer.lock().expect("the layer lock");
                let Some(layer) = layer.as_deref_mut() else {
                    break Err(Error::GuestFault {
                        syndrome: info.syndrome,
                        far: 0,
                    });
                };
                if let Some(probe) = probe {
                    probe("before-spill", crate::footprint::process_footprint());
                }
                let n = layer.spill(reg(0), reg(1))?;
                if let Some(probe) = probe {
                    probe("spilled", crate::footprint::process_footprint());
                }
                shared.spilled_bytes.fetch_add(n, Ordering::Relaxed);
                shared.spills.fetch_add(1, Ordering::Relaxed);
                set_x0(0)?;
                continue;
            }
            5 => {
                if shared.journal.is_some() {
                    return Err(Error::Host {
                        call: "boundary log requires one thread",
                    });
                }
                // A thread to start: the parent's registers are in the slot's frame.
                let new_slot = reg(0) as u32;
                if new_slot == 0 || new_slot as usize >= poet_vm_linux::MAX_THREADS {
                    set_x0((-EINVAL) as u64)?;
                    continue;
                }
                let at = (CLONE_FRAMES - REGION_BASE) as usize + new_slot as usize * 256;
                let frame = &region.block.bytes()[at..at + 31 * 8];
                let mut regs = [0u64; 31];
                for (i, r) in regs.iter_mut().enumerate() {
                    *r = u64::from_le_bytes(
                        frame[i * 8..i * 8 + 8]
                            .try_into()
                            .expect("an 8-byte slice is a [u8; 8]"),
                    );
                }
                // SAFETY: the caller's vCPU, stopped on this thread.
                let (elr, spsr, ttbr0, tls) = unsafe {
                    (
                        get_sys(vcpu, ELR_EL1),
                        get_sys(vcpu, SPSR_EL1),
                        get_sys(vcpu, TTBR0_EL1),
                        if reg(3) != 0 {
                            reg(2)
                        } else {
                            get_sys(vcpu, TPIDR_EL0)
                        },
                    )
                };
                let mut simd = [[0u8; 16]; 32];
                for (q, v) in (0u32..).zip(simd.iter_mut()) {
                    // SAFETY: the caller's vCPU, stopped on this thread.
                    *v = unsafe { get_simd(vcpu, q) }?;
                }
                // A forked process runs the copy of the parent's space that the sentry made:
                // its table must be one of the tables' range, with the ASID the
                // sentry names; the host trusts nothing else.
                let ttbr0 = match reg(4) {
                    0 => ttbr0,
                    forked => {
                        if !layout::is_space(forked) {
                            set_x0((-EINVAL) as u64)?;
                            continue;
                        }
                        forked
                    }
                };
                let t = Start {
                    simd,
                    slot: new_slot,
                    ttbr0,
                    stack: reg(1),
                    tls,
                    regs,
                    elr,
                    spsr,
                    fpcr: reg(FPCR),
                    fpsr: reg(FPSR),
                };
                set_x0(start_thread(ThreadStart::New(Box::new(t)), shared) as u64)?;
                continue;
            }
            7 => {
                // A link call of the sentry (ADR nz4h): answered at once, or a wait that also
                // watches the host's streams.
                // SAFETY: the caller's vCPU, stopped on this thread.
                let ttbr0 = unsafe { get_sys(vcpu, TTBR0_EL1) };
                let image = shared.image();
                let args = [reg(1), reg(2), reg(3), reg(4), reg(5)];
                let program = Program {
                    region,
                    image,
                    ttbr0,
                };
                let request = if let Some(journal) = shared.journal {
                    let request = crate::journal::Request::read(reg(0), args, &program)?;
                    if let Some(answer) = journal
                        .lock()
                        .expect("the journal lock")
                        .answer(&request, &program)?
                    {
                        set_x0(answer as u64)?;
                        continue;
                    }
                    Some(request)
                } else {
                    None
                };
                let answer: i64 = if reg(0) == poet_vm_linux::link::op::WAIT {
                    let _interval = shared.waits.map(|t| t.enter(Cause::Link));
                    let watched = shared.links.watched(args[0], args[1]);
                    let timeout = match args[4] {
                        u64::MAX => None,
                        ns => Some(std::time::Duration::from_nanos(ns)),
                    };
                    let addr = args[2];
                    let key = futex_key(addr, ttbr0);
                    let word = || wait_word(region, image, ttbr0, addr);
                    let end = match shared.links.waker(slot) {
                        Some(waker) => shared.crew.wait_with(
                            slot,
                            key,
                            args[3] as u32,
                            u32::MAX,
                            timeout,
                            word,
                            waker.clone(),
                            |left| crate::links::Links::sleep(&watched, &waker, left),
                        ),
                        None => {
                            shared
                                .crew
                                .wait(slot, key, args[3] as u32, u32::MAX, timeout, word)
                        }
                    };
                    match end {
                        WaitEnd::Woken => 0,
                        WaitEnd::Changed => -EAGAIN,
                        WaitEnd::TimedOut => -ETIMEDOUT,
                        WaitEnd::Unmapped => -EFAULT,
                        WaitEnd::Ended => break 'run Ok(Leave::Stopped),
                        WaitEnd::Interrupted => -EINTR,
                    }
                } else {
                    shared.links.call(reg(0), args, &program)
                };
                if let (Some(journal), Some(request)) = (shared.journal, request) {
                    journal
                        .lock()
                        .expect("the journal lock")
                        .record(request, answer, &program)?;
                }
                set_x0(answer as u64)?;
                continue;
            }
            6 => {
                // A call about this thread, made without the sentry's lock.
                // SAFETY: the caller's vCPU, stopped on this thread.
                let ttbr0 = unsafe { get_sys(vcpu, TTBR0_EL1) };
                let answer: i64 = match reg(0) {
                    0 => {
                        let timeout = match reg(4) {
                            u64::MAX => None,
                            ns => Some(std::time::Duration::from_nanos(ns)),
                        };
                        let addr = reg(1);
                        let key = futex_key(addr, ttbr0);
                        let _interval = shared.waits.map(|t| {
                            let lock = layout::WAIT_WORDS + 4 * poet_vm_linux::LOCK_WORD as u64;
                            t.enter(if addr == lock {
                                Cause::Lock
                            } else {
                                Cause::Unknown
                            })
                        });
                        match shared.crew.wait(
                            slot,
                            key,
                            reg(2) as u32,
                            reg(3) as u32,
                            timeout,
                            || wait_word(region, shared.image(), ttbr0, addr),
                        ) {
                            WaitEnd::Woken => 0,
                            WaitEnd::Changed => -EAGAIN,
                            WaitEnd::TimedOut => -ETIMEDOUT,
                            WaitEnd::Unmapped => -EFAULT,
                            WaitEnd::Ended => break 'run Ok(Leave::Stopped),
                            WaitEnd::Interrupted => -EINTR,
                        }
                    }
                    1 => i64::from(shared.crew.wake(
                        futex_key(reg(1), ttbr0),
                        reg(2) as u32,
                        reg(3) as u32,
                    )),
                    2 => match shared
                        .crew
                        .sleep(slot, std::time::Duration::from_nanos(reg(1)))
                    {
                        SleepEnd::Done => 0,
                        SleepEnd::Interrupted => -EINTR,
                        SleepEnd::Ended => break 'run Ok(Leave::Stopped),
                    },
                    3 => {
                        // The thread's end: one waiter on its cleared ID word is woken (a join).
                        if reg(2) != 0 {
                            shared.crew.wake(futex_key(reg(2), ttbr0), 1, u32::MAX);
                        }
                        break 'run Ok(Leave::Thread);
                    }
                    4 => {
                        // The other threads of a process that ended, a bit each by slot, are
                        // stopped; the answer comes once none runs.
                        shared
                            .crew
                            .stop_slots(reg(1) & !(1u64 << slot), STOP_EVERY, stop);
                        0
                    }
                    5 => {
                        // A signal was sent to the thread in this slot: its wait ends.
                        shared.crew.interrupt(reg(1) as u32);
                        shared.crew.request_irq(Some(reg(1) as u32), stop);
                        0
                    }
                    _ => {
                        break 'run Err(Error::GuestFault {
                            syndrome: info.syndrome,
                            far: 0,
                        });
                    }
                };
                set_x0(answer as u64)?;
                continue;
            }
            0 => {}
            _ => {
                // 1: the program faulted, and ESR_EL1 holds its syndrome; 2: the sentry met
                // something it did not expect.
                // SAFETY: the caller's vCPU, stopped on this thread.
                let (far, esr) = unsafe { (get_sys(vcpu, FAR_EL1), get_sys(vcpu, ESR_EL1)) };
                let syndrome = if imm == 1 { esr } else { info.syndrome };
                if let Some(limit) = out_of_memory(region) {
                    break Err(Error::OutOfMemory { limit });
                }
                break Err(Error::GuestFault { syndrome, far });
            }
        }
        let call = reg(8);
        let args = [reg(0), reg(1), reg(2), reg(3), reg(4), reg(5)];
        // The program's memory is read through the tables of the caller's space.
        // SAFETY: the caller's vCPU, stopped on this thread.
        let ttbr0 = unsafe { get_sys(vcpu, TTBR0_EL1) };
        match call {
            nr::WRITE => {
                // The sentry's ordinary write: the fallback, or a write the ring does not carry. A
                // burst that starts here wakes the ring's thread.
                if let Some(r) = shared
                    .responder
                    .lock()
                    .expect("the responder lock")
                    .as_mut()
                {
                    r.fallback();
                }
                // The sentry forwards only descriptors 1 and 2. The buffer is checked here too: it
                // must be the program's backed memory.
                let (buf, len) = (args[1], args[2]);
                let pieces = program_pieces(region, image, ttbr0, buf, len, false)?;
                if let Some(probe) = probe {
                    probe("before-read", crate::footprint::process_footprint());
                }
                let guest = guest(region, image);
                let mut sink = shared.out.lock().expect("the output lock");
                let first = sink.is_empty() && len != 0;
                for &piece in &pieces {
                    sink.extend_from_slice(guest.bytes(piece));
                }
                drop(sink);
                if let Some(mark) = shared.clone_probe.filter(|_| first) {
                    mark("output");
                }
                if let Some(probe) = probe {
                    probe("read", crate::footprint::process_footprint());
                }
                if remap {
                    // The image is the host's file, not memory the world charged.
                    for p in pieces.iter().filter(|p| p.source == layout::Source::Pool) {
                        if let Some(span) = batch.touch(p.at, p.len, region.pool.len) {
                            remap_span(region.pool.ptr, region.pool.len, span)?;
                        }
                    }
                }
                if let Some(probe) = probe {
                    probe("remapped", crate::footprint::process_footprint());
                }
                set_x0(len)?;
            }
            nr::GETRANDOM => {
                // The host's random bytes, into the program's memory.
                let (buf, len) = (args[0], args[1].min(256 << 10));
                let mut bytes = vec![0u8; len as usize];
                match &shared.random {
                    Some(seeded) => seeded.lock().expect("the seeded lock").fill(&mut bytes),
                    None => getrandom(&mut bytes)?,
                }
                let mut done = 0usize;
                for layout::Piece { at, len: n, .. } in
                    program_pieces(region, image, ttbr0, buf, len, true)?
                {
                    // SAFETY: `[at, at + n)` lies in the pool, the buffer the stopped vCPU named,
                    // and no reference to it is live.
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            bytes.as_ptr().add(done),
                            region.pool.ptr.add(at),
                            n,
                        );
                    }
                    done += n;
                }
                set_x0(len)?;
            }
            nr::WRITEV => {
                // A gathered write to descriptor 1 or 2: each piece in turn, as one write.
                // The sentry forwards only those two descriptors.
                let (iov, count) = (args[1], args[2]);
                if count > 1024 {
                    set_x0((-EINVAL) as u64)?;
                    continue;
                }
                let table = program_read(region, image, ttbr0, iov, count * 16)?;
                let mut total = 0u64;
                let mut pieces = Vec::with_capacity(count as usize);
                for i in 0..count as usize {
                    let word = |n: usize| {
                        let at = i * 16 + n;
                        u64::from_le_bytes(
                            table[at..at + 8]
                                .try_into()
                                .expect("an 8-byte slice is a [u8; 8]"),
                        )
                    };
                    let (base, len) = (word(0), word(8));
                    pieces.extend(program_pieces(region, image, ttbr0, base, len, false)?);
                    total += len;
                }
                let guest = guest(region, image);
                let mut sink = shared.out.lock().expect("the output lock");
                let first = sink.is_empty() && total != 0;
                for piece in pieces {
                    sink.extend_from_slice(guest.bytes(piece));
                }
                drop(sink);
                if let Some(mark) = shared.clone_probe.filter(|_| first) {
                    mark("output");
                }
                set_x0(total)?;
            }
            nr::READ => {
                // The sentry forwards only reads of standard input, at most `INPUT_READ` bytes,
                // into a buffer it backed.
                let mut input = shared.input.lock().expect("the input lock");
                if input.pause && input.at >= input.bytes.len() {
                    let _interval = shared.waits.map(|t| t.enter(Cause::Input));
                    drop(input);
                    // SAFETY: the caller's vCPU, stopped on this thread.
                    let mut state = unsafe { capture(vcpu, slot) }?;
                    if let Some(random) = &shared.random {
                        let position = random.lock().expect("the seeded lock").0;
                        state.deterministic = Some((
                            position,
                            shared.crew.turn_time().expect("deterministic turns"),
                        ));
                    }
                    let mut paused = shared.paused.lock().expect("the pause lock");
                    let waits = if shared.crew.running().len() == 1 {
                        Vec::new()
                    } else {
                        shared.crew.freeze(slot).ok_or(Error::SnapshotRefused {
                            reason: "another thread runs where the program waits",
                        })?
                    };
                    *paused = Some(Paused {
                        reader: state,
                        waits,
                        registers: Vec::new(),
                    });
                    break Ok(Leave::Group(0));
                }
                let n = answer_input(region, image, ttbr0, args[1], args[2], &mut input)?;
                set_x0(n)?;
            }
            nr::EXIT_GROUP => break Ok(Leave::Group(args[0] as i32)),
            other => break Err(Error::UnknownCall { nr: other }),
        }
    };
    if matches!(left, Ok(Leave::Stopped)) {
        let mut paused = shared.paused.lock().expect("the pause lock");
        if let Some(p) = paused
            .as_mut()
            .filter(|p| p.waits.iter().any(|w| w.slot == slot))
        {
            // SAFETY: only this thread owns its stopped vCPU.
            p.registers.push(unsafe { capture(vcpu, slot) }?);
        }
    }
    if remap && let Some(span) = batch.take() {
        remap_span(region.pool.ptr, region.pool.len, span)?;
    }
    left
}

/// The pool's pieces of `[addr, addr + len)`, which must be the program's backed memory: a buffer
/// the program names is checked by the host too, through the tables.
pub(super) fn program_pieces(
    region: &Region,
    image: &[u8],
    ttbr0: u64,
    addr: u64,
    len: u64,
    write: bool,
) -> Result<Vec<layout::Piece>, Error> {
    layout::pieces(&guest(region, image), ttbr0, addr, len, write).ok_or(Error::GuestFault {
        syndrome: 0,
        far: addr,
    })
}

/// The program's memory as a link call reads and writes it.
struct Program<'r> {
    region: &'r Region,
    image: &'r [u8],
    ttbr0: u64,
}

impl crate::links::ProgramMemory for Program<'_> {
    fn read(&self, addr: u64, len: u64) -> Option<Vec<u8>> {
        program_read(self.region, self.image, self.ttbr0, addr, len).ok()
    }

    fn places(&self, addr: u64, len: u64) -> Option<Vec<(*mut u8, usize)>> {
        let pieces = layout::pieces(&guest(self.region, self.image), self.ttbr0, addr, len, true)?;
        Some(
            pieces
                .into_iter()
                // SAFETY: a writable piece lies in the pool, `len` bytes from `at`.
                .map(|p| (unsafe { self.region.pool.ptr.add(p.at) }, p.len))
                .collect(),
        )
    }
}

/// A copy of the program's `len` bytes at `addr`.
fn program_read(
    region: &Region,
    image: &[u8],
    ttbr0: u64,
    addr: u64,
    len: u64,
) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(len as usize);
    let guest = guest(region, image);
    for piece in program_pieces(region, image, ttbr0, addr, len, false)? {
        out.extend_from_slice(guest.bytes(piece));
    }
    Ok(out)
}

/// Copies the next bytes of the world's input, at most `len`, into the program's buffer at `buf`,
/// which the sentry backed; gives how many, 0 at the input's end.
pub(super) fn answer_input(
    region: &Region,
    image: &[u8],
    ttbr0: u64,
    buf: u64,
    len: u64,
    input: &mut Input,
) -> Result<u64, Error> {
    let n = (input.bytes.len() - input.at).min(len as usize);
    let mut done = 0usize;
    for layout::Piece { at, len: k, .. } in
        program_pieces(region, image, ttbr0, buf, n as u64, true)?
    {
        // SAFETY: `[at, at + k)` lies in the pool, the buffer the stopped vCPU named, and no
        // reference to it is live; the source holds `n` bytes from `input.at`.
        unsafe {
            std::ptr::copy_nonoverlapping(
                input.bytes.as_ptr().add(input.at + done),
                region.pool.ptr.add(at),
                k,
            );
        }
        done += k;
    }
    input.at += n;
    Ok(n as u64)
}
