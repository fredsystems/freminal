//! Retrying the rows a glyph atlas had no room for, for as long as that helps.

use std::sync::Arc;

/// The row epoch recorded for a row whose last build left glyphs out. A real
/// epoch counts up from zero and never reaches it, so the next diff reports the
/// row changed.
pub(super) const RENDERED_NOTHING_EPOCH: u64 = u64::MAX;

/// Whether a rebuild changed anything besides the rows marked for another try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RebuildCause {
    /// Only rows recorded as [`RENDERED_NOTHING_EPOCH`] differ from the
    /// snapshot: this rebuild is the retry itself.
    Retry,
    /// Content, size or anything else moved as well, or nothing was recorded.
    Other,
}

impl RebuildCause {
    /// What caused a rebuild of `current`, given the epochs recorded by the
    /// last one.
    pub(super) fn of(recorded: Option<&Arc<[u64]>>, current: &[u64]) -> Self {
        let Some(recorded) = recorded else {
            return Self::Other;
        };
        if recorded.len() != current.len() {
            return Self::Other;
        }
        let only_marked = recorded
            .iter()
            .zip(current)
            .all(|(was, now)| was == now || *was == RENDERED_NOTHING_EPOCH);
        if only_marked {
            Self::Retry
        } else {
            Self::Other
        }
    }
}

/// How a pane stands in retrying rows that lost glyphs to the atlas.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui::terminal) enum AtlasShortfall {
    /// No retry is under way.
    #[default]
    None,
    /// The last build left this many rows out and they were marked for another.
    Retrying {
        /// Rows the build that started or last continued the retry left out.
        rows_left_out: usize,
    },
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
    pub(super) const fn after_build(
        self,
        rows_left_out: usize,
        cause: RebuildCause,
    ) -> (Self, ShortfallResponse) {
        if rows_left_out == 0 {
            return (Self::None, ShortfallResponse::Settle);
        }
        match (self, cause) {
            (
                Self::Retrying {
                    rows_left_out: before,
                },
                RebuildCause::Retry,
            ) if rows_left_out >= before => (Self::None, ShortfallResponse::Settle),
            _ => (Self::Retrying { rows_left_out }, ShortfallResponse::Retry),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn epochs(values: &[u64]) -> Arc<[u64]> {
        Arc::from(values.to_vec())
    }

    #[test]
    fn the_first_shortfall_retries() {
        assert_eq!(
            AtlasShortfall::None.after_build(3, RebuildCause::Other),
            (
                AtlasShortfall::Retrying { rows_left_out: 3 },
                ShortfallResponse::Retry
            )
        );
    }

    #[test]
    fn a_retry_that_leaves_out_fewer_rows_retries_again() {
        assert_eq!(
            AtlasShortfall::Retrying { rows_left_out: 3 }.after_build(2, RebuildCause::Retry),
            (
                AtlasShortfall::Retrying { rows_left_out: 2 },
                ShortfallResponse::Retry
            )
        );
    }

    #[test]
    fn a_retry_that_leaves_out_as_many_or_more_rows_settles() {
        for now in [3, 4] {
            assert_eq!(
                AtlasShortfall::Retrying { rows_left_out: 3 }.after_build(now, RebuildCause::Retry),
                (AtlasShortfall::None, ShortfallResponse::Settle)
            );
        }
    }

    #[test]
    fn a_rebuild_for_another_reason_starts_over() {
        assert_eq!(
            AtlasShortfall::Retrying { rows_left_out: 3 }.after_build(3, RebuildCause::Other),
            (
                AtlasShortfall::Retrying { rows_left_out: 3 },
                ShortfallResponse::Retry
            )
        );
    }

    #[test]
    fn a_build_that_leaves_nothing_out_clears_the_state() {
        assert_eq!(
            AtlasShortfall::Retrying { rows_left_out: 3 }.after_build(0, RebuildCause::Retry),
            (AtlasShortfall::None, ShortfallResponse::Settle)
        );
    }

    #[test]
    fn only_marked_rows_differing_makes_a_rebuild_a_retry() {
        let marked = epochs(&[1, RENDERED_NOTHING_EPOCH, 3]);
        assert_eq!(
            RebuildCause::of(Some(&marked), &[1, 2, 3]),
            RebuildCause::Retry
        );
        assert_eq!(
            RebuildCause::of(Some(&marked), &[9, 2, 3]),
            RebuildCause::Other
        );
        assert_eq!(
            RebuildCause::of(Some(&marked), &[1, 2]),
            RebuildCause::Other
        );
        assert_eq!(RebuildCause::of(None, &[1, 2, 3]), RebuildCause::Other);
    }
}
