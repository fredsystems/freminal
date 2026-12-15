// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use freminal_common::buffer_states::{
    modes::{decanm::Decanm, s8c1t::S8c1t},
    terminal_output::TerminalOutput,
};

use crate::ansi::{FreminalAnsiParser, ParserInner, ParserOutcome, PrevByte};
use crate::ansi_components::tracer::lossy_sequence_for_log_bounded;

/// Maximum size of a DCS sequence, in bytes.
///
/// The cap applies to the stored sequence **before its terminator**: the `P`
/// introducer plus the body. A sequence whose stored bytes, excluding the
/// closing `ESC \`, number `MAX_DCS_BYTES` or fewer is dispatched; one more
/// byte and it is dropped. (A trailing ESC is not counted until the byte after
/// it shows it was not the start of the terminator.)
///
/// DCS carries sixel images and tmux passthrough, where a single large
/// sequence is legitimate, so unlike OSC and APC (1 MiB) the cap is 64 MiB.
/// kitty's own cap is 256 KiB (`MAX_ESCAPE_CODE_LENGTH` in `vt-parser.c`);
/// Freminal is deliberately more generous because it also implements sixel.
pub const MAX_DCS_BYTES: usize = 64 * 1024 * 1024;

/// How many bytes from the start of a sequence are examined to classify it.
///
/// A dropped sequence's buffer is released, so its kind is decided from this
/// bounded prefix of what was stored. Each tmux wrapper level costs seven bytes
/// and doubles every ESC inside it, so the prefix reaches several levels of
/// nesting; a kitty graphics command that starts after the prefix, or sits
/// deeper than it reaches, is not found and the sequence is classified
/// [`DcsKind::Other`].
const KIND_PREFIX_BYTES: usize = 4096;

/// The parser modes a tmux passthrough payload is replayed under: the DECANM
/// and S8C1T state in force where its wrapper sits in the byte stream.
///
/// Both decide how the replay parser reads a payload. Under S8C1T the byte
/// `0x9F` is an 8-bit APC introducer, but VT52 mode has no 8-bit C1 controls,
/// so the classification of a dropped payload needs both.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ReplayModes {
    pub(crate) vt52_mode: Decanm,
    pub(crate) s8c1t_mode: S8c1t,
}

/// What a DCS sequence carries, as far as the parser needs to know once it has
/// released the body.
#[derive(Clone, Copy, Eq, PartialEq, Debug)]
enum DcsKind {
    /// A `DCS tmux;` wrapper whose payload contains a kitty graphics APC
    /// (`ESC _ G`, or `0x9F G` where the replay parser reads it as one, with
    /// the ESC doubled on the wire) within the examined prefix.
    TmuxWrappedKittyGraphics,
    /// Anything else.
    Other,
}

impl DcsKind {
    /// The kind of the sequence stored so far (`P` followed by the body),
    /// whose payload would be replayed under `modes`.
    fn of(sequence: &[u8], modes: ReplayModes) -> Self {
        let Some(body) = bounded_prefix(sequence).strip_prefix(b"Ptmux;") else {
            return Self::Other;
        };
        if passthrough_payload_is_kitty_graphics(&undouble_esc(body), modes) {
            Self::TmuxWrappedKittyGraphics
        } else {
            Self::Other
        }
    }
}

/// The first [`KIND_PREFIX_BYTES`] bytes of `bytes`.
fn bounded_prefix(bytes: &[u8]) -> &[u8] {
    bytes.get(..KIND_PREFIX_BYTES).unwrap_or(bytes)
}

/// Collapse each `ESC ESC` pair in `data` to one ESC, as the handler does when
/// it unwraps a tmux payload.
pub(crate) fn undouble_esc(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while let Some(&b) = data.get(i) {
        out.push(b);
        i += if b == 0x1b && data.get(i + 1) == Some(&0x1b) {
            2
        } else {
            1
        };
    }
    out
}

/// Whether a tmux passthrough payload (the inner sequence of a `DCS tmux;`
/// wrapper, ESC bytes already un-doubled) would run a kitty graphics command:
/// it passes the handler's checks (at least two bytes, starting with ESC) and
/// a kitty graphics APC (`ESC _ G`) starts anywhere in its first
/// [`KIND_PREFIX_BYTES`] bytes, directly or inside a further `DCS tmux;`
/// wrapper at any depth the prefix reaches. `modes` are the parser modes the
/// payload is replayed under.
///
/// Only a bounded prefix of the payload is examined. The 7-bit `ESC _`
/// introducer counts while DECANM is ANSI (VT52 mode has no APC). The 8-bit
/// APC introducer `0x9F` counts exactly where the replay parser would read it
/// as one: at the start of a sequence after the first (a payload starts with
/// ESC, and `ESC 0x9F` is not an APC), only while 8-bit C1 controls are in
/// force and DECANM is ANSI (a payload may switch S8C1T itself), and not where
/// `0x9F` continues a UTF-8 character or sits inside a string body. Both are
/// decided by running the real parser over the prefix, so they cannot drift
/// from the replay. A nested wrapper's payload is classified under the modes
/// the parser holds where the wrapper starts, so a mode change earlier in the
/// outer payload is carried into it.
#[must_use]
pub(crate) fn passthrough_payload_is_kitty_graphics(payload: &[u8], modes: ReplayModes) -> bool {
    let prefix = bounded_prefix(payload);
    prefix.len() >= 2
        && prefix.first() == Some(&0x1b)
        && stream_starts_kitty_graphics(prefix, modes)
}

/// Whether a kitty graphics APC starts anywhere in `stream`, a parsed byte
/// stream whose ESC bytes are not doubled: `ESC _ G` (see
/// [`stream_starts_seven_bit_kitty_apc`]) or the 8-bit `0x9F G` (see
/// [`stream_starts_eight_bit_kitty_apc`]).
fn stream_starts_kitty_graphics(stream: &[u8], modes: ReplayModes) -> bool {
    stream_starts_seven_bit_kitty_apc(stream, modes)
        || stream_starts_eight_bit_kitty_apc(stream, modes)
}

/// Whether the 8-bit C1 APC (`0x9F`) followed by `G` starts a sequence in
/// `stream`, as the parser that replays a payload under `modes` would read it.
///
/// The prefix is fed to a fresh [`FreminalAnsiParser`] seeded with `modes`, one
/// byte at a time, and a `0x9F` counts when it moves the parser from some
/// other state into its APC state and `G` follows. The parser already applies
/// the rules that make `0x9F` an introducer (S8C1T in force, ANSI mode, a
/// ground-state boundary, not a UTF-8 continuation byte) and follows mode
/// changes inside the stream. Only a dropped payload reaches this, and a
/// stream without a `0x9F` byte is not parsed at all.
fn stream_starts_eight_bit_kitty_apc(stream: &[u8], modes: ReplayModes) -> bool {
    const C1_APC: u8 = 0x9f;
    if !stream.contains(&C1_APC) {
        return false;
    }
    let mut parser = FreminalAnsiParser::new();
    parser.vt52_mode = modes.vt52_mode;
    parser.s8c1t_mode = modes.s8c1t_mode;
    for (index, &b) in stream.iter().enumerate() {
        let was_in_apc = matches!(parser.inner, ParserInner::Apc(_));
        let _ = parser.push(&[b]);
        if b == C1_APC
            && !was_in_apc
            && matches!(parser.inner, ParserInner::Apc(_))
            && stream.get(index + 1) == Some(&b'G')
        {
            return true;
        }
    }
    false
}

/// The DECANM / S8C1T state a seeded replay parser holds at increasing offsets
/// of one byte stream.
///
/// The stream is fed to the parser only as far as each query reaches, so a
/// scan that asks at ever-later offsets parses every byte once. Mode changes
/// inside a `DCS tmux;` wrapper met on the way are not applied: the parser
/// emits the wrapper's payload as one output and never reads into it.
struct ModesAlongStream {
    parser: FreminalAnsiParser,
    fed: usize,
}

impl ModesAlongStream {
    /// A walk of a stream that starts under `modes`.
    const fn new(modes: ReplayModes) -> Self {
        let mut parser = FreminalAnsiParser::new();
        parser.vt52_mode = modes.vt52_mode;
        parser.s8c1t_mode = modes.s8c1t_mode;
        Self { parser, fed: 0 }
    }

    /// The modes in force just before `stream[offset]`. `offset` must not be
    /// lower than the offset of an earlier query on the same `stream`; a lower
    /// one answers for the earlier offset.
    fn at(&mut self, stream: &[u8], offset: usize) -> ReplayModes {
        if let Some(unfed) = stream.get(self.fed..offset) {
            let _ = self.parser.push(unfed);
            self.fed = offset;
        }
        ReplayModes {
            vt52_mode: self.parser.vt52_mode,
            s8c1t_mode: self.parser.s8c1t_mode,
        }
    }
}

/// Whether a kitty graphics APC (`ESC _ G`) starts anywhere in `stream`, a
/// parsed byte stream whose ESC bytes are not doubled, replayed under `modes`.
///
/// Every ESC starts (or restarts) an escape sequence, so a run of ESC bytes
/// introduces whatever follows its last byte. The one place ESC is data is the
/// body of a `DCS tmux;` wrapper, where it is doubled: that body is skipped as
/// a stream of its own (un-doubled one level, and replayed only when it starts
/// with ESC, as the handler requires) and scanning resumes at the ESC that ends
/// it. Every step moves forward and every nested stream is shorter than the
/// one that holds it, so the scan terminates.
///
/// In VT52 mode `ESC _` and `ESC P` introduce nothing (xterm's `vt52_esc_table`
/// has no APC or DCS), so neither an APC nor a nested wrapper is found there.
/// The mode at each introducer is the one the replay parser holds at that
/// point, so a switch earlier in the stream counts, and a nested wrapper's
/// payload is classified under it.
fn stream_starts_seven_bit_kitty_apc(stream: &[u8], modes: ReplayModes) -> bool {
    const ESC: u8 = 0x1b;
    let mut walk = ModesAlongStream::new(modes);
    let mut i = 0;
    while let Some(offset) = stream
        .get(i..)
        .and_then(|rest| rest.iter().position(|&b| b == ESC))
    {
        let run_start = i + offset;
        let run = stream
            .get(run_start..)
            .map_or(0, |rest| rest.iter().take_while(|&&b| b == ESC).count());
        let introduced = run_start + run;
        let after = stream.get(introduced..).unwrap_or_default();
        let is_apc = after.starts_with(b"_G");
        let wrapper_body = after.strip_prefix(b"Ptmux;");
        i = introduced;
        if !is_apc && wrapper_body.is_none() {
            continue;
        }
        let modes_here = walk.at(stream, run_start);
        if modes_here.vt52_mode == Decanm::Vt52 {
            continue;
        }
        if is_apc {
            return true;
        }
        if let Some(body) = wrapper_body {
            let body_len = tmux_body_len(body);
            let nested = undouble_esc(body.get(..body_len).unwrap_or(body));
            if nested.len() >= 2
                && nested.first() == Some(&ESC)
                && stream_starts_kitty_graphics(&nested, modes_here)
            {
                return true;
            }
            // The ESC that ends the body starts the next sequence: it is the
            // last byte before `\` or before whatever follows a bare ESC.
            i = introduced + b"Ptmux;".len() + body_len;
        }
    }
    false
}

