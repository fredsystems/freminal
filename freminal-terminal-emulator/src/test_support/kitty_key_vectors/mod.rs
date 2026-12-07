// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The keyboard golden vectors and the ratchet that compares them with what an
//! implementation produces.
//!
//! The same table is run at two levels: straight into the key encoder, from this
//! crate's integration tests, and through the GUI's real key path, from the GUI
//! crate's unit tests. Both levels share the vocabulary ([`model`]), the table
//! ([`vectors`]) and the ratchet engine ([`ratchet`]); each keeps its own lists
//! of deviations, because a change at one level moves entries at that level
//! only.

pub mod model;
pub mod ratchet;
pub mod vectors;
