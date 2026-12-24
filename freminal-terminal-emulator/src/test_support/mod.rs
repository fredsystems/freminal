// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Test fixtures shared with the crates that sit above this one.
//!
//! Compiled only for this crate's own tests and behind the `test-utils`
//! feature, so no production build carries any of it.

pub mod kitty_key_vectors;
pub mod sgr_model;
