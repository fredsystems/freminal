// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Whether the output loop has follow-up work after an output.

use super::TerminalHandler;

/// Whether the loop that applies a batch of outputs has anything to do after
/// an output besides moving to the next one.
///
/// Plain output never has: the loop reads this one field per output and goes
/// on. Only a tmux passthrough payload waiting to be parsed, or a file-transfer
/// command that may have left a packet partly applied, makes it
/// [`Self::Needed`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BatchAttention {
    /// Nothing is waiting on the loop.
    #[default]
    None,
    /// A tmux payload is queued, or a file-transfer hold may be outstanding.
    Needed,
}

impl TerminalHandler {
    /// Whether the output loop must look at the tmux queue and the
    /// file-transfer hold after the output it just applied.
    #[inline]
    #[must_use]
    pub const fn batch_attention(&self) -> BatchAttention {
        self.batch_attention
    }

    /// Mark that the output loop has follow-up work.
    #[inline]
    pub(crate) const fn require_batch_attention(&mut self) {
        self.batch_attention = BatchAttention::Needed;
    }

    /// The output loop has handled what it was told to look at.
    pub(crate) const fn clear_batch_attention(&mut self) {
        self.batch_attention = BatchAttention::None;
    }
}
