//! Every consumer of terminal state over every content shape at `N`, `2N` and
//! `4N`, on counted work: none may grow faster than the state it reads.
//!
//! The counters belong to the process, so this test has no test harness
//! (`harness = false`): `main` is the only thread, and nothing else in the
//! process starts one, so nothing runs counted code during a measurement.
//!
//! It must be built and started for counting. `cargo xtask fuzz-replay` does
//! that; `fuzz/README.md` gives the command to run it by hand. It panics
//! otherwise, rather than pass without checking anything.
//!
//! Set `FREMINAL_SCALING_TABLE` to print every measurement.

#![forbid(unsafe_code)]

mod consumers;
mod limits;
mod planted;
mod shapes;

use std::process::ExitCode;

use freminal_fuzz::work::WorkCounter;

use crate::consumers::{CONSUMERS, Consumer, sample};
use crate::limits::{Failure, Sample, failed_checks};
use crate::shapes::{SHAPES, Shape};

/// Run each consumer once on a small input, so that what is set up on first
/// use (the URL regex and its caches) is not counted as the first sample's.
fn warm_up(counter: &mut WorkCounter) {
    for consumer in CONSUMERS {
        for shape in SHAPES {
            if consumer.skips(shape).is_none() {
                sample(counter, consumer, shape, 100);
            }
        }
    }
}

fn print_row(consumer: &Consumer, shape: &Shape, [a, b, c]: [Sample; 3]) {
    let tenths = |from: u64, to: u64| {
        let ratio = to.saturating_mul(10) / from.max(1);
        format!("{}.{}", ratio / 10, ratio % 10)
    };
    let per_item = |s: Sample| s.work / s.items.max(1);
    println!(
        "| {} | {} | {} | {} | {} | {}, {} | {}, {}, {} | {}, {}, {} |",
        consumer.name,
        shape.name,
        a.work,
        b.work,
        c.work,
        tenths(a.work, b.work),
        tenths(b.work, c.work),
        a.items,
        b.items,
        c.items,
        per_item(a),
        per_item(b),
        per_item(c),
    );
}

fn main() -> ExitCode {
    let mut counter = match WorkCounter::open() {
        Ok(counter) => counter,
        Err(error) => panic!("{error}"),
    };
    planted::check_the_checks(&mut counter);
    warm_up(&mut counter);

    let table = std::env::var_os("FREMINAL_SCALING_TABLE").is_some();
    let mut failures = Vec::new();
    for consumer in CONSUMERS {
        for shape in SHAPES {
            if let Some(reason) = consumer.skips(shape) {
                if table {
                    println!("skipped {} on {}: {reason}", consumer.name, shape.name);
                }
                continue;
            }
            let samples = consumer
                .sizes(shape)
                .map(|size| sample(&mut counter, consumer, shape, size));
            if table {
                print_row(consumer, shape, samples);
            }
            // One line for each combination, however many sizes are over.
            if let Some(&check) = failed_checks(samples, consumer.limit).first() {
                failures.push(Failure {
                    consumer: consumer.name,
                    shape: shape.name,
                    samples,
                    limit: consumer.limit,
                    check,
                });
            }
        }
    }

    println!(
        "scaling: {} consumers over {} shapes, {} failed",
        CONSUMERS.len(),
        SHAPES.len(),
        failures.len()
    );
    for failure in &failures {
        eprintln!("{failure}");
    }
    if failures.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
