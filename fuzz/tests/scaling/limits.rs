//! The two checks on counted work, and what a failure says.
//!
//! Each catches what the other misses. A quadratic with a small constant can
//! stay under any multiple of the state at the sizes tested, but it grows too
//! fast from one size to the next. A loop that is linear but repeats a long
//! piece of work for every item grows at the right rate, but costs too much for
//! each item.

use std::fmt;

/// How much `N`, `2N` and `4N` grow from one to the next: at most
/// `GROWTH_TENTHS / 10` times the work, after [`GROWTH_ALLOWANCE`].
///
/// Linear work gives 2.0 and a little more where caches, wraps and tables grow;
/// quadratic work tends to 4.0.
pub const GROWTH_TENTHS: u64 = 25;

/// Work a doubling may add whatever the sizes, for cost that does not depend on
/// the state: a table set up once, or a step that only happens past a size. It
/// is small beside the work at `4N`, so it cannot hide growth there.
pub const GROWTH_ALLOWANCE: u64 = 50_000;

/// The most work a consumer may do: `fixed + per_item * items`.
#[derive(Clone, Copy, Debug)]
pub struct Limit {
    /// Work allowed whatever the consumer reads.
    pub fixed: u64,
    /// Work allowed for each item of state it reads.
    pub per_item: u64,
}

impl Limit {
    const fn at(self, items: u64) -> u64 {
        self.fixed
            .saturating_add(self.per_item.saturating_mul(items))
    }
}

/// One measurement.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    /// The `N` the shape was built at.
    pub size: usize,
    /// The counted work.
    pub work: u64,
    /// The items of state the consumer read.
    pub items: u64,
}

/// Which check failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    /// Work grew too fast from the sample at this index to the next.
    Growth { from: usize },
    /// Work at this index was more than the items read allow.
    PerItem { at: usize },
}

/// A consumer that did too much work on a shape.
#[derive(Debug)]
pub struct Failure<'a> {
    pub consumer: &'a str,
    pub shape: &'a str,
    pub samples: [Sample; 3],
    pub limit: Limit,
    pub check: Check,
}

impl fmt::Display for Failure<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c] = self.samples;
        write!(
            f,
            "{} on {}: N = {}, {}, {}; counts {}, {}, {}; items {}, {}, {}; ",
            self.consumer,
            self.shape,
            a.size,
            b.size,
            c.size,
            a.work,
            b.work,
            c.work,
            a.items,
            b.items,
            c.items
        )?;
        match self.check {
            Check::Growth { from } => {
                let (from, to) = (self.samples[from], self.samples[from + 1]);
                write!(
                    f,
                    "growth from N = {} to {} is over the limit of {}.{} times plus {}: {}",
                    from.size,
                    to.size,
                    GROWTH_TENTHS / 10,
                    GROWTH_TENTHS % 10,
                    GROWTH_ALLOWANCE,
                    growth_limit(from.work)
                )
            }
            Check::PerItem { at } => {
                let sample = self.samples[at];
                write!(
                    f,
                    "work at N = {} is over the limit of {} + {} per item: {}",
                    sample.size,
                    self.limit.fixed,
                    self.limit.per_item,
                    self.limit.at(sample.items)
                )
            }
        }
    }
}

/// The most work the size after one that did `work` may do.
const fn growth_limit(work: u64) -> u64 {
    work.saturating_mul(GROWTH_TENTHS) / 10 + GROWTH_ALLOWANCE
}

/// Every check `samples` (at `N`, `2N`, `4N`) fails against `limit`.
pub fn failed_checks(samples: [Sample; 3], limit: Limit) -> Vec<Check> {
    let growth = (0..2).filter_map(|from| {
        (samples[from + 1].work > growth_limit(samples[from].work))
            .then_some(Check::Growth { from })
    });
    let per_item = (0..3).filter_map(|at| {
        let sample: Sample = samples[at];
        (sample.work > limit.at(sample.items)).then_some(Check::PerItem { at })
    });
    growth.chain(per_item).collect()
}
