//! Bounds tests for `parse_recording_from_bytes`.
//!
//! Every count, length and offset in a `.frec` file is attacker-controlled. Each
//! test here crafts a file whose declared size disagrees with the bytes present
//! and asserts the parser returns a typed [`ParseError`] instead of panicking or
//! asking the allocator for an absurd amount of memory.

#![allow(clippy::expect_used)]

use std::io::Write;

use freminal_terminal_emulator::recording::{
    BLOCK_HEADER_SIZE, EVENT_HEADER_SIZE, EventPayload, EventQueued, EventType,
    FLAG_DEFLATE_BLOCKS, FOOTER_SIZE_V2, FOOTER_SIZE_V3, FREC_MAGIC, FREC_VERSION, FREC_VERSION_V2,
    FrecVersion, HEADER_FIXED_SIZE, MAX_BLOCK_RAW_LEN, MAX_NESTING_DEPTH, PaneNodeSnapshot,
    PaneTreeSnapshot, ParseError, ParseLimits, RecordingEvent, RecordingHealth, RecordingMetadata,
    RecordingSplitDirection, SEEK_INDEX_ENTRY_SIZE, TabSnapshot, TopologySnapshot, WindowSnapshot,
    parse_recording_from_bytes, parse_recording_from_bytes_with_limits, start_recording,
};

fn metadata() -> RecordingMetadata {
    RecordingMetadata {
        freminal_version: "0.13.0".to_string(),
        created_at: 1,
        term: "xterm-256color".to_string(),
        initial_topology: TopologySnapshot { windows: vec![] },
        scrollback_limit: 10,
    }
}

/// Serialise `value` the way the recorder does.
fn pack<T: serde::Serialize>(value: &T) -> Vec<u8> {
    rmp_serde::to_vec_named(value).expect("serialize test value")
}

/// A file assembled from raw parts, so each test can lie about one of them.
struct Frame {
    /// Value written for the header's `metadata_length` field.
    declared_meta_len: u32,
    metadata: Vec<u8>,
    /// Raw bytes between the metadata and the seek index.
    events: Vec<u8>,
    /// Value written for the footer's `seek_index_offset`; `None` means "where the
    /// seek index really starts".
    declared_seek_offset: Option<u64>,
    /// Value written for the seek index's `entry_count`.
    declared_entry_count: u64,
    /// Raw seek index entries following `entry_count`.
    table: Vec<u8>,
}

impl Frame {
    fn valid() -> Self {
        let metadata = pack(&metadata());
        Self {
            declared_meta_len: u32::try_from(metadata.len()).expect("small metadata"),
            metadata,
            events: Vec::new(),
            declared_seek_offset: None,
            declared_entry_count: 0,
            table: Vec::new(),
        }
    }

    fn build(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(FREC_MAGIC);
        out.push(FREC_VERSION_V2);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&self.declared_meta_len.to_le_bytes());
        out.extend_from_slice(&self.metadata);
        out.extend_from_slice(&self.events);

        let real_seek_offset = u64::try_from(out.len()).expect("small file");
        out.extend_from_slice(&self.declared_entry_count.to_le_bytes());
        out.extend_from_slice(&self.table);

        let seek_offset = self.declared_seek_offset.unwrap_or(real_seek_offset);
        out.extend_from_slice(&seek_offset.to_le_bytes());
        out.extend_from_slice(&0_u64.to_le_bytes());
        out.extend_from_slice(&0_u64.to_le_bytes());
        out.extend_from_slice(FREC_MAGIC);
        out
    }
}

