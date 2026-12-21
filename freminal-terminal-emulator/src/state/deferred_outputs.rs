// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Parsed output kept back while the terminal finishes a bounded piece of work
//! that an earlier output started.

use freminal_common::buffer_states::terminal_output::TerminalOutput;

use crate::ansi_components::dcs::ReplayModes;

/// Whether output that waited for a file-transfer packet has been acted on
/// since the consumer last asked.
///
/// The consumer publishes a new snapshot after the input it hands in; output
/// acted on later, from a retry, changed the screen without any such hand-in,
/// and this is how it learns to publish.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ResumedOutput {
    /// Nothing waited, or what waited is not yet acted on.
    #[default]
    None,
    /// Output that had waited was acted on.
    Applied,
}

/// One piece of work that waits for a file-transfer packet that is partly
/// applied, with the tmux nesting depth it runs at.
#[derive(Debug)]
pub(super) enum Pending {
    /// Outputs already parsed.
    Outputs {
        outputs: Vec<TerminalOutput>,
        depth: usize,
    },
    /// The unparsed rest of a tmux passthrough payload, which is parsed afresh
    /// under the modes in force when its turn comes.
    Payload { bytes: Vec<u8>, depth: usize },
}

/// What waits for a file-transfer packet that is partly applied: the rest of
/// the work that was under way when it was left so, in the order it would have
/// run (the innermost tmux payload first, the outer batch last), and then the
/// bytes read since.
///
/// The outputs are acted on, in order, once the packet is done, and only then
/// are the bytes parsed, under the modes the outputs left the parser in. Until
/// then nothing takes effect, so a `cancel` queued behind a packet still ends
/// the transfer after the packet, as it would have without the pause.
#[derive(Debug, Default)]
pub(super) struct DeferredOutputs {
    pending: Vec<Pending>,
    /// The DECANM and S8C1T modes in force at the front of `pending`.
    modes: ReplayModes,
    /// Bytes read while waiting, not yet parsed.
    raw: Vec<u8>,
    resumed: ResumedOutput,
}

impl DeferredOutputs {
    /// Note that waiting output was acted on.
    pub(super) const fn note_resumed(&mut self) {
        self.resumed = ResumedOutput::Applied;
    }

    /// Whether waiting output was acted on since this was last called.
    pub(super) const fn take_resumed(&mut self) -> ResumedOutput {
        std::mem::replace(&mut self.resumed, ResumedOutput::None)
    }

    /// Whether nothing is waiting.
    pub(super) const fn is_empty(&self) -> bool {
        self.pending.is_empty() && self.raw.is_empty()
    }

    /// Keep `bytes` behind everything already waiting.
    pub(super) fn push_raw(&mut self, bytes: &[u8]) {
        self.raw.extend_from_slice(bytes);
    }

    /// Replace the waiting work with `rest`, which starts under `modes`.
    pub(super) fn restore(&mut self, rest: Vec<Pending>, modes: ReplayModes) {
        self.pending = rest;
        self.modes = modes;
    }

    /// Take the waiting work, with the modes in force at its start.
    pub(super) fn take(&mut self) -> (Vec<Pending>, ReplayModes) {
        (std::mem::take(&mut self.pending), self.modes)
    }

    /// Whether parsed work (not just bytes) is waiting.
    pub(super) const fn has_outputs(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Take the bytes read while waiting.
    pub(super) fn take_raw(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.raw)
    }
}
