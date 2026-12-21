//! A byte budget shared by the sessions of one pane.
//!
//! A receive session holds memory the client controls the size of: the rsync
//! signatures it has been sent and the path text of a listing. Capping each
//! session alone lets ten sessions hold ten times the cap, so the caps are
//! budgets for the whole pane. Each session takes bytes through a
//! [`BudgetHold`] and the hold gives back whatever it still has when it is
//! dropped, so every way a session, job or listing can end (finishing,
//! failing, a cancel, expiry, the policy turning off, the pane going away)
//! returns its bytes without anyone having to remember to.
//!
//! The counter is atomic only so the holds, which live inside paced reply
//! sources that must be `Send`, can share it; everything runs on the one
//! thread that owns the emulator, so there is no contention.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

/// The bytes a budget allows and the bytes taken from it so far.
#[derive(Debug)]
struct Pool {
    cap: u64,
    held: AtomicU64,
}

impl Pool {
    /// Replace the held count with what `next` makes of it, or change nothing
    /// when `next` says `None`.
    fn update(&self, next: impl Fn(u64) -> Option<u64>) -> Result<(), ()> {
        let mut current = self.held.load(Ordering::Relaxed);
        loop {
            let Some(wanted) = next(current) else {
                return Err(());
            };
            match self.held.compare_exchange_weak(
                current,
                wanted,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Ok(()),
                Err(seen) => current = seen,
            }
        }
    }
}

/// A cap on bytes, shared by every hold drawn from it (and every clone).
#[derive(Debug, Clone)]
pub struct ByteBudget {
    pool: Arc<Pool>,
}

impl ByteBudget {
    /// A budget of `cap` bytes with nothing taken.
    #[must_use]
    pub fn new(cap: u64) -> Self {
        Self {
            pool: Arc::new(Pool {
                cap,
                held: AtomicU64::new(0),
            }),
        }
    }

    /// The most bytes all holds together may have.
    #[must_use]
    pub fn cap(&self) -> u64 {
        self.pool.cap
    }

    /// How many more bytes may be taken.
    #[must_use]
    pub fn room(&self) -> u64 {
        self.pool
            .cap
            .saturating_sub(self.pool.held.load(Ordering::Relaxed))
    }

    /// A hold that has taken nothing yet.
    #[must_use]
    pub fn hold(&self) -> BudgetHold {
        BudgetHold {
            budget: self.clone(),
            held: 0,
        }
    }
}

/// The bytes one owner has taken from a [`ByteBudget`]; all of them go back
/// when the hold is dropped.
#[derive(Debug)]
pub struct BudgetHold {
    budget: ByteBudget,
    held: u64,
}

impl Default for BudgetHold {
    /// A hold on a budget of nothing, for a value that holds no text.
    fn default() -> Self {
        ByteBudget::new(0).hold()
    }
}

impl BudgetHold {
    /// How many bytes this hold has taken.
    #[must_use]
    pub const fn held(&self) -> u64 {
        self.held
    }

    /// How many more bytes the whole budget (not only this hold) has room for.
    #[must_use]
    pub fn room(&self) -> u64 {
        self.budget.room()
    }

    /// The most bytes the whole budget allows.
    #[must_use]
    pub fn cap(&self) -> u64 {
        self.budget.cap()
    }

    /// Take `bytes` if the budget has room for them; otherwise take nothing
    /// and say so.
    pub fn try_take(&mut self, bytes: u64) -> Result<(), BudgetExhausted> {
        let cap = self.budget.pool.cap;
        self.budget
            .pool
            .update(|held| held.checked_add(bytes).filter(|total| *total <= cap))
            .map_err(|()| BudgetExhausted)?;
        self.held = self.held.saturating_add(bytes);
        Ok(())
    }

    /// Take `bytes` that the caller has already checked fit (against
    /// [`Self::room`]); the total saturates instead of passing the type's range.
    pub fn charge(&mut self, bytes: u64) {
        let _ = self
            .budget
            .pool
            .update(|held| Some(held.saturating_add(bytes)));
        self.held = self.held.saturating_add(bytes);
    }

    /// Give back `bytes`, or everything this hold has if it has less.
    pub fn release(&mut self, bytes: u64) {
        let bytes = bytes.min(self.held);
        let _ = self
            .budget
            .pool
            .update(|held| Some(held.saturating_sub(bytes)));
        self.held -= bytes;
    }

    /// Give back everything this hold has.
    pub fn release_all(&mut self) {
        self.release(self.held);
    }
}

impl Drop for BudgetHold {
    fn drop(&mut self) {
        self.release_all();
    }
}

/// A [`BudgetHold`] asked for more bytes than the budget has room for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetExhausted;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_share_one_cap_and_give_back_on_drop() {
        let budget = ByteBudget::new(10);
        let mut first = budget.hold();
        let mut second = budget.hold();

        assert_eq!(first.try_take(7), Ok(()));
        assert_eq!(second.try_take(4), Err(BudgetExhausted), "3 left of 10");
        assert_eq!(second.held(), 0, "a refusal takes nothing");
        assert_eq!(second.try_take(3), Ok(()));
        assert_eq!(budget.room(), 0);

        drop(first);
        assert_eq!(budget.room(), 7, "a dropped hold gives everything back");
        assert_eq!(second.held(), 3);
    }

    #[test]
    fn release_gives_back_no_more_than_the_hold_has() {
        let budget = ByteBudget::new(10);
        let mut first = budget.hold();
        let mut second = budget.hold();
        assert_eq!(first.try_take(2), Ok(()));
        assert_eq!(second.try_take(5), Ok(()));

        first.release(100);

        assert_eq!(first.held(), 0);
        assert_eq!(budget.room(), 5, "the other hold's bytes are untouched");
    }

    #[test]
    fn a_take_that_would_overflow_is_refused() {
        let budget = ByteBudget::new(u64::MAX);
        let mut hold = budget.hold();
        assert_eq!(hold.try_take(u64::MAX), Ok(()));
        assert_eq!(hold.try_take(1), Err(BudgetExhausted));
    }

    #[test]
    fn charge_counts_against_the_budget_and_is_given_back() {
        let budget = ByteBudget::new(10);
        let mut hold = budget.hold();
        hold.charge(6);
        assert_eq!(budget.room(), 4);
        hold.release_all();
        assert_eq!(budget.room(), 10);
    }
}
