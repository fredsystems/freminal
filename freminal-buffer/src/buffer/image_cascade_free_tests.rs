// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: every way the buffer removes a placement frees the image of a
//! relative child that goes with it.
//!
//! A kitty placement positioned from a parent is deleted when its parent is
//! ("the image is deleted as well"), so a removal that takes the parent frees
//! the child's image once nothing else shows it, whatever its name. The parent
//! itself follows the rule of a delete that does not ask for data to be freed:
//! an image the client cannot name goes with its last placement, a client-named
//! image stays addressable. The paths are row eviction, margin and plain
//! scrolls, a reflow that loses an origin, the sixel and iTerm2 whole deletes,
//! ED 2, ED 3, and removing every placement of an image.

use std::sync::Arc;

use crate::{
    buffer::{Buffer, ReflowRemap, reflow_remap::OldRowMeta},
    image_store::{
        AnimationControl, FIRST_AUTO_IMAGE_ID, ImagePixelFormat, ImageProtocol, ImageSizeMode,
        InlineImage,
    },
    placement_store::{
        Placement, PlacementAnchor, PlacementInstance, PlacementKey, PlacementSize,
        PlacementsGeneration, RowClip,
    },
};
use freminal_common::buffer_states::{
    kitty_graphics::ImageUsageHint, row_number::RowNumber, tchar::TChar,
};

/// The client-named image of the parent placement in every test.
const PARENT: u64 = 7;
/// The client-named image of the child placement in every test.
const CHILD: u64 = 20;
/// An image of another placement, which no removal here touches.
const BYSTANDER: u64 = 30;

fn alt_buf(width: usize, height: usize) -> Buffer {
    let mut buf = Buffer::new(width, height);
    buf.enter_fresh_alternate();
    buf
}

fn one_cell() -> PlacementSize {
    PlacementSize {
        cols: 1,
        rows: 1,
        mode: ImageSizeMode::ExplicitCells,
    }
}

