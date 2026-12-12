//! A cap on how many helper threads of one kind are alive at once.
//!
//! Both the threads that serve a paste to another client and the threads that
//! run a blocking arboard read can be stranded by a peer that never answers,
//! so each kind is counted against a cap and a request over it is refused
//! rather than given a thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// How many threads of one kind are alive, against a cap.
///
/// Cloning shares the count. A thread holds a [`ThreadSlot`] for its whole
/// life, and the slot gives its place back when it is dropped, which a thread
/// that panics does too.
#[derive(Clone)]
pub struct ThreadSlots {
    active: Arc<AtomicUsize>,
    max: usize,
}

impl ThreadSlots {
    /// A counter that allows at most `max` slots at once.
    pub fn new(max: usize) -> Self {
        Self {
            active: Arc::new(AtomicUsize::new(0)),
            max,
        }
    }

    /// Takes a slot, or `None` when `max` are already held.
    pub fn acquire(&self) -> Option<ThreadSlot> {
        self.active
            .try_update(Ordering::AcqRel, Ordering::Acquire, |active| {
                (active < self.max).then_some(active.saturating_add(1))
            })
            .ok()
            .map(|_| ThreadSlot {
                active: Arc::clone(&self.active),
            })
    }

    /// How many slots are held now.
    pub fn active(&self) -> usize {
        self.active.load(Ordering::Acquire)
    }
}

/// One place under the cap, released on drop.
pub struct ThreadSlot {
    active: Arc<AtomicUsize>,
}

impl Drop for ThreadSlot {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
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
    fn clones_share_one_count() {
        let slots = ThreadSlots::new(1);
        let other = slots.clone();
        let _held = slots.acquire().expect("slot");
        assert!(other.acquire().is_none());
        assert_eq!(other.active(), 1);
    }
}
