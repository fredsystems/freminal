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
/// bytes of text past one in each, with each link's text once. The two line
/// feed bounds say their own measurements and items.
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
    /// The bytes of hyperlink text held outside the compressed blocks, against
    /// the bytes that built the state. A link's text is held once, so this is
    /// at most what was sent to open links: measured never over the expanded
    /// bytes, among about 9,000 inputs. The fixed part is two of the longest
    /// link, so a passing duplicate is not a finding.
    ///
    /// Caught: copies adding more than that, for a link of [`MAX_URL_BYTES`]
    /// three or more beside an input of its own size. Not caught: fewer, or
    /// copies of short links that stay within the bytes sent.
    ///
    /// [`MAX_URL_BYTES`]: freminal_common::buffer_states::url::MAX_URL_BYTES
    LinkText,
    /// The bytes the compressed scrollback blocks take, their packed link text
    /// included, against the bytes that built the state.
    ///
    /// Largest measured, with links of every legal length: 31,585 bytes for
    /// 39,996, and 29,120 for 25,678. The bound is three times those or more.
    ///
    /// Caught: what takes a block store over it, such as a link of 4 KiB or
    /// more that does not compress, or any link of [`MAX_URL_BYTES`] kept
    /// uncompressed, copied into each of eight or more blocks by an input of
    /// about 16,000 bytes. Not caught: fewer copies, copies that compress to
    /// almost nothing, and link text held by rows that are compacted but not
    /// yet in a block, which the buffer's own count leaves out.
    ///
    /// [`MAX_URL_BYTES`]: freminal_common::buffer_states::url::MAX_URL_BYTES
    Blocks,
    /// The work of the line feeds fed to the state an input leaves, when the
    /// input sent no sized text. Items are the cells of the grid once for each
    /// line feed: a scroll has each cell to move at most once or so.
    ///
    /// Largest measured, with debug assertions as the target is built: 330,869
    /// for 337,920 items on 132 columns by 40 rows, 211,142 for 25,600 on 10 by
    /// 40, and 198,085 for 122,880 on 80 by 24. The bound is over three times
    /// every count measured.
    ///
    /// Caught: rows between left and right margins copied cell by cell, when
    /// the area scrolled is large enough for the copying to pass the fixed
    /// part. That area is the columns between the margins times the rows of
    /// the scrolling region. Each cell more of that area adds about 17 to what
    /// each line feed counts, and over a full screen the copying is caught from
    /// between 672 and 696 cells on 80 columns by 24 rows, and between 800 and
    /// 840 on 132 by 40. Margins a column or two short of those grids count
    /// from 2,171,670 and 5,880,510.
    ///
    /// Not caught: the same over a smaller area, such as margins 2 to 5
    /// columns wide on any grid, half the width of 40 by 24 or of 80 by 12, any
    /// grid of 4 rows or of 10 columns, and a short scrolling region. Nor a
    /// scroll that does not cross the margins.
    LineFeeds,
    /// The same when the input sent sized text. A row that holds or has held
    /// it has every cell between the margins read by each scroll, so the
    /// legitimate counts are several times higher.
    ///
    /// Largest measured: 1,207,660 for 337,920 items on 132 by 40, 457,026 for
    /// 25,600 on 10 by 40, and 567,114 for 122,880 on 80 by 24. The bound is
    /// three times every count measured, or more.
    ///
    /// Caught: the copying above, over a larger area than the other bound
    /// needs. Each cell more of that area adds about 20 to what each line feed
    /// counts, and over a screen full of sized text the copying is caught from
    /// between 1,584 and 1,632 cells on 80 columns by 24 rows, and between 2,640
    /// and 2,800 on 132 by 40.
    ///
    /// Not caught: a smaller area, which half the width of either grid is, and
    /// narrow grids. A screen that has held less sized text counts less, and
    /// needs a larger area still.
    SizedTextLineFeeds,
}

impl Bounded {
    #[must_use]
    pub const fn limit(self) -> Limit {
        let (fixed, per_item) = match self {
            Self::KeptShaping | Self::NewShaping => (50_000_000, 4_000),
            Self::Search => (1_000_000, 400),
            Self::LinkText => (16_384, 1),
            Self::Blocks => (16_384, 3),
            Self::LineFeeds => (700_000, 1),
            Self::SizedTextLineFeeds => (1_200_000, 8),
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

    const ALL: [Bounded; 7] = [
        Bounded::KeptShaping,
        Bounded::NewShaping,
        Bounded::Search,
        Bounded::LinkText,
        Bounded::Blocks,
        Bounded::LineFeeds,
        Bounded::SizedTextLineFeeds,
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

    /// Counts measured for 64 line feeds: what the scroll counts, and what it
    /// counts with each row between the margins copied cell by cell.
    #[test]
    fn copying_the_rows_between_the_margins_is_over_the_line_feed_bounds() {
        let large = 64 * 132 * 40;
        let small = 64 * 80 * 24;
        for (what, items, now, copying) in [
            (Bounded::LineFeeds, large, 330_869, 2_964_194),
            (Bounded::LineFeeds, small, 198_085, 2_197_843),
            (Bounded::SizedTextLineFeeds, large, 1_207_660, 7_299_252),
            (Bounded::SizedTextLineFeeds, small, 567_114, 2_662_372),
        ] {
            assert_eq!(check(what, now, items), Ok(()), "{what:?} {items}");
            assert!(check(what, copying, items).is_err(), "{what:?} {items}");
        }
    }

    /// Counts of the copying over a full screen, on areas just under and just
    /// over what each bound catches: 28 and 29 columns of 24 rows, 20 and 21 of
    /// 40, and with sized text 66 and 68 of 24, and 66 and 70 of 40.
    #[test]
    fn copying_over_a_small_area_is_under_the_line_feed_bounds() {
        let large = 64 * 132 * 40;
        let small = 64 * 80 * 24;
        for (what, items, missed, caught) in [
            (Bounded::LineFeeds, small, 804_962, 830_114),
            (Bounded::LineFeeds, large, 1_011_298, 1_053_858),
            (Bounded::SizedTextLineFeeds, small, 2_174_825, 2_235_429),
            (Bounded::SizedTextLineFeeds, large, 3_743_273, 3_953_115),
        ] {
            assert_eq!(check(what, missed, items), Ok(()), "{what:?} {items}");
            assert!(check(what, caught, items).is_err(), "{what:?} {items}");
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
