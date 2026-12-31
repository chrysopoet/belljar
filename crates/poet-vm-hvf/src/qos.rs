//! A world's priority on macOS: the quality-of-service class of each host thread the world runs
//! on (ADR 77cj). The caller's thread takes the world's class for the run and has its own back
//! after; every thread the world starts besides takes the class of the thread that starts it.

use poet_vm::{Error, Priority};

// The classes of `<sys/qos.h>`, from the most urgent down.
#[cfg(test)]
const USER_INTERACTIVE: u32 = 0x21;
#[cfg(test)]
const USER_INITIATED: u32 = 0x19;
const DEFAULT: u32 = 0x15;
const UTILITY: u32 = 0x11;
const BACKGROUND: u32 = 0x09;
const UNSPECIFIED: u32 = 0x00;

unsafe extern "C" {
    fn qos_class_self() -> u32;
    fn pthread_set_qos_class_self_np(class: u32, relative_priority: i32) -> i32;
}

/// The class of the calling thread. A thread that was never given one counts as the default:
/// macOS refuses to set a thread back to none.
pub(crate) fn current() -> u32 {
    // SAFETY: reads the calling thread's class.
    match unsafe { qos_class_self() } {
        UNSPECIFIED => DEFAULT,
        class => class,
    }
}

/// Gives the calling thread `class`.
pub(crate) fn set(class: u32) -> Result<(), Error> {
    // SAFETY: changes only the calling thread's class.
    match unsafe { pthread_set_qos_class_self_np(class, 0) } {
        0 => Ok(()),
        _ => Err(Error::Host {
            call: "pthread_set_qos_class_self_np",
        }),
    }
}

/// The class a world at `priority` runs at, when the thread that runs it is at `base`: Normal
/// keeps it, Utility is below the caller's work and never above it, Background is the lowest.
pub(crate) fn class_for(priority: Priority, base: u32) -> u32 {
    match priority {
        Priority::Normal => base,
        Priority::Utility => base.min(UTILITY),
        Priority::Background => BACKGROUND,
    }
}

/// The caller's thread at a world's class, until dropped: then at its own again.
pub(crate) struct Held {
    before: Option<u32>,
}

/// Puts the calling thread at the class of `priority` for as long as the guard lives. A world
/// at Normal leaves the thread as it is.
pub(crate) fn hold(priority: Priority) -> Result<Held, Error> {
    if priority == Priority::Normal {
        return Ok(Held { before: None });
    }
    let before = current();
    set(class_for(priority, before))?;
    Ok(Held {
        before: Some(before),
    })
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(before) = self.before {
            // Raising a thread back to its own class is allowed; a failure leaves it lower,
            // which slows only the caller and harms no world.
            let _ = set(before);
        }
    }
}

/// Starts a thread at the calling thread's class, which a new thread would not take by itself.
pub(crate) fn spawn_alike<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> std::thread::JoinHandle<T> {
    let class = current();
    std::thread::spawn(move || {
        let _ = set(class);
        f()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_world_never_runs_above_the_thread_that_runs_it() {
        let classes = [USER_INTERACTIVE, USER_INITIATED, DEFAULT, UTILITY];
        for base in classes.into_iter().chain([BACKGROUND]) {
            assert_eq!(class_for(Priority::Normal, base), base);
            assert!(class_for(Priority::Utility, base) <= base.min(UTILITY));
            assert_eq!(class_for(Priority::Background, base), BACKGROUND);
        }
    }

    #[test]
    fn the_callers_thread_takes_the_worlds_class_for_the_run_and_its_own_after() {
        std::thread::spawn(|| {
            set(USER_INITIATED).unwrap();
            {
                let _held = hold(Priority::Background).unwrap();
                assert_eq!(current(), BACKGROUND);
                assert_eq!(spawn_alike(current).join().unwrap(), BACKGROUND);
            }
            assert_eq!(current(), USER_INITIATED);
            {
                let _held = hold(Priority::Utility).unwrap();
                assert_eq!(current(), UTILITY);
            }
            assert_eq!(current(), USER_INITIATED);
            let _held = hold(Priority::Normal).unwrap();
            assert_eq!(current(), USER_INITIATED);
        })
        .join()
        .unwrap();
    }
}
