// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A divider drag's hold on the split it resizes, while panes close on either
//! side of it.
//!
//! A [`SplitId`] names a split by one pane from each side, which is enough for
//! the frame that drew the divider. A drag lasts many frames, and either of
//! those panes' programs may exit during it while the split stays. So a drag
//! remembers every pane on each side, and names the split again at each step
//! from a survivor of each. Panes only leave a side while a drag lasts, because
//! the pane actions of keys are held back until it ends.

use super::{PaneError, PaneId, PaneNode, PaneTree, SplitDirection, SplitId};

/// The panes on each side of one split, as they were when a drag began.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitMembers {
    /// The panes of the first (left or top) side.
    first: Vec<PaneId>,
    /// The panes of the second (right or bottom) side.
    second: Vec<PaneId>,
}

/// What one step of a divider drag did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragStep {
    /// The split's ratio took the step.
    Resized,
    /// Every pane of one side has closed, so the split is gone and nothing was
    /// changed. It does not come back: the drag is over.
    SplitGone,
}

impl SplitMembers {
    /// Name the split by the panes that are still in `tree`, or `None` once a
    /// whole side has closed.
    #[must_use]
    pub fn surviving_split(&self, tree: &PaneTree) -> Option<SplitId> {
        let survivor = |side: &[PaneId]| side.iter().copied().find(|&id| tree.find(id).is_some());
        Some(SplitId {
            first: survivor(&self.first)?,
            second: survivor(&self.second)?,
        })
    }

    /// Add `delta` to the ratio of the split, as
    /// [`PaneTree::resize_identified_split`] does. Nothing is allocated.
    ///
    /// # Errors
    ///
    /// As [`PaneTree::resize_identified_split`]; the tree is unchanged.
    pub fn resize(
        &self,
        tree: &mut PaneTree,
        direction: SplitDirection,
        delta: f32,
    ) -> Result<DragStep, PaneError> {
        let Some(split) = self.surviving_split(tree) else {
            return Ok(DragStep::SplitGone);
        };
        tree.resize_identified_split(split, direction, delta)?;
        Ok(DragStep::Resized)
    }
}

impl PaneTree {
    /// Every pane on each side of the split `split` names, or `None` if there
    /// is no such split.
    #[must_use]
    pub fn split_members(&self, split: SplitId) -> Option<SplitMembers> {
        let (first, second) = self.root().ok()?.sides_of(split)?;
        let ids = |side: &PaneNode| {
            let mut panes = Vec::new();
            side.collect_panes(&mut panes);
            panes.into_iter().map(|pane| pane.id).collect()
        };
        Some(SplitMembers {
            first: ids(first),
            second: ids(second),
        })
    }
}