/// One event record: header (timestamp, type byte, declared length) plus payload bytes.
fn event_record(declared_payload_len: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0_u64.to_le_bytes());
    out.push(0x01);
    out.extend_from_slice(&declared_payload_len.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn assert_invalid_format(result: Result<impl std::fmt::Debug, ParseError>, expected: &str) {
    match result {
        Err(ParseError::InvalidFormat(message)) => assert!(
            message.contains(expected),
            "expected InvalidFormat containing {expected:?}, got {message:?}"
        ),
        other => panic!("expected InvalidFormat({expected:?}), got {other:?}"),
    }
}

#[test]
fn well_formed_file_still_parses() {
    let mut frame = Frame::valid();
    let payload = pack(&EventPayload::PaneClose { pane_id: 7 });
    frame.events = event_record(u32::try_from(payload.len()).expect("small"), &payload);
    frame.declared_entry_count = 1;
    frame.table = [3_u64.to_le_bytes(), 9_u64.to_le_bytes()].concat();

    let parsed = parse_recording_from_bytes(&frame.build()).expect("valid file parses");
    assert_eq!(parsed.metadata, metadata());
    assert_eq!(parsed.events.len(), 1);
    assert_eq!(parsed.seek_index.len(), 1);
    assert_eq!(parsed.seek_index[0].timestamp_us, 3);
    assert_eq!(parsed.seek_index[0].file_offset, 9);
    assert_eq!(parsed.version, FrecVersion::V2);
    assert_eq!(parsed.dropped_events, 0);
}

#[test]
fn seek_index_entry_count_far_beyond_file_is_rejected() {
    // A fuzz reproducer's count: asked the allocator for 0x2000000000060 bytes.
    let mut frame = Frame::valid();
    frame.declared_entry_count = 0x2000_0000_0006;
    assert_invalid_format(
        parse_recording_from_bytes(&frame.build()),
        "truncated seek index",
    );
}

#[test]
fn seek_index_entry_count_whose_byte_size_overflows_is_rejected() {
    // 2^60 * 16 overflows usize; the old code panicked with `capacity overflow`.
    let mut frame = Frame::valid();
    frame.declared_entry_count = 1 << 60;
    assert_invalid_format(
        parse_recording_from_bytes(&frame.build()),
        "truncated seek index",
    );

    frame.declared_entry_count = u64::MAX;
    assert_invalid_format(
        parse_recording_from_bytes(&frame.build()),
        "truncated seek index",
    );
}

#[test]
fn seek_index_entry_count_one_past_the_table_is_rejected() {
    let mut frame = Frame::valid();
    frame.declared_entry_count = 2;
    frame.table = vec![0; SEEK_INDEX_ENTRY_SIZE];
    assert_invalid_format(
        parse_recording_from_bytes(&frame.build()),
        "truncated seek index",
    );
}

#[test]
fn seek_index_entries_may_fill_the_space_up_to_the_footer_exactly() {
    let mut frame = Frame::valid();
    frame.declared_entry_count = 2;
    frame.table = vec![0; 2 * SEEK_INDEX_ENTRY_SIZE];
    let parsed = parse_recording_from_bytes(&frame.build()).expect("exact fit parses");
    assert_eq!(parsed.seek_index.len(), 2);
}

#[test]
fn seek_index_offset_past_end_of_file_is_rejected_by_the_event_loop() {
    // The event loop runs until `seek_index_offset`, so a huge offset makes it
    // read the seek index and footer as an event header; the footer's 0xFF..
    // bytes become the payload length. (The `checked_add` guard in
    // `parse_seek_index` is defence in depth, unreachable through this API.)
    for offset in [u64::MAX, u64::MAX - 7, u64::MAX - 8] {
        let mut frame = Frame::valid();
        frame.declared_seek_offset = Some(offset);
        assert_invalid_format(
            parse_recording_from_bytes(&frame.build()),
            "truncated event payload",
        );
    }
}

#[test]
fn seek_index_that_starts_inside_the_footer_is_rejected() {
    // One event whose declared payload runs 4 bytes into the seek index area (the
    // payload decoder ignores trailing bytes). The event loop ends at
    // `footer_start - 4`, which is also where the footer claims the seek index
    // starts, so the count field would straddle the footer.
    let mut frame = Frame::valid();
    let payload = pack(&EventPayload::PaneClose { pane_id: 7 });
    let declared = u32::try_from(payload.len() + 4).expect("small");
    frame.events = event_record(declared, &payload);
    let real_seek_offset = HEADER_FIXED_SIZE + frame.metadata.len() + frame.events.len();
    frame.declared_seek_offset = Some(u64::try_from(real_seek_offset + 4).expect("small"));
    assert_invalid_format(
        parse_recording_from_bytes(&frame.build()),
        "seek index overlaps footer",
    );
}

#[test]
fn metadata_length_past_end_of_file_is_rejected() {
    for declared in [u32::MAX, u32::MAX - 12] {
        let mut frame = Frame::valid();
        frame.declared_meta_len = declared;
        assert_invalid_format(
            parse_recording_from_bytes(&frame.build()),
            "metadata length exceeds file size",
        );
    }
}

#[test]
fn event_payload_length_past_end_of_file_is_rejected() {
    let mut frame = Frame::valid();
    let payload = pack(&EventPayload::PaneClose { pane_id: 7 });
    frame.events = event_record(u32::MAX, &payload);
    assert_invalid_format(
        parse_recording_from_bytes(&frame.build()),
        "truncated event payload",
    );
}

#[test]
fn truncated_event_header_is_rejected() {
    // One event whose declared payload swallows all but the last 5 bytes of the
    // file (the payload decoder ignores trailing bytes), and a footer that claims
    // the seek index lies further on. The event loop then wants another record
    // header with only 5 bytes left, which is fewer than EVENT_HEADER_SIZE.
    let mut frame = Frame::valid();
    let payload = pack(&EventPayload::PaneClose { pane_id: 7 });
    // After the events come 8 bytes of entry_count and FOOTER_SIZE_V2 of footer.
    let tail = 8 + FOOTER_SIZE_V2;
    let declared = u32::try_from(payload.len() + tail - (EVENT_HEADER_SIZE - 8)).expect("small");
    frame.events = event_record(declared, &payload);
    frame.declared_seek_offset = Some(u64::MAX);
    assert_invalid_format(
        parse_recording_from_bytes(&frame.build()),
        "truncated event header",
    );
}

#[test]
fn declared_msgpack_lengths_beyond_the_slice_are_rejected_without_allocating() {
    // Each blob declares a 2^32-1 element/byte container but supplies none of it.
    // rmp_serde reads str/bin as borrowed sub-slices and serde caps the
    // preallocation for arrays and maps, so these fail fast with a Deserialize
    // error; this pins that the declared length is never trusted.
    let declared: [(&str, &[u8]); 4] = [
        ("array32", &[0xdd, 0xff, 0xff, 0xff, 0xff]),
        ("map32", &[0xdf, 0xff, 0xff, 0xff, 0xff]),
        ("str32", &[0xdb, 0xff, 0xff, 0xff, 0xff]),
        ("bin32", &[0xc6, 0xff, 0xff, 0xff, 0xff]),
    ];

    for (name, blob) in declared {
        // In the metadata: a bare container instead of the metadata map.
        let mut frame = Frame::valid();
        frame.metadata = blob.to_vec();
        frame.declared_meta_len = u32::try_from(blob.len()).expect("small");
        assert!(
            matches!(
                parse_recording_from_bytes(&frame.build()),
                Err(ParseError::Deserialize(_))
            ),
            "metadata {name}"
        );

        // In an event payload: the externally-tagged `PtyOutput { data }` with `data`
        // replaced by the oversized declaration.
        let mut payload = vec![0x81]; // map(1)
        payload.extend_from_slice(&pack(&"PtyOutput"));
        payload.push(0x82); // map(2)
        payload.extend_from_slice(&pack(&"pane_id"));
        payload.push(0x00);
        payload.extend_from_slice(&pack(&"data"));
        payload.extend_from_slice(blob);

        let mut frame = Frame::valid();
        frame.events = event_record(u32::try_from(payload.len()).expect("small"), &payload);
        assert!(
            matches!(
                parse_recording_from_bytes(&frame.build()),
                Err(ParseError::Deserialize(_))
            ),
            "event payload {name}"
        );
    }
}

#[test]
fn committed_fuzz_regressions_do_not_panic() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("fuzz")
        .join("regressions")
        .join("frec_parse");
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).expect("regressions dir exists") {
        let path = entry.expect("dir entry").path();
        if path.file_name().is_some_and(|n| n == ".gitkeep") {
            continue;
        }
        let bytes = std::fs::read(&path).expect("read reproducer");
        // The point is that this returns at all; the reproducers are all malformed.
        assert!(
            parse_recording_from_bytes(&bytes).is_err(),
            "{} should be rejected",
            path.display()
        );
        seen += 1;
    }
    assert!(seen > 0, "no reproducers found in {}", dir.display());
}

// ---------------------------------------------------------------------------
// v2 fixture written by the v2 writer
// ---------------------------------------------------------------------------

#[test]
fn v2_file_written_by_the_v2_writer_parses() {
    let bytes = include_bytes!("fixtures/frec/v2_written_by_v2_writer.frec");
    let parsed = parse_recording_from_bytes(bytes).expect("fixture parses");

    assert_eq!(parsed.version, FrecVersion::V2);
    assert_eq!(parsed.dropped_events, 0);
    assert_eq!(parsed.metadata, metadata());
    assert_eq!(parsed.total_events, 6);
    assert_eq!(parsed.total_duration_us, 600);
    assert_eq!(parsed.seek_index.len(), 1);

    let expected = vec![
        (
            100,
            EventPayload::PtyOutput {
                pane_id: 0,
                data: b"\x1b[1;32mhello\x1b[0m\r\n".to_vec(),
            },
        ),
        (
            200,
            EventPayload::PtyInput {
                pane_id: 0,
                data: b"ls\r".to_vec(),
            },
        ),
        (
            300,
            EventPayload::PaneResize {
                pane_id: 0,
                cols: 120,
                rows: 40,
            },
        ),
        (
            400,
            EventPayload::KeyboardInput {
                window_id: 0,
                pane_id: 0,
                key_name: "Ctrl+C".to_string(),
                modifiers: 2,
                encoded: vec![3],
            },
        ),
        (
            500,
            EventPayload::MouseMove {
                window_id: 0,
                pane_id: 0,
                x: 10,
                y: 5,
                coalesced_count: 3,
            },
        ),
        (
            600,
            EventPayload::WindowCreate {
                window_id: 1,
                width_px: 800,
                height_px: 600,
                x: 50,
                y: -50,
            },
        ),
    ];
    let actual: Vec<_> = parsed
        .events
        .iter()
        .map(|e| (e.timestamp_us, e.payload.clone()))
        .collect();
    assert_eq!(actual, expected);
}

// ---------------------------------------------------------------------------
// v3 fixture with layout events, written by the v3 writer
// ---------------------------------------------------------------------------

// `fixtures/frec/v3_layout_events.frec` is also what the tests of
// `sequence_decoder.py` read, and they expect its exact contents. After changing
// `layout_fixture_events` or `layout_fixture_metadata`, regenerate it with
//
//   cargo test -p freminal-terminal-emulator --test recording_parse_bounds \
//       regenerate_v3_layout_events_fixture -- --ignored
//
// and update the expected output in `test_sequence_decoder.py`.

