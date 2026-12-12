//! The queue that hands finished reads back to the main thread.
//!
//! Reads are asynchronous in shape: a backend may finish one on any thread, so
//! completions go into a [`CompletionQueue`] that the main thread drains, and
//! the queue calls the waker so the event loop notices.

use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::{CompletedRead, Waker};

/// Finished reads waiting to be taken, shared with the threads that finish
/// them.
///
/// The queue owns the waker, because completions are pushed from whichever
/// thread finished the read.
pub struct CompletionQueue {
    completed: Mutex<Vec<CompletedRead>>,
    waker: Waker,
}

impl CompletionQueue {
    /// An empty queue that calls `waker` after every push.
    pub fn new(waker: Waker) -> Self {
        Self {
            completed: Mutex::new(Vec::new()),
            waker,
        }
    }

    /// Adds a finished read and calls the waker. The waker runs with the
    /// queue unlocked, so it may take the queue itself.
    pub fn push(&self, read: CompletedRead) {
        self.lock().push(read);
        (self.waker)();
    }

    /// Takes everything pushed so far, oldest first.
    pub fn take(&self) -> Vec<CompletedRead> {
        std::mem::take(&mut *self.lock())
    }

    /// A panic on another thread while it held the lock leaves the queue
    /// itself intact (a push is one `Vec::push`), so a poisoned lock is
    /// recovered rather than propagated.
    fn lock(&self) -> MutexGuard<'_, Vec<CompletedRead>> {
        self.completed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    use super::*;
    use crate::{ReadOutcome, ReadToken, SelectionKind};

    fn counting_queue() -> (Arc<CompletionQueue>, Arc<AtomicUsize>) {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        let queue = Arc::new(CompletionQueue::new(Box::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        })));
        (queue, wakes)
    }

    fn finished(token: u64, outcome: ReadOutcome) -> CompletedRead {
        CompletedRead {
            token: ReadToken(token),
            kind: SelectionKind::Clipboard,
            outcome,
        }
    }

    #[test]
    fn a_completion_from_another_thread_is_taken_and_wakes_once() {
        let (queue, wakes) = counting_queue();
        let pusher = Arc::clone(&queue);
        thread::spawn(move || pusher.push(finished(3, ReadOutcome::Text("hi".to_owned()))))
            .join()
            .expect("pusher");
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert_eq!(
            queue.take(),
            vec![finished(3, ReadOutcome::Text("hi".to_owned()))]
        );
        assert!(queue.take().is_empty(), "the queue is drained");
    }

    #[test]
    fn completions_are_taken_in_the_order_they_were_pushed() {
        let (queue, wakes) = counting_queue();
        queue.push(finished(1, ReadOutcome::Empty));
        queue.push(finished(2, ReadOutcome::Unsupported));
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
        let tokens: Vec<_> = queue.take().iter().map(|read| read.token).collect();
        assert_eq!(tokens, [ReadToken(1), ReadToken(2)]);
    }

    #[test]
    fn the_waker_runs_with_the_queue_unlocked() {
        // A waker that drains the queue, as an event loop's wake handler may.
        let slot: Arc<Mutex<Option<Arc<CompletionQueue>>>> = Arc::new(Mutex::new(None));
        let seen = Arc::new(AtomicUsize::new(0));
        let (waker_slot, waker_seen) = (Arc::clone(&slot), Arc::clone(&seen));
        let queue = Arc::new(CompletionQueue::new(Box::new(move || {
            let held = waker_slot.lock().expect("slot").clone();
            if let Some(queue) = held {
                waker_seen.fetch_add(queue.take().len(), Ordering::SeqCst);
            }
        })));
        *slot.lock().expect("slot") = Some(Arc::clone(&queue));
        queue.push(finished(1, ReadOutcome::Empty));
        assert_eq!(seen.load(Ordering::SeqCst), 1);
        // The slot holds the queue, which holds the waker, which holds the
        // slot: break the cycle.
        *slot.lock().expect("slot") = None;
    }

    #[test]
    fn a_poisoned_queue_is_still_usable() {
        let (queue, _) = counting_queue();
        let poisoner = Arc::clone(&queue);
        let _ = thread::spawn(move || {
            let _guard = poisoner.completed.lock().expect("lock");
            panic!("poison the queue");
        })
        .join();
        queue.push(finished(9, ReadOutcome::Empty));
        assert_eq!(queue.take().len(), 1);
    }
}
