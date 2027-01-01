//! The `consumer_work` target's library half: the things that read terminal
//! state for the GUI, run over content of any size and held to a simpler
//! answer and to a bound on their work.
//!
//! An input is decoded into steps ([`input`]). Each feeds a headless terminal,
//! shapes the visible lines and searches the buffer, and every step is checked
//! (`session`).
//!
//! The input format and the shape of a bound need no GUI, so other targets use
//! them; the rest is built only with the `gui` feature.

pub mod input;
pub mod limits;
#[cfg(feature = "gui")]
pub mod session;
#[cfg(feature = "gui")]
pub mod shaped_eq;
#[cfg(feature = "gui")]
pub mod simple_search;
// Two attributes, so that the lints still see a test module.
#[cfg(test)]
#[cfg(feature = "gui")]
mod token_effects;