fn fixture_leaf(pane_id: u32, cols: u32, rows: u32) -> PaneNodeSnapshot {
    PaneNodeSnapshot::Leaf {
        pane_id,
        cols,
        rows,
        cwd: (pane_id == 0).then(|| "/tmp".to_string()),
        shell: Some("/bin/zsh".to_string()),
        title: "zsh".to_string(),
    }
}

fn fixture_split(
    direction: RecordingSplitDirection,
    ratio: f32,
    first: PaneNodeSnapshot,
    second: PaneNodeSnapshot,
) -> PaneNodeSnapshot {
    PaneNodeSnapshot::Split {
        direction,
        ratio,
        first: Box::new(first),
        second: Box::new(second),
    }
}

const fn fixture_tab(
    tab_id: u32,
    node: PaneNodeSnapshot,
    active_pane: u32,
    zoomed_pane: Option<u32>,
) -> TabSnapshot {
    TabSnapshot {
        tab_id,
        window_id: 0,
        pane_tree: PaneTreeSnapshot { node },
        active_pane,
        zoomed_pane,
    }
}

const fn fixture_window(position: Option<(i32, i32)>, tabs: Vec<TabSnapshot>) -> WindowSnapshot {
    WindowSnapshot {
        window_id: 0,
        position,
        size: (1200, 800),
        tabs,
        active_tab: 0,
    }
}

fn layout_fixture_metadata() -> RecordingMetadata {
    let tab = fixture_tab(0, fixture_leaf(0, 120, 40), 0, None);
    RecordingMetadata {
        initial_topology: TopologySnapshot {
            windows: vec![fixture_window(Some((10, 20)), vec![tab])],
        },
        ..metadata()
    }
}

/// Pane 5 writes before any layout names it, then is split off pane 0, and ends
/// up in a nested tree beside a second tab.
fn layout_fixture_events() -> Vec<RecordingEvent> {
    let two_panes = fixture_split(
        RecordingSplitDirection::Horizontal,
        0.5,
        fixture_leaf(0, 60, 40),
        fixture_leaf(5, 60, 40),
    );
    let three_panes = fixture_split(
        RecordingSplitDirection::Horizontal,
        0.5,
        fixture_leaf(0, 60, 40),
        fixture_split(
            RecordingSplitDirection::Vertical,
            0.25,
            fixture_leaf(5, 60, 10),
            fixture_leaf(6, 60, 30),
        ),
    );
    let payloads = [
        EventPayload::PtyOutput {
            pane_id: 0,
            data: b"\x1b[1mzero\r\n".to_vec(),
        },
        EventPayload::PtyOutput {
            pane_id: 5,
            data: b"early".to_vec(),
        },
        EventPayload::WindowLayout {
            window: fixture_window(Some((10, 20)), vec![fixture_tab(0, two_panes, 5, None)]),
        },
        EventPayload::TerminalReset { pane_id: 0 },
        EventPayload::ScrollbackClear { pane_id: 5 },
        EventPayload::WindowLayout {
            window: fixture_window(
                None,
                vec![
                    fixture_tab(0, three_panes, 5, None),
                    fixture_tab(1, fixture_leaf(7, 120, 40), 7, Some(7)),
                ],
            ),
        },
        EventPayload::PaneClose { pane_id: 6 },
        EventPayload::WindowClose { window_id: 0 },
    ];
    payloads
        .into_iter()
        .zip(1_u64..)
        .map(|(payload, n)| ev(n * 1000, payload))
        .collect()
}

/// Record `layout_fixture_events` to `path` with the real writer.
fn write_layout_fixture(path: &std::path::Path) {
    let events = layout_fixture_events();
    let (handle, mut join) =
        start_recording(path, layout_fixture_metadata(), events.len()).expect("start recording");
    for event in events {
        assert_eq!(handle.try_send(event), EventQueued::Queued);
    }
    drop(handle);
    join.join();
    assert_eq!(join.health(), RecordingHealth::Writing);
}

fn assert_is_layout_fixture(bytes: &[u8]) {
    let parsed = parse_recording_from_bytes(bytes).expect("layout recording parses");
    assert_eq!(parsed.version, FrecVersion::V3);
    assert_eq!(parsed.dropped_events, 0);
    assert_eq!(parsed.metadata, layout_fixture_metadata());
    assert_eq!(parsed.events, layout_fixture_events());
}

#[test]
fn layout_events_written_by_the_writer_parse_back() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("layouts.frec");
    write_layout_fixture(&path);
    assert_is_layout_fixture(&std::fs::read(&path).expect("read recording"));
}

#[test]
fn committed_layout_fixture_holds_the_expected_events() {
    assert_is_layout_fixture(include_bytes!("fixtures/frec/v3_layout_events.frec"));
}

#[test]
#[ignore = "rewrites the committed fixture; run it by name after changing its events"]
fn regenerate_v3_layout_events_fixture() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/frec/v3_layout_events.frec");
    write_layout_fixture(&path);
}

// ---------------------------------------------------------------------------
// v3 builders
// ---------------------------------------------------------------------------

/// One well-formed event record for `event`, with the real type byte.
fn record(event: &RecordingEvent) -> Vec<u8> {
    let payload = pack(&event.payload);
    let mut out = Vec::new();
    out.extend_from_slice(&event.timestamp_us.to_le_bytes());
    out.push(event.payload.event_type().to_u8());
    out.extend_from_slice(&u32::try_from(payload.len()).expect("small").to_le_bytes());
    out.extend_from_slice(&payload);
    out
}

fn zlib(raw: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(raw).expect("compress");
    encoder.finish().expect("finish")
}

/// A block header followed by `stored`, with both lengths chosen by the caller.
fn raw_block(stored_len: u32, raw_len: u32, stored: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&stored_len.to_le_bytes());
    out.extend_from_slice(&raw_len.to_le_bytes());
    out.extend_from_slice(stored);
    out
}

/// A correct block holding `records` (whole event records).
fn block(records: &[u8]) -> Vec<u8> {
    let stored = zlib(records);
    raw_block(
        u32::try_from(stored.len()).expect("small"),
        u32::try_from(records.len()).expect("small"),
        &stored,
    )
}

/// A v3 file: `region` is the bytes between the metadata and the seek index. The seek
/// index is written empty and the footer declares no events, which is only consistent
/// for a region with no blocks; see [`build_v3_full`] and [`consistent_v3`].
fn build_v3(flags: u32, region: &[u8], dropped_events: u64) -> Vec<u8> {
    build_v3_full(flags, region, &[], 0, dropped_events)
}

/// A v3 file with every part chosen by the caller: the seek index `entries` as
/// `(timestamp_us, file_offset)` and the footer's `total_events`.
fn build_v3_full(
    flags: u32,
    region: &[u8],
    entries: &[(u64, u64)],
    total_events: u64,
    dropped_events: u64,
) -> Vec<u8> {
    let metadata = pack(&metadata());
    let mut out = Vec::new();
    out.extend_from_slice(FREC_MAGIC);
    out.push(FREC_VERSION);
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&u32::try_from(metadata.len()).expect("small").to_le_bytes());
    out.extend_from_slice(&metadata);
    out.extend_from_slice(region);

    let seek_offset = u64::try_from(out.len()).expect("small file");
    out.extend_from_slice(&u64::try_from(entries.len()).expect("small").to_le_bytes());
    for (timestamp_us, file_offset) in entries {
        out.extend_from_slice(&timestamp_us.to_le_bytes());
        out.extend_from_slice(&file_offset.to_le_bytes());
    }
    out.extend_from_slice(&seek_offset.to_le_bytes());
    out.extend_from_slice(&0_u64.to_le_bytes());
    out.extend_from_slice(&total_events.to_le_bytes());
    out.extend_from_slice(&dropped_events.to_le_bytes());
    out.extend_from_slice(FREC_MAGIC);
    out
}

