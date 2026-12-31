//! The `consumer_work` target's library half: the things that read terminal
//! state for the GUI, run over content of any size and held to a simpler
//! answer and to a bound on their work.
//!
//! An input is decoded into steps ([`input`]). Each feeds a headless terminal,
//! shapes the visible lines and searches the buffer, and every step is checked
//! ([`session`]).

pub mod input;
pub mod limits;
pub mod session;
pub mod shaped_eq;
pub mod simple_search;
#[cfg(test)]
mod token_effects;
