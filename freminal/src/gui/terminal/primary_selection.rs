// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Publishing a settled selection as the PRIMARY selection.
//!
//! A selection *settles* when the user finishes making it: the release of a
//! drag (including the word and line selections of a double and triple click),
//! an interrupted drag that kept a real range, and Select All. Each of those
//! calls [`publish_settled_selection`], which asks the PTY thread for the
//! selected text with `InputEvent::ExtractSelection` and registers the request
//! on the pane's copy tracker as a [`CopyDestination::Primary`] copy. The GUI
//! writes the answer to PRIMARY when the reply arrives (the completion in
//! `update`).
//!
//! The selection is never cleared by this, and clearing one never touches
//! PRIMARY: ownership of PRIMARY outlives the selection that took it.

use std::time::Instant;

use crossbeam_channel::Sender;
use freminal_common::selection_policy::PrimaryOnSelect;
use freminal_terminal_emulator::io::InputEvent;
use freminal_windowing::SelectionAvailability;
use tracing::error;

use crate::gui::{
    panes::copy_request::{CopyDestination, SelectionAfterCopy},
    view_state::ViewState,
};

/// Whether the clipboard can hold a PRIMARY selection on this window right now.
///
/// PRIMARY exists on X11 and Wayland only, and on a Wayland guest it also
/// depends on the compositor. The terminal widget caches the answer each frame
/// from the windowing layer, and it starts as [`Self::Unavailable`] so nothing
/// is requested before the first answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrimarySupport {
    /// The clipboard can set PRIMARY.
    Available,
    /// PRIMARY cannot be set, or it is not known yet.
    #[default]
    Unavailable,
}

/// The support the windowing layer reports for PRIMARY. This type stays apart
/// from [`SelectionAvailability`] because it is the widget's cache, whose
/// default means "not asked yet"; the windowing answer has no such state.
impl From<SelectionAvailability> for PrimarySupport {
    fn from(availability: SelectionAvailability) -> Self {
        match availability {
            SelectionAvailability::Available => Self::Available,
            SelectionAvailability::Unavailable => Self::Unavailable,
        }
    }
}

/// The two things that decide whether a settled selection is published: the
/// user's `[selection] primary_on_select` choice and whether the platform can
/// do it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrimarySelectionPolicy {
    /// The configured policy.
    pub on_select: PrimaryOnSelect,
    /// What the clipboard supports.
    pub support: PrimarySupport,
}

impl PrimarySelectionPolicy {
    /// A policy that never publishes, for tests that have no PRIMARY to feed.
    #[cfg(test)]
    pub const DISABLED: Self = Self {
        on_select: PrimaryOnSelect::Disabled,
        support: PrimarySupport::Unavailable,
    };

    /// Whether this policy publishes a settled selection: enabled by the user
    /// and supported by the clipboard.
    #[must_use]
    pub const fn publishes(self) -> bool {
        matches!(
            (self.on_select, self.support),
            (PrimaryOnSelect::Enabled, PrimarySupport::Available)
        )
    }
}