/// The event region, seek entries and event total of a file whose blocks hold `groups`
/// of events, one block per group, as the writer would produce them.
struct V3Parts {
    region: Vec<u8>,
    entries: Vec<(u64, u64)>,
    total_events: u64,
}

fn v3_parts(groups: &[Vec<RecordingEvent>]) -> V3Parts {
    let start = HEADER_FIXED_SIZE + pack(&metadata()).len();
    let mut parts = V3Parts {
        region: Vec::new(),
        entries: Vec::new(),
        total_events: 0,
    };
    for group in groups {
        let first = group.first().expect("a block holds at least one event");
        parts.entries.push((
            first.timestamp_us,
            u64::try_from(start + parts.region.len()).expect("small"),
        ));
        parts.region.extend_from_slice(&block(&records(group)));
        parts.total_events += u64::try_from(group.len()).expect("small");
    }
    parts
}

/// A v3 file the way the writer produces it: one block per group, a matching seek
/// index, and the true event total.
fn consistent_v3(groups: &[Vec<RecordingEvent>]) -> Vec<u8> {
    let parts = v3_parts(groups);
    build_v3_full(
        FLAG_DEFLATE_BLOCKS,
        &parts.region,
        &parts.entries,
        parts.total_events,
        0,
    )
}

const fn ev(timestamp_us: u64, payload: EventPayload) -> RecordingEvent {
    RecordingEvent {
        timestamp_us,
        payload,
    }
}

const fn pane_close(timestamp_us: u64, pane_id: u32) -> RecordingEvent {
    ev(timestamp_us, EventPayload::PaneClose { pane_id })
}

fn records(events: &[RecordingEvent]) -> Vec<u8> {
    events.iter().flat_map(record).collect()
}

fn every_event_type() -> Vec<RecordingEvent> {
    let payloads = [first_half_payloads(), second_half_payloads()].concat();
    payloads
        .into_iter()
        .zip(1_u64..)
        .map(|(payload, n)| ev(n * 100, payload))
        .collect()
}

fn first_half_payloads() -> Vec<EventPayload> {
    vec![
        EventPayload::PtyOutput {
            pane_id: 0,
            data: b"\x1b[31mred\x1b[0m".to_vec(),
        },
        EventPayload::PtyInput {
            pane_id: 0,
            data: b"ls\r".to_vec(),
        },
        EventPayload::PaneResize {
            pane_id: 0,
            cols: 120,
            rows: 40,
        },
        EventPayload::WindowResize {
            window_id: 0,
            width_px: 1920,
            height_px: 1080,
        },
        EventPayload::PaneClose { pane_id: 2 },
    ]
}

fn second_half_payloads() -> Vec<EventPayload> {
    vec![
        EventPayload::ThemeChange {
            theme_name: "Catppuccin Mocha".to_string(),
        },
        EventPayload::KeyboardInput {
            window_id: 0,
            pane_id: 0,
            key_name: "Ctrl+C".to_string(),
            modifiers: 2,
            encoded: vec![3],
        },
        EventPayload::MouseMove {
            window_id: 0,
            pane_id: 0,
            x: 10,
            y: 5,
            coalesced_count: 3,
        },
        EventPayload::MouseButton {
            window_id: 0,
            pane_id: 0,
            button: 0,
            pressed: true,
            x: 10,
            y: 5,
        },
        EventPayload::MouseScroll {
            window_id: 0,
            pane_id: 0,
            delta_x: 0.0,
            delta_y: -3.0,
        },
        EventPayload::WindowCreate {
            window_id: 1,
            width_px: 800,
            height_px: 600,
            x: 50,
            y: -50,
        },
        EventPayload::WindowClose { window_id: 1 },
        EventPayload::WindowFocus {
            window_id: 0,
            focused: true,
        },
        EventPayload::ClipboardPaste {
            pane_id: 0,
            data: b"pasted".to_vec(),
        },
        EventPayload::BellEvent {
            pane_id: 0,
            bell_type: 0,
        },
        EventPayload::SelectionEvent {
            pane_id: 0,
            start_row: 0,
            start_col: 0,
            end_row: 0,
            end_col: 10,
            is_block: false,
        },
        EventPayload::WindowMove {
            window_id: 0,
            x: 200,
            y: 300,
        },
        EventPayload::WindowLayout {
            window: split_zoomed_window(),
        },
        EventPayload::TerminalReset { pane_id: 3 },
        EventPayload::ScrollbackClear { pane_id: 4 },
    ]
}

/// A window with one tab split into two panes, the second of them zoomed.
fn split_zoomed_window() -> WindowSnapshot {
    let leaf = |pane_id| {
        Box::new(PaneNodeSnapshot::Leaf {
            pane_id,
            cols: 40,
            rows: 24,
            cwd: None,
            shell: Some("/bin/zsh".to_string()),
            title: "zsh".to_string(),
        })
    };
    WindowSnapshot {
        window_id: 0,
        position: Some((10, -20)),
        size: (800, 600),
        tabs: vec![TabSnapshot {
            tab_id: 0,
            window_id: 0,
            pane_tree: PaneTreeSnapshot {
                node: PaneNodeSnapshot::Split {
                    direction: RecordingSplitDirection::Horizontal,
                    ratio: 0.25,
                    first: leaf(0),
                    second: leaf(1),
                },
            },
            active_pane: 1,
            zoomed_pane: Some(1),
        }],
        active_tab: 0,
    }
}

fn assert_parse_error(
    result: Result<impl std::fmt::Debug, ParseError>,
    matches: impl FnOnce(&ParseError) -> bool,
    what: &str,
) {
    match result {
        Err(err) => assert!(matches(&err), "expected {what}, got {err:?}"),
        Ok(ok) => panic!("expected {what}, got Ok({ok:?})"),
    }
}

// ---------------------------------------------------------------------------
// v3 round trips
// ---------------------------------------------------------------------------

#[test]
fn v3_with_zero_blocks_parses() {
    let parsed = parse_recording_from_bytes(&build_v3(FLAG_DEFLATE_BLOCKS, &[], 0))
        .expect("empty v3 parses");
    assert_eq!(parsed.version, FrecVersion::V3);
    assert_eq!(parsed.metadata, metadata());
    assert_eq!(parsed.events.len(), 0);
    assert_eq!(parsed.seek_index.len(), 0);
    assert_eq!(parsed.dropped_events, 0);
}

#[test]
fn v3_with_one_block_round_trips() {
    let events = vec![pane_close(1, 1), pane_close(2, 2), pane_close(3, 3)];
    let file = consistent_v3(std::slice::from_ref(&events));
    let parsed = parse_recording_from_bytes(&file).expect("parses");
    assert_eq!(parsed.events, events);
    assert_eq!(parsed.total_events, 3);
    assert_eq!(parsed.seek_index.len(), 1);
}

#[test]
fn v3_with_several_blocks_keeps_event_order() {
    let first = vec![pane_close(1, 1), pane_close(2, 2)];
    let second = vec![pane_close(3, 3)];
    let third = vec![pane_close(4, 4), pane_close(5, 5), pane_close(6, 6)];
    let file = consistent_v3(&[first.clone(), second.clone(), third.clone()]);
    let parsed = parse_recording_from_bytes(&file).expect("parses");
    let expected: Vec<_> = [first, second, third].concat();
    assert_eq!(parsed.events, expected);
    assert_eq!(parsed.seek_index.len(), 3);
    assert_eq!(parsed.seek_index[1].timestamp_us, 3);
    assert_eq!(parsed.seek_index[2].timestamp_us, 4);
}

