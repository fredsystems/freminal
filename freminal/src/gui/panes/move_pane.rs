// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Moving a pane through the split tree: the four directional moves and
//! "stack with neighbor".
//!
//! Every rule is stated on *runs*. A run is a maximal chain of nested splits of
//! one direction; its items are what remains when the chain is flattened, so an
//! item is a pane or a split of the other direction. How a run happens to be
//! nested is invisible on screen, so it has no say in the arrangement an
//! operation produces. It does have a say in sizes: which pane grows when one
//! leaves a run follows the tree, as closing a pane does.
//!
//! Each operation first decides what to do by reading the tree, then changes
//! it. Zoom is not considered here.

use super::{Pane, PaneError, PaneId, PaneNode, PaneTree, SplitDirection};

/// The direction a pane is moved in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveDirection {
    /// Toward the left edge of the tab.
    Left,
    /// Toward the bottom edge of the tab.
    Down,
    /// Toward the top edge of the tab.
    Up,
    /// Toward the right edge of the tab.
    Right,
}

impl MoveDirection {
    /// The direction of the splits this move travels along.
    #[must_use]
    pub const fn axis(self) -> SplitDirection {
        match self {
            Self::Left | Self::Right => SplitDirection::Horizontal,
            Self::Up | Self::Down => SplitDirection::Vertical,
        }
    }

    /// The side of a split on [`Self::axis`] that this move heads to.
    #[must_use]
    pub const fn toward(self) -> SplitSide {
        match self {
            Self::Left | Self::Up => SplitSide::First,
            Self::Right | Self::Down => SplitSide::Second,
        }
    }
}

/// One of the two sides of a split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitSide {
    /// The left or top side.
    First,
    /// The right or bottom side.
    Second,
}

impl SplitSide {
    const fn opposite(self) -> Self {
        match self {
            Self::First => Self::Second,
            Self::Second => Self::First,
        }
    }
}

/// What a move or a stack did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveOutcome {
    /// The arrangement changed.
    Moved,
    /// The pane is already at that edge of the tab; nothing changed.
    AtEdge,
    /// The tree holds one pane; nothing changed.
    OnlyPane,
}

/// The other direction of split.
const fn across(direction: SplitDirection) -> SplitDirection {
    match direction {
        SplitDirection::Horizontal => SplitDirection::Vertical,
        SplitDirection::Vertical => SplitDirection::Horizontal,
    }
}

/// One split on the way from the root down to the moving pane.
#[derive(Clone, Copy)]
struct Step<'a> {
    direction: SplitDirection,
    ratio: f32,
    first: &'a PaneNode,
    second: &'a PaneNode,
    /// The side the moving pane is on.
    side: SplitSide,
}

impl<'a> Step<'a> {
    const fn child(&self, side: SplitSide) -> &'a PaneNode {
        match side {
            SplitSide::First => self.first,
            SplitSide::Second => self.second,
        }
    }
}

/// Names a node by its first and last leaf. No node below it holds both, so
/// the name still finds it after the moving pane has been taken out elsewhere.
#[derive(Debug, Clone, Copy)]
struct Anchor {
    first: PaneId,
    last: PaneId,
}

/// Where a pane taken out of the tree is put back.
#[derive(Debug, Clone, Copy)]
struct Landing {
    /// The node to share a slot with; `None` is the whole tree.
    beside: Option<Anchor>,
    /// The direction of the new split.
    direction: SplitDirection,
    /// The side of the new split the pane takes.
    side: SplitSide,
}

/// The change an operation has decided on, holding no borrow of the tree.
#[derive(Debug, Clone, Copy)]
enum Plan {
    Stay,
    Swap(PaneId),
    Land(Landing),
}

