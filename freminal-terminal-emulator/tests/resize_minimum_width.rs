// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A resize to fewer than two columns is a resize to two, for the program as
//! well as for the text.
//!
//! The buffer never gets narrower than two columns. If the emulator went on
//! comparing and reporting the width it was asked for, the program would be
//! told a size the screen does not have, and asking twice would count as a
//! change each time.

use crossbeam_channel::Receiver;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::interface::{MIN_COLUMNS, TerminalEmulator};

const HEIGHT: usize = 5;
const TEXT: &str = "ab 世界 cd";

/// Which of the emulator's two resize calls a test makes.
#[derive(Debug, Clone, Copy)]
enum Entry {
    SetWinSize,
    ResizeEvent,
}

const ENTRIES: [Entry; 2] = [Entry::SetWinSize, Entry::ResizeEvent];

fn resize(emu: &mut TerminalEmulator, entry: Entry, width: usize) {
    match entry {
        Entry::SetWinSize => assert!(emu.set_win_size(width, HEIGHT, 8, 16).is_ok()),
        Entry::ResizeEvent => emu.handle_resize_event(width, HEIGHT, 8, 16),
    }
}

/// An 80-column emulator that reports its size to the program (mode 2048),
/// with everything it has sent so far taken off the channel.
fn emulator(entry: Entry) -> (TerminalEmulator, Receiver<PtyWrite>) {
    let (mut emu, rx) = TerminalEmulator::new_headless(None);
    resize(&mut emu, entry, 80);
    emu.handle_incoming_data(b"\x1b[?2048h");
    for i in 0..100 {
        emu.handle_incoming_data(format!("{i} {TEXT}\r\n").as_bytes());
    }
    let _ = sent(&rx);
    (emu, rx)
}

/// The widths, in columns and pixels, told to the kernel, and the reports
/// written to the program, since the last call.
fn sent(rx: &Receiver<PtyWrite>) -> (Vec<(usize, usize)>, Vec<String>) {
    let (mut sizes, mut reports) = (Vec::new(), Vec::new());
    for message in rx.try_iter() {
        match message {
            PtyWrite::Resize(size) => sizes.push((size.width, size.pixel_width)),
            PtyWrite::Write(bytes) => reports.push(String::from_utf8_lossy(&bytes).into_owned()),
            PtyWrite::ApplyPendingResize => panic!("no pending-resize slot is set"),
        }
    }
    (sizes, reports)
}

/// The lines of text, scrollback included.
fn lines(emu: &TerminalEmulator) -> Vec<String> {
    let buffer = emu.internal.handler.buffer();
    buffer
        .rows()
        .iter()
        .map(|row| {
            let text: String = row
                .cells()
                .iter()
                .filter(|cell| !cell.is_continuation())
                .map(|cell| cell.into_utf8(buffer.clusters()))
                .collect();
            text.trim_end().to_owned()
        })
        .filter(|line| !line.is_empty())
        .collect()
}

#[test]
fn text_survives_a_width_below_two() {
    let expected: Vec<String> = (0..100).map(|i| format!("{i} {TEXT}")).collect();
    for entry in ENTRIES {
        for width in [0, 1] {
            let (mut emu, _rx) = emulator(entry);
            assert_eq!(lines(&emu), expected, "fixture");

            resize(&mut emu, entry, width);
            resize(&mut emu, entry, 80);

            assert_eq!(lines(&emu), expected, "{entry:?}, width {width}");
        }
    }
}

#[test]
fn the_program_is_told_the_width_the_screen_has() {
    for entry in ENTRIES {
        for width in [0, 1] {
            let (mut emu, rx) = emulator(entry);

            resize(&mut emu, entry, width);

            assert_eq!(emu.internal.win_size(), (MIN_COLUMNS, HEIGHT));
            assert_eq!(
                sent(&rx),
                (vec![(2, 16)], vec!["\x1b[48;5;2;80;16t".to_owned()]),
                "{entry:?}, width {width}"
            );
        }
    }
}

/// An open search reads the text again whenever the output generation moves.
#[test]
fn asking_again_for_a_width_below_two_is_not_a_change() {
    for entry in ENTRIES {
        for width in [0, 1] {
            let (mut emu, rx) = emulator(entry);
            resize(&mut emu, entry, width);
            let generation = emu.build_snapshot().output_generation;
            let _ = sent(&rx);

            for _ in 0..3 {
                resize(&mut emu, entry, width);
            }

            let context = format!("{entry:?}, width {width}");
            assert_eq!(
                emu.build_snapshot().output_generation,
                generation,
                "{context}"
            );
            let (sizes, reports) = sent(&rx);
            assert!(reports.is_empty(), "{context}: {reports:?}");
            // A resize event always passes its size on; the kernel ignores one
            // that is no change.
            match entry {
                Entry::SetWinSize => assert!(sizes.is_empty(), "{context}: {sizes:?}"),
                Entry::ResizeEvent => assert_eq!(sizes, [(2, 16); 3], "{context}"),
            }
        }
    }
}
