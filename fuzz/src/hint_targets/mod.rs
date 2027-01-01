//! The `hint_targets` target's library half: what hints mode finds on a screen,
//! and whether it is still there on a later one.
//!
//! An input is decoded into steps ([`input`]). Each feeds a headless terminal
//! and takes a snapshot, on which `find_hints` runs; `presences` of the targets
//! found first runs on every later one. Every answer is held to a second,
//! plain reading of the snapshot ([`screen`], [`oracles`]) and the work of
//! each call to a bound ([`limits`]).
//!
//! **What the work counter does not see.** It counts the code built from
//! source, and not the precompiled standard library's bulk byte operations.
//! So it misses the comparing of long link addresses held as separate copies,
//! which is the costliest thing a screen can make `find_hints` and `presences`
//! do. The bounds here say nothing about that cost. What holds it is the limit
//! on address bytes, tested in
//! `freminal-terminal-emulator/src/hints/tests.rs` by:
//!
//! - `equal_copies_of_an_address_are_read_up_to_the_limit`
//! - `one_comparison_over_the_address_limit_ends_the_search`
//! - `the_address_limit_covers_all_lines_of_a_call`
//! - `a_target_is_shown_up_to_the_address_limit`
//! - `the_targets_of_one_call_share_the_address_limit`
//!
//! No input of this target is known to reach that limit. Each pair of copies
//! is read once, so passing it takes many copies, every one sent in full
//! within [`input::EXPANDED_CAP`], and placed so that they meet in very many
//! different pairs of neighbouring cells. The oracles do not depend on that:
//! [`oracles`] counts the pairs on each screen, and excuses the answers only
//! where the limit can have been met.

pub mod input;
pub mod limits;
pub mod oracles;
pub mod screen;
#[cfg(test)]
mod seeds;
pub mod session;
#[cfg(test)]
mod token_effects;
