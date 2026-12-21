// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

pub use freminal_common::buffer_states::terminal_sections::TerminalSections;

mod deferred_outputs;
pub mod internal;

pub use deferred_outputs::ResumedOutput;