/// The length of the body of a `DCS tmux;` wrapper that starts `body`, a
/// stream whose ESC bytes are doubled inside the wrapper: the offset of the
/// first unpaired ESC (the last byte of an odd run of ESC bytes), which
/// ends the string, or all of `body` when none does.
fn tmux_body_len(body: &[u8]) -> usize {
    let mut i = 0;
    while let Some(&b) = body.get(i) {
        if b != 0x1b {
            i += 1;
            continue;
        }
        let run = body
            .get(i..)
            .map_or(0, |rest| rest.iter().take_while(|&&c| c == 0x1b).count());
        if run % 2 == 1 {
            return i + run - 1;
        }
        i += run;
    }
    body.len()
}

/// How an overflowed DCS finds its terminator.
#[derive(Eq, PartialEq, Debug)]
enum DcsOverflowTerminator {
    /// Plain DCS: a real ST is any `ESC \`.
    Plain { prev: PrevByte },
    /// tmux passthrough (`Ptmux;`): every inner ESC is doubled, so `ESC \` is
    /// a real ST only when the run of consecutive ESC bytes before the `\` is
    /// odd. `esc_run` is the current run length.
    Tmux { esc_run: usize },
}

/// Whether a DCS sequence is still being accumulated or has been dropped.
#[derive(Eq, PartialEq, Debug)]
enum DcsState {
    /// Bytes are accumulated in [`DcsParser::sequence`].
    Accumulating,
    /// The sequence went over [`MAX_DCS_BYTES`]; its buffer was released and
    /// only what terminator detection needs is kept, plus its [`DcsKind`] so
    /// a dropped tmux-wrapped kitty graphics command can still be reported.
    Overflow {
        total: usize,
        terminator: DcsOverflowTerminator,
        kind: DcsKind,
    },
}

/// Parser for DCS (Device Control String) sequences.
///
/// A DCS sequence is introduced by `ESC P` and terminated by ST (`ESC \`).
/// The parser accumulates all bytes between the introducer and the terminator,
/// including the `P` prefix and the trailing `ESC \`.
///
/// For tmux DCS passthrough sequences (`ESC P tmux; ... ESC \`), every ESC
/// in the inner payload is doubled. The parser correctly handles this by
/// counting consecutive ESC bytes before the trailing `\` to distinguish
/// real ST from doubled inner content.
///
/// A sequence larger than [`MAX_DCS_BYTES`] is dropped: its buffer is freed,
/// it is consumed through its (real) terminator, and one warning (introducer,
/// cap and total length, never the payload) is logged. It produces no output,
/// except that a dropped `DCS tmux;` wrapper around a kitty graphics command
/// produces [`TerminalOutput::KittyGraphicsDropped`], so the handler learns
/// that a chunk of a transfer is missing.
#[derive(Eq, PartialEq, Debug)]
pub struct DcsParser {
    /// Accumulated sequence bytes, starting with `P`.
    pub sequence: Vec<u8>,
    state: DcsState,
    /// The modes a tmux passthrough payload in this sequence is replayed
    /// under, which decide whether a dropped one held a kitty graphics command.
    replay_modes: ReplayModes,
    /// The cap in force, which tests lower so that the over-cap path can be
    /// driven without 64 MiB of input. Production always uses
    /// [`MAX_DCS_BYTES`], so the field does not exist outside tests.
    #[cfg(test)]
    max_bytes: usize,
}

impl Default for DcsParser {
    fn default() -> Self {
        Self::new()
    }
}

impl DcsParser {
    #[must_use]
    pub fn new() -> Self {
        Self {
            sequence: vec![b'P'],
            state: DcsState::Accumulating,
            replay_modes: ReplayModes::default(),
            #[cfg(test)]
            max_bytes: MAX_DCS_BYTES,
        }
    }

    /// This parser, with a tmux payload in the sequence it parses to be
    /// replayed under `replay_modes` (the DECANM / S8C1T state in force where
    /// the sequence starts) instead of the power-on modes.
    #[must_use]
    pub(crate) const fn with_replay_modes(mut self, replay_modes: ReplayModes) -> Self {
        self.replay_modes = replay_modes;
        self
    }

    /// A parser whose cap is `max_bytes` instead of [`MAX_DCS_BYTES`].
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_cap(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            ..Self::new()
        }
    }

    /// The cap on the stored sequence, before its terminator.
    const fn cap(&self) -> usize {
        #[cfg(test)]
        {
            self.max_bytes
        }
        #[cfg(not(test))]
        {
            let _ = self;
            MAX_DCS_BYTES
        }
    }

    /// Returns `true` when the accumulated sequence ends with a real
    /// String Terminator (`ESC \`).
    ///
    /// For **tmux DCS passthrough** (`\x1bPtmux;…\x1b\\`), every ESC in
    /// the inner payload is doubled.  A naïve `ends_with(b"\x1b\\")` would
    /// falsely detect `ESC ESC \` (a doubled-ESC followed by a literal
    /// backslash) as the real ST.
    ///
    /// The algorithm counts consecutive ESC bytes immediately before the
    /// trailing `\`:
    ///
    /// - **Odd count** (1, 3, …) → the final ESC is unpaired → real ST.
    /// - **Even count** (2, 4, …) → all ESCs are doubled pairs, the `\` is
    ///   inner content → **not** an ST.
    ///
    /// For non-tmux DCS sequences the simple suffix check is used
    /// (no doubling is expected there).
    #[must_use]
    pub fn contains_string_terminator(&self) -> bool {
        if !self.sequence.ends_with(b"\x1b\\") {
            return false;
        }

        // Non-tmux sequences: the simple suffix check is sufficient.
        if !self.is_tmux_passthrough() {
            return true;
        }

        // Tmux passthrough: count consecutive ESC bytes before the final `\`.
        // The `\` is at sequence[len - 1], so we walk backwards from
        // sequence[len - 2].
        let len = self.sequence.len();
        let mut esc_count: usize = 0;
        for &b in self.sequence[..len - 1].iter().rev() {
            if b == 0x1b {
                esc_count += 1;
            } else {
                break;
            }
        }

        // Odd count → real ST; even count → doubled inner content.
        esc_count % 2 == 1
    }

    /// Returns `true` when `b`, arriving next, shows that the stored trailing
    /// ESC is a bare ESC: one that starts neither `ESC \` nor (in tmux
    /// passthrough) a doubled `ESC ESC`. A bare ESC ends the string.
    ///
    /// A stored ESC is always the last stored byte, because the byte after it
    /// either completes the terminator or ends the string here.
    ///
    /// - **Plain DCS:** any byte but `\` after the ESC, `ESC` included.
    /// - **tmux passthrough:** an `ESC ESC` pair is data, so only an unpaired
    ///   ESC (an odd run of ESC bytes) followed by a byte that is neither `\`
    ///   (the real ST) nor ESC (which would pair it) is bare. Runs are counted
    ///   only when a non-ESC byte arrives, so a flood of ESC bytes costs
    ///   nothing per byte.
    fn ends_at_bare_esc(&self, b: u8) -> bool {
        if b == b'\\' || self.sequence.last() != Some(&0x1b) {
            return false;
        }
        if !self.is_tmux_passthrough() {
            return true;
        }
        if b == 0x1b {
            return false;
        }
        let run = self
            .sequence
            .iter()
            .rev()
            .take_while(|&&c| c == 0x1b)
            .count();
        run % 2 == 1
    }

    /// Returns `true` when the stored trailing ESC is not half of a doubled
    /// `ESC ESC` pair: always in plain DCS, and for an odd run of ESC bytes in
    /// tmux passthrough.
    fn trailing_esc_is_unpaired(&self) -> bool {
        if !self.is_tmux_passthrough() {
            return true;
        }
        let run = self
            .sequence
            .iter()
            .rev()
            .take_while(|&&c| c == 0x1b)
            .count();
        run % 2 == 1
    }

    /// Returns `true` when this parser is accumulating a tmux DCS
    /// passthrough sequence (the sequence buffer starts with `Ptmux;`).
    #[must_use]
    fn is_tmux_passthrough(&self) -> bool {
        self.sequence.starts_with(b"Ptmux;")
    }

    /// Expose the current sequence for testing and diagnostics.
    ///
    /// Rendered from [`Self::sequence`] without its leading `P` introducer,
    /// lossily decoded and bounded to
    /// [`crate::ansi_components::tracer::LOG_SEQUENCE_MAX_BYTES`].
    #[must_use]
    pub fn trace_str(&self) -> String {
        lossy_sequence_for_log_bounded(self.sequence.get(1..).unwrap_or_default())
    }

    /// Push a byte into the DCS parser and return the parser outcome.
    ///
    /// Accumulates bytes until a String Terminator is detected, at which
    /// point it emits `TerminalOutput::DeviceControlString` and returns
    /// `ParserOutcome::Finished`. A sequence over [`MAX_DCS_BYTES`] is
    /// consumed through its terminator and returns `Finished`; it emits
    /// nothing, except `TerminalOutput::KittyGraphicsDropped` when it was a
    /// tmux-wrapped kitty graphics sequence.
    ///
    /// A bare ESC (one not followed by `\`) also ends the sequence: it is
    /// dispatched (or dropped, if over the cap) as if ST had arrived, and the
    /// parser returns `ParserOutcome::FinishedAtEsc` without consuming `b`. The
    /// top-level parser parses `b` as the second byte of the new escape
    /// sequence that ESC starts. In `DCS tmux;` passthrough a doubled
    /// `ESC ESC` is data and does not end the sequence.
    ///
    /// CAN and SUB cancel the sequence, as in xterm's `sos_table` (`CASE_CAN` /
    /// `CASE_SUB`) and the DEC VT500 state machine: nothing is dispatched, no
    /// drop is reported (the sequence was cancelled, not lost), and the parser
    /// returns `ParserOutcome::Finished` so the top-level parser returns to
    /// ground. This holds in tmux passthrough too: tmux's own parser is
    /// cancelled by these bytes, so none can be inner payload.
    pub fn dcs_parser_inner(&mut self, b: u8, output: &mut Vec<TerminalOutput>) -> ParserOutcome {
        // The range test keeps the common (printable) byte to one comparison.
        if b < 0x1b && matches!(b, 0x18 | 0x1a) {
            return self.cancel(b);
        }

        let cap = self.cap();
        if let DcsState::Overflow {
            total,
            terminator,
            kind,
        } = &mut self.state
        {
            let (terminated, bare_esc) = match terminator {
                DcsOverflowTerminator::Plain { prev } => {
                    let after_esc = *prev == PrevByte::Esc;
                    *prev = PrevByte::of(b);
                    (after_esc && b == b'\\', after_esc && b != b'\\')
                }
                DcsOverflowTerminator::Tmux { esc_run } => {
                    // An odd run leaves one unpaired ESC: `\` ends the string
                    // (real ST) and any byte but ESC shows the ESC was bare.
                    let unpaired = *esc_run % 2 == 1;
                    *esc_run = if b == 0x1b {
                        esc_run.saturating_add(1)
                    } else {
                        0
                    };
                    (unpaired && b == b'\\', unpaired && b != b'\\' && b != 0x1b)
                }
            };
            if !bare_esc {
                *total = total.saturating_add(1);
            }
            if terminated || bare_esc {
                report_dropped(cap, *total, *kind, output);
                return if bare_esc {
                    ParserOutcome::FinishedAtEsc
                } else {
                    ParserOutcome::Finished
                };
            }
            return ParserOutcome::Continue;
        }

        if self.ends_at_bare_esc(b) {
            // Dispatch exactly as if the ESC had been the start of ST.
            self.sequence.push(b'\\');
            output.push(TerminalOutput::DeviceControlString(std::mem::take(
                &mut self.sequence,
            )));
            return ParserOutcome::FinishedAtEsc;
        }

        self.sequence.push(b);

        if self.contains_string_terminator() {
            output.push(TerminalOutput::DeviceControlString(std::mem::take(
                &mut self.sequence,
            )));
            return ParserOutcome::Finished;
        }

        if self.sequence.len() > cap {
            self.overflow_if_over_cap();
        }

        ParserOutcome::Continue
    }

    /// Cancel the sequence on CAN or SUB: no output, buffer released.
    fn cancel(&mut self, b: u8) -> ParserOutcome {
        debug!(
            "DCS cancelled by 0x{b:02x} after {} stored bytes",
            self.sequence.len()
        );
        self.sequence = Vec::new();
        ParserOutcome::Finished
    }

    /// End the sequence at an 8-bit C1 ST (`0x9C`): the same as `ESC \`. The
    /// top-level parser calls this only when 8-bit C1 controls are in force
    /// (S8C1T); otherwise `0x9C` is an ordinary byte of the body.
    ///
    /// A stored trailing ESC is dropped, and the sequence is dispatched with
    /// the canonical `ESC \` terminator appended. An overflowed sequence is
    /// dropped, as at any other terminator.
    pub fn terminate_c1_st(&mut self, output: &mut Vec<TerminalOutput>) -> ParserOutcome {
        let cap = self.cap();
        if let DcsState::Overflow { total, kind, .. } = &self.state {
            report_dropped(cap, *total, *kind, output);
            return ParserOutcome::Finished;
        }

        // Only an unpaired trailing ESC is a bare ESC to strip. In tmux
        // passthrough an even run of ESC bytes is doubled inner data, and the
        // canonical terminator appended below must see it intact.
        if self.sequence.last() == Some(&0x1b) && self.trailing_esc_is_unpaired() {
            self.sequence.pop();
        }
        if self.sequence.len() > cap {
            // A trailing ESC was not counted while it might start the
            // terminator; as data it is, and the body is over the cap.
            report_dropped(
                cap,
                self.sequence.len(),
                DcsKind::of(&self.sequence, self.replay_modes),
                output,
            );
            self.sequence = Vec::new();
            return ParserOutcome::Finished;
        }
        self.sequence.extend_from_slice(b"\x1b\\");
        output.push(TerminalOutput::DeviceControlString(std::mem::take(
            &mut self.sequence,
        )));
        ParserOutcome::Finished
    }

    /// Called only once the stored sequence is longer than the cap and is not
    /// terminated. A trailing ESC may still be the start of the terminator, so
    /// it is not counted; if the rest is still over the cap, drop the buffer.
    fn overflow_if_over_cap(&mut self) {
        let last = self.sequence.last().copied().unwrap_or_default();
        let uncounted = usize::from(last == 0x1b);
        if self.sequence.len().saturating_sub(uncounted) <= self.cap() {
            return;
        }

        let terminator = if self.is_tmux_passthrough() {
            let esc_run = self
                .sequence
                .iter()
                .rev()
                .take_while(|&&c| c == 0x1b)
                .count();
            DcsOverflowTerminator::Tmux { esc_run }
        } else {
            DcsOverflowTerminator::Plain {
                prev: PrevByte::of(last),
            }
        };
        self.state = DcsState::Overflow {
            total: self.sequence.len(),
            terminator,
            kind: DcsKind::of(&self.sequence, self.replay_modes),
        };
        self.sequence = Vec::new();
    }
}

