//! The bounds the target holds the work of each call to.

use std::fmt;

use crate::consumer_work::limits::Limit;

/// The call being bounded.
///
/// Work is in executed counter increments. The figures were measured in a
/// counted build over the shapes of the scaling test, the seeds of the target
/// and a corpus of about 1,500 inputs that it built. Each bound is 2 to 2.5
/// times the call of those that came closest to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    /// `find_hints`. Items are [`crate::hint_targets::screen::Screen::items`].
    ///
    /// Largest measured: 4.8 million (a link of 8,192 bytes on every cell), and
    /// 83 per item on 200 items or more. A window with more text than is
    /// searched counts far less than one per item. Under 200 items, at most
    /// 12,727.
    Find,
    /// `presences`. Items are
    /// [`crate::hint_targets::oracles::presence_items`].
    ///
    /// Largest measured: 6.2 million for 882,704 items (thousands of targets on
    /// long rows), and 13 per item on 200 items or more. Under 200 items, at
    /// most 2,305.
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
