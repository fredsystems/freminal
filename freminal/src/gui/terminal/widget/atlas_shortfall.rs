// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Retrying the rows a glyph atlas had no room for, for as long as that helps.

use std::sync::Arc;

/// The row epoch recorded for a row whose last build left glyphs out. A real
/// epoch counts up from zero and never reaches it, so the next diff reports the
/// row changed.
pub(super) const RENDERED_NOTHING_EPOCH: u64 = u64::MAX;

/// Whether a rebuild changed anything besides the rows marked for another try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RebuildCause {
    /// The snapshot's rows are the ones the build that left rows out was made
    /// from: this rebuild is the retry itself.
    Retry,
    /// Content, size or anything else moved as well, or nothing was recorded.
    Other,
}

impl RebuildCause {
    /// What caused a rebuild of `current`: a retry when the shortfall being
    /// retried was built from exactly these row epochs, so a newer epoch on
    /// any row, a marked one included, is a content change.
    pub(super) fn of(shortfall: &AtlasShortfall, current: &[u64]) -> Self {
        match shortfall {
            AtlasShortfall::Retrying { built_from, .. } if **built_from == *current => Self::Retry,
            _ => Self::Other,
        }
    }
}

/// How a pane stands in retrying rows that lost glyphs to the atlas.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(in crate::gui::terminal) enum AtlasShortfall {
    /// No retry is under way.
    #[default]
    None,
    /// The last build left rows out and they were marked for another.
    Retrying {
        /// Rows the build that started or last continued the retry left out.
        rows_left_out: usize,
        /// The snapshot's row epochs that build was made from.
        built_from: Arc<[u64]>,
    },
}

/// Which rows of the snapshot to rebuild for the rows a build left out.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum RetryMarks {
    /// These snapshot rows, and only these.
    Rows(Vec<usize>),
    /// A left-out row has no snapshot row of its own (a fold placeholder, or
    /// one outside the window), so the whole pane is built again.
    WholePane,
}

impl RetryMarks {
    /// The snapshot rows for `screen_rows`, each resolved by `snapshot_row`
    /// (`None` for a row that is not a snapshot row).
    pub(super) fn of(screen_rows: &[usize], snapshot_row: impl Fn(usize) -> Option<usize>) -> Self {
        let mut rows = Vec::with_capacity(screen_rows.len());
        for screen in screen_rows {
            match snapshot_row(*screen) {
                Some(row) => rows.push(row),
                None => return Self::WholePane,
            }
        }
        Self::Rows(rows)
    }
}

/// What a build that left rows out should do about them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShortfallResponse {
    /// Mark the rows and ask for another frame.
    Retry,
    /// Leave them: another try would not do better.
    Settle,
}

impl AtlasShortfall {
    /// The state and response after a rebuild that left `rows_left_out` rows
    /// out.
    ///
    /// The first shortfall retries. A retry that leaves out fewer rows made
    /// progress and retries again; one that leaves out as many or more has
    /// reached what the atlas can hold, so the rows stay as drawn until their
    /// content changes. A rebuild for any other reason starts over.
    pub(super) fn after_build(
        &self,
        rows_left_out: usize,
        cause: RebuildCause,
        built_from: &Arc<[u64]>,
    ) -> (Self, ShortfallResponse) {
        if rows_left_out == 0 {
            return (Self::None, ShortfallResponse::Settle);
        }
        match (self, cause) {
            (
                Self::Retrying {
                    rows_left_out: before,
                    ..
                },
                RebuildCause::Retry,
            ) if rows_left_out >= *before => (Self::None, ShortfallResponse::Settle),
            _ => (
                Self::Retrying {
                    rows_left_out,
                    built_from: Arc::clone(built_from),
                },
                ShortfallResponse::Retry,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn epochs(values: &[u64]) -> Arc<[u64]> {
        Arc::from(values.to_vec())
    }

    fn retrying(rows_left_out: usize) -> AtlasShortfall {
        AtlasShortfall::Retrying {
            rows_left_out,
            built_from: epochs(&[1, 2, 3]),
        }
    }

    #[test]
    fn the_first_shortfall_retries() {
        assert_eq!(
            AtlasShortfall::None.after_build(3, RebuildCause::Other, &epochs(&[1, 2, 3])),
            (retrying(3), ShortfallResponse::Retry)
        );
    }

    #[test]
    fn a_retry_that_leaves_out_fewer_rows_retries_again() {
        assert_eq!(
            retrying(3).after_build(2, RebuildCause::Retry, &epochs(&[1, 2, 3])),
            (retrying(2), ShortfallResponse::Retry)
        );
    }

    #[test]
    fn a_retry_that_leaves_out_as_many_or_more_rows_settles() {
        for now in [3, 4] {
            assert_eq!(
                retrying(3).after_build(now, RebuildCause::Retry, &epochs(&[1, 2, 3])),
                (AtlasShortfall::None, ShortfallResponse::Settle)
            );
        }
    }

    #[test]
    fn a_rebuild_for_another_reason_starts_over() {
        assert_eq!(
            retrying(3).after_build(3, RebuildCause::Other, &epochs(&[1, 2, 3])),
            (retrying(3), ShortfallResponse::Retry)
        );
    }

    #[test]
    fn a_build_that_leaves_nothing_out_clears_the_state() {
        assert_eq!(
            retrying(3).after_build(0, RebuildCause::Retry, &epochs(&[1, 2, 3])),
            (AtlasShortfall::None, ShortfallResponse::Settle)
        );
    }

    #[test]
    fn only_the_same_row_epochs_make_a_rebuild_a_retry() {
        let shortfall = retrying(1);
        assert_eq!(
            RebuildCause::of(&shortfall, &[1, 2, 3]),
            RebuildCause::Retry
        );
        // A newer epoch on any row, one that was marked included, is content.
        assert_eq!(
            RebuildCause::of(&shortfall, &[1, 9, 3]),
            RebuildCause::Other
        );
        assert_eq!(RebuildCause::of(&shortfall, &[1, 2]), RebuildCause::Other);
        assert_eq!(
            RebuildCause::of(&AtlasShortfall::None, &[1, 2, 3]),
            RebuildCause::Other
        );
    }

    #[test]
    fn left_out_screen_rows_resolve_to_snapshot_rows_or_the_whole_pane() {
        let shifted = |screen: usize| Some(screen + 4);
        assert_eq!(
            RetryMarks::of(&[0, 2], shifted),
            RetryMarks::Rows(vec![4, 6])
        );
        let placeholder_at_1 = |screen: usize| (screen != 1).then_some(screen);
        assert_eq!(
            RetryMarks::of(&[0, 1], placeholder_at_1),
            RetryMarks::WholePane
        );
    }
}
