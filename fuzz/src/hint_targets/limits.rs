//! The bounds the target holds the work of each call to.

use std::fmt;

use crate::consumer_work::limits::Limit;

/// The call being bounded.
///
/// Work is in executed counter increments. The figures were measured in a
/// counted build over the seeds of the target and a corpus of about 2,400
/// inputs that it built. Each bound is about twice the call that came closest
/// to it, or more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    /// `find_hints`. Items are [`crate::hint_targets::screen::Screen::items`].
    ///
    /// Largest measured: 7.1 million, and 93 per item on 200 items or more. A
    /// window with more text than is searched counts far less than one per
    /// item. Under 200 items, at most 18,349. Closest to the bound: 0.44 of it.
    Find,
    /// `presences`. Items are
    /// [`crate::hint_targets::oracles::presence_items`].
    ///
    /// Largest measured: 6.2 million for 862,157 items (thousands of targets on
    /// long rows), and 13 per item on 200 items or more. Under 200 items, at
    /// most 1,657. Closest to the bound: 0.50 of it.
    Presences,
}

impl Call {
    #[must_use]
    pub const fn limit(self) -> Limit {
        let (fixed, per_item) = match self {
            Self::Find => (20_000, 200),
            Self::Presences => (10_000, 20),
        };
        Limit { fixed, per_item }
    }
}

/// A call that did more work than it reads accounts for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Over {
    pub call: Call,
    pub work: u64,
    pub items: u64,
    pub allowed: u64,
}

impl fmt::Display for Over {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?}: {} is over the {} allowed for {} items",
            self.call, self.work, self.allowed, self.items
        )
    }
}

/// Check the `work` of one `call` that read `items`.
///
/// # Errors
///
/// [`Over`] when it is more than the bound allows.
pub const fn check(call: Call, work: u64, items: u64) -> Result<(), Over> {
    let allowed = call.limit().at(items);
    if work <= allowed {
        Ok(())
    } else {
        Err(Over {
            call,
            work,
            items,
            allowed,
        })
    }
}
