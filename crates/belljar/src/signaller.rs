//! Signals a caller sends into a world from outside it, as a terminal sends them (ADR hku3).

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// A signal a caller may send into a world: the ones a terminal sends to its foreground process
/// group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalSignal {
    /// `SIGINT`: the interrupt key.
    Interrupt,
    /// `SIGQUIT`: the quit key.
    Quit,
    /// `SIGWINCH`: the window's size changed.
    WindowChanged,
}

impl TerminalSignal {
    /// The signal's Linux number.
    pub fn number(self) -> u8 {
        match self {
            TerminalSignal::Interrupt => 2,
            TerminalSignal::Quit => 3,
            TerminalSignal::WindowChanged => 28,
        }
    }
}

/// The watchers of a [`Signaller`], each with the number its [`SignalWatch`] removes it by.
type Watchers = Vec<(u64, Box<dyn Fn(TerminalSignal) + Send>)>;

#[derive(Default)]
struct State {
    next: AtomicU64,
    watchers: Mutex<Watchers>,
}

/// A handle that sends [`TerminalSignal`]s into the world it is given to
/// ([`crate::World::signalled_by`]): each goes to every process of the world's foreground process
/// group, at its next system call or as its wait ends. Clones share one state. A signal sent while
/// no world runs is dropped. `send` takes a lock, so it is not for a signal handler.
#[derive(Clone, Default)]
pub struct Signaller {
    inner: Arc<State>,
}

impl Signaller {
    /// A handle with no world yet.
    pub fn new() -> Signaller {
        Signaller::default()
    }

    /// Sends `signal` to the world that runs now, if one does.
    pub fn send(&self, signal: TerminalSignal) {
        for (_, watcher) in self.watchers().iter() {
            watcher(signal);
        }
    }

    /// Calls `on_signal` with each signal sent, until the returned [`SignalWatch`] is dropped. For a
    /// platform, while a world runs.
    pub fn watch(&self, on_signal: impl Fn(TerminalSignal) + Send + 'static) -> SignalWatch<'_> {
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        self.watchers().push((id, Box::new(on_signal)));
        SignalWatch {
            signaller: self,
            id,
        }
    }

    fn watchers(&self) -> std::sync::MutexGuard<'_, Watchers> {
        self.inner
            .watchers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }
}

impl fmt::Debug for Signaller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signaller").finish_non_exhaustive()
    }
}

/// Two handles are equal when they are clones of one.
impl PartialEq for Signaller {
    fn eq(&self, other: &Signaller) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl Eq for Signaller {}

/// A watcher of a [`Signaller`]: it is no longer called once this is dropped.
pub struct SignalWatch<'s> {
    signaller: &'s Signaller,
    id: u64,
}

impl Drop for SignalWatch<'_> {
    fn drop(&mut self) {
        self.signaller.watchers().retain(|(id, _)| *id != self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    #[test]
    fn a_watcher_gets_each_signal_until_it_is_dropped() {
        let signaller = Signaller::new();
        signaller.send(TerminalSignal::Interrupt);
        let seen = Arc::new(AtomicU64::new(0));
        let into = Arc::clone(&seen);
        let watch = signaller.watch(move |s| {
            into.fetch_or(1 << s.number(), Ordering::Relaxed);
        });
        signaller.send(TerminalSignal::Quit);
        signaller.send(TerminalSignal::WindowChanged);
        drop(watch);
        signaller.send(TerminalSignal::Interrupt);
        assert_eq!(seen.load(Ordering::Relaxed), (1 << 3) | (1 << 28));
    }
}