#[test]
fn v3_round_trips_every_event_type() {
    let events = every_event_type();
    assert_eq!(events.len(), 20);
    let file = consistent_v3(std::slice::from_ref(&events));
    let parsed = parse_recording_from_bytes(&file).expect("parses");
    assert_eq!(parsed.events, events);
}

#[test]
fn v3_reads_dropped_events_from_the_footer() {
    let file = build_v3(FLAG_DEFLATE_BLOCKS, &[], 0x0123_4567_89ab_cdef);
    let parsed = parse_recording_from_bytes(&file).expect("parses");
    assert_eq!(parsed.dropped_events, 0x0123_4567_89ab_cdef);
}

// ---------------------------------------------------------------------------
// A pane tree nested too deep
// ---------------------------------------------------------------------------

/// Most nested splits a `WindowLayout` event and the header's topology can hold.
const LAYOUT_SPLITS: usize = 121;
const HEADER_SPLITS: usize = 119;

/// A map header; every map written by hand here has fewer than sixteen entries.
fn map(out: &mut Vec<u8>, entries: u8) {
    out.push(0x80 | entries);
}

fn text(out: &mut Vec<u8>, value: &str) {
    out.extend_from_slice(&pack(&value));
}

/// The `MessagePack` of a window whose one tab nests `depth` splits, each in the
/// first child of the one above. Written byte by byte, because building or
/// serialising such a tree would itself recurse `depth` times.
fn nested_window(out: &mut Vec<u8>, depth: usize) {
    /// A key and a value that is one byte: a small integer or `nil` (0xc0).
    fn field(out: &mut Vec<u8>, key: &str, value: u8) {
        text(out, key);
        out.push(value);
    }
    fn leaf(out: &mut Vec<u8>) {
        map(out, 1);
        text(out, "Leaf");
        map(out, 6);
        field(out, "pane_id", 0);
        field(out, "cols", 80);
        field(out, "rows", 24);
        field(out, "cwd", 0xc0);
        field(out, "shell", 0xc0);
        text(out, "title");
        text(out, "");
    }

    map(out, 5);
    field(out, "window_id", 0);
    field(out, "position", 0xc0);
    text(out, "size");
    out.extend_from_slice(&[0x92, 0x01, 0x01]);
    field(out, "active_tab", 0);
    text(out, "tabs");
    out.push(0x91);
    map(out, 5);
    field(out, "tab_id", 0);
    field(out, "window_id", 0);
    field(out, "active_pane", 0);
    field(out, "zoomed_pane", 0xc0);
    text(out, "pane_tree");
    map(out, 1);
    text(out, "node");
    for _ in 0..depth {
        map(out, 1);
        text(out, "Split");
        map(out, 4);
        text(out, "direction");
        text(out, "Horizontal");
        text(out, "ratio");
        out.extend_from_slice(&pack(&0.5_f32));
        text(out, "second");
        leaf(out);
        text(out, "first");
    }
    leaf(out);
}

/// The payload of a `WindowLayout` event holding [`nested_window`].
fn nested_layout_payload(depth: usize) -> Vec<u8> {
    let mut out = Vec::new();
    map(&mut out, 1);
    text(&mut out, "WindowLayout");
    map(&mut out, 1);
    text(&mut out, "window");
    nested_window(&mut out, depth);
    out
}

/// A file whose header metadata has [`nested_window`] as its initial topology.
fn v2_with_nested_header(depth: usize) -> Vec<u8> {
    let mut metadata = Vec::new();
    map(&mut metadata, 5);
    text(&mut metadata, "freminal_version");
    text(&mut metadata, "0");
    text(&mut metadata, "created_at");
    metadata.push(0);
    text(&mut metadata, "term");
    text(&mut metadata, "x");
    text(&mut metadata, "scrollback_limit");
    metadata.push(0);
    text(&mut metadata, "initial_topology");
    map(&mut metadata, 1);
    text(&mut metadata, "windows");
    metadata.push(0x91);
    nested_window(&mut metadata, depth);

    let mut frame = Frame::valid();
    frame.declared_meta_len = u32::try_from(metadata.len()).expect("small");
    frame.metadata = metadata;
    frame.build()
}

/// A v3 file, consistent in every other way, holding one `WindowLayout` record.
fn v3_with_layout_payload(payload: &[u8]) -> Vec<u8> {
    let mut record = 5_u64.to_le_bytes().to_vec();
    record.push(EventType::WindowLayout.to_u8());
    record.extend_from_slice(&u32::try_from(payload.len()).expect("small").to_le_bytes());
    record.extend_from_slice(payload);
    let start = HEADER_FIXED_SIZE + pack(&metadata()).len();
    build_v3_full(
        FLAG_DEFLATE_BLOCKS,
        &block(&record),
        &[(5, u64::try_from(start).expect("small"))],
        1,
        0,
    )
}

fn assert_too_deep(result: Result<impl std::fmt::Debug, ParseError>) {
    assert_parse_error(
        result,
        |e| {
            matches!(
                e,
                ParseError::Deserialize(rmp_serde::decode::Error::DepthLimitExceeded)
            )
        },
        "DepthLimitExceeded",
    );
}

#[test]
fn v3_layout_nested_far_too_deep_is_an_error() {
    // The control: the same hand-written bytes, nested a little, are a layout.
    let shallow = v3_with_layout_payload(&nested_layout_payload(3));
    let parsed = parse_recording_from_bytes(&shallow).expect("a shallow layout parses");
    assert_eq!(
        parsed.events[0].payload.event_type(),
        EventType::WindowLayout
    );

    let deep = v3_with_layout_payload(&nested_layout_payload(200_000));
    assert_too_deep(parse_recording_from_bytes(&deep));
}

#[test]
fn header_nested_far_too_deep_is_an_error() {
    let shallow = v2_with_nested_header(3);
    let parsed = parse_recording_from_bytes(&shallow).expect("a shallow header parses");
    assert_eq!(parsed.metadata.initial_topology.windows.len(), 1);

    assert_too_deep(parse_recording_from_bytes(&v2_with_nested_header(200_000)));
}

#[test]
fn layout_nesting_is_accepted_up_to_the_limit_and_no_further() {
    assert_eq!(MAX_NESTING_DEPTH, 128);
    let deepest = v3_with_layout_payload(&nested_layout_payload(LAYOUT_SPLITS));
    parse_recording_from_bytes(&deepest).expect("the deepest accepted layout parses");
    let one_more = v3_with_layout_payload(&nested_layout_payload(LAYOUT_SPLITS + 1));
    assert_too_deep(parse_recording_from_bytes(&one_more));
}

#[test]
fn header_nesting_is_accepted_up_to_the_limit_and_no_further() {
    let deepest = v2_with_nested_header(HEADER_SPLITS);
    parse_recording_from_bytes(&deepest).expect("the deepest accepted header parses");
    assert_too_deep(parse_recording_from_bytes(&v2_with_nested_header(
        HEADER_SPLITS + 1,
    )));
}

#[test]
fn committed_nested_reproducers_reach_the_depth_limit() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("fuzz")
        .join("regressions")
        .join("frec_parse");
    for name in [
        "layout-nested-stack-overflow",
        "header-nested-stack-overflow",
    ] {
        let bytes = std::fs::read(dir.join(name)).expect("read reproducer");
        assert_too_deep(parse_recording_from_bytes(&bytes));
    }
}

