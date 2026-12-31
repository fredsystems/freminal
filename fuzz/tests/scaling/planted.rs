//! Proof that the checks can fail: loops with a known fault, counted and
//! checked the way the consumers are.

use std::hint::black_box;

use freminal_fuzz::work::WorkCounter;

use crate::limits::{Check, Limit, Sample, failed_checks};

/// What a loop of `n` steps is allowed. Its items are its steps.
const LIMIT: Limit = Limit {
    fixed: 1_000,
    per_item: 50,
};

/// The smallest size.
const BASE: usize = 4_000;

/// One step for each item.
fn linear(n: usize) {
    for step in 0..n {
        black_box(step);
    }
}

/// A quadratic with a small constant: one step in 256 for each pair of items.
/// It is under [`LIMIT`] at the smallest size.
fn small_quadratic(n: usize) {
    for step in 0..n {
        for earlier in (0..step).step_by(256) {
            black_box(earlier);
        }
    }
}

/// Linear, but every item repeats a long piece of work, as reading a whole
/// link for every styled run would.
fn repeated(n: usize) {
    for step in 0..n {
        for byte in 0..200 {
            black_box((step, byte));
        }
    }
}

fn samples(counter: &mut WorkCounter, run: fn(usize)) -> [Sample; 3] {
    [1, 2, 4].map(|times| {
        let size = BASE * times;
        let Ok(((), work)) = counter.measure(|| run(black_box(size))) else {
            panic!("the counter failed on a planted loop");
        };
        let Ok(items) = u64::try_from(size) else {
            panic!("size {size} does not fit");
        };
        Sample { size, work, items }
    })
}

/// Check that each planted loop fails exactly the check that is meant to see
/// it, and that the linear one passes.
///
/// # Panics
///
/// If any of them does not.
pub fn check_the_checks(counter: &mut WorkCounter) {
    let good = samples(counter, linear);
    assert_eq!(failed_checks(good, LIMIT), [], "linear loop: {good:?}");

    let grows = samples(counter, small_quadratic);
    let failed = failed_checks(grows, LIMIT);
    assert!(
        failed.contains(&Check::Growth { from: 1 }),
        "a small quadratic passed the growth check: {grows:?}"
    );
    assert!(
        !failed.contains(&Check::PerItem { at: 0 }),
        "the quadratic must be one the per-item check misses at N: {grows:?}"
    );

    let costly = samples(counter, repeated);
    let failed = failed_checks(costly, LIMIT);
    assert_eq!(
        failed,
        [0, 1, 2].map(|at| Check::PerItem { at }),
        "a repeating loop must fail the per-item check and only it: {costly:?}"
    );
}