impl PaneNode {
    /// The two sides of the lowest split that has `split.first` on its first
    /// side and `split.second` on its second.
    fn sides_of(&self, split: SplitId) -> Option<(&Self, &Self)> {
        let Self::Split { first, second, .. } = self else {
            return None;
        };
        if first.contains(split.first) && second.contains(split.second) {
            return Some((first, second));
        }
        first.sides_of(split).or_else(|| second.sides_of(split))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::app_impl::window_bench::detached_pane;
    use crate::gui::panes::PaneIdGenerator;
    use freminal_common::geometry::{Rect, point};

    use SplitDirection::{Horizontal, Vertical};

    const STEP: f32 = 0.1;

    /// A tree built by splitting pane 0 and then each `(target, direction)`
    /// in turn; the new panes are numbered 1, 2, 3 in that order.
    fn tree_of(splits: &[(u64, SplitDirection)]) -> PaneTree {
        let mut tree = PaneTree::new(detached_pane(PaneId(0)).0);
        let mut ids = PaneIdGenerator::new(1);
        for &(target, direction) in splits {
            tree.split(PaneId(target), direction, &mut ids, |id| {
                detached_pane(id).0
            })
            .unwrap();
        }
        tree
    }

    /// Every split ratio, outer splits before the ones inside them.
    fn ratios(tree: &PaneTree) -> Vec<f32> {
        fn walk(node: &PaneNode, out: &mut Vec<f32>) {
            if let PaneNode::Split {
                ratio,
                first,
                second,
                ..
            } = node
            {
                out.push(*ratio);
                walk(first, out);
                walk(second, out);
            }
        }
        let mut out = Vec::new();
        walk(tree.root().unwrap(), &mut out);
        out
    }

    /// The members of the outermost divider, as a drag of it collects them.
    fn outer_members(tree: &PaneTree) -> SplitMembers {
        let area = Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0));
        let border = tree.split_borders(area, PaneId(0)).unwrap()[0].split;
        tree.split_members(border).unwrap()
    }

    /// Take one drag step and check that the outermost split, and no other,
    /// took it.
    fn assert_outer_step(tree: &mut PaneTree, members: &SplitMembers, when: &str) {
        let mut expected = ratios(tree);
        expected[0] += STEP;
        let step = members.resize(tree, Horizontal, STEP);
        assert!(matches!(step, Ok(DragStep::Resized)), "{when}: {step:?}");
        let got = ratios(tree);
        assert_eq!(got.len(), expected.len(), "{when}");
        for (got, expected) in got.iter().zip(&expected) {
            assert!((got - expected).abs() < 1e-5, "{when}: {got} != {expected}");
        }
    }

    /// Drag the outer divider of the tree `splits` builds, closing the panes
    /// of `closing` one at a time with a step after each.
    fn assert_outer_drag_survives(splits: &[(u64, SplitDirection)], closing: &[u64]) {
        let mut tree = tree_of(splits);
        let members = outer_members(&tree);
        // Back and forth, so that no step is lost to the ratio's limits.
        assert_outer_step(&mut tree, &members, "before any close");
        for &pane in closing {
            tree.close(PaneId(pane)).unwrap();
            let back = members.resize(&mut tree, Horizontal, -STEP);
            assert!(matches!(back, Ok(DragStep::Resized)), "{pane}: {back:?}");
            assert_outer_step(&mut tree, &members, &format!("after {pane} closed"));
        }
    }

    #[test]
    fn the_first_pane_of_the_first_side_closing_leaves_the_drag_going() {
        // H(H(A, B), C): A closes.
        assert_outer_drag_survives(&[(0, Horizontal), (0, Horizontal)], &[0]);
    }

    #[test]
    fn the_first_pane_of_the_second_side_closing_leaves_the_drag_going() {
        // H(A, V(C, D)): C closes.
        assert_outer_drag_survives(&[(0, Horizontal), (1, Vertical)], &[1]);
    }

    #[test]
    fn the_first_panes_of_both_sides_closing_leave_the_drag_going() {
        // H(V(A, H(B, E)), V(C, H(D, F))): A then C close, and inner splits
        // remain on both sides to be mistaken for the outer one.
        assert_outer_drag_survives(
            &[
                (0, Horizontal),
                (0, Vertical),
                (1, Vertical),
                (2, Horizontal),
                (3, Horizontal),
            ],
            &[0, 1],
        );
    }

    #[test]
    fn panes_closing_one_after_another_leave_the_drag_going() {
        // H(H(0, H(2, 3)), H(1, H(4, 5))), down to H(3, 5).
        assert_outer_drag_survives(
            &[
                (0, Horizontal),
                (0, Horizontal),
                (2, Horizontal),
                (1, Horizontal),
                (4, Horizontal),
            ],
            &[0, 1, 2, 4],
        );
    }

    #[test]
    fn a_whole_side_closing_ends_the_drag_and_resizes_nothing() {
        // H(H(0, 2), H(1, 3)), and H(H(0, 2), 1) for a side of one pane.
        let both_split: &[(u64, SplitDirection)] =
            &[(0, Horizontal), (0, Horizontal), (1, Horizontal)];
        let one_leaf: &[(u64, SplitDirection)] = &[(0, Horizontal), (0, Horizontal)];
        for (splits, closing) in [
            (both_split, &[0, 2][..]),
            (both_split, &[1, 3][..]),
            (one_leaf, &[1][..]),
            (one_leaf, &[0, 2][..]),
        ] {
            let mut tree = tree_of(splits);
            let members = outer_members(&tree);
            for &pane in closing {
                tree.close(PaneId(pane)).unwrap();
            }
            let before = ratios(&tree);
            assert_eq!(members.surviving_split(&tree), None, "{closing:?}");
            let step = members.resize(&mut tree, Horizontal, STEP);
            assert!(
                matches!(step, Ok(DragStep::SplitGone)),
                "{closing:?}: {step:?}"
            );
            assert_eq!(ratios(&tree), before, "{closing:?}");
        }
    }

    #[test]
    fn a_drag_collects_the_panes_on_each_side_of_its_own_split() {
        // H(V(H(0, 3), 2), 1)
        let tree = tree_of(&[(0, Horizontal), (0, Vertical), (0, Horizontal)]);
        let ids = |side: &[u64]| side.iter().map(|&id| PaneId(id)).collect::<Vec<_>>();
        let members = |first, second| {
            tree.split_members(SplitId {
                first: PaneId(first),
                second: PaneId(second),
            })
        };
        for (named, first, second) in [
            ((0, 1), ids(&[0, 3, 2]), ids(&[1])),
            ((0, 2), ids(&[0, 3]), ids(&[2])),
            ((0, 3), ids(&[0]), ids(&[3])),
        ] {
            assert_eq!(
                members(named.0, named.1),
                Some(SplitMembers { first, second })
            );
        }
        assert_eq!(members(1, 0), None, "the sides are the other way round");
        assert_eq!(members(0, 9), None);
    }
}