// ---------------------------------------------------------------------------
// v3 header, footer and flags
// ---------------------------------------------------------------------------

#[test]
fn v3_flags_other_than_deflate_blocks_are_rejected() {
    for flags in [0, 0b11, 0b10, 0x8000_0001, u32::MAX] {
        let file = build_v3(flags, &[], 0);
        assert_parse_error(
            parse_recording_from_bytes(&file),
            |e| matches!(e, ParseError::UnsupportedFlags(f) if *f == flags),
            &format!("UnsupportedFlags({flags:#x})"),
        );
    }
}

#[test]
fn v2_ignores_flags() {
    let mut bytes = Frame::valid().build();
    bytes[5..9].copy_from_slice(&0xffff_ffff_u32.to_le_bytes());
    let parsed = parse_recording_from_bytes(&bytes).expect("v2 ignores flags");
    assert_eq!(parsed.version, FrecVersion::V2);
}

#[test]
fn unknown_version_is_rejected() {
    let mut bytes = build_v3(FLAG_DEFLATE_BLOCKS, &[], 0);
    bytes[4] = 0x04;
    assert_invalid_format(parse_recording_from_bytes(&bytes), "unsupported version");
}

#[test]
fn v3_footer_must_end_in_the_magic() {
    let mut bytes = build_v3(FLAG_DEFLATE_BLOCKS, &[], 0);
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    assert_invalid_format(parse_recording_from_bytes(&bytes), "bad footer magic");
}

#[test]
fn v3_file_with_room_for_a_v2_footer_only_is_rejected() {
    // Header, empty metadata, and exactly FOOTER_SIZE_V2 bytes: fits a v2 footer,
    // not a v3 one.
    let mut bytes = Vec::new();
    bytes.extend_from_slice(FREC_MAGIC);
    bytes.push(FREC_VERSION);
    bytes.extend_from_slice(&FLAG_DEFLATE_BLOCKS.to_le_bytes());
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    bytes.extend_from_slice(&[0; FOOTER_SIZE_V2]);
    assert!(bytes.len() >= HEADER_FIXED_SIZE + FOOTER_SIZE_V2);
    assert!(bytes.len() < HEADER_FIXED_SIZE + FOOTER_SIZE_V3);
    assert_invalid_format(
        parse_recording_from_bytes(&bytes),
        "file too small for header + footer",
    );
}

#[test]
fn v3_seek_index_offset_inside_the_footer_is_rejected() {
    let mut bytes = build_v3(FLAG_DEFLATE_BLOCKS, &[], 0);
    let footer_start = bytes.len() - FOOTER_SIZE_V3;
    let bad = u64::try_from(footer_start + 1).expect("small");
    bytes[footer_start..footer_start + 8].copy_from_slice(&bad.to_le_bytes());
    assert_invalid_format(
        parse_recording_from_bytes(&bytes),
        "seek index overlaps footer",
    );
}

#[test]
fn v3_seek_index_offset_before_the_event_region_is_rejected() {
    let mut bytes = build_v3(FLAG_DEFLATE_BLOCKS, &[], 0);
    let footer_start = bytes.len() - FOOTER_SIZE_V3;
    bytes[footer_start..footer_start + 8].copy_from_slice(&0_u64.to_le_bytes());
    assert_invalid_format(
        parse_recording_from_bytes(&bytes),
        "seek index precedes the event region",
    );
}

// ---------------------------------------------------------------------------
// v3 block bounds
// ---------------------------------------------------------------------------

#[test]
fn v3_truncated_block_header_is_rejected() {
    let region = vec![0_u8; BLOCK_HEADER_SIZE - 1];
    assert_invalid_format(
        parse_recording_from_bytes(&build_v3(FLAG_DEFLATE_BLOCKS, &region, 0)),
        "truncated block header",
    );
}

#[test]
fn v3_stored_len_past_the_region_is_rejected() {
    for stored_len in [100, u32::MAX] {
        let region = raw_block(stored_len, 10, &[0; 3]);
        assert_invalid_format(
            parse_recording_from_bytes(&build_v3(FLAG_DEFLATE_BLOCKS, &region, 0)),
            "truncated block",
        );
    }
}

#[test]
fn v3_raw_len_above_the_block_cap_is_rejected_before_inflating() {
    let declared = u32::try_from(MAX_BLOCK_RAW_LEN + 1).expect("fits u32");
    for raw_len in [declared, u32::MAX] {
        // The stored bytes are never read: the cap is checked first.
        let region = raw_block(2, raw_len, &[0, 0]);
        assert_parse_error(
            parse_recording_from_bytes(&build_v3(FLAG_DEFLATE_BLOCKS, &region, 0)),
            |e| matches!(e, ParseError::BlockTooLarge { .. }),
            "BlockTooLarge",
        );
    }
}

#[test]
fn v3_raw_len_at_the_block_cap_passes_the_cap_check() {
    // Declares exactly the cap but inflates to nothing: it must get past the cap and
    // fail on the length mismatch instead.
    let stored = zlib(&[]);
    let region = raw_block(
        u32::try_from(stored.len()).expect("small"),
        u32::try_from(MAX_BLOCK_RAW_LEN).expect("fits u32"),
        &stored,
    );
    assert_parse_error(
        parse_recording_from_bytes(&build_v3(FLAG_DEFLATE_BLOCKS, &region, 0)),
        |e| {
            matches!(e, ParseError::BlockLengthMismatch { expected, actual }
            if *expected == MAX_BLOCK_RAW_LEN && *actual == 0)
        },
        "BlockLengthMismatch",
    );
}

#[test]
fn v3_raw_len_that_disagrees_with_the_output_is_rejected() {
    let raw = records(&[pane_close(1, 1)]);
    let stored = zlib(&raw);
    let stored_len = u32::try_from(stored.len()).expect("small");
    let actual_len = u32::try_from(raw.len()).expect("small");

    // Declared larger than the output.
    let region = raw_block(stored_len, actual_len + 1, &stored);
    assert_parse_error(
        parse_recording_from_bytes(&build_v3(FLAG_DEFLATE_BLOCKS, &region, 0)),
        |e| {
            matches!(e, ParseError::BlockLengthMismatch { expected, actual }
            if *expected == raw.len() + 1 && *actual == raw.len())
        },
        "BlockLengthMismatch (declared too large)",
    );

    // Declared smaller than the output.
    let region = raw_block(stored_len, actual_len - 1, &stored);
    assert_parse_error(
        parse_recording_from_bytes(&build_v3(FLAG_DEFLATE_BLOCKS, &region, 0)),
        |e| {
            matches!(e, ParseError::BlockLengthMismatch { expected, actual }
            if *expected == raw.len() - 1 && *actual == raw.len())
        },
        "BlockLengthMismatch (declared too small)",
    );
}

#[test]
fn v3_corrupt_zlib_stream_is_rejected() {
    let region = raw_block(4, 10, &[0xde, 0xad, 0xbe, 0xef]);
    assert_parse_error(
        parse_recording_from_bytes(&build_v3(FLAG_DEFLATE_BLOCKS, &region, 0)),
        |e| matches!(e, ParseError::Decompress(_)),
        "Decompress",
    );
}