/// Log the drop of an over-cap sequence (introducer, cap and length, never the
/// payload) and, for a tmux-wrapped kitty graphics command, tell the handler.
///
/// The event goes out at the terminator, where the sequence would have been
/// dispatched, so it stays in byte-stream order with the commands around it.
fn report_dropped(cap: usize, total: usize, kind: DcsKind, output: &mut Vec<TerminalOutput>) {
    tracing::warn!("DCS sequence over the {cap}-byte cap dropped: total length {total} bytes");
    match kind {
        DcsKind::TmuxWrappedKittyGraphics => output.push(TerminalOutput::KittyGraphicsDropped),
        DcsKind::Other => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DcsKind, DcsParser, KIND_PREFIX_BYTES, MAX_DCS_BYTES, ReplayModes,
        passthrough_payload_is_kitty_graphics, undouble_esc,
    };
    use crate::ansi::{FreminalAnsiParser, ParserOutcome};
    use freminal_common::buffer_states::{
        modes::{decanm::Decanm, s8c1t::S8c1t},
        terminal_output::TerminalOutput,
    };

    /// 7-bit controls, ANSI mode: the modes a payload is replayed under unless
    /// the application switched them.
    const SEVEN_BIT: ReplayModes = ReplayModes {
        vt52_mode: Decanm::Ansi,
        s8c1t_mode: S8c1t::SevenBit,
    };
    /// 8-bit C1 controls in force, ANSI mode.
    const EIGHT_BIT: ReplayModes = ReplayModes {
        vt52_mode: Decanm::Ansi,
        s8c1t_mode: S8c1t::EightBit,
    };
    /// 8-bit C1 controls selected, but VT52 mode (which has none).
    const EIGHT_BIT_VT52: ReplayModes = ReplayModes {
        vt52_mode: Decanm::Vt52,
        s8c1t_mode: S8c1t::EightBit,
    };

    fn kind_of(sequence: &[u8]) -> DcsKind {
        DcsKind::of(sequence, SEVEN_BIT)
    }

    fn is_kitty(payload: &[u8]) -> bool {
        passthrough_payload_is_kitty_graphics(payload, SEVEN_BIT)
    }

    #[test]
    fn default_creates_valid_parser() {
        let parser = DcsParser::default();
        assert_eq!(parser.sequence, vec![b'P']);
        assert!(!parser.contains_string_terminator());
    }

    #[test]
    fn new_creates_valid_parser() {
        let parser = DcsParser::new();
        assert_eq!(parser.sequence, vec![b'P']);
        assert!(!parser.contains_string_terminator());
    }

    #[test]
    fn dcs_parser_accumulates_bytes_until_st() {
        let mut parser = DcsParser::new();
        let mut output = Vec::new();
        // Feed data bytes
        for &b in b"hello" {
            let result = parser.dcs_parser_inner(b, &mut output);
            assert!(matches!(result, ParserOutcome::Continue));
        }
        assert_eq!(output, []);
        // Feed ST: ESC \
        parser.dcs_parser_inner(0x1b, &mut output);
        let result = parser.dcs_parser_inner(b'\\', &mut output);
        assert!(matches!(result, ParserOutcome::Finished));
        assert_eq!(output.len(), 1);
        assert!(matches!(&output[0], TerminalOutput::DeviceControlString(_)));
    }

    #[test]
    fn dcs_parser_no_terminator_keeps_continuing() {
        let mut parser = DcsParser::new();
        let mut output = Vec::new();
        for &b in b"data without terminator" {
            let result = parser.dcs_parser_inner(b, &mut output);
            assert!(matches!(result, ParserOutcome::Continue));
        }
        assert_eq!(output, []);
    }

    #[test]
    fn trace_str_returns_string() {
        let mut parser = DcsParser::new();
        let mut output = Vec::new();
        parser.dcs_parser_inner(b'A', &mut output);
        let trace = parser.trace_str();
        assert!(trace.contains('A'));
    }

    #[test]
    fn contains_string_terminator_false_without_st() {
        let parser = DcsParser::new();
        assert!(!parser.contains_string_terminator());
    }

    #[test]
    fn tmux_passthrough_not_false_terminated_by_doubled_esc() {
        // A tmux passthrough that ends with \x1b\x1b\ should NOT be treated as ST.
        // Sequence: b"Ptmux;" + data + ESC ESC \
        let mut parser = DcsParser::new();
        // Set up a tmux passthrough sequence manually
        for &b in b"tmux;" {
            parser.sequence.push(b);
        }
        // Add inner ESC ESC \ (doubled ESC = even count → not real ST)
        parser.sequence.push(0x1b);
        parser.sequence.push(0x1b);
        parser.sequence.push(b'\\');
        assert!(!parser.contains_string_terminator());
    }

    #[test]
    fn tmux_passthrough_terminated_by_single_esc() {
        // A tmux passthrough ending with a single ESC \ is a real ST.
        let mut parser = DcsParser::new();
        for &b in b"tmux;" {
            parser.sequence.push(b);
        }
        // Single ESC \ (odd count → real ST)
        parser.sequence.push(0x1b);
        parser.sequence.push(b'\\');
        assert!(parser.contains_string_terminator());
    }

    // ── undouble_esc tests ────────────────────────────────────────────────

    #[test]
    fn undouble_esc_no_esc_bytes() {
        let data = b"hello world";
        let result = undouble_esc(data);
        assert_eq!(result, b"hello world");
    }

    #[test]
    fn undouble_esc_single_pair() {
        // ESC ESC → ESC
        let data = b"\x1b\x1b";
        let result = undouble_esc(data);
        assert_eq!(result, b"\x1b");
    }

    #[test]
    fn undouble_esc_multiple_pairs() {
        // Two doubled pairs with content between
        let data = b"\x1b\x1b_G\x1b\x1b\\";
        let result = undouble_esc(data);
        assert_eq!(result, b"\x1b_G\x1b\\");
    }

    #[test]
    fn undouble_esc_lone_esc_at_end() {
        // A single ESC at the end (not doubled) stays as-is
        let data = b"abc\x1b";
        let result = undouble_esc(data);
        assert_eq!(result, b"abc\x1b");
    }

    #[test]
    fn undouble_esc_empty() {
        let result = undouble_esc(b"");
        assert_eq!(result.len(), 0);
    }

    #[test]
    fn undouble_esc_triple_esc() {
        // Three consecutive ESC bytes: first two form a pair → ESC, the third
        // remains as a lone ESC.
        let data = b"\x1b\x1b\x1b";
        let result = undouble_esc(data);
        assert_eq!(result, b"\x1b\x1b");
    }

    // ------------------------------------------------------------------
    // Byte cap
    // ------------------------------------------------------------------

    /// A parser whose stored sequence is `prefix` padded with `x` to exactly
    /// `len` bytes. Avoids pushing 64 MiB a byte at a time in every test.
    fn parser_with_stored_len(prefix: &[u8], len: usize) -> DcsParser {
        let mut parser = DcsParser::new();
        parser.sequence = prefix.to_vec();
        parser.sequence.resize(len, b'x');
        parser
    }

    fn push_all(parser: &mut DcsParser, bytes: &[u8], output: &mut Vec<TerminalOutput>) {
        for &b in bytes {
            let outcome = parser.dcs_parser_inner(b, output);
            assert!(matches!(outcome, ParserOutcome::Continue));
        }
    }

    #[test]
    fn exactly_at_cap_is_dispatched() {
        // Stored bytes before the terminator: `P` + body == MAX_DCS_BYTES.
        let mut parser = parser_with_stored_len(b"P", MAX_DCS_BYTES);
        let mut output = Vec::new();
        // The terminator is not counted: the ESC is accepted at the cap...
        parser.dcs_parser_inner(0x1b, &mut output);
        // ...and `\` completes it.
        let outcome = parser.dcs_parser_inner(b'\\', &mut output);
        assert!(matches!(outcome, ParserOutcome::Finished));
        assert_eq!(output.len(), 1);
        let TerminalOutput::DeviceControlString(seq) = &output[0] else {
            panic!("expected a DCS output, got {:?}", output[0]);
        };
        assert_eq!(seq.len(), MAX_DCS_BYTES + 2);
    }

    #[test]
    fn tmux_exactly_at_cap_is_dispatched() {
        let mut parser = parser_with_stored_len(b"Ptmux;", MAX_DCS_BYTES);
        let mut output = Vec::new();
        parser.dcs_parser_inner(0x1b, &mut output);
        let outcome = parser.dcs_parser_inner(b'\\', &mut output);
        assert!(matches!(outcome, ParserOutcome::Finished));
        assert_eq!(output.len(), 1);
    }

    #[test]
    fn one_byte_over_cap_is_dropped() {
        let mut parser = parser_with_stored_len(b"P", MAX_DCS_BYTES);
        let mut output = Vec::new();
        push_all(&mut parser, b"x", &mut output);
        // Over the cap: buffer released, nothing emitted.
        assert_eq!(parser.sequence.capacity(), 0);
        parser.dcs_parser_inner(0x1b, &mut output);
        let outcome = parser.dcs_parser_inner(b'\\', &mut output);
        assert!(matches!(outcome, ParserOutcome::Finished));
        assert_eq!(output, []);
    }

    /// Drive `parser` (already at the cap) over it and through `ESC \`, and
    /// assert the single warn names `DCS` and the total length but not the
    /// marker.
    fn assert_overflow_warn_is_payload_free(mut parser: DcsParser) {
        let mut output = Vec::new();
        let events = crate::log_capture::capture(|| {
            push_all(&mut parser, b"x", &mut output);
            parser.dcs_parser_inner(0x1b, &mut output);
            let outcome = parser.dcs_parser_inner(b'\\', &mut output);
            assert!(matches!(outcome, ParserOutcome::Finished));
        });
        assert_eq!(output, []);
        let warns = crate::log_capture::warnings(&events);
        assert_eq!(warns.len(), 1, "{events:?}");
        let total = MAX_DCS_BYTES + 3;
        assert!(warns[0].1.contains("DCS"), "{warns:?}");
        assert!(
            warns[0].1.contains(&format!("total length {total} bytes")),
            "{warns:?}"
        );
        assert!(!warns[0].1.contains("SECRETMARK"), "{warns:?}");
    }

    #[test]
    fn overflow_warns_with_introducer_and_length_but_not_payload() {
        assert_overflow_warn_is_payload_free(parser_with_stored_len(b"PSECRETMARK", MAX_DCS_BYTES));
    }

    #[test]
    fn tmux_overflow_warns_with_introducer_and_length_but_not_payload() {
        assert_overflow_warn_is_payload_free(parser_with_stored_len(
            b"Ptmux;SECRETMARK",
            MAX_DCS_BYTES,
        ));
    }

    #[test]
    fn overflowed_plain_dcs_ends_only_at_a_real_st_or_a_bare_esc() {
        let mut parser = parser_with_stored_len(b"P", MAX_DCS_BYTES);
        let mut output = Vec::new();
        push_all(&mut parser, b"x", &mut output);
        // A lone backslash does not end it.
        push_all(&mut parser, b"\\", &mut output);
        // ESC `\` does.
        push_all(&mut parser, b"\x1b", &mut output);
        let outcome = parser.dcs_parser_inner(b'\\', &mut output);
        assert!(matches!(outcome, ParserOutcome::Finished));
        assert_eq!(output, []);

        // An ESC followed by anything else (ESC included) is a bare ESC: it
        // ends the sequence, dropped, leaving the next byte unconsumed.
        for next in [b'x', b'[', 0x1b] {
            let mut parser = parser_with_stored_len(b"P", MAX_DCS_BYTES);
            push_all(&mut parser, b"x\x1b", &mut output);
            let outcome = parser.dcs_parser_inner(next, &mut output);
            assert!(matches!(outcome, ParserOutcome::FinishedAtEsc), "{next:#x}");
            assert_eq!(output, []);
        }
    }

    #[test]
    fn overflowed_tmux_dcs_ends_at_an_unpaired_esc_but_not_a_doubled_one() {
        let overflowed = || {
            let mut parser = parser_with_stored_len(b"Ptmux;", MAX_DCS_BYTES);
            let mut output = Vec::new();
            push_all(&mut parser, b"x", &mut output);
            parser
        };
        let mut output = Vec::new();

        // A doubled ESC followed by a non-`\` byte is data.
        let mut parser = overflowed();
        push_all(&mut parser, b"\x1b\x1b[", &mut output);
        // An unpaired ESC (run of one, or of three) ends it...
        for run in [&b"\x1b"[..], b"\x1b\x1b\x1b"] {
            let mut parser = overflowed();
            push_all(&mut parser, run, &mut output);
            let outcome = parser.dcs_parser_inner(b'[', &mut output);
            assert!(matches!(outcome, ParserOutcome::FinishedAtEsc), "{run:?}");
        }
        // ...and the ST is still an unpaired ESC followed by `\`.
        push_all(&mut parser, b"\x1b", &mut output);
        let outcome = parser.dcs_parser_inner(b'\\', &mut output);
        assert!(matches!(outcome, ParserOutcome::Finished));
        assert_eq!(output, []);
    }

    // ------------------------------------------------------------------
    // A bare ESC ends the string
    // ------------------------------------------------------------------

    fn dcs_of(output: &[TerminalOutput]) -> &[u8] {
        let [TerminalOutput::DeviceControlString(seq)] = output else {
            panic!("expected a single DCS, got {output:?}");
        };
        seq
    }

    #[test]
    fn bare_esc_dispatches_the_body_as_if_st_had_arrived() {
        let mut parser = DcsParser::new();
        let mut output = Vec::new();
        push_all(&mut parser, b"$qm\x1b", &mut output);
        assert_eq!(output, []);
        let outcome = parser.dcs_parser_inner(b'[', &mut output);
        assert!(matches!(outcome, ParserOutcome::FinishedAtEsc));
        // The same bytes as the `ESC \`-terminated form.
        assert_eq!(dcs_of(&output), b"P$qm\x1b\\");
    }

    #[test]
    fn esc_followed_by_backslash_still_terminates() {
        let mut parser = DcsParser::new();
        let mut output = Vec::new();
        push_all(&mut parser, b"$qm\x1b", &mut output);
        let outcome = parser.dcs_parser_inner(b'\\', &mut output);
        assert!(matches!(outcome, ParserOutcome::Finished));
        assert_eq!(dcs_of(&output), b"P$qm\x1b\\");
    }

    #[test]
    fn esc_esc_in_a_plain_dcs_ends_it_at_the_second_esc() {
        let mut parser = DcsParser::new();
        let mut output = Vec::new();
        push_all(&mut parser, b"$qm\x1b", &mut output);
        let outcome = parser.dcs_parser_inner(0x1b, &mut output);
        assert!(matches!(outcome, ParserOutcome::FinishedAtEsc));
        assert_eq!(dcs_of(&output), b"P$qm\x1b\\");
    }

    #[test]
    fn tmux_doubled_esc_is_data_and_only_an_unpaired_esc_ends_the_string() {
        let mut parser = DcsParser::new();
        let mut output = Vec::new();
        // A doubled `ESC ESC [` is the wrapped CSI introducer: data.
        push_all(&mut parser, b"tmux;\x1b\x1b[31m\x1b\x1b\\", &mut output);
        assert_eq!(output, []);
        // The outer ST is an unpaired ESC followed by `\`.
        parser.dcs_parser_inner(0x1b, &mut output);
        let outcome = parser.dcs_parser_inner(b'\\', &mut output);
        assert!(matches!(outcome, ParserOutcome::Finished));
        assert_eq!(dcs_of(&output), b"Ptmux;\x1b\x1b[31m\x1b\x1b\\\x1b\\");
    }

    #[test]
    fn tmux_unpaired_esc_followed_by_another_byte_ends_the_string() {
        // `ESC ESC ESC [`: the first two are a pair (data), the third is bare.
        let mut parser = DcsParser::new();
        let mut output = Vec::new();
        push_all(&mut parser, b"tmux;a\x1b\x1b\x1b", &mut output);
        let outcome = parser.dcs_parser_inner(b'[', &mut output);
        assert!(matches!(outcome, ParserOutcome::FinishedAtEsc));
        assert_eq!(dcs_of(&output), b"Ptmux;a\x1b\x1b\x1b\\");
    }

    #[test]
    fn tmux_long_even_esc_run_is_data() {
        let mut parser = DcsParser::new();
        let mut output = Vec::new();
        push_all(&mut parser, b"tmux;", &mut output);
        let esc_run = 200_000;
        push_all(&mut parser, &vec![0x1b; esc_run], &mut output);
        let outcome = parser.dcs_parser_inner(b'[', &mut output);
        // An even run is all doubled pairs: data, no end.
        assert!(matches!(outcome, ParserOutcome::Continue));
        assert_eq!(output, []);
    }

    #[test]
    fn overflowed_tmux_dcs_with_doubled_escapes_ends_at_the_real_st() {
        let mut parser = parser_with_stored_len(b"Ptmux;", MAX_DCS_BYTES);
        let mut output = Vec::new();
        push_all(&mut parser, b"x", &mut output);
        assert_eq!(parser.sequence.capacity(), 0);

        // A doubled ESC followed by `\` is inner content, not the ST.
        push_all(&mut parser, b"\x1b\x1b\\", &mut output);
        // So is two doubled ESCs (run of four) followed by `\`.
        push_all(&mut parser, b"yy\x1b\x1b\x1b\x1b\\", &mut output);
        // An ESC, an inner doubled pair, then `\` makes a run of three: odd,
        // so this is a real ST.
        push_all(&mut parser, b"z\x1b\x1b", &mut output);
        parser.dcs_parser_inner(0x1b, &mut output);
        let outcome = parser.dcs_parser_inner(b'\\', &mut output);
        assert!(matches!(outcome, ParserOutcome::Finished));
        assert_eq!(output, []);
    }

    #[test]
    fn tmux_escape_run_is_carried_across_the_overflow_point() {
        // The ESC run that is still open when the cap is crossed must be
        // counted: here the buffer is MAX - 1 long, then three ESC bytes cross
        // the cap, so an odd run (3) is open and the next `\` is the real ST.
        let mut parser = parser_with_stored_len(b"Ptmux;", MAX_DCS_BYTES - 1);
        let mut output = Vec::new();
        push_all(&mut parser, b"\x1b\x1b\x1b", &mut output);
        assert_eq!(parser.sequence.capacity(), 0);
        let outcome = parser.dcs_parser_inner(b'\\', &mut output);
        assert!(matches!(outcome, ParserOutcome::Finished));
        assert_eq!(output, []);

        // Four ESC bytes cross the cap: an even run, so `\` is inner content
        // and only a following ESC `\` ends the sequence.
        let mut parser = parser_with_stored_len(b"Ptmux;", MAX_DCS_BYTES - 2);
        push_all(&mut parser, b"\x1b\x1b\x1b\x1b", &mut output);
        assert_eq!(parser.sequence.capacity(), 0);
        push_all(&mut parser, b"\\", &mut output);
        parser.dcs_parser_inner(0x1b, &mut output);
        let outcome = parser.dcs_parser_inner(b'\\', &mut output);
        assert!(matches!(outcome, ParserOutcome::Finished));
        assert_eq!(output, []);
    }

    #[test]
    fn overflowed_sequence_is_followed_by_normal_text() {
        let mut bytes = b"\x1bPq".to_vec();
        bytes.extend(std::iter::repeat_n(b'~', MAX_DCS_BYTES + 10));
        bytes.extend_from_slice(b"\x1b\\hello");

        let mut parser = FreminalAnsiParser::new();
        let output = parser.push(&bytes);
        assert_eq!(output, vec![TerminalOutput::Data(b"hello".to_vec())]);
    }

    // ------------------------------------------------------------------
    // CAN / SUB and C1 ST
    // ------------------------------------------------------------------

    #[test]
    fn can_and_sub_cancel_the_sequence_with_no_output() {
        for cancel in [0x18_u8, 0x1a] {
            let mut parser = DcsParser::new();
            let mut output = Vec::new();
            push_all(&mut parser, b"abc", &mut output);
            let outcome = parser.dcs_parser_inner(cancel, &mut output);
            assert!(matches!(outcome, ParserOutcome::Finished), "{outcome:?}");
            assert_eq!(output, []);
        }
    }

    #[test]
    fn can_cancels_an_overflowed_sequence() {
        let mut parser = parser_with_stored_len(b"P", MAX_DCS_BYTES);
        let mut output = Vec::new();
        // One more byte takes the stored sequence over the cap.
        assert!(matches!(
            parser.dcs_parser_inner(b'x', &mut output),
            ParserOutcome::Continue
        ));
        let outcome = parser.dcs_parser_inner(0x18, &mut output);
        assert!(matches!(outcome, ParserOutcome::Finished), "{outcome:?}");
        assert_eq!(output, []);
    }

    #[test]
    fn c1_st_dispatches_the_sequence_with_the_canonical_terminator() {
        let mut parser = DcsParser::new();
        let mut output = Vec::new();
        push_all(&mut parser, b"abc", &mut output);
        let outcome = parser.terminate_c1_st(&mut output);
        assert!(matches!(outcome, ParserOutcome::Finished), "{outcome:?}");
        assert_eq!(
            output,
            [TerminalOutput::DeviceControlString(b"Pabc\x1b\\".to_vec())]
        );
    }

    #[test]
    fn c1_st_drops_a_stored_trailing_esc() {
        let mut parser = DcsParser::new();
        let mut output = Vec::new();
        push_all(&mut parser, b"abc\x1b", &mut output);
        let outcome = parser.terminate_c1_st(&mut output);
        assert!(matches!(outcome, ParserOutcome::Finished), "{outcome:?}");
        assert_eq!(
            output,
            [TerminalOutput::DeviceControlString(b"Pabc\x1b\\".to_vec())]
        );
    }

    #[test]
    fn c1_st_keeps_a_doubled_esc_pair_at_the_end_of_a_tmux_body() {
        let mut parser = DcsParser::new();
        let mut output = Vec::new();
        push_all(&mut parser, b"tmux;a\x1b\x1b", &mut output);
        let outcome = parser.terminate_c1_st(&mut output);
        assert!(matches!(outcome, ParserOutcome::Finished), "{outcome:?}");
        // The pair stays whole, then the canonical terminator: a run of three.
        assert_eq!(dcs_of(&output), b"Ptmux;a\x1b\x1b\x1b\\");

        // An unpaired trailing ESC (a run of three) is still stripped.
        let mut parser = DcsParser::new();
        let mut output = Vec::new();
        push_all(&mut parser, b"tmux;a\x1b\x1b\x1b", &mut output);
        parser.terminate_c1_st(&mut output);
        assert_eq!(dcs_of(&output), b"Ptmux;a\x1b\x1b\x1b\\");
    }

    #[test]
    fn c1_st_rechecks_the_cap_once_a_doubled_esc_counts_as_data() {
        // `MAX - 1` stored bytes plus a doubled pair is `MAX + 1` of body: the
        // last ESC was uncounted only while it might have started the ST.
        let mut parser = parser_with_stored_len(b"Ptmux;", MAX_DCS_BYTES - 1);
        let mut output = Vec::new();
        push_all(&mut parser, b"\x1b\x1b", &mut output);
        let outcome = parser.terminate_c1_st(&mut output);
        assert!(matches!(outcome, ParserOutcome::Finished), "{outcome:?}");
        assert_eq!(output, []);

        // An unpaired trailing ESC at the same length leaves `MAX` of body.
        let mut parser = parser_with_stored_len(b"Ptmux;", MAX_DCS_BYTES);
        parser.dcs_parser_inner(0x1b, &mut output);
        parser.terminate_c1_st(&mut output);
        assert_eq!(dcs_of(&output).len(), MAX_DCS_BYTES + 2);
    }

    #[test]
    fn c1_st_ends_an_overflowed_sequence_with_no_output() {
        let mut parser = parser_with_stored_len(b"P", MAX_DCS_BYTES);
        let mut output = Vec::new();
        // One more byte takes the stored sequence over the cap.
        assert!(matches!(
            parser.dcs_parser_inner(b'x', &mut output),
            ParserOutcome::Continue
        ));
        let outcome = parser.terminate_c1_st(&mut output);
        assert!(matches!(outcome, ParserOutcome::Finished), "{outcome:?}");
        assert_eq!(output, []);
    }

    // ------------------------------------------------------------------
    // A dropped tmux-wrapped kitty graphics command is reported
    // ------------------------------------------------------------------

    /// A tmux wrapper's start around a kitty graphics chunk, ESC doubled.
    const TMUX_KITTY: &[u8] = b"Ptmux;\x1b\x1b_Gi=7,m=1;";

    /// Wrap `inner` in `levels` nested `DCS tmux;` envelopes, as the stored
    /// sequence of the outermost one (`P` first, no terminator).
    fn nested_stored(inner: &[u8], levels: usize) -> Vec<u8> {
        let mut bytes = inner.to_vec();
        for _ in 0..levels {
            let mut wrapped = b"Ptmux;".to_vec();
            for &b in &bytes {
                if b == 0x1b {
                    wrapped.push(0x1b);
                }
                wrapped.push(b);
            }
            // The next level's inner sequence starts with ESC, not `P`.
            bytes = [b"\x1b".as_slice(), &wrapped].concat();
        }
        bytes.remove(0);
        bytes
    }

    #[test]
    fn kind_is_kitty_only_for_a_tmux_wrapper_around_a_kitty_apc() {
        assert_eq!(kind_of(TMUX_KITTY), DcsKind::TmuxWrappedKittyGraphics);
        assert_eq!(
            kind_of(b"Ptmux;\x1b\x1b_Ga=q,i=1;\x1b\x1b\\"),
            DcsKind::TmuxWrappedKittyGraphics
        );

        for other in [
            &b"Ptmux;\x1b\x1b_Aa=q"[..], // another APC command
            b"Ptmux;\x1b\x1b]0;title",   // an OSC
            b"Ptmux;\x1b\x1b[31m",       // a CSI
            b"Ptmux;_G",                 // no ESC before the APC introducer
            b"Ptmux;",                   // empty wrapper
            b"Ptmux;\x1b",               // truncated mid-escape
            b"P$qm",                     // DECRQSS
            b"Pq~~~~",                   // sixel
            b"P",                        // nothing stored yet
            b"P\x1b_Gi=7,m=1;",          // plain DCS: not a tmux wrapper
            b"Pxtmux;\x1b\x1b_Gi=7",     // `tmux;` is not the introducer
        ] {
            assert_eq!(kind_of(other), DcsKind::Other, "{other:?}");
        }
    }

    #[test]
    fn kind_looks_through_nested_tmux_wrappers() {
        // `Ptmux;` + (ESC doubled) `ESC P tmux;` + (doubled again) `ESC _ G`.
        let two = nested_stored(b"\x1b_Gi=7,m=1;", 2);
        assert_eq!(kind_of(&two), DcsKind::TmuxWrappedKittyGraphics);
        let three = nested_stored(b"\x1b_Gi=7,m=1;", 3);
        assert_eq!(kind_of(&three), DcsKind::TmuxWrappedKittyGraphics);

        // A non-kitty command at the bottom of the nest is not reported.
        let osc = nested_stored(b"\x1b]0;title\x07", 3);
        assert_eq!(kind_of(&osc), DcsKind::Other);
    }

    #[test]
    fn kind_examines_only_a_bounded_prefix() {
        // Every level doubles the ESC bytes below it, so a deep nest pushes
        // the APC introducer past the examined prefix: classified `Other`,
        // not an unbounded scan.
        let deep = nested_stored(b"\x1b_Gi=7,m=1;", 14);
        assert!(deep.len() > KIND_PREFIX_BYTES);
        assert_eq!(kind_of(&deep), DcsKind::Other);

        // The prefix is cut at the cap, so a long body after a kitty
        // introducer does not change the answer.
        let mut long = TMUX_KITTY.to_vec();
        long.resize(KIND_PREFIX_BYTES * 4, b'x');
        assert_eq!(kind_of(&long), DcsKind::TmuxWrappedKittyGraphics);
    }

    #[test]
    fn passthrough_payload_kind_is_a_kitty_apc_or_a_wrapper_around_one() {
        assert!(is_kitty(b"\x1b_Gi=7,m=1;AAAA\x1b\\"));
        // One level deeper: the payload is itself a tmux wrapper (ESC still
        // doubled inside it) around a kitty APC.
        assert!(is_kitty(b"\x1bPtmux;\x1b\x1b_Gi=7,m=1;"));

        assert!(!is_kitty(b"\x1b_Aa=q;\x1b\\"));
        assert!(!is_kitty(b"\x1b]0;title\x07"));
        assert!(!is_kitty(b"\x1bPtmux;\x1b\x1b]0;title"));
        assert!(!is_kitty(b"\x1bP$qm\x1b\\"));
        assert!(!is_kitty(b"_Gi=7"));
        assert!(!is_kitty(b""));
        assert!(!is_kitty(b"\x1b"));
    }

    /// Drive `parser` (already at the cap) over it, then through `terminator`,
    /// returning what the terminator produced.
    fn drop_through(
        mut parser: DcsParser,
        terminator: &[u8],
    ) -> (ParserOutcome, Vec<TerminalOutput>) {
        let mut output = Vec::new();
        push_all(&mut parser, b"x", &mut output);
        assert_eq!(output, [], "nothing is emitted before the terminator");
        let (&last, rest) = terminator.split_last().expect("a terminator");
        push_all(&mut parser, rest, &mut output);
        assert_eq!(output, [], "nothing is emitted before the final byte");
        let outcome = parser.dcs_parser_inner(last, &mut output);
        (outcome, output)
    }

    #[test]
    fn overflowed_tmux_kitty_wrapper_reports_the_drop_at_its_terminator() {
        let (outcome, output) =
            drop_through(parser_with_stored_len(TMUX_KITTY, MAX_DCS_BYTES), b"\x1b\\");
        assert!(matches!(outcome, ParserOutcome::Finished), "{outcome:?}");
        assert_eq!(output, [TerminalOutput::KittyGraphicsDropped]);
    }

    #[test]
    fn overflowed_tmux_kitty_wrapper_reports_the_drop_at_a_bare_esc() {
        // An unpaired ESC followed by a non-`\` byte ends the string; the
        // byte is left for the top-level parser.
        let (outcome, output) =
            drop_through(parser_with_stored_len(TMUX_KITTY, MAX_DCS_BYTES), b"\x1b[");
        assert!(
            matches!(outcome, ParserOutcome::FinishedAtEsc),
            "{outcome:?}"
        );
        assert_eq!(output, [TerminalOutput::KittyGraphicsDropped]);
    }

    #[test]
    fn overflowed_tmux_kitty_wrapper_reports_the_drop_at_a_c1_st() {
        let mut parser = parser_with_stored_len(TMUX_KITTY, MAX_DCS_BYTES);
        let mut output = Vec::new();
        push_all(&mut parser, b"x", &mut output);
        let outcome = parser.terminate_c1_st(&mut output);
        assert!(matches!(outcome, ParserOutcome::Finished), "{outcome:?}");
        assert_eq!(output, [TerminalOutput::KittyGraphicsDropped]);
    }

    #[test]
    fn tmux_kitty_wrapper_made_oversize_by_a_trailing_doubled_esc_reports_the_drop() {
        // `MAX - 1` stored bytes plus a doubled pair is over the cap once the
        // last ESC is data; the drop happens at the C1 ST, not at overflow.
        let mut parser = parser_with_stored_len(TMUX_KITTY, MAX_DCS_BYTES - 1);
        let mut output = Vec::new();
        push_all(&mut parser, b"\x1b\x1b", &mut output);
        let outcome = parser.terminate_c1_st(&mut output);
        assert!(matches!(outcome, ParserOutcome::Finished), "{outcome:?}");
        assert_eq!(output, [TerminalOutput::KittyGraphicsDropped]);
    }

    #[test]
    fn cancelled_overflowed_tmux_kitty_wrapper_reports_nothing() {
        for cancel in [0x18_u8, 0x1a] {
            let mut parser = parser_with_stored_len(TMUX_KITTY, MAX_DCS_BYTES);
            let mut output = Vec::new();
            push_all(&mut parser, b"x", &mut output);
            let outcome = parser.dcs_parser_inner(cancel, &mut output);
            assert!(matches!(outcome, ParserOutcome::Finished), "{outcome:?}");
            assert_eq!(output, [], "{cancel:#x}");
        }
    }

    #[test]
    fn overflowed_dcs_that_is_not_a_tmux_kitty_wrapper_reports_nothing() {
        for prefix in [
            &b"Ptmux;\x1b\x1b]0;title"[..],
            b"Ptmux;\x1b\x1b_Aa=q;",
            b"P\x1b_Gi=7,m=1;",
            b"Pq",
        ] {
            let (outcome, output) =
                drop_through(parser_with_stored_len(prefix, MAX_DCS_BYTES), b"\x1b\\");
            assert!(matches!(outcome, ParserOutcome::Finished), "{prefix:?}");
            assert_eq!(output, [], "{prefix:?}");
        }
    }

    #[test]
    fn tmux_kitty_wrapper_at_the_cap_is_dispatched_not_reported() {
        let mut parser = parser_with_stored_len(TMUX_KITTY, MAX_DCS_BYTES);
        let mut output = Vec::new();
        push_all(&mut parser, b"\x1b", &mut output);
        let outcome = parser.dcs_parser_inner(b'\\', &mut output);
        assert!(matches!(outcome, ParserOutcome::Finished), "{outcome:?}");
        assert_eq!(dcs_of(&output).len(), MAX_DCS_BYTES + 2);
    }

    #[test]
    fn dropped_tmux_kitty_wrapper_keeps_stream_order_with_surrounding_output() {
        let mut bytes = b"before\x1bPtmux;\x1b\x1b_Gi=7,m=1;".to_vec();
        bytes.extend(std::iter::repeat_n(b'x', MAX_DCS_BYTES));
        bytes.extend_from_slice(b"\x1b\\after");

        let mut parser = FreminalAnsiParser::new();
        let output = parser.push(&bytes);
        assert_eq!(
            output,
            vec![
                TerminalOutput::Data(b"before".to_vec()),
                TerminalOutput::KittyGraphicsDropped,
                TerminalOutput::Data(b"after".to_vec()),
            ]
        );
    }

    // ------------------------------------------------------------------
    // A kitty graphics command that does not start the payload
    // ------------------------------------------------------------------

    /// A tmux wrapper's start (stored form, ESC doubled) around a CSI SGR and
    /// then a kitty graphics chunk: the chunk is the payload's second sequence.
    const TMUX_SGR_THEN_KITTY: &[u8] = b"Ptmux;\x1b\x1b[m\x1b\x1b_Gi=7,m=1;";

    #[test]
    fn kind_finds_a_kitty_command_after_another_sequence_in_the_payload() {
        assert_eq!(
            kind_of(TMUX_SGR_THEN_KITTY),
            DcsKind::TmuxWrappedKittyGraphics
        );
        // After an OSC that a bare ESC ended, and after text.
        assert_eq!(
            kind_of(b"Ptmux;\x1b\x1b]0;t\x1b\x1b_Gi=7,m=1;"),
            DcsKind::TmuxWrappedKittyGraphics
        );
        assert_eq!(
            kind_of(b"Ptmux;\x1b\x1b[mhello\x1b\x1b_Gi=7,m=1;"),
            DcsKind::TmuxWrappedKittyGraphics
        );
        // After a nested wrapper that ended, still at this level.
        assert_eq!(
            kind_of(b"Ptmux;\x1b\x1bPtmux;\x1b\x1b\x1b\x1b[m\x1b\x1b\\\x1b\x1b_Gi=7,m=1;"),
            DcsKind::TmuxWrappedKittyGraphics
        );

        // The other command after the SGR is not kitty graphics.
        assert_eq!(kind_of(b"Ptmux;\x1b\x1b[m\x1b\x1b_Aa=q;"), DcsKind::Other);
        assert_eq!(kind_of(b"Ptmux;\x1b\x1b[m\x1b\x1b]0;t"), DcsKind::Other);
        // A single ESC cannot occur in a tmux body, and `_G` without one is
        // text.
        assert_eq!(kind_of(b"Ptmux;\x1b\x1b[m_Gi=7"), DcsKind::Other);
    }

    #[test]
    fn kind_does_not_report_a_kitty_command_the_handler_would_not_replay() {
        // The handler drops a payload that does not start with ESC, so the
        // chunk behind it never runs and is not reported.
        assert_eq!(kind_of(b"Ptmux;text\x1b\x1b_Gi=7,m=1;"), DcsKind::Other);
        // The same holds for a nested wrapper's payload.
        assert_eq!(
            kind_of(b"Ptmux;\x1b\x1bPtmux;text\x1b\x1b\x1b\x1b_Gi=7,m=1;"),
            DcsKind::Other
        );
        // And a nested wrapper's data does not leak into the outer scan: the
        // doubled `ESC ESC _ G` inside it is data of the wrapper, and the
        // wrapper's own payload (`text ESC _ G`) does not start with ESC.
        assert_eq!(
            kind_of(b"Ptmux;\x1b\x1b[m\x1b\x1bPtmux;text\x1b\x1b\x1b\x1b_Gi=7;"),
            DcsKind::Other
        );
    }

    /// `Ptmux;` + a doubled SGR + `x` padding + a doubled kitty APC whose ESC
    /// pair starts at stored offset `at`.
    fn stored_with_kitty_at(at: usize) -> Vec<u8> {
        let mut bytes = b"Ptmux;\x1b\x1b[m".to_vec();
        bytes.resize(at, b'x');
        bytes.extend_from_slice(b"\x1b\x1b_Gi=7,m=1;");
        bytes
    }

    #[test]
    fn kind_scans_the_kitty_command_up_to_the_prefix_bound_and_no_further() {
        // The command's last examined byte is `G`: it must lie inside the
        // prefix. The ESC pair is four bytes (ESC ESC _ G) from the bound.
        let last_inside = KIND_PREFIX_BYTES - 4;
        assert_eq!(
            kind_of(&stored_with_kitty_at(last_inside)),
            DcsKind::TmuxWrappedKittyGraphics,
            "`G` is the last byte of the prefix"
        );
        assert_eq!(
            kind_of(&stored_with_kitty_at(last_inside + 1)),
            DcsKind::Other,
            "`G` is one byte past the prefix"
        );
        assert_eq!(
            kind_of(&stored_with_kitty_at(KIND_PREFIX_BYTES * 3)),
            DcsKind::Other
        );
    }

    #[test]
    fn passthrough_payload_finds_a_kitty_command_after_another_sequence() {
        assert!(is_kitty(b"\x1b[m\x1b_Gi=7,m=1;AAAA\x1b\\"));
        assert!(is_kitty(b"\x1b]0;t\x07\x1b_Gi=7,m=1;"));
        assert!(is_kitty(b"\x1b[mtext\x1b_Gi=7,m=1;"));
        // ESC ESC introduces what follows the second ESC.
        assert!(is_kitty(b"\x1b[m\x1b\x1b_Gi=7,m=1;"));
        // Inside a nested wrapper that follows another sequence.
        assert!(is_kitty(b"\x1b[m\x1bPtmux;\x1b\x1b_Gi=7,m=1;"));
        // A nested wrapper, ended by its ST, then the chunk.
        assert!(is_kitty(b"\x1bPtmux;\x1b\x1b[m\x1b\\\x1b_Gi=7,m=1;"));

        assert!(!is_kitty(b"\x1b[m\x1b_Aa=q;"));
        assert!(!is_kitty(b"\x1b[mtext_Gi=7"));
        assert!(!is_kitty(b"\x1b[m"));
        // A nested wrapper whose payload does not start with ESC is dropped by
        // the handler, so the kitty-looking bytes inside it never run.
        assert!(!is_kitty(b"\x1b[m\x1bPtmux;text\x1b\x1b_Gi=7;"));
        // A payload that does not start with ESC is not replayed at all.
        assert!(!is_kitty(b"text\x1b_Gi=7,m=1;"));
    }

    /// A payload of an SGR, `x` padding, then a kitty command whose `ESC`
    /// is at offset `at`.
    fn payload_with_kitty_at(at: usize) -> Vec<u8> {
        let mut bytes = b"\x1b[m".to_vec();
        bytes.resize(at, b'x');
        bytes.extend_from_slice(b"\x1b_Gi=7,m=1;");
        bytes
    }

    #[test]
    fn passthrough_payload_scans_the_kitty_command_up_to_the_prefix_bound_and_no_further() {
        // `ESC _ G` is three bytes: it fits when its ESC is at bound - 3.
        assert!(is_kitty(&payload_with_kitty_at(KIND_PREFIX_BYTES - 3)));
        assert!(!is_kitty(&payload_with_kitty_at(KIND_PREFIX_BYTES - 2)));
        assert!(!is_kitty(&payload_with_kitty_at(KIND_PREFIX_BYTES)));
        assert!(!is_kitty(&payload_with_kitty_at(KIND_PREFIX_BYTES * 4)));
    }

    // ------------------------------------------------------------------
    // The 8-bit APC introducer inside a payload
    // ------------------------------------------------------------------

    #[test]
    fn eight_bit_apc_is_not_a_kitty_command_at_the_start_of_a_tmux_payload() {
        // A payload starts with ESC, and `ESC 0x9F` is not an APC: the replay
        // parser reads it as an unrecognised escape, in either mode.
        for modes in [SEVEN_BIT, EIGHT_BIT] {
            let is_kitty = |p: &[u8]| passthrough_payload_is_kitty_graphics(p, modes);
            assert!(!is_kitty(b"\x1b\x9fGi=7,m=1;AAAA\x1b\\"), "{modes:?}");
            assert!(!is_kitty(b"\x1bPtmux;\x1b\x1b\x9fGi=7,m=1;"), "{modes:?}");
            assert_eq!(
                DcsKind::of(b"Ptmux;\x1b\x1b\x9fGi=7,m=1;", modes),
                DcsKind::Other,
                "{modes:?}"
            );
            assert_eq!(
                DcsKind::of(b"Ptmux;\x9fGi=7,m=1;", modes),
                DcsKind::Other,
                "{modes:?}"
            );
        }
        // The 7-bit form of each does count.
        assert!(is_kitty(b"\x1b_Gi=7,m=1;"));
        assert_eq!(
            kind_of(b"Ptmux;\x1b\x1b_Gi=7,m=1;"),
            DcsKind::TmuxWrappedKittyGraphics
        );
    }

    #[test]
    fn eight_bit_apc_after_another_sequence_counts_only_under_s8c1t() {
        let payload = b"\x1b[m\x9fGi=7,m=1;AAAA\x1b\\";
        assert!(passthrough_payload_is_kitty_graphics(payload, EIGHT_BIT));
        assert!(!passthrough_payload_is_kitty_graphics(payload, SEVEN_BIT));
        // VT52 mode has no 8-bit C1 controls.
        assert!(!passthrough_payload_is_kitty_graphics(
            payload,
            EIGHT_BIT_VT52
        ));

        // The stored form of a wrapper around it (ESC doubled).
        let stored = b"Ptmux;\x1b\x1b[m\x9fGi=7,m=1;";
        assert_eq!(
            DcsKind::of(stored, EIGHT_BIT),
            DcsKind::TmuxWrappedKittyGraphics
        );
        assert_eq!(DcsKind::of(stored, SEVEN_BIT), DcsKind::Other);
        assert_eq!(DcsKind::of(stored, EIGHT_BIT_VT52), DcsKind::Other);

        // After text and after an OSC the string ended, too.
        assert!(passthrough_payload_is_kitty_graphics(
            b"\x1b[mtext\x9fGi=7,m=1;",
            EIGHT_BIT
        ));
        assert!(passthrough_payload_is_kitty_graphics(
            b"\x1b]0;t\x07\x9fGi=7,m=1;",
            EIGHT_BIT
        ));
        // Inside a nested wrapper that follows another sequence.
        assert!(passthrough_payload_is_kitty_graphics(
            b"\x1b[m\x1bPtmux;\x1b\x1b[m\x9fGi=7,m=1;",
            EIGHT_BIT
        ));
    }

    #[test]
    fn eight_bit_apc_that_is_not_a_kitty_command_is_not_reported() {
        // Another APC command, and an APC with no command byte.
        assert!(!passthrough_payload_is_kitty_graphics(
            b"\x1b[m\x9fAa=q;\x1b\\",
            EIGHT_BIT
        ));
        assert!(!passthrough_payload_is_kitty_graphics(
            b"\x1b[m\x9f",
            EIGHT_BIT
        ));
    }

    #[test]
    fn a_0x9f_that_continues_a_utf8_character_is_not_an_apc() {
        // `ß` is C3 9F: the 0x9F is text, as the replay parser reads it, so
        // the `G` after it is text too.
        assert!(!passthrough_payload_is_kitty_graphics(
            b"\x1b[m\xc3\x9fGi=7,m=1;",
            EIGHT_BIT
        ));
        assert_eq!(
            DcsKind::of(b"Ptmux;\x1b\x1b[m\xc3\x9fGi=7,m=1;", EIGHT_BIT),
            DcsKind::Other
        );
        // A stray 0x9F after a character that is whole is an introducer again.
        assert!(passthrough_payload_is_kitty_graphics(
            b"\x1b[m\xc3\x9f\x9fGi=7,m=1;",
            EIGHT_BIT
        ));
        // And a 0x9F that is not a valid continuation of an open character
        // breaks it and is an introducer.
        assert!(passthrough_payload_is_kitty_graphics(
            b"\x1b[m\xe0\x9fGi=7,m=1;",
            EIGHT_BIT
        ));
    }

    #[test]
    fn a_0x9f_inside_a_string_body_is_not_an_apc() {
        // The OSC body is data until BEL, so the 0x9F inside it starts nothing.
        assert!(!passthrough_payload_is_kitty_graphics(
            b"\x1b]0;t\x9fGi=7,m=1;\x07",
            EIGHT_BIT
        ));
    }

    #[test]
    fn a_payload_that_selects_s8c1t_reads_a_later_0x9f_as_an_apc() {
        // `ESC SP G` is S8C1T: the replay parser follows it, so the 0x9F after
        // it is an introducer even though the payload started in 7-bit mode.
        let payload = b"\x1b G\x9fGi=7,m=1;";
        assert!(passthrough_payload_is_kitty_graphics(payload, SEVEN_BIT));
        // And `ESC SP F` (S7C1T) takes it away again.
        assert!(!passthrough_payload_is_kitty_graphics(
            b"\x1b F\x9fGi=7,m=1;",
            EIGHT_BIT
        ));
    }

    /// 7-bit controls selected, VT52 mode.
    const SEVEN_BIT_VT52: ReplayModes = ReplayModes {
        vt52_mode: Decanm::Vt52,
        s8c1t_mode: S8c1t::SevenBit,
    };

    #[test]
    fn seven_bit_apc_is_not_a_kitty_command_in_vt52_mode() {
        // VT52 has no APC: `ESC _` is not an introducer there.
        for modes in [SEVEN_BIT_VT52, EIGHT_BIT_VT52] {
            let is_kitty = |p: &[u8]| passthrough_payload_is_kitty_graphics(p, modes);
            assert!(!is_kitty(b"\x1b_Gi=7,m=1;AAAA\x1b\\"), "{modes:?}");
            assert!(!is_kitty(b"\x1b[m\x1b_Gi=7,m=1;"), "{modes:?}");
            assert_eq!(
                DcsKind::of(b"Ptmux;\x1b\x1b_Gi=7,m=1;", modes),
                DcsKind::Other,
                "{modes:?}"
            );
        }
        // The same bytes are a kitty command in ANSI mode.
        assert!(is_kitty(b"\x1b_Gi=7,m=1;AAAA\x1b\\"));
    }

    #[test]
    fn a_nested_wrapper_is_not_a_wrapper_in_vt52_mode() {
        // `ESC P` is not a DCS in VT52, so the bytes after it are not a payload
        // to replay.
        let payload = b"\x1b[m\x1bPtmux;\x1b\x1b_Gi=7,m=1;";
        assert!(passthrough_payload_is_kitty_graphics(payload, SEVEN_BIT));
        assert!(!passthrough_payload_is_kitty_graphics(
            payload,
            SEVEN_BIT_VT52
        ));
    }

    #[test]
    fn a_payload_that_switches_decanm_is_followed_by_the_7_bit_scan() {
        // `CSI ? 2 l` enters VT52 mode, where the later `ESC _ G` is not an APC.
        assert!(!is_kitty(b"\x1b[?2l\x1b_Gi=7,m=1;"));
        // `ESC <` leaves VT52 mode, where it is one again.
        assert!(passthrough_payload_is_kitty_graphics(
            b"\x1b<\x1b_Gi=7,m=1;",
            SEVEN_BIT_VT52
        ));
        // An APC before the switch counts in the mode it was read under.
        assert!(is_kitty(b"\x1b_Gi=7,m=1;\x1b\\\x1b[?2l"));
    }

    #[test]
    fn a_nested_wrapper_is_classified_under_the_mode_the_payload_switched_to() {
        // The payload selects S8C1T and then nests a wrapper around an 8-bit
        // kitty command: replayed, the command runs.
        let selects = b"\x1b G\x1bPtmux;\x1b\x1b[m\x9fGi=7,m=1;";
        assert!(is_kitty(selects));
        // Without the selection, or after S7C1T takes it back, it is text.
        assert!(!is_kitty(b"\x1b[m\x1bPtmux;\x1b\x1b[m\x9fGi=7,m=1;"));
        assert!(!passthrough_payload_is_kitty_graphics(
            b"\x1b F\x1bPtmux;\x1b\x1b[m\x9fGi=7,m=1;",
            EIGHT_BIT
        ));
        // Under an 8-bit seed the nested command counts with no selection.
        assert!(passthrough_payload_is_kitty_graphics(
            b"\x1b[m\x1bPtmux;\x1b\x1b[m\x9fGi=7,m=1;",
            EIGHT_BIT
        ));

        // The stored form of the outer wrapper (every ESC doubled).
        let stored = b"Ptmux;\x1b\x1b G\x1b\x1bPtmux;\x1b\x1b\x1b\x1b[m\x9fGi=7,m=1;";
        assert_eq!(
            DcsKind::of(stored, SEVEN_BIT),
            DcsKind::TmuxWrappedKittyGraphics
        );
    }

    /// A parser that reads 8-bit C1 controls, capped at `cap` bytes per DCS.
    fn eight_bit_parser_with_cap(cap: usize) -> FreminalAnsiParser {
        let mut parser = FreminalAnsiParser::with_dcs_cap(cap);
        parser.s8c1t_mode = freminal_common::buffer_states::modes::s8c1t::S8c1t::EightBit;
        parser
    }

    #[test]
    fn dropped_wrapper_reports_one_drop_for_each_introducer_form_of_the_wrapper() {
        let body = b"tmux;\x1b\x1b_Gi=7,m=1;";
        let mut seven = b"\x1bP".to_vec();
        seven.extend_from_slice(body);
        seven.extend(std::iter::repeat_n(b'x', 100));
        seven.extend_from_slice(b"\x1b\\");
        let mut eight = b"\x90".to_vec();
        eight.extend_from_slice(body);
        eight.extend(std::iter::repeat_n(b'x', 100));
        eight.extend_from_slice(b"\x1b\\");

        assert_eq!(
            FreminalAnsiParser::with_dcs_cap(64).push(&seven),
            vec![TerminalOutput::KittyGraphicsDropped]
        );
        assert_eq!(
            eight_bit_parser_with_cap(64).push(&eight),
            vec![TerminalOutput::KittyGraphicsDropped]
        );
    }

    #[test]
    fn dropped_wrapper_around_an_eight_bit_apc_reports_nothing() {
        for body in [
            &b"tmux;\x1b\x1b\x9fGi=7,m=1;"[..],
            b"tmux;\x9fGi=7,m=1;",
            b"tmux;\x1b\x1b[m\x1b\x1b\x9fGi=7,m=1;",
        ] {
            let mut wire = b"\x1bP".to_vec();
            wire.extend_from_slice(body);
            wire.extend(std::iter::repeat_n(b'x', 100));
            wire.extend_from_slice(b"\x1b\\");
            assert_eq!(
                eight_bit_parser_with_cap(64).push(&wire),
                vec![],
                "{body:?}"
            );
        }
    }

    /// A wrapper (7-bit introducer) over a cap of 64 bytes whose payload is
    /// `body` (stored form, ESC doubled), then padding and the ST, then text.
    fn oversize_wrapper(body: &[u8]) -> Vec<u8> {
        let mut wire = b"\x1bPtmux;".to_vec();
        wire.extend_from_slice(body);
        wire.extend(std::iter::repeat_n(b'x', 100));
        wire.extend_from_slice(b"\x1b\\after");
        wire
    }

    #[test]
    fn dropped_wrapper_reports_one_drop_for_an_eight_bit_apc_after_another_sequence_under_s8c1t() {
        let wire = oversize_wrapper(b"\x1b\x1b[m\x9fGi=7,m=1;");
        assert_eq!(
            eight_bit_parser_with_cap(64).push(&wire),
            vec![
                TerminalOutput::KittyGraphicsDropped,
                TerminalOutput::Data(b"after".to_vec()),
            ]
        );
        // The 8-bit DCS introducer carries the same state.
        let mut eight_dcs = wire;
        eight_dcs.splice(..2, [0x90]);
        assert_eq!(
            eight_bit_parser_with_cap(64).push(&eight_dcs),
            vec![
                TerminalOutput::KittyGraphicsDropped,
                TerminalOutput::Data(b"after".to_vec()),
            ]
        );
    }

    #[test]
    fn dropped_wrapper_reports_nothing_for_an_eight_bit_apc_in_seven_bit_mode() {
        let wire = oversize_wrapper(b"\x1b\x1b[m\x9fGi=7,m=1;");
        assert_eq!(
            FreminalAnsiParser::with_dcs_cap(64).push(&wire),
            vec![TerminalOutput::Data(b"after".to_vec())]
        );
    }

    #[test]
    fn dropped_wrapper_reports_nothing_for_an_eight_bit_apc_in_vt52_mode() {
        // The DCS parser is told the payload is replayed under VT52 with 8-bit
        // controls selected, which reads no 8-bit C1 control.
        let mut wire = b"tmux;\x1b\x1b[m\x9fGi=7,m=1;".to_vec();
        wire.extend(std::iter::repeat_n(b'x', 100));
        wire.extend_from_slice(b"\x1b\\");
        for (modes, expected) in [
            (EIGHT_BIT, vec![TerminalOutput::KittyGraphicsDropped]),
            (EIGHT_BIT_VT52, vec![]),
        ] {
            let mut parser = DcsParser::with_cap(64).with_replay_modes(modes);
            let mut output = Vec::new();
            let (&last, rest) = wire.split_last().expect("a terminator");
            push_all(&mut parser, rest, &mut output);
            let outcome = parser.dcs_parser_inner(last, &mut output);
            assert!(matches!(outcome, ParserOutcome::Finished), "{outcome:?}");
            assert_eq!(output, expected, "{modes:?}");
        }
    }

    #[test]
    fn dropped_wrapper_reports_nothing_for_a_seven_bit_apc_in_vt52_mode() {
        // The DCS parser is told the payload is replayed under VT52, where
        // `ESC _` is not an APC.
        let mut wire = b"tmux;\x1b\x1b_Gi=7,m=1;".to_vec();
        wire.extend(std::iter::repeat_n(b'x', 100));
        wire.extend_from_slice(b"\x1b\\");
        for (modes, expected) in [
            (SEVEN_BIT, vec![TerminalOutput::KittyGraphicsDropped]),
            (SEVEN_BIT_VT52, vec![]),
            (EIGHT_BIT_VT52, vec![]),
        ] {
            let mut parser = DcsParser::with_cap(64).with_replay_modes(modes);
            let mut output = Vec::new();
            let (&last, rest) = wire.split_last().expect("a terminator");
            push_all(&mut parser, rest, &mut output);
            let outcome = parser.dcs_parser_inner(last, &mut output);
            assert!(matches!(outcome, ParserOutcome::Finished), "{outcome:?}");
            assert_eq!(output, expected, "{modes:?}");
        }
    }

    #[test]
    fn dropped_wrapper_reports_one_drop_for_a_nested_wrapper_after_s8c1t_in_the_payload() {
        // Stored form (every ESC doubled) of a payload that selects S8C1T and
        // then nests a wrapper around `ESC [ m 0x9F G`.
        let selects = oversize_wrapper(b"\x1b\x1b G\x1b\x1bPtmux;\x1b\x1b\x1b\x1b[m\x9fGi=7,m=1;");
        assert_eq!(
            FreminalAnsiParser::with_dcs_cap(64).push(&selects),
            vec![
                TerminalOutput::KittyGraphicsDropped,
                TerminalOutput::Data(b"after".to_vec()),
            ]
        );
        // Without the selection the `0x9F` is text and nothing is reported.
        let plain = oversize_wrapper(b"\x1b\x1b[m\x1b\x1bPtmux;\x1b\x1b\x1b\x1b[m\x9fGi=7,m=1;");
        assert_eq!(
            FreminalAnsiParser::with_dcs_cap(64).push(&plain),
            vec![TerminalOutput::Data(b"after".to_vec())]
        );
    }

    #[test]
    fn dropped_wrapper_reports_nothing_when_the_0x9f_continues_a_utf8_character() {
        let wire = oversize_wrapper(b"\x1b\x1b[m\xc3\x9fGi=7,m=1;");
        assert_eq!(
            eight_bit_parser_with_cap(64).push(&wire),
            vec![TerminalOutput::Data(b"after".to_vec())]
        );
    }

    #[test]
    fn dropped_wrapper_reports_a_kitty_command_after_another_sequence() {
        let mut wire = b"\x1bPtmux;\x1b\x1b[m\x1b\x1b_Gi=7,m=1;".to_vec();
        wire.extend(std::iter::repeat_n(b'x', 100));
        wire.extend_from_slice(b"\x1b\\after");
        assert_eq!(
            FreminalAnsiParser::with_dcs_cap(64).push(&wire),
            vec![
                TerminalOutput::KittyGraphicsDropped,
                TerminalOutput::Data(b"after".to_vec()),
            ]
        );
    }

    // ------------------------------------------------------------------
    // The cap is injectable for tests and is `MAX_DCS_BYTES` otherwise
    // ------------------------------------------------------------------

    #[test]
    fn the_default_cap_is_sixty_four_mebibytes() {
        assert_eq!(MAX_DCS_BYTES, 64 * 1024 * 1024);
        assert_eq!(DcsParser::new().cap(), MAX_DCS_BYTES);
        assert_eq!(DcsParser::default().cap(), MAX_DCS_BYTES);
    }

    #[test]
    fn a_lowered_cap_governs_dispatch_and_the_drop() {
        assert_eq!(DcsParser::with_cap(8).cap(), 8);

        // `P` + 7 body bytes is exactly the cap: dispatched.
        let at_cap = FreminalAnsiParser::with_dcs_cap(8).push(b"\x1bP1234567\x1b\\");
        assert_eq!(
            at_cap,
            vec![TerminalOutput::DeviceControlString(
                b"P1234567\x1b\\".to_vec()
            )]
        );
        // One more byte: dropped.
        assert_eq!(
            FreminalAnsiParser::with_dcs_cap(8).push(b"\x1bP12345678\x1b\\"),
            vec![]
        );
    }

    #[test]
    fn the_drop_warning_names_the_cap_in_force_and_not_the_payload() {
        let mut parser = FreminalAnsiParser::with_dcs_cap(8);
        let events = crate::log_capture::capture(|| {
            let _ = parser.push(b"\x1bPSECRETMARK123\x1b\\");
        });
        let warns = crate::log_capture::warnings(&events);
        assert_eq!(warns.len(), 1, "{events:?}");
        assert!(warns[0].1.contains("8-byte cap"), "{warns:?}");
        assert!(!warns[0].1.contains("SECRETMARK"), "{warns:?}");
    }
}
