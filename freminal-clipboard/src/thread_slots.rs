//! A cap on how many helper threads of one kind are alive at once.
//!
//! Both the threads that serve a paste to another client and the threads that
//! run a blocking arboard read can be stranded by a peer that never answers,
//! so each kind is counted against a cap and a request over it is refused
//! rather than given a thread.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
#[cfg(test)]
use std::time::Duration;

/// The count, and the signal raised when a slot is given back.
struct Shared {
    active: AtomicUsize,
    /// Held while a waiter checks the count and by a release before it
    /// notifies, so a release cannot slip between a check and the wait.
    released: Mutex<()>,
    freed: Condvar,
}

/// How many threads of one kind are alive, against a cap.
///
/// Cloning shares the count. A thread holds a [`ThreadSlot`] for its whole
/// life, and the slot gives its place back when it is dropped, which a thread
/// that panics does too.
#[derive(Clone)]
pub struct ThreadSlots {
    shared: Arc<Shared>,
    max: usize,
}

impl ThreadSlots {
    /// A counter that allows at most `max` slots at once.
    pub fn new(max: usize) -> Self {
        Self {
            shared: Arc::new(Shared {
                active: AtomicUsize::new(0),
                released: Mutex::new(()),
                freed: Condvar::new(),
            }),
            max,
        }
    }

    /// Takes a slot, or `None` when `max` are already held.
    pub fn acquire(&self) -> Option<ThreadSlot> {
        self.shared
            .active
            .try_update(Ordering::AcqRel, Ordering::Acquire, |active| {
                (active < self.max).then_some(active.saturating_add(1))
            })
            .ok()
            .map(|_| ThreadSlot {
                shared: Arc::clone(&self.shared),
            })
    }

    /// How many slots are held now.
    pub fn active(&self) -> usize {
        self.shared.active.load(Ordering::Acquire)
    }

    /// Blocks until `expected` slots are held, or `timeout` passes, and returns
    /// the count then. Woken by each release, so it never polls.
    #[cfg(test)]
    pub fn wait_for_active(&self, expected: usize, timeout: Duration) -> usize {
        drop(
            self.shared.freed.wait_timeout_while(
                self.shared
                    .released
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
                timeout,
                |()| self.active() != expected,
            ),
        );
        self.active()
    }
}

/// One place under the cap, released on drop.
pub struct ThreadSlot {
    shared: Arc<Shared>,
}

impl Drop for ThreadSlot {
    fn drop(&mut self) {
        self.shared.active.fetch_sub(1, Ordering::AcqRel);
        // Taking the lock orders this notify after any waiter that checked the
        // old count, so that waiter is already waiting and is woken. A thread
        // that panicked reaches here too; a poisoned lock is still usable.
        drop(
            self.shared
                .released
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        self.shared.freed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    #[test]
    fn slots_are_handed_out_up_to_the_cap_and_returned_on_drop() {
        let slots = ThreadSlots::new(2);
        let first = slots.acquire().expect("first");
        let second = slots.acquire().expect("second");
        assert!(slots.acquire().is_none(), "the cap holds");
        assert_eq!(slots.active(), 2);
        drop(first);
        assert_eq!(slots.active(), 1);
        let third = slots.acquire().expect("a freed place is reusable");
        drop((second, third));
        assert_eq!(slots.active(), 0);
    }

    #[test]
    fn a_slot_is_returned_when_its_thread_panics() {
        let slots = ThreadSlots::new(1);
        let slot = slots.acquire().expect("slot");
        let result = thread::spawn(move || {
            let _slot = slot;
            panic!("the thread fails");
        })
        .join();
        assert!(result.is_err());
        assert_eq!(slots.active(), 0);
        assert!(slots.acquire().is_some());
    }

    #[test]
    fn waiting_for_a_count_returns_when_a_slot_is_given_back() {
        let slots = ThreadSlots::new(1);
        let slot = slots.acquire().expect("slot");
        let releaser = thread::spawn(move || drop(slot));
        assert_eq!(slots.wait_for_active(0, Duration::from_secs(10)), 0);
        releaser.join().expect("releaser");
    }

    #[test]
    fn waiting_for_a_count_that_never_comes_gives_up_and_reports_the_count() {
        let slots = ThreadSlots::new(1);
        let _held = slots.acquire().expect("slot");
        assert_eq!(slots.wait_for_active(0, Duration::from_millis(50)), 1);
    }

    #[test]
    fn clones_share_one_count() {
        let slots = ThreadSlots::new(1);
        let other = slots.clone();
        let _held = slots.acquire().expect("slot");
        assert!(other.acquire().is_none());
        assert_eq!(other.active(), 1);
    }
}