#[test]
fn v3_record_straddling_two_blocks_is_rejected() {
    let whole = records(&[pane_close(1, 1), pane_close(2, 2)]);
    let first_len = record(&pane_close(1, 1)).len();
    // Cut inside the second record's payload.
    let cut = first_len + EVENT_HEADER_SIZE + 1;
    let region = [block(&whole[..cut]), block(&whole[cut..])].concat();
    assert_invalid_format(
        parse_recording_from_bytes(&build_v3(FLAG_DEFLATE_BLOCKS, &region, 0)),
        "truncated event payload",
    );

    // Cut inside the second record's header.
    let cut = first_len + 3;
    let region = [block(&whole[..cut]), block(&whole[cut..])].concat();
    assert_invalid_format(
        parse_recording_from_bytes(&build_v3(FLAG_DEFLATE_BLOCKS, &region, 0)),
        "truncated event header",
    );
}

#[test]
fn v3_total_decompressed_size_budget_is_enforced() {
    let first = records(&[pane_close(1, 1)]);
    let second = records(&[pane_close(2, 2), pane_close(3, 3)]);
    let file = consistent_v3(&[
        vec![pane_close(1, 1)],
        vec![pane_close(2, 2), pane_close(3, 3)],
    ]);
    let total = first.len() + second.len();

    let at_limit = ParseLimits {
        max_total_raw_len: total,
    };
    let parsed = parse_recording_from_bytes_with_limits(&file, at_limit).expect("at the limit");
    assert_eq!(parsed.events.len(), 3);

    let one_under = ParseLimits {
        max_total_raw_len: total - 1,
    };
    assert_parse_error(
        parse_recording_from_bytes_with_limits(&file, one_under),
        |e| matches!(e, ParseError::DecompressBudgetExceeded { limit } if *limit == total - 1),
        "DecompressBudgetExceeded",
    );
}

#[test]
fn default_parse_limits_use_the_documented_total() {
    assert_eq!(
        ParseLimits::default().max_total_raw_len,
        freminal_terminal_emulator::recording::DEFAULT_MAX_TOTAL_RAW_LEN
    );
}

// ---------------------------------------------------------------------------
// v3 zlib stream framing
// ---------------------------------------------------------------------------

/// A block whose stored bytes are `stored`, declaring `raw` as the inflated size.
fn block_with_stored(raw: &[u8], stored: &[u8]) -> Vec<u8> {
    raw_block(
        u32::try_from(stored.len()).expect("small"),
        u32::try_from(raw.len()).expect("small"),
        stored,
    )
}

fn framing_fixture() -> (Vec<u8>, Vec<u8>) {
    let raw = records(&[pane_close(1, 1), pane_close(2, 2)]);
    let stored = zlib(&raw);
    (raw, stored)
}

#[test]
fn v3_block_with_a_valid_stream_parses_from_the_helper() {
    let (raw, stored) = framing_fixture();
    let region = block_with_stored(&raw, &stored);
    let start = HEADER_FIXED_SIZE + pack(&metadata()).len();
    let file = build_v3_full(
        FLAG_DEFLATE_BLOCKS,
        &region,
        &[(1, u64::try_from(start).expect("small"))],
        2,
        0,
    );
    let parsed = parse_recording_from_bytes(&file).expect("parses");
    assert_eq!(parsed.events.len(), 2);
}

#[test]
fn v3_trailing_bytes_after_the_zlib_stream_are_rejected() {
    let (raw, mut stored) = framing_fixture();
    let real = stored.len();
    stored.push(0xaa);
    let region = block_with_stored(&raw, &stored);
    assert_parse_error(
        parse_recording_from_bytes(&build_v3(FLAG_DEFLATE_BLOCKS, &region, 0)),
        |e| {
            matches!(e, ParseError::BlockTrailingData { stored_len, consumed }
            if *stored_len == real + 1 && *consumed == real)
        },
        "BlockTrailingData",
    );
}

#[test]
fn v3_stream_missing_its_checksum_is_rejected() {
    let (raw, stored) = framing_fixture();
    let region = block_with_stored(&raw, &stored[..stored.len() - 4]);
    assert_parse_error(
        parse_recording_from_bytes(&build_v3(FLAG_DEFLATE_BLOCKS, &region, 0)),
        |e| {
            matches!(
                e,
                ParseError::Decompress(_) | ParseError::BlockTrailingData { .. }
            )
        },
        "a truncated-stream error",
    );
}

#[test]
fn v3_stream_missing_its_last_deflate_bytes_is_rejected() {
    let (raw, stored) = framing_fixture();
    // Drop the 4 bytes in front of the 4-byte Adler-32 trailer.
    let cut = [&stored[..stored.len() - 8], &stored[stored.len() - 4..]].concat();
    let region = block_with_stored(&raw, &cut);
    assert!(
        parse_recording_from_bytes(&build_v3(FLAG_DEFLATE_BLOCKS, &region, 0)).is_err(),
        "stream with missing deflate bytes must be rejected"
    );
}

#[test]
fn v3_zero_length_block_is_rejected() {
    let region = raw_block(0, 0, &[]);
    assert_parse_error(
        parse_recording_from_bytes(&build_v3(FLAG_DEFLATE_BLOCKS, &region, 0)),
        |e| matches!(e, ParseError::Decompress(_)),
        "Decompress (an empty input is not a zlib stream)",
    );
}

// ---------------------------------------------------------------------------
// v3 footer and seek index must agree with the blocks
// ---------------------------------------------------------------------------

fn three_blocks() -> Vec<Vec<RecordingEvent>> {
    vec![
        vec![pane_close(10, 1), pane_close(11, 2)],
        vec![pane_close(20, 3)],
        vec![pane_close(30, 4), pane_close(31, 5), pane_close(32, 6)],
    ]
}

#[test]
fn v3_footer_total_events_must_match_the_blocks() {
    let parts = v3_parts(&three_blocks());
    for declared in [0, 5, 7, u64::MAX] {
        let file = build_v3_full(
            FLAG_DEFLATE_BLOCKS,
            &parts.region,
            &parts.entries,
            declared,
            0,
        );
        assert_parse_error(
            parse_recording_from_bytes(&file),
            |e| {
                matches!(e, ParseError::TotalEventsMismatch { footer, parsed }
                if *footer == declared && *parsed == 6)
            },
            &format!("TotalEventsMismatch (declared {declared})"),
        );
    }
}

#[test]
fn v3_seek_index_must_have_one_entry_per_block() {
    let parts = v3_parts(&three_blocks());

    let mut fewer = parts.entries.clone();
    fewer.pop();
    let mut more = parts.entries.clone();
    more.push((99, 99));
    for (entries, expected) in [(fewer, 2), (more, 4), (Vec::new(), 0)] {
        let file = build_v3_full(
            FLAG_DEFLATE_BLOCKS,
            &parts.region,
            &entries,
            parts.total_events,
            0,
        );
        assert_parse_error(
            parse_recording_from_bytes(&file),
            |e| {
                matches!(e, ParseError::SeekIndexCountMismatch { entries, blocks }
                if *entries == expected && *blocks == 3)
            },
            &format!("SeekIndexCountMismatch ({expected} entries)"),
        );
    }
}

#[test]
fn v3_seek_entries_must_point_at_their_block_headers() {
    let parts = v3_parts(&three_blocks());
    for index in 0..3 {
        for delta in [-1_i64, 1] {
            let mut entries = parts.entries.clone();
            let right = entries[index].1;
            entries[index].1 = right.checked_add_signed(delta).expect("small");
            let file = build_v3_full(
                FLAG_DEFLATE_BLOCKS,
                &parts.region,
                &entries,
                parts.total_events,
                0,
            );
            assert_parse_error(
                parse_recording_from_bytes(&file),
                |e| {
                    matches!(e, ParseError::SeekIndexOffsetMismatch { index: i, expected, actual }
                    if *i == u64::try_from(index).expect("small")
                        && *expected == right
                        && *actual == right.checked_add_signed(delta).expect("small"))
                },
                &format!("SeekIndexOffsetMismatch (entry {index}, delta {delta})"),
            );
        }
    }
}

