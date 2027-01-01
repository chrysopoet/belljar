//! Execution wiring for `poet-vm run` and `poet-vm snapshot`, plus Ctrl-C cancellation.

use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::process::ExitCode;

use poet_vm::{Cancel, Error, Platform, World};
use poet_vm_hvf::HvfPlatform;

use crate::args::{
    Format, InputSource, LayerMode, RunOptions, SnapshotOptions, Usage, WorldOptions,
};
use crate::output::{emit_usage, emit_vm_error, report, report_snapshot};

fn read_input(source: Option<&InputSource>) -> Result<Vec<u8>, Usage> {
    match source {
        None => Ok(Vec::new()),
        Some(InputSource::Inline(text)) => Ok(text.as_bytes().to_vec()),
        Some(InputSource::File(path)) if path == "-" => {
            let mut bytes = Vec::new();
            io::stdin()
                .read_to_end(&mut bytes)
                .map_err(|e| Usage(format!("cannot read stdin for --input-file -: {e}")))?;
            Ok(bytes)
        }
        Some(InputSource::File(path)) => {
            fs::read(path).map_err(|e| Usage(format!("cannot read --input-file `{path}`: {e}")))
        }
    }
}

fn load_program_world(program_path: &str, args: Vec<String>) -> Result<World, Error> {
    let program = fs::read(program_path).map_err(|_| Error::ProgramUnreadable {
        path: program_path.into(),
    })?;
    let mut argv = vec![program_path.as_bytes().to_vec()];
    argv.extend(args.into_iter().map(String::into_bytes));
    Ok(World::new(program).args(argv))
}

fn apply_world_options(
    mut world: World,
    opts: &WorldOptions,
    input_bytes: Vec<u8>,
    cancel: &Cancel,
) -> World {
    world = world.image(&opts.image).cancelled_by(cancel);
    if !input_bytes.is_empty() {
        world = world.input(input_bytes);
    }
    if let Some(seed) = opts.deterministic {
        world = world.deterministic(seed);
    }
    if let Some(base) = opts.base.as_deref() {
        world = world.base(base);
    }
    for path in &opts.shared {
        world = world.shared(path);
    }
    match opts.layer.as_deref() {
        Some(path) if opts.mode == LayerMode::Resume => world.resume_layer(path),
        Some(path) => world.layer(path),
        None => world,
    }
}

fn open_platform(opts: &WorldOptions) -> Result<HvfPlatform, Error> {
    let platform = HvfPlatform::new()?;
    if opts.layer.is_some() && opts.mode == LayerMode::Compact {
        Ok(platform.with_compact_build())
    } else {
        Ok(platform)
    }
}

/// Run a fresh program or a clone from a snapshot over the selected image, base and optional layer.
pub(crate) fn run(opts: RunOptions) -> ExitCode {
    let json = opts.format != Format::Raw;
    let input_bytes = match read_input(opts.world.input.as_ref()) {
        Ok(bytes) => bytes,
        Err(Usage(message)) => return emit_usage(&message, json),
    };
    // Ctrl-C cancels the run, which then leaves no layer file.
    let cancel = Cancel::new();
    if ctrl_c::cancel_on(&cancel).is_err() {
        return emit_vm_error(
            Error::Host {
                call: "the Ctrl-C handler",
            },
            None,
            json,
        );
    }
    let world = if let Some(snapshot_path) = opts.clone.as_deref() {
        let mut w = World::clone_of(snapshot_path);
        if let Some(checked) = opts.checked {
            w = w.checked(checked);
        }
        w
    } else {
        let program_path = opts.program.as_deref().expect("validated by parse_run");
        match load_program_world(program_path, opts.args) {
            Ok(w) => w,
            Err(e) => return emit_vm_error(e, None, json),
        }
    };
    let world = apply_world_options(world, &opts.world, input_bytes, &cancel);
    let mut platform = match open_platform(&opts.world) {
        Ok(p) => p,
        Err(e) => return emit_vm_error(e, None, json),
    };
    let outcome = match platform.run(&world) {
        Ok(o) => o,
        Err(e) => return emit_vm_error(e, None, json),
    };
    report(
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
        &outcome,
        opts.format,
    )
}

/// Run a program until it pauses on stdin and save a reusable snapshot file.
pub(crate) fn snapshot(opts: SnapshotOptions) -> ExitCode {
    let input_bytes = match read_input(opts.world.input.as_ref()) {
        Ok(bytes) => bytes,
        Err(Usage(message)) => return emit_usage(&message, opts.json),
    };
    let world = match load_program_world(&opts.program, opts.args) {
        Ok(w) => w,
        Err(e) => return emit_vm_error(e, None, opts.json),
    };
    let cancel = Cancel::new();
    if ctrl_c::cancel_on(&cancel).is_err() {
        return emit_vm_error(
            Error::Host {
                call: "the Ctrl-C handler",
            },
            None,
            opts.json,
        );
    }
    let world = apply_world_options(world, &opts.world, input_bytes, &cancel);
    let mut platform = match open_platform(&opts.world) {
        Ok(p) => p,
        Err(e) => return emit_vm_error(e, None, opts.json),
    };
    let snap = match platform.snapshot(&world, Path::new(&opts.out)) {
        Ok(s) => s,
        Err(e) => return emit_vm_error(e, None, opts.json),
    };
    report_snapshot(
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
        &snap,
        opts.json,
    )
}

/// Ctrl-C, as a cancel of the run. The signal handler writes a byte to a
/// pipe, which is all a handler may safely do; a thread reads it and cancels. The handler is reset
/// after the first signal, so a second Ctrl-C ends the command at once, as by default.
#[cfg(unix)]
mod ctrl_c {
    use std::fs::File;
    use std::io::{self, Read};
    use std::os::fd::FromRawFd;
    use std::sync::atomic::{AtomicI32, Ordering};

    use poet_vm::Cancel;

    /// The pipe's end the handler writes to; -1 until it is made.
    static WAKE: AtomicI32 = AtomicI32::new(-1);

    extern "C" fn on_signal(_: libc::c_int) {
        let fd = WAKE.load(Ordering::Relaxed);
        if fd >= 0 {
            // SAFETY: `write` is async-signal-safe; the byte is a static.
            unsafe { libc::write(fd, b"i".as_ptr().cast(), 1) };
        }
    }

    /// Cancels `cancel` on the first `SIGINT`.
    pub fn cancel_on(cancel: &Cancel) -> io::Result<()> {
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: `fds` has room for the two descriptors `pipe` writes.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `pipe` gave this descriptor, and nothing else owns it.
        let mut wake = unsafe { File::from_raw_fd(fds[0]) };
        WAKE.store(fds[1], Ordering::Relaxed);
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            let mut byte = [0u8; 1];
            if wake.read_exact(&mut byte).is_ok() {
                cancel.cancel();
            }
        });
        // SAFETY: a zeroed `sigaction` is valid; the fields set are the handler, its flags and an
        // empty mask, and the handler only writes to a pipe.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
            action.sa_flags = libc::SA_RESETHAND | libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

/// No run is made on a system without a Unix signal, so Ctrl-C ends the command by default there.
#[cfg(not(unix))]
mod ctrl_c {
    /// Does nothing: see the module.
    pub fn cancel_on(_: &poet_vm::Cancel) -> std::io::Result<()> {
        Ok(())
    }
}