/// Store a one-pixel image under `id`.
fn store_image(buf: &mut Buffer, id: u64) {
    buf.image_store_mut().insert(InlineImage {
        id,
        pixels: Arc::from(vec![0u8; 4]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: 1,
        height_px: 1,
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    });
}

fn is_stored(buf: &Buffer, id: u64) -> bool {
    buf.image_store().contains(id)
}

/// Store image `id` and put a one-cell placement of it of `protocol` at retained
/// row index `row`, column `col`. Returns the placement's instance.
fn put(
    buf: &mut Buffer,
    protocol: ImageProtocol,
    id: u64,
    (row, col): (usize, usize),
) -> PlacementInstance {
    store_image(buf, id);
    let instance = PlacementInstance::new();
    buf.place_image_at(
        id,
        row,
        col,
        one_cell(),
        protocol,
        None,
        None,
        0,
        None,
        instance.get(),
        None,
    );
    buf.placements()
        .iter()
        .find(|p| p.key.image_id == id)
        .expect("the placement was recorded")
        .instance
}

/// Store [`CHILD`] and put a placement of it relative to `parent`.
fn put_child(buf: &mut Buffer, parent: PlacementInstance) -> PlacementInstance {
    store_image(buf, CHILD);
    buf.place_relative_image(Placement {
        key: PlacementKey {
            image_id: CHILD,
            placement_id: 0,
        },
        instance: PlacementInstance::new(),
        protocol: ImageProtocol::Kitty,
        image_number: None,
        anchor: PlacementAnchor::RelativeToPlacement { parent, h: 1, v: 0 },
        size: one_cell(),
        z_index: 0,
        source_crop: None,
        subcell_offset: None,
        clip: RowClip::default(),
        revision: PlacementsGeneration::default(),
    })
    .expect("the parent is stored")
    .instance
}

/// The assertions every path shares: the parent and child placements are gone,
/// the child's image is freed, the parent's client-named image stays, and a
/// bystander is untouched.
#[track_caller]
fn assert_child_image_freed(buf: &Buffer, parent: PlacementInstance, child: PlacementInstance) {
    assert!(buf.placements().get(parent).is_none(), "the parent left");
    assert!(buf.placements().get(child).is_none(), "the child left");
    assert!(
        !is_stored(buf, CHILD),
        "the cascaded child's named image is freed with its parent"
    );
    assert!(
        is_stored(buf, PARENT),
        "the selected parent's named image stays addressable"
    );
    assert!(is_stored(buf, BYSTANDER), "an unrelated image is untouched");
}

#[test]
fn row_eviction_frees_the_image_of_a_child_whose_parent_scrolled_out() {
    let mut buf = Buffer::new(20, 4).with_scrollback_limit(6);
    // Every screen row exists, so a placement can sit on any of them.
    buf.set_cursor_pos(Some(0), Some(3));
    buf.set_cursor_pos(Some(0), Some(0));
    let parent = put(&mut buf, ImageProtocol::Kitty, PARENT, (0, 0));
    let child = put_child(&mut buf, parent);
    let _ = put(&mut buf, ImageProtocol::Kitty, BYSTANDER, (3, 0));

    for _ in 0..40 {
        buf.handle_lf();
        buf.handle_cr();
    }

    assert!(
        buf.placements().get(parent).is_none(),
        "setup: parent evicted"
    );
    assert!(
        buf.placements().get(child).is_none(),
        "setup: child with it"
    );
    assert!(!is_stored(&buf, CHILD), "the child's image is freed");
    assert!(is_stored(&buf, PARENT), "the parent's named image stays");
}

#[test]
fn a_margin_scroll_frees_the_image_of_a_child_whose_parent_left_the_page() {
    let mut buf = alt_buf(10, 6);
    buf.set_scroll_region(2, 4);
    let parent = put(&mut buf, ImageProtocol::Kitty, PARENT, (1, 0));
    let child = put_child(&mut buf, parent);
    let _ = put(&mut buf, ImageProtocol::Kitty, BYSTANDER, (5, 0));
    // The bottom margin: a line feed here scrolls the region up one row, and
    // the parent on the region's first row leaves it.
    buf.set_cursor_pos(Some(0), Some(3));

    buf.handle_lf();

    assert_child_image_freed(&buf, parent, child);
}

#[test]
fn a_plain_scroll_frees_the_image_of_a_child_whose_parent_left_the_top() {
    let mut buf = alt_buf(10, 4);
    let parent = put(&mut buf, ImageProtocol::Kitty, PARENT, (0, 0));
    let child = put_child(&mut buf, parent);
    let _ = put(&mut buf, ImageProtocol::Kitty, BYSTANDER, (3, 0));
    buf.set_cursor_pos(Some(0), Some(3));

    buf.handle_lf();

    assert_child_image_freed(&buf, parent, child);
}

#[test]
fn a_reflow_that_loses_an_origin_frees_the_image_of_the_parents_child() {
    let mut buf = Buffer::new(10, 4);
    buf.set_cursor_pos(Some(0), Some(3));
    buf.set_cursor_pos(Some(0), Some(0));
    let parent = put(&mut buf, ImageProtocol::Kitty, PARENT, (0, 0));
    let child = put_child(&mut buf, parent);
    let _ = put(&mut buf, ImageProtocol::Kitty, BYSTANDER, (3, 0));
    // A reflow whose pre-reflow rows begin at row 3: the parent's origin row 0
    // is outside them, so its origin cell no longer maps, while the
    // bystander's row 3 still does.
    let remap = ReflowRemap::single(
        RowNumber::new(3),
        RowNumber::new(3),
        vec![OldRowMeta {
            line: 0,
            flat_start: 0,
            cells: 0,
        }],
        vec![0],
        vec![0],
    );

    buf.remap_placements(&remap);

    assert_child_image_freed(&buf, parent, child);
}

#[test]
fn a_whole_delete_of_a_sixel_placement_frees_the_image_of_its_relative_child() {
    let mut buf = alt_buf(10, 4);
    // A sixel image's id comes from the terminal's own counter.
    let sixel = FIRST_AUTO_IMAGE_ID + 5;
    let parent = put(&mut buf, ImageProtocol::Sixel, sixel, (0, 0));
    let child = put_child(&mut buf, parent);
    let _ = put(&mut buf, ImageProtocol::Kitty, BYSTANDER, (3, 0));
    buf.set_cursor_pos(Some(0), Some(0));

    buf.insert_text(&[TChar::Ascii(b'x')]);

    assert!(buf.placements().get(parent).is_none(), "the sixel went");
    assert!(buf.placements().get(child).is_none(), "its child with it");
    assert!(
        !is_stored(&buf, sixel),
        "the unnameable sixel image is freed"
    );
    assert!(
        !is_stored(&buf, CHILD),
        "the cascaded child's named image is freed"
    );
    assert!(is_stored(&buf, BYSTANDER));
}

#[test]
fn ed_two_frees_the_image_of_a_child_cleared_with_its_parent() {
    let mut buf = alt_buf(10, 4);
    let parent = put(&mut buf, ImageProtocol::Kitty, PARENT, (1, 0));
    let child = put_child(&mut buf, parent);

    buf.erase_display();

    assert!(buf.placements().get(parent).is_none());
    assert!(buf.placements().get(child).is_none());
    assert!(
        !is_stored(&buf, CHILD),
        "ED 2 frees every image no placement is left for"
    );
    assert!(
        !is_stored(&buf, PARENT),
        "the cleared parent's named image goes too: ED 2 keeps only what is in scrollback"
    );
}

#[test]
fn ed_two_keeps_a_placement_wholly_in_the_scrollback_and_its_image() {
    let mut buf = Buffer::new(10, 4);
    for _ in 0..10 {
        buf.insert_text(&[TChar::Ascii(b'a')]);
        buf.handle_lf();
        buf.handle_cr();
    }
    let first_visible = buf.visible_window_start(0);
    assert!(first_visible > 2, "setup: scrollback exists");
    let parent = put(&mut buf, ImageProtocol::Kitty, PARENT, (0, 0));

    buf.erase_display();

    assert!(
        buf.placements().get(parent).is_some(),
        "it is in scrollback"
    );
    assert!(is_stored(&buf, PARENT));
}

#[test]
fn ed_three_frees_the_image_of_a_child_cleared_with_its_parent() {
    let mut buf = alt_buf(10, 4);
    let parent = put(&mut buf, ImageProtocol::Kitty, PARENT, (1, 0));
    let child = put_child(&mut buf, parent);

    buf.erase_scrollback();

    assert!(buf.placements().get(parent).is_none());
    assert!(buf.placements().get(child).is_none());
    assert!(
        !is_stored(&buf, CHILD),
        "ED 3 frees every image no placement is left for"
    );
    assert!(!is_stored(&buf, PARENT));
}

#[test]
fn removing_the_placements_of_an_image_frees_the_image_of_their_children() {
    let mut buf = alt_buf(10, 4);
    let parent = put(&mut buf, ImageProtocol::Kitty, PARENT, (0, 0));
    let child = put_child(&mut buf, parent);
    let _ = put(&mut buf, ImageProtocol::Kitty, BYSTANDER, (3, 0));

    buf.remove_placements_of_image(PARENT);

    assert_child_image_freed(&buf, parent, child);
}
