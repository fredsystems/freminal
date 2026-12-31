//! The bounds the target holds work and memory to.

/// A bound of the form `fixed + per_item * items`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    pub fixed: u64,
    pub per_item: u64,
}

impl Limit {
    /// The most allowed for `items`.
    #[must_use]
    pub const fn at(self, items: u64) -> u64 {
        self.fixed
            .saturating_add(self.per_item.saturating_mul(items))
    }
}

/// What is being bounded.
///
/// The figures were measured in a counted build over about 1,600 inputs that
/// fill the expansion cap: each kind of content the input format can write, in
/// narrow and wide grids, with and without ligatures, and random operations.
/// Work is in executed counter increments; items are the cells read and the
/// bytes of text past one in each, with each link's text once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bounded {
    /// Shaping through the cache kept from the step before.
    ///
    /// Largest measured: 15.9 million for 19,892 items, 11.0 million for 2,599,
    /// and about 1,350 per item among windows of more than 5,000.
    KeptShaping,
    /// Shaping through an empty cache. Measured within 1% of the kept one.
    NewShaping,
    /// Extracting the search text and scanning it.
    ///
    /// Largest measured: 4.5 million, and 122 per item.
    Search,
    /// The bytes compressed scrollback and the hyperlinks take, against the
    /// bytes that built them.
    ///
    /// Largest measured: 38,912 bytes, and 1.0 per byte sent. The bound is low
    /// enough that a 16 KiB link copied into every compressed block it crosses
    /// is over it: that takes about 500,000 bytes for 25,000 sent.
    Scrollback,
}

impl Bounded {
    #[must_use]
    pub const fn limit(self) -> Limit {
        let (fixed, per_item) = match self {
            Self::KeptShaping | Self::NewShaping => (50_000_000, 4_000),
            Self::Search => (1_000_000, 400),
            Self::Scrollback => (131_072, 4),
        };
        Limit { fixed, per_item }
    }
}

/// An amount over its bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Over {
    pub what: Bounded,
    pub amount: u64,
    pub items: u64,
    pub allowed: u64,
}

impl std::fmt::Display for Over {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:?}: {} is over the {} allowed for {} items",
            self.what, self.amount, self.allowed, self.items
        )
    }
}

/// Check `amount` for `items` against the bound of `what`.
///
/// # Errors
///
/// [`Over`] when it is more than the bound allows.
pub const fn check(what: Bounded, amount: u64, items: u64) -> Result<(), Over> {
    let allowed = what.limit().at(items);
    if amount <= allowed {
        Ok(())
    } else {
        Err(Over {
            what,
            amount,
            items,
            allowed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Bounded; 4] = [
        Bounded::KeptShaping,
        Bounded::NewShaping,
        Bounded::Search,
        Bounded::Scrollback,
    ];

    #[test]
    fn the_bound_is_allowed_and_one_more_is_not() {
        for what in ALL {
            let allowed = what.limit().at(1_000);
            assert_eq!(check(what, allowed, 1_000), Ok(()));
            assert_eq!(
                check(what, allowed + 1, 1_000),
                Err(Over {
                    what,
                    amount: allowed + 1,
                    items: 1_000,
                    allowed,
                })
            );
        }
    }

    #[test]
    fn work_quadratic_in_the_largest_input_is_over_every_bound() {
        let items = 40_000;
        for what in ALL {
            assert!(check(what, items * items, items).is_err(), "{what:?}");
        }
    }

    #[test]
    fn a_bound_does_not_overflow_and_the_message_names_the_figures() {
        assert_eq!(Bounded::Search.limit().at(u64::MAX), u64::MAX);
        let over = check(Bounded::Search, 2_000_000, 1).unwrap_err();
        assert_eq!(
            over.to_string(),
            "Search: 2000000 is over the 1000400 allowed for 1 items"
        );
    }
}