/// Request the text of the pane's settled selection, to be set as PRIMARY.
///
/// Does nothing unless `policy` publishes, and nothing when there is no
/// selection to publish: no range (a click that collapsed, a cleared
/// selection), or a drag still in progress (`is_selecting`), whose release is
/// what settles it. On success the request is registered on
/// `view_state.copy_request` as a PRIMARY copy that keeps the selection; a
/// failed send is logged and registers nothing.
pub(in crate::gui) fn publish_settled_selection(
    policy: PrimarySelectionPolicy,
    view_state: &mut ViewState,
    input_tx: &Sender<InputEvent>,
) {
    if !policy.publishes() || view_state.selection.is_selecting {
        return;
    }
    if !view_state.selection.has_selection() {
        return;
    }
    let Some((start, end)) = view_state.selection.normalised() else {
        return;
    };
    match input_tx.send(InputEvent::ExtractSelection {
        start_row: start.row,
        start_col: start.col,
        end_row: end.row,
        end_col: end.col,
        reflow: view_state.applied_reflow,
        shape: view_state.selection.shape,
    }) {
        Ok(()) => view_state.copy_request.begin(
            CopyDestination::Primary,
            SelectionAfterCopy::Keep,
            Instant::now(),
        ),
        Err(e) => error!("Failed to send ExtractSelection for PRIMARY: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::view_state::LogicalCell;
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_terminal_emulator::{ReflowGeneration, io::SelectionShape};

    const ENABLED_AND_AVAILABLE: PrimarySelectionPolicy = PrimarySelectionPolicy {
        on_select: PrimaryOnSelect::Enabled,
        support: PrimarySupport::Available,
    };

    fn cell(col: usize, row: u64) -> LogicalCell {
        LogicalCell {
            col,
            row: RowNumber::new(row),
        }
    }

    /// A view state holding a finished, real selection.
    fn settled_view_state() -> ViewState {
        let mut view_state = ViewState::new();
        view_state.selection.anchor = Some(cell(2, 1));
        view_state.selection.end = Some(cell(9, 3));
        view_state.selection.is_selecting = false;
        view_state
    }

    fn sent(rx: &crossbeam_channel::Receiver<InputEvent>) -> Vec<InputEvent> {
        rx.try_iter().collect()
    }

    #[test]
    fn support_defaults_to_unavailable() {
        assert_eq!(PrimarySupport::default(), PrimarySupport::Unavailable);
    }

    #[test]
    fn support_names_the_windowing_layers_answer() {
        assert_eq!(
            PrimarySupport::from(SelectionAvailability::Available),
            PrimarySupport::Available
        );
        assert_eq!(
            PrimarySupport::from(SelectionAvailability::Unavailable),
            PrimarySupport::Unavailable
        );
    }

    #[test]
    fn only_enabled_and_available_publishes() {
        let combos = [
            (PrimaryOnSelect::Enabled, PrimarySupport::Available, true),
            (PrimaryOnSelect::Enabled, PrimarySupport::Unavailable, false),
            (PrimaryOnSelect::Disabled, PrimarySupport::Available, false),
            (
                PrimaryOnSelect::Disabled,
                PrimarySupport::Unavailable,
                false,
            ),
        ];
        for (on_select, support, expected) in combos {
            assert_eq!(
                PrimarySelectionPolicy { on_select, support }.publishes(),
                expected,
                "{on_select:?} / {support:?}"
            );
        }
        assert!(!PrimarySelectionPolicy::DISABLED.publishes());
    }

    #[test]
    fn a_settled_selection_sends_one_extraction_and_registers_a_primary_copy() {
        let mut view_state = settled_view_state();
        view_state.applied_reflow = ReflowGeneration::ZERO.next();
        let (tx, rx) = crossbeam_channel::unbounded();

        publish_settled_selection(ENABLED_AND_AVAILABLE, &mut view_state, &tx);

        let events = sent(&rx);
        assert!(
            matches!(
                events.as_slice(),
                [InputEvent::ExtractSelection {
                    start_row,
                    start_col: 2,
                    end_row,
                    end_col: 9,
                    reflow,
                    shape: SelectionShape::Linear,
                }] if *start_row == RowNumber::new(1)
                    && *end_row == RowNumber::new(3)
                    && *reflow == view_state.applied_reflow
            ),
            "one extraction of the normalised range: {events:?}"
        );
        assert!(view_state.copy_request.is_in_flight());
        assert!(
            view_state.selection.has_selection(),
            "publishing to PRIMARY never clears the selection"
        );
    }

    #[test]
    fn a_backwards_selection_is_sent_normalised() {
        let mut view_state = settled_view_state();
        view_state.selection.anchor = Some(cell(9, 3));
        view_state.selection.end = Some(cell(2, 1));
        let (tx, rx) = crossbeam_channel::unbounded();

        publish_settled_selection(ENABLED_AND_AVAILABLE, &mut view_state, &tx);

        assert!(matches!(
            sent(&rx).as_slice(),
            [InputEvent::ExtractSelection {
                start_col: 2,
                end_col: 9,
                ..
            }]
        ));
    }

    #[test]
    fn a_block_selection_keeps_its_shape() {
        let mut view_state = settled_view_state();
        view_state.selection.shape = SelectionShape::Block;
        let (tx, rx) = crossbeam_channel::unbounded();

        publish_settled_selection(ENABLED_AND_AVAILABLE, &mut view_state, &tx);

        assert!(matches!(
            sent(&rx).as_slice(),
            [InputEvent::ExtractSelection {
                shape: SelectionShape::Block,
                ..
            }]
        ));
    }

    #[test]
    fn the_config_off_sends_nothing() {
        let mut view_state = settled_view_state();
        let (tx, rx) = crossbeam_channel::unbounded();
        let policy = PrimarySelectionPolicy {
            on_select: PrimaryOnSelect::Disabled,
            support: PrimarySupport::Available,
        };

        publish_settled_selection(policy, &mut view_state, &tx);

        assert!(sent(&rx).is_empty());
        assert!(!view_state.copy_request.is_in_flight());
    }

    #[test]
    fn primary_unavailable_sends_nothing() {
        let mut view_state = settled_view_state();
        let (tx, rx) = crossbeam_channel::unbounded();
        let policy = PrimarySelectionPolicy {
            on_select: PrimaryOnSelect::Enabled,
            support: PrimarySupport::Unavailable,
        };

        publish_settled_selection(policy, &mut view_state, &tx);

        assert!(sent(&rx).is_empty());
        assert!(!view_state.copy_request.is_in_flight());
    }

    #[test]
    fn a_collapsed_selection_sends_nothing() {
        let mut view_state = ViewState::new();
        view_state.selection.anchor = Some(cell(4, 1));
        view_state.selection.end = Some(cell(4, 1));
        let (tx, rx) = crossbeam_channel::unbounded();

        publish_settled_selection(ENABLED_AND_AVAILABLE, &mut view_state, &tx);

        assert!(sent(&rx).is_empty());
        assert!(!view_state.copy_request.is_in_flight());
    }

    #[test]
    fn no_selection_sends_nothing() {
        let mut view_state = ViewState::new();
        let (tx, rx) = crossbeam_channel::unbounded();

        publish_settled_selection(ENABLED_AND_AVAILABLE, &mut view_state, &tx);

        assert!(sent(&rx).is_empty());
    }

    #[test]
    fn a_drag_still_in_progress_sends_nothing() {
        let mut view_state = settled_view_state();
        view_state.selection.is_selecting = true;
        let (tx, rx) = crossbeam_channel::unbounded();

        publish_settled_selection(ENABLED_AND_AVAILABLE, &mut view_state, &tx);

        assert!(sent(&rx).is_empty());
        assert!(!view_state.copy_request.is_in_flight());
    }

    #[test]
    fn a_failed_send_registers_nothing() {
        let mut view_state = settled_view_state();
        let (tx, rx) = crossbeam_channel::unbounded();
        drop(rx);

        publish_settled_selection(ENABLED_AND_AVAILABLE, &mut view_state, &tx);

        assert!(!view_state.copy_request.is_in_flight());
    }
}