impl PaneNode {
    /// Fill `path` with the splits from this node down to `id`. Returns whether
    /// `id` is in this subtree.
    fn path_to<'a>(&'a self, id: PaneId, path: &mut Vec<Step<'a>>) -> bool {
        match self {
            Self::Leaf(pane) => pane.id == id,
            Self::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                let side = if first.contains(id) {
                    SplitSide::First
                } else if second.contains(id) {
                    SplitSide::Second
                } else {
                    return false;
                };
                let step = Step {
                    direction: *direction,
                    ratio: *ratio,
                    first,
                    second,
                    side,
                };
                path.push(step);
                step.child(side).path_to(id, path)
            }
        }
    }

    /// The first leaf other than `without`.
    fn first_leaf_but(&self, without: PaneId) -> Option<PaneId> {
        match self {
            Self::Leaf(pane) => (pane.id != without).then_some(pane.id),
            Self::Split { first, second, .. } => first
                .first_leaf_but(without)
                .or_else(|| second.first_leaf_but(without)),
        }
    }

    /// The last leaf other than `without`.
    fn last_leaf_but(&self, without: PaneId) -> Option<PaneId> {
        match self {
            Self::Leaf(pane) => (pane.id != without).then_some(pane.id),
            Self::Split { first, second, .. } => second
                .last_leaf_but(without)
                .or_else(|| first.last_leaf_but(without)),
        }
    }

    /// The name of what is left of this node once `without` is taken out.
    fn anchor_but(&self, without: PaneId) -> Option<Anchor> {
        Some(Anchor {
            first: self.first_leaf_but(without)?,
            last: self.last_leaf_but(without)?,
        })
    }

    fn holds(&self, anchor: Anchor) -> bool {
        self.contains(anchor.first) && self.contains(anchor.last)
    }

    /// Give the node `landing` names, and `pane`, half each of that node's
    /// slot. Every path through here places `pane`, so it cannot be lost.
    fn land(self, landing: Landing, pane: Box<Pane>) -> Self {
        match (self, landing.beside) {
            (
                Self::Split {
                    direction,
                    ratio,
                    first,
                    second,
                },
                Some(anchor),
            ) if first.holds(anchor) => Self::Split {
                direction,
                ratio,
                first: Box::new(first.land(landing, pane)),
                second,
            },
            (
                Self::Split {
                    direction,
                    ratio,
                    first,
                    second,
                },
                Some(anchor),
            ) if second.holds(anchor) => Self::Split {
                direction,
                ratio,
                first,
                second: Box::new(second.land(landing, pane)),
            },
            (node, _) => {
                let node = Box::new(node);
                let leaf = Box::new(Self::Leaf(pane));
                let (first, second) = match landing.side {
                    SplitSide::First => (leaf, node),
                    SplitSide::Second => (node, leaf),
                };
                Self::Split {
                    direction: landing.direction,
                    ratio: 0.5,
                    first,
                    second,
                }
            }
        }
    }
}

/// Where the run of `direction` splits that ends just above `end` begins.
fn run_start(path: &[Step<'_>], end: usize, direction: SplitDirection) -> usize {
    path[..end]
        .iter()
        .rposition(|step| step.direction != direction)
        .map_or(0, |other| other + 1)
}

/// The item next to the moving one on the `toward` side, where `run` is the
/// run's splits from its top down to the moving item.
fn next_item<'a>(run: &[Step<'a>], toward: SplitSide) -> Option<&'a PaneNode> {
    let step = run.iter().rev().find(|step| step.side != toward)?;
    Some(nearest_item(step.child(toward), step.direction, toward))
}

/// The item of `node`'s run that faces the pane coming from the side opposite
/// `toward`.
fn nearest_item(node: &PaneNode, run: SplitDirection, toward: SplitSide) -> &PaneNode {
    match node {
        PaneNode::Split {
            direction,
            first,
            second,
            ..
        } if *direction == run => {
            let near = match toward.opposite() {
                SplitSide::First => first,
                SplitSide::Second => second,
            };
            nearest_item(near, run, toward)
        }
        _ => node,
    }
}