#[test]
fn v3_seek_entries_must_carry_the_first_event_timestamp_of_their_block() {
    let parts = v3_parts(&three_blocks());
    for index in 0..3 {
        let mut entries = parts.entries.clone();
        let right = entries[index].0;
        entries[index].0 = right + 1;
        let file = build_v3_full(
            FLAG_DEFLATE_BLOCKS,
            &parts.region,
            &entries,
            parts.total_events,
            0,
        );
        assert_parse_error(
            parse_recording_from_bytes(&file),
            |e| {
                matches!(e, ParseError::SeekIndexTimestampMismatch { index: i, expected, actual }
                if *i == u64::try_from(index).expect("small")
                    && *expected == right
                    && *actual == right + 1)
            },
            &format!("SeekIndexTimestampMismatch (entry {index})"),
        );
    }
}

#[test]
fn v3_seek_entries_naming_the_second_event_of_a_block_are_rejected() {
    // The timestamp must be that of the block's *first* event.
    let groups = three_blocks();
    let mut parts = v3_parts(&groups);
    parts.entries[0].0 = groups[0][1].timestamp_us;
    let file = build_v3_full(
        FLAG_DEFLATE_BLOCKS,
        &parts.region,
        &parts.entries,
        parts.total_events,
        0,
    );
    assert_parse_error(
        parse_recording_from_bytes(&file),
        |e| matches!(e, ParseError::SeekIndexTimestampMismatch { index: 0, .. }),
        "SeekIndexTimestampMismatch",
    );
}

#[test]
fn v3_block_without_events_is_rejected() {
    let first = vec![pane_close(5, 1)];
    let mut parts = v3_parts(&[first]);
    let empty_at = HEADER_FIXED_SIZE + pack(&metadata()).len() + parts.region.len();
    parts.region.extend_from_slice(&block(&[]));
    parts
        .entries
        .push((5, u64::try_from(empty_at).expect("small")));
    let file = build_v3_full(
        FLAG_DEFLATE_BLOCKS,
        &parts.region,
        &parts.entries,
        parts.total_events,
        0,
    );
    assert_parse_error(
        parse_recording_from_bytes(&file),
        |e| {
            matches!(e, ParseError::EmptyBlock { offset }
            if *offset == u64::try_from(empty_at).expect("small"))
        },
        "EmptyBlock",
    );
}

#[test]
fn v2_footer_and_seek_index_are_not_cross_checked() {
    // This file declares no events in its footer and two seek entries for one event,
    // which the v2 reader has never checked, and still does not.
    let mut frame = Frame::valid();
    let payload = pack(&EventPayload::PaneClose { pane_id: 7 });
    frame.events = event_record(u32::try_from(payload.len()).expect("small"), &payload);
    frame.declared_entry_count = 2;
    frame.table = [1_u64, 2, 3, 4]
        .iter()
        .flat_map(|n| n.to_le_bytes())
        .collect();
    let parsed = parse_recording_from_bytes(&frame.build()).expect("v2 parses");
    assert_eq!(parsed.events.len(), 1);
    assert_eq!(parsed.total_events, 0);
    assert_eq!(parsed.seek_index.len(), 2);
}

// ---------------------------------------------------------------------------
// Bytes between the seek index and the footer
// ---------------------------------------------------------------------------

/// `file` with one extra byte inserted between the seek index and the footer.
fn with_byte_before_footer(file: &[u8], footer_size: usize) -> Vec<u8> {
    let footer_start = file.len() - footer_size;
    let mut out = file[..footer_start].to_vec();
    out.push(0xAB);
    out.extend_from_slice(&file[footer_start..]);
    out
}

#[test]
fn v3_seek_index_must_end_where_the_footer_starts() {
    let with_entries = consistent_v3(&three_blocks());
    let empty = build_v3(FLAG_DEFLATE_BLOCKS, &[], 0);
    for (file, what) in [(with_entries, "with entries"), (empty, "empty index")] {
        parse_recording_from_bytes(&file).expect("the unmodified file parses");

        let gapped = with_byte_before_footer(&file, FOOTER_SIZE_V3);
        assert_parse_error(
            parse_recording_from_bytes(&gapped),
            |e| matches!(e, ParseError::SeekIndexNotAdjacentToFooter { gap: 1, .. }),
            &format!("SeekIndexNotAdjacentToFooter ({what})"),
        );
    }
}

#[test]
fn v2_seek_index_may_end_before_the_footer() {
    let mut frame = Frame::valid();
    let payload = pack(&EventPayload::PaneClose { pane_id: 7 });
    frame.events = event_record(u32::try_from(payload.len()).expect("small"), &payload);
    frame.declared_entry_count = 1;
    frame.table = [3_u64.to_le_bytes(), 9_u64.to_le_bytes()].concat();

    for frame in [Frame::valid(), frame] {
        let file = frame.build();
        let expected = parse_recording_from_bytes(&file).expect("the unmodified file parses");
        let gapped = with_byte_before_footer(&file, FOOTER_SIZE_V2);
        let parsed = parse_recording_from_bytes(&gapped).expect("a v2 gap is not checked");
        assert_eq!(parsed.events.len(), expected.events.len());
        assert_eq!(parsed.seek_index.len(), expected.seek_index.len());
    }
}

// ---------------------------------------------------------------------------
// A record's type byte against its payload
// ---------------------------------------------------------------------------

/// A v3 file of one block holding one `PaneClose` record whose type byte is `type_byte`.
fn v3_with_record_type_byte(type_byte: u8) -> Vec<u8> {
    let event = pane_close(5, 1);
    let mut record = record(&event);
    record[8] = type_byte;
    let region = block(&record);
    let start = HEADER_FIXED_SIZE + pack(&metadata()).len();
    build_v3_full(
        FLAG_DEFLATE_BLOCKS,
        &region,
        &[(5, u64::try_from(start).expect("small"))],
        1,
        0,
    )
}

#[test]
fn v3_record_type_byte_must_be_the_type_of_its_payload() {
    let right = EventType::PaneClose.to_u8();
    parse_recording_from_bytes(&v3_with_record_type_byte(right)).expect("matching byte parses");

    let start = u64::try_from(HEADER_FIXED_SIZE + pack(&metadata()).len()).expect("small");
    for wrong in [0x00, 0x01, right + 1, 0xFF] {
        assert_parse_error(
            parse_recording_from_bytes(&v3_with_record_type_byte(wrong)),
            |e| {
                matches!(e, ParseError::EventTypeMismatch { block_offset, record_offset: 0, expected, found }
                if *block_offset == start && *expected == right && *found == wrong)
            },
            &format!("EventTypeMismatch (found {wrong:#04x})"),
        );
    }
}

#[test]
fn v2_record_type_byte_is_not_checked() {
    // `event_record` writes type byte 0x01 (`PtyOutput`) in front of a `PaneClose`.
    let mut frame = Frame::valid();
    let payload = pack(&EventPayload::PaneClose { pane_id: 7 });
    frame.events = event_record(u32::try_from(payload.len()).expect("small"), &payload);
    let parsed = parse_recording_from_bytes(&frame.build()).expect("a v2 mismatch is accepted");
    assert_eq!(parsed.events.len(), 1);
}
