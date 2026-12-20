use super::*;
use crate::gui::atlas::GlyphAtlas;
use crate::gui::test_support::ShowHarness;

/// Six rows of every printable ASCII glyph, more than a 64 px atlas holds.
fn busy_page() -> Vec<u8> {
    let mut page = b"\x1b[H\x1b[2J".to_vec();
    for row in 0..6_u8 {
        page.extend(b'!'..=b'~');
        if row < 5 {
            page.extend_from_slice(b"\r\n");
        }
    }
    page
}

/// Rows the atlas had no room for are recorded as never rendered and another
/// frame is requested; once the atlas can hold them, the next frame rebuilds
/// exactly those rows and the record is the snapshot's own again.
#[test]
fn rows_the_atlas_had_no_room_for_are_built_again_on_the_next_frame() {
    let mut harness = ShowHarness::new();
    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(64, 64);
    let snap = harness.feed(&busy_page());

    harness.show_frame(&snap, Vec::new());
    let recorded = harness.cache.last_rendered_row_epochs.clone().unwrap();
    assert!(
        recorded.contains(&RENDERED_NOTHING_EPOCH),
        "no row was marked for another build"
    );
    assert_ne!(
        harness.cache.take_pending_repaint_delay(),
        None,
        "no frame was requested"
    );

    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(1024, 4096);
    harness.show_frame(&snap, Vec::new());
    let settled = harness.cache.last_rendered_row_epochs.clone().unwrap();
    assert_eq!(*settled, *snap.row_epochs, "the rows were not rebuilt");
}

/// An atlas that can never hold the page stops asking for frames: the rows
/// are tried again while that helps, and once a retry does no better the pane
/// goes quiet instead of repainting for ever.
#[test]
fn a_page_that_can_never_fit_stops_requesting_frames() {
    let mut harness = ShowHarness::new();
    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(64, 64);
    let snap = harness.feed(&busy_page());

    let mut requested = Vec::new();
    for _ in 0..6 {
        harness.show_frame(&snap, Vec::new());
        requested.push(harness.cache.take_pending_repaint_delay());
    }
    assert_ne!(requested[0], None, "the first shortfall asked for no retry");
    assert_eq!(
        requested.last(),
        Some(&None),
        "still asking for frames: {requested:?}"
    );
}