/// The start and length, as fractions of the whole tab, of the node below
/// `path`, measured along the axis that `direction` splits divide.
///
/// Worked out from the stored ratios: laid-out rectangles are rounded to whole
/// pixels, which would make the answer depend on the window size.
fn span(path: &[Step<'_>], direction: SplitDirection) -> (f64, f64) {
    path.iter().filter(|step| step.direction == direction).fold(
        (0.0, 1.0),
        |(start, length), step| {
            let ratio = f64::from(step.ratio);
            match step.side {
                SplitSide::First => (start, length * ratio),
                SplitSide::Second => (length.mul_add(ratio, start), length * (1.0 - ratio)),
            }
        },
    )
}

/// Choose where a pane whose center is at `center` lands on entering the run of
/// `run` splits that `node` heads: beside which item, and on which side of it.
fn enter(
    node: &PaneNode,
    run: SplitDirection,
    start: f64,
    length: f64,
    center: f64,
) -> (&PaneNode, SplitSide) {
    match node {
        PaneNode::Split {
            direction,
            ratio,
            first,
            second,
        } if *direction == run => {
            let ratio = f64::from(*ratio);
            let edge = length.mul_add(ratio, start);
            // Compared exactly, here and against the item's center below: a
            // tolerance would only move the boundary and make new ties at its
            // own ends. A tie goes down or right.
            if center < edge {
                enter(first, run, start, length * ratio, center)
            } else {
                enter(second, run, edge, length * (1.0 - ratio), center)
            }
        }
        _ => {
            let side = if center < length.mul_add(0.5, start) {
                SplitSide::First
            } else {
                SplitSide::Second
            };
            (node, side)
        }
    }
}

/// Decide what moving `id`, found below `path`, does.
fn plan_move(path: &[Step<'_>], id: PaneId, direction: MoveDirection) -> Result<Plan, PaneError> {
    let axis = direction.axis();
    let toward = direction.toward();
    let depth = path.len();

    // The run on the move's axis that the pane is itself an item of, if its
    // parent split is one; `top` is where that run begins.
    let top = run_start(path, depth, axis);
    if top < depth {
        if let Some(next) = next_item(&path[top..], toward) {
            return match next {
                PaneNode::Leaf(other) => Ok(Plan::Swap(other.id)),
                PaneNode::Split { .. } => plan_enter(path, id, next, top, axis),
            };
        }
        if top == 0 {
            return Ok(Plan::Stay);
        }
    }

    // Climb to the nearest run on the move's axis above.
    let Some(above) = path[..top].iter().rposition(|step| step.direction == axis) else {
        return Ok(Plan::Land(Landing {
            beside: None,
            direction: axis,
            side: toward,
        }));
    };
    let start = run_start(path, above + 1, axis);
    match next_item(&path[start..=above], toward) {
        Some(next @ PaneNode::Leaf(_)) => Ok(Plan::Land(Landing {
            beside: next.anchor_but(id),
            direction: axis,
            side: toward.opposite(),
        })),
        Some(next) => plan_enter(path, id, next, above, axis),
        None => {
            let item = path[above].child(path[above].side);
            Ok(Plan::Land(Landing {
                beside: Some(item.anchor_but(id).ok_or(PaneError::InvalidState)?),
                direction: axis,
                side: toward,
            }))
        }
    }
}

/// Decide where `id` lands inside `item`, a split of the other direction.
///
/// `level` is the index in `path` of a split in the run on `axis` that holds
/// `item`: below it, only splits on `axis` lead to `item`, so both cover the
/// same span across that axis.
fn plan_enter(
    path: &[Step<'_>],
    id: PaneId,
    item: &PaneNode,
    level: usize,
    axis: SplitDirection,
) -> Result<Plan, PaneError> {
    let run = across(axis);
    let (pane_start, pane_length) = span(path, run);
    let (start, length) = span(&path[..level], run);
    let center = pane_length.mul_add(0.5, pane_start);
    let (beside, side) = enter(item, run, start, length, center);
    Ok(Plan::Land(Landing {
        beside: Some(beside.anchor_but(id).ok_or(PaneError::InvalidState)?),
        direction: run,
        side,
    }))
}

/// Decide what stacking `id`, found below `path`, with its neighbor does.
fn plan_stack(path: &[Step<'_>], id: PaneId) -> Result<Plan, PaneError> {
    let parent = path.last().ok_or(PaneError::InvalidState)?;
    let run = &path[run_start(path, path.len(), parent.direction)..];

    // The two keep their order.
    let (neighbor, side) = next_item(run, SplitSide::Second)
        .map(|item| (item, SplitSide::First))
        .or_else(|| next_item(run, SplitSide::First).map(|item| (item, SplitSide::Second)))
        .ok_or(PaneError::InvalidState)?;

    Ok(Plan::Land(Landing {
        beside: Some(neighbor.anchor_but(id).ok_or(PaneError::InvalidState)?),
        direction: across(parent.direction),
        side,
    }))
}

impl PaneTree {
    /// Move the pane `id` one step in `direction`.
    ///
    /// Beside a pane in the same run the two swap, and sizes stay with the
    /// slots. A neighbor that is a split is entered one level deep, next to the
    /// item level with the moving pane's center. With no neighbor in its own
    /// run the pane climbs to the next split on the move's axis, or becomes one
    /// side of a new root split.
    ///
    /// # Errors
    ///
    /// The tree is unchanged in every error case.
    ///
    /// - [`PaneError::NotFound`] if `id` does not exist.
    /// - [`PaneError::InvalidState`] if the tree is empty or inconsistent
    ///   (bug).
    pub fn move_pane(
        &mut self,
        id: PaneId,
        direction: MoveDirection,
    ) -> Result<MoveOutcome, PaneError> {
        self.rearrange(id, |path| plan_move(path, id, direction))
    }

    /// Take the pane `id` out of its run and split the next item of that run,
    /// or the previous one if there is no next, in the other direction with it.
    /// The two keep their order.
    ///
    /// # Errors
    ///
    /// As [`Self::move_pane`].
    pub fn stack_with_neighbor(&mut self, id: PaneId) -> Result<MoveOutcome, PaneError> {
        self.rearrange(id, |path| plan_stack(path, id))
    }

    /// Plan a change to where `id` sits, then make it.
    fn rearrange(
        &mut self,
        id: PaneId,
        plan: impl FnOnce(&[Step<'_>]) -> Result<Plan, PaneError>,
    ) -> Result<MoveOutcome, PaneError> {
        let mut path = Vec::new();
        if !self.root()?.path_to(id, &mut path) {
            return Err(PaneError::NotFound(id));
        }
        if path.is_empty() {
            return Ok(MoveOutcome::OnlyPane);
        }

        match plan(&path)? {
            Plan::Stay => return Ok(MoveOutcome::AtEdge),
            Plan::Swap(other) => self.swap_panes(id, other)?,
            Plan::Land(landing) => self.relocate(id, landing)?,
        }
        Ok(MoveOutcome::Moved)
    }

    /// Exchange two panes, leaving every split as it is.
    fn swap_panes(&mut self, one: PaneId, other: PaneId) -> Result<(), PaneError> {
        let mut panes = Vec::new();
        self.root_mut()?.collect_panes_mut(&mut panes);
        let (mut first, mut second) = (None, None);
        for pane in panes {
            if pane.id == one {
                first = Some(pane);
            } else if pane.id == other {
                second = Some(pane);
            }
        }
        let (Some(first), Some(second)) = (first, second) else {
            return Err(PaneError::InvalidState);
        };
        std::mem::swap(first, second);
        Ok(())
    }

    /// Take the pane `id` out of the tree and put it back at `landing`.
    fn relocate(&mut self, id: PaneId, landing: Landing) -> Result<(), PaneError> {
        match self.take_root()?.close(id) {
            Ok((rest, pane)) => {
                self.root = Some(rest.land(landing, Box::new(pane)));
                Ok(())
            }
            Err(unchanged) => {
                self.root = Some(unchanged);
                Err(PaneError::InvalidState)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use freminal_common::geometry::{Rect, point};

    use super::super::{MAX_SPLIT_RATIO, MIN_SPLIT_RATIO};
    use super::*;
    use crate::gui::app_impl::window_bench::detached_pane;

    const ALL_MOVES: [MoveDirection; 4] = [
        MoveDirection::Left,
        MoveDirection::Down,
        MoveDirection::Up,
        MoveDirection::Right,
    ];

    /// The id of the pane written as `name`.
    fn id(name: char) -> PaneId {
        PaneId(u64::from(u32::from(name)))
    }

    fn name(id: PaneId) -> char {
        u32::try_from(id.0).ok().and_then(char::from_u32).unwrap()
    }

    fn leaf(pane: char) -> PaneNode {
        PaneNode::Leaf(Box::new(detached_pane(id(pane)).0))
    }

    fn split(direction: SplitDirection, ratio: f32, first: PaneNode, second: PaneNode) -> PaneNode {
        PaneNode::Split {
            direction,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    fn h_at(ratio: f32, first: PaneNode, second: PaneNode) -> PaneNode {
        split(SplitDirection::Horizontal, ratio, first, second)
    }

    fn v_at(ratio: f32, first: PaneNode, second: PaneNode) -> PaneNode {
        split(SplitDirection::Vertical, ratio, first, second)
    }

    fn h(first: PaneNode, second: PaneNode) -> PaneNode {
        h_at(0.5, first, second)
    }

    fn v(first: PaneNode, second: PaneNode) -> PaneNode {
        v_at(0.5, first, second)
    }

    fn tree(root: PaneNode) -> PaneTree {
        PaneTree { root: Some(root) }
    }

    /// The arrangement as `H(A,V(B,C))`, with runs flattened.
    fn shape(tree: &PaneTree) -> String {
        fn items(node: &PaneNode, run: SplitDirection, out: &mut Vec<String>) {
            match node {
                PaneNode::Split {
                    direction,
                    first,
                    second,
                    ..
                } if *direction == run => {
                    items(first, run, out);
                    items(second, run, out);
                }
                _ => out.push(node_shape(node)),
            }
        }
        fn node_shape(node: &PaneNode) -> String {
            match node {
                PaneNode::Leaf(pane) => name(pane.id).to_string(),
                PaneNode::Split { direction, .. } => {
                    let mut parts = Vec::new();
                    items(node, *direction, &mut parts);
                    let letter = match direction {
                        SplitDirection::Horizontal => 'H',
                        SplitDirection::Vertical => 'V',
                    };
                    format!("{letter}({})", parts.join(","))
                }
            }
        }
        node_shape(tree.root().unwrap())
    }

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

    fn assert_ratios(tree: &PaneTree, expected: &[f32]) {
        let actual = ratios(tree);
        assert_eq!(actual.len(), expected.len(), "{actual:?}");
        for (got, want) in actual.iter().zip(expected) {
            assert!((got - want).abs() < 1e-6, "{actual:?} != {expected:?}");
        }
    }

    /// The width and height of `pane` in an 800 by 800 tab.
    fn size(tree: &PaneTree, pane: char) -> (f32, f32) {
        let rect = Rect::from_min_max(point(0.0, 0.0), point(800.0, 800.0));
        let layout = tree.layout(rect).unwrap();
        let (_, rect) = layout.iter().find(|(found, _)| *found == id(pane)).unwrap();
        (rect.width(), rect.height())
    }

    fn assert_size(tree: &PaneTree, pane: char, width: f32, height: f32) {
        let (got_width, got_height) = size(tree, pane);
        assert!(
            (got_width - width).abs() < 0.01 && (got_height - height).abs() < 0.01,
            "{pane} is {got_width} by {got_height}, not {width} by {height}"
        );
    }

    /// Move `pane` and check the outcome is "moved" and the arrangement is
    /// `expected`.
    fn moved(root: PaneNode, pane: char, direction: MoveDirection, expected: &str) -> PaneTree {
        let mut tree = tree(root);
        let before = shape(&tree);
        assert_eq!(
            tree.move_pane(id(pane), direction).unwrap(),
            MoveOutcome::Moved,
            "{pane} {direction:?} in {before}"
        );
        assert_eq!(shape(&tree), expected, "{pane} {direction:?} in {before}");
        tree
    }

    fn stacked(tree: &mut PaneTree, pane: char, expected: &str) {
        let before = shape(tree);
        assert_eq!(
            tree.stack_with_neighbor(id(pane)).unwrap(),
            MoveOutcome::Moved
        );
        assert_eq!(shape(tree), expected, "stack {pane} in {before}");
    }

    #[test]
    fn each_direction_has_its_axis_and_side() {
        use MoveDirection::{Down, Left, Right, Up};
        use SplitDirection::{Horizontal, Vertical};
        for (direction, axis, side) in [
            (Left, Horizontal, SplitSide::First),
            (Right, Horizontal, SplitSide::Second),
            (Up, Vertical, SplitSide::First),
            (Down, Vertical, SplitSide::Second),
        ] {
            assert_eq!(direction.axis(), axis, "{direction:?}");
            assert_eq!(direction.toward(), side, "{direction:?}");
        }
    }

    #[test]
    fn a_tree_of_one_pane_has_nowhere_to_move_it() {
        let mut tree = tree(leaf('A'));
        for direction in ALL_MOVES {
            assert_eq!(
                tree.move_pane(id('A'), direction).unwrap(),
                MoveOutcome::OnlyPane
            );
        }
        assert_eq!(
            tree.stack_with_neighbor(id('A')).unwrap(),
            MoveOutcome::OnlyPane
        );
        assert_eq!(shape(&tree), "A");
    }

    #[test]
    fn a_neighboring_pane_is_swapped_and_sizes_stay_with_the_slots() {
        let root = || h_at(0.3, leaf('A'), h_at(0.6, leaf('B'), leaf('C')));
        let untouched = ratios(&self::tree(root()));
        let mut tree = moved(root(), 'B', MoveDirection::Right, "H(A,C,B)");
        assert_eq!(ratios(&tree), untouched);

        assert_eq!(
            tree.move_pane(id('B'), MoveDirection::Left).unwrap(),
            MoveOutcome::Moved
        );
        assert_eq!(shape(&tree), "H(A,B,C)");
        assert_eq!(ratios(&tree), untouched);

        moved(root(), 'B', MoveDirection::Left, "H(B,A,C)");
        moved(v(leaf('A'), leaf('B')), 'A', MoveDirection::Down, "V(B,A)");
        moved(v(leaf('A'), leaf('B')), 'B', MoveDirection::Up, "V(B,A)");
    }

    #[test]
    fn the_outer_edge_of_the_root_run_stops_a_move() {
        for (root, pane, direction) in [
            (h(leaf('A'), leaf('B')), 'A', MoveDirection::Left),
            (
                h(h(leaf('A'), leaf('B')), leaf('C')),
                'C',
                MoveDirection::Right,
            ),
            (v(leaf('A'), leaf('B')), 'A', MoveDirection::Up),
            (
                v(leaf('A'), v(leaf('B'), leaf('C'))),
                'C',
                MoveDirection::Down,
            ),
        ] {
            let mut tree = tree(root);
            let before = (shape(&tree), ratios(&tree));
            assert_eq!(
                tree.move_pane(id(pane), direction).unwrap(),
                MoveOutcome::AtEdge,
                "{pane} {direction:?} in {}",
                before.0
            );
            assert_eq!((shape(&tree), ratios(&tree)), before);
        }
    }

    #[test]
    fn the_end_of_an_inner_run_climbs_to_the_next_one() {
        moved(
            h(v(h(leaf('A'), leaf('B')), leaf('C')), leaf('D')),
            'B',
            MoveDirection::Right,
            "H(V(A,C),B,D)",
        );
    }

    #[test]
    fn climbing_to_a_neighboring_pane_lands_between_it_and_where_the_pane_was() {
        let tree = moved(
            h_at(0.3, v_at(0.7, leaf('A'), leaf('B')), leaf('C')),
            'A',
            MoveDirection::Right,
            "H(B,A,C)",
        );
        // B takes the slot the split left; A and C halve C's.
        assert_ratios(&tree, &[0.3, 0.5]);

        moved(
            h(leaf('C'), v(leaf('A'), leaf('B'))),
            'A',
            MoveDirection::Left,
            "H(C,A,B)",
        );
        moved(
            v(h(leaf('A'), leaf('B')), leaf('C')),
            'B',
            MoveDirection::Down,
            "V(A,B,C)",
        );
    }

    #[test]
    fn climbing_to_a_neighboring_split_enters_it() {
        // A's center is level with C's, so A lands after C.
        let tree = moved(
            h_at(0.3, v(leaf('A'), leaf('B')), v(leaf('C'), leaf('D'))),
            'A',
            MoveDirection::Right,
            "H(B,V(C,A,D))",
        );
        assert_ratios(&tree, &[0.3, 0.5, 0.5]);
    }

    #[test]
    fn climbing_to_a_run_with_no_next_item_lands_at_its_end() {
        let tree = moved(
            h_at(0.3, leaf('D'), v_at(0.7, leaf('A'), leaf('B'))),
            'B',
            MoveDirection::Right,
            "H(D,A,B)",
        );
        assert_ratios(&tree, &[0.3, 0.5]);

        moved(
            h(v(leaf('A'), leaf('B')), leaf('D')),
            'A',
            MoveDirection::Left,
            "H(A,B,D)",
        );
        moved(
            h(leaf('D'), v(leaf('A'), h(leaf('B'), leaf('C')))),
            'C',
            MoveDirection::Right,
            "H(D,V(A,B),C)",
        );
    }

    #[test]
    fn a_move_climbs_only_once() {
        // B reaches the end of the run holding V(A,B); it stays there instead
        // of going on to the root run, where F is.
        moved(
            h(
                v(h(leaf('D'), v(leaf('A'), leaf('B'))), leaf('E')),
                leaf('F'),
            ),
            'B',
            MoveDirection::Right,
            "H(V(H(D,A,B),E),F)",
        );
    }

    #[test]
    fn with_no_split_on_the_axis_the_pane_becomes_one_side_of_a_new_root() {
        let tree = moved(
            v_at(0.3, leaf('A'), leaf('B')),
            'B',
            MoveDirection::Left,
            "H(B,A)",
        );
        assert_ratios(&tree, &[0.5]);
        moved(v(leaf('A'), leaf('B')), 'A', MoveDirection::Right, "H(B,A)");
        moved(h(leaf('A'), leaf('B')), 'B', MoveDirection::Up, "V(B,A)");
        moved(h(leaf('A'), leaf('B')), 'A', MoveDirection::Down, "V(B,A)");
        moved(
            v(leaf('A'), h(leaf('B'), leaf('C'))),
            'C',
            MoveDirection::Right,
            "H(V(A,B),C)",
        );
    }

    #[test]
    fn a_neighboring_split_is_entered_before_an_item_from_its_first_half() {
        // A's center, at 0.25, is above the center of B, at 0.4.
        let tree = moved(
            h(v(leaf('A'), leaf('D')), v_at(0.8, leaf('B'), leaf('C'))),
            'A',
            MoveDirection::Right,
            "H(D,V(A,B,C))",
        );
        assert_ratios(&tree, &[0.5, 0.8, 0.5]);
    }

    #[test]
    fn a_neighboring_split_is_entered_after_an_item_from_its_second_half() {
        // A's center, at 0.25, is below the center of B, at 0.2.
        let tree = moved(
            h(v(leaf('A'), leaf('D')), v_at(0.4, leaf('B'), leaf('C'))),
            'A',
            MoveDirection::Right,
            "H(D,V(B,A,C))",
        );
        assert_ratios(&tree, &[0.5, 0.4, 0.5]);
    }

    #[test]
    fn a_center_level_with_an_items_center_lands_after_it() {
        let tree = moved(
            h(v(leaf('A'), leaf('D')), v(leaf('B'), leaf('C'))),
            'A',
            MoveDirection::Right,
            "H(D,V(B,A,C))",
        );
        assert_size(&tree, 'B', 400.0, 200.0);
        assert_size(&tree, 'A', 400.0, 200.0);
        assert_size(&tree, 'C', 400.0, 400.0);
    }

    #[test]
    fn a_center_on_the_edge_between_two_items_lands_before_the_lower_or_right_one() {
        let tree = moved(
            h(leaf('A'), v(leaf('B'), leaf('C'))),
            'A',
            MoveDirection::Right,
            "V(B,A,C)",
        );
        assert_size(&tree, 'B', 800.0, 400.0);
        assert_size(&tree, 'A', 800.0, 200.0);
        assert_size(&tree, 'C', 800.0, 200.0);

        let tree = moved(
            v(leaf('A'), h(leaf('B'), leaf('C'))),
            'A',
            MoveDirection::Down,
            "H(B,A,C)",
        );
        assert_size(&tree, 'B', 400.0, 800.0);
        assert_size(&tree, 'A', 200.0, 800.0);
        assert_size(&tree, 'C', 200.0, 800.0);
    }

    #[test]
    fn an_item_that_is_a_split_is_landed_beside_and_not_entered() {
        moved(
            h(leaf('A'), v_at(0.8, h(leaf('B'), leaf('C')), leaf('D'))),
            'A',
            MoveDirection::Right,
            "V(H(B,C),A,D)",
        );
        moved(
            h(leaf('A'), v_at(0.2, leaf('D'), h(leaf('B'), leaf('C')))),
            'A',
            MoveDirection::Right,
            "V(D,A,H(B,C))",
        );
    }

    #[test]
    fn a_split_that_covers_part_of_the_tab_is_entered_level_with_the_pane() {
        moved(
            v(leaf('X'), h(leaf('A'), v(leaf('B'), leaf('C')))),
            'A',
            MoveDirection::Right,
            "V(X,B,A,C)",
        );
        moved(
            h_at(
                0.6,
                leaf('X'),
                v(leaf('A'), h_at(0.3, leaf('B'), leaf('C'))),
            ),
            'A',
            MoveDirection::Down,
            "H(X,B,A,C)",
        );
    }

    #[test]
    fn a_split_is_entered_from_the_side_the_pane_comes_from() {
        moved(
            h(v(leaf('B'), leaf('C')), leaf('A')),
            'A',
            MoveDirection::Left,
            "V(B,A,C)",
        );
        moved(
            v(h(leaf('B'), leaf('C')), leaf('A')),
            'A',
            MoveDirection::Up,
            "H(B,A,C)",
        );
    }

    #[test]
    fn stacking_takes_the_next_item_or_else_the_previous_one() {
        let mut row = tree(h(h(leaf('A'), leaf('B')), h(leaf('C'), leaf('D'))));
        stacked(&mut row, 'C', "H(A,B,V(C,D))");

        let mut end = tree(h(leaf('A'), h(leaf('B'), leaf('C'))));
        stacked(&mut end, 'C', "H(A,V(B,C))");

        for pane in ['A', 'B'] {
            stacked(&mut tree(h(leaf('A'), leaf('B'))), pane, "V(A,B)");
            stacked(&mut tree(v(leaf('A'), leaf('B'))), pane, "H(A,B)");
        }
    }

    #[test]
    fn stacking_onto_a_split_takes_half_of_it() {
        let mut tree = tree(h(leaf('A'), v(leaf('B'), leaf('C'))));
        stacked(&mut tree, 'A', "V(A,B,C)");
        assert_size(&tree, 'A', 800.0, 400.0);
        assert_size(&tree, 'B', 800.0, 200.0);
        assert_size(&tree, 'C', 800.0, 200.0);
    }

    #[test]
    fn a_two_by_two_grid_is_reached_from_a_row_of_four() {
        let mut tree = tree(h(leaf('A'), h(leaf('B'), h(leaf('C'), leaf('D')))));
        stacked(&mut tree, 'C', "H(A,B,V(C,D))");
        stacked(&mut tree, 'A', "H(V(A,B),V(C,D))");
    }

    #[test]
    fn a_pane_that_is_not_there_changes_nothing() {
        for root in [leaf('A'), h_at(0.3, leaf('A'), leaf('B'))] {
            let mut tree = tree(root);
            let before = (shape(&tree), ratios(&tree));
            for direction in ALL_MOVES {
                let err = tree.move_pane(id('Z'), direction).unwrap_err();
                assert!(matches!(err, PaneError::NotFound(found) if found == id('Z')));
            }
            let err = tree.stack_with_neighbor(id('Z')).unwrap_err();
            assert!(matches!(err, PaneError::NotFound(found) if found == id('Z')));
            assert_eq!((shape(&tree), ratios(&tree)), before);
        }
    }

    // ── Every tree of up to four panes ───────────────────────────────

    /// A tree without panes in it, so that it can be built more than once.
    #[derive(Debug, Clone)]
    enum Spec {
        Leaf(char),
        Split(SplitDirection, Box<Self>, Box<Self>),
    }

    /// Every tree whose leaves read `panes` in order.
    fn specs(panes: &[char]) -> Vec<Spec> {
        if let [only] = panes {
            return vec![Spec::Leaf(*only)];
        }
        let mut out = Vec::new();
        for cut in 1..panes.len() {
            for first in specs(&panes[..cut]) {
                for second in specs(&panes[cut..]) {
                    for direction in [SplitDirection::Horizontal, SplitDirection::Vertical] {
                        out.push(Spec::Split(
                            direction,
                            Box::new(first.clone()),
                            Box::new(second.clone()),
                        ));
                    }
                }
            }
        }
        out
    }

    fn all_specs() -> Vec<(&'static [char], Spec)> {
        let panes: &[char] = &['A', 'B', 'C', 'D'];
        (1..=panes.len())
            .flat_map(|count| {
                specs(&panes[..count])
                    .into_iter()
                    .map(move |spec| (&panes[..count], spec))
            })
            .collect()
    }

    /// The share of the tab each pane is given, so that every nesting of a run
    /// can be given the same visible sizes. The values are unrelated enough
    /// that no center falls on an edge or on another center.
    fn weight(spec: &Spec) -> f32 {
        match spec {
            Spec::Leaf('A') => 7.0,
            Spec::Leaf('B') => 11.0,
            Spec::Leaf('C') => 13.0,
            Spec::Leaf(_) => 17.0,
            Spec::Split(_, first, second) => weight(first) + weight(second),
        }
    }

    /// How a `Spec` is given ratios.
    #[derive(Debug, Clone, Copy)]
    enum Sizing {
        Even,
        Weighted,
    }

    fn build(spec: &Spec, sizing: Sizing) -> PaneNode {
        match spec {
            Spec::Leaf(pane) => leaf(*pane),
            Spec::Split(direction, first, second) => {
                let ratio = match sizing {
                    Sizing::Even => 0.5,
                    Sizing::Weighted => weight(first) / weight(spec),
                };
                split(
                    *direction,
                    ratio,
                    build(first, sizing),
                    build(second, sizing),
                )
            }
        }
    }

    /// One of the five operations.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum Op {
        Move(u8),
        Stack,
    }

    fn all_ops() -> [Op; 5] {
        [
            Op::Move(0),
            Op::Move(1),
            Op::Move(2),
            Op::Move(3),
            Op::Stack,
        ]
    }

    fn apply(tree: &mut PaneTree, pane: char, op: Op) -> MoveOutcome {
        match op {
            Op::Move(index) => tree
                .move_pane(id(pane), ALL_MOVES[usize::from(index)])
                .unwrap(),
            Op::Stack => tree.stack_with_neighbor(id(pane)).unwrap(),
        }
    }

    #[test]
    fn no_operation_loses_or_duplicates_a_pane_and_moved_means_it_changed() {
        for (panes, spec) in all_specs() {
            for sizing in [Sizing::Even, Sizing::Weighted] {
                for &pane in panes {
                    for op in all_ops() {
                        let mut tree = tree(build(&spec, sizing));
                        let before = shape(&tree);
                        let outcome = apply(&mut tree, pane, op);
                        let context = format!("{op:?} {pane} in {before}, {sizing:?}");

                        let mut found: Vec<char> = tree
                            .iter_panes()
                            .unwrap()
                            .iter()
                            .map(|pane| name(pane.id))
                            .collect();
                        found.sort_unstable();
                        assert_eq!(found, panes, "{context}");
                        for ratio in ratios(&tree) {
                            assert!(
                                (MIN_SPLIT_RATIO..=MAX_SPLIT_RATIO).contains(&ratio),
                                "{context}: {ratio}"
                            );
                        }
                        assert_eq!(
                            outcome == MoveOutcome::Moved,
                            shape(&tree) != before,
                            "{context}: {outcome:?}, now {}",
                            shape(&tree)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn how_a_run_is_nested_does_not_change_the_arrangement_an_operation_gives() {
        let mut seen: HashMap<(String, char, Op), String> = HashMap::new();
        let mut compared = 0;
        for (panes, spec) in all_specs() {
            for &pane in panes {
                for op in all_ops() {
                    let mut tree = tree(build(&spec, Sizing::Weighted));
                    let before = shape(&tree);
                    apply(&mut tree, pane, op);
                    let after = shape(&tree);
                    if let Some(other) = seen.insert((before.clone(), pane, op), after.clone()) {
                        assert_eq!(after, other, "{op:?} {pane} in {before}");
                        compared += 1;
                    }
                }
            }
        }
        assert!(compared > 0);
    }
}
