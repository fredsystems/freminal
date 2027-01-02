// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Keyboard and mouse input translation from egui events to terminal bytes.

use crate::gui::{
    mouse::{
        PointerButtonHold, PreviousMouseState, handle_pointer_button, handle_pointer_scroll,
        motion_position_changed, motion_track_wants_report,
    },
    selection_unit::{
        EdgeAsk, UnitAsk, WindowUnit, apply_resolved_unit, request_unit, track_edge_request,
    },
    view_state::{
        LogicalCell, PasteAudience, PasteGuardMode, PasteOrigin, PendingPaste, PendingUnit,
        SelectionUnit, UnitSide, ViewState,
    },
};

use conv2::ConvUtil;
use crossbeam_channel::Sender;
use egui::{Event, InputState, Key, Modifiers, PointerButton, Rect};
use freminal_common::buffer_states::buffer_type::BufferType;
use freminal_common::buffer_states::command_block::{CommandBlock, CommandBlockId};
use freminal_common::buffer_states::modes::{
    alternate_scroll::AlternateScroll, decarm::Decarm, mouse::MouseTrack,
};
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_common::config::MacosOptionAsAlt;
use freminal_common::keybindings::{BindingKey, BindingMap, BindingModifiers, KeyAction};
use freminal_common::send_or_log;
use freminal_terminal_emulator::{
    input::{
        EncodeModes, FunctionalKey, KeyEvent, KeyEventType, KeyId, KeyModifiers,
        TerminalInputPayload,
    },
    io::{
        END_OF_ROW, InputEvent, ScrollTarget, SelectionShape, SelectionUnitKind, UnitRequestSlot,
    },
    recording::{EventPayload, RecordingContext},
    snapshot::TerminalSnapshot,
    terminal_handler::InputReportingReset,
};
use freminal_windowing::{KeyOrigin, KeyTransition, SideModifiers};
use std::time::Instant;

use super::alt_text::HostPlatform;
use super::coords::{
    cursor_buffer_row, encode_egui_mouse_pos, visible_window_start, visible_window_start_for,
};
use super::held_keys::{HeldKeys, RawKeyQueue};
use super::key_event_builder::build_key_event;
use super::key_identity::KeyIdentityTable;
pub use super::key_input::{BroadcastTarget, broadcast_targets};
use super::key_input::{KeyInput, KeyOutcome, KeySender, encode_modes_for_pane};
use super::keyboard_handoff::{KeyboardAfter, keyboard_after};
use super::middle_click::{MiddleClickPasteRequest, MiddleClickPolicy};
use super::primary_selection::{PrimarySelectionPolicy, publish_settled_selection};
use super::prompt_click::{PromptClickPolicy, PromptClickRelease};
use super::pty_mouse_report::{release_forgotten_press, release_forgotten_presses};
use super::reported_presses::PressReport;
use super::shift_override::{ButtonPhase, ButtonRoute, route_pointer_button};
use super::widget::hit_test_placeholder;
use crate::gui::action_applicability::{ActionApplicability, PaneDecidedAction};
use crate::gui::command_blocks::BlockRows;
use crate::gui::folding::{ScrollDir, compute_extra_rows, compute_fold_ranges};
use crate::gui::panes::PaneLife;
use crate::gui::panes::copy_request::{CopyDestination, SelectionAfterCopy};

/// Build an [`InputEvent::ScrollView`] for a target raw scroll offset,
/// computing the fold-aware `extra_rows` the renderer needs at that offset.
///
/// The offset is a distance from the live bottom of `snap`, and output that
/// arrives before the PTY thread applies the request would shift it, so the
/// event names the row at the top of that view (and the reflow generation it
/// is numbered in) instead. An offset of `0` asks for the live bottom, and an
/// offset past `snap.max_scroll_offset` names the oldest row the snapshot
/// holds.
///
/// `extra_rows` is the number of rows that must be flattened above the normal
/// visible window so the screen stays full after collapsing every fold that
/// overlaps the window (see [`compute_extra_rows`]). When no fold is in view
/// it is `0`.
pub fn scroll_event(
    snap: &TerminalSnapshot,
    folded_blocks: &std::collections::HashSet<CommandBlockId>,
    offset: usize,
) -> InputEvent {
    let extra_rows = if folded_blocks.is_empty() {
        0
    } else {
        let ranges = compute_fold_ranges(&snap.command_blocks, snap.row_base, folded_blocks);
        let win_start = visible_window_start_for(snap, offset);
        compute_extra_rows(&ranges, win_start, snap.term_height)
    };
    // A request past what the snapshot can scroll clamps to it; when nothing
    // can scroll (no scrollback, or the alternate screen) that is the live
    // bottom, and naming the live top row instead would pin a view that has
    // nowhere to be.
    let clamped = offset.min(snap.max_scroll_offset);
    let target = if clamped == 0 {
        ScrollTarget::LiveBottom
    } else {
        let top_index = visible_window_start_for(snap, clamped);
        ScrollTarget::TopRow {
            row: snap.row_base.saturating_add(top_index),
            numbered_in: snap.reflow_latest,
            history: snap.history_epoch,
        }
    };
    InputEvent::ScrollView { target, extra_rows }
}

/// Map an on-screen row (0 = top of the painted terminal area) to a
/// buffer-absolute row, accounting for command-block folds and the
/// bottom-anchored extra-row window.
///
/// Mirrors the renderer's `FoldLayout`: screen → rendered → snapshot →
/// buffer. When the screen row lands on a fold placeholder, the folded block's
/// first row is returned (so a click/selection on the placeholder anchors at
/// the block). When no fold is in view this is exactly
/// `visible_window_start(snap) + screen_row`.
pub(super) fn screen_row_to_buffer_row(
    snap: &TerminalSnapshot,
    folded_blocks: &std::collections::HashSet<CommandBlockId>,
    screen_row: usize,
) -> usize {
    if folded_blocks.is_empty() && snap.window_extra_rows == 0 {
        return visible_window_start(snap) + screen_row;
    }
    let ranges = compute_fold_ranges(&snap.command_blocks, snap.row_base, folded_blocks);
    let flat_window_start = visible_window_start(snap).saturating_sub(snap.window_extra_rows);
    let snap_rows = snap.term_height.saturating_add(snap.window_extra_rows);
    let translated = crate::gui::folding::translate_ranges_to_snapshot(&ranges, flat_window_start);
    let row_map = crate::gui::folding::RowMap::new(snap_rows, &translated);
    let render_skip = row_map
        .rendered_row_count()
        .saturating_sub(snap.term_height);
    let rendered = screen_row.saturating_add(render_skip);
    match row_map.rendered_to_snapshot(rendered) {
        Some(crate::gui::folding::RenderedRow::Snapshot(snap_row)) => flat_window_start + snap_row,
        Some(crate::gui::folding::RenderedRow::Placeholder(range)) => {
            flat_window_start + range.start_row
        }
        // Below the last rendered row → clamp to the live bottom.
        None => visible_window_start(snap) + snap.term_height.saturating_sub(1),
    }
}

/// Compute a new raw scroll offset for a scroll request expressed in
/// **rendered rows** (visible lines), skipping over rows hidden inside
/// collapsed folds so each step moves the view by exactly one visible line.
///
/// Delegates to [`crate::gui::folding::apply_rendered_scroll`]. When no fold is
/// in view this is exactly `current ± steps` (clamped), matching the unfolded
/// behaviour.
pub(super) fn scrolled_offset(
    snap: &TerminalSnapshot,
    folded_blocks: &std::collections::HashSet<CommandBlockId>,
    current: usize,
    dir: crate::gui::folding::ScrollDir,
    steps: usize,
) -> usize {
    if folded_blocks.is_empty() {
        return match dir {
            crate::gui::folding::ScrollDir::Up => {
                current.saturating_add(steps).min(snap.max_scroll_offset)
            }
            crate::gui::folding::ScrollDir::Down => current.saturating_sub(steps),
        };
    }
    let ranges = compute_fold_ranges(&snap.command_blocks, snap.row_base, folded_blocks);
    crate::gui::folding::apply_rendered_scroll(
        &ranges,
        snap.total_rows,
        snap.term_height,
        snap.max_scroll_offset,
        current,
        dir,
        steps,
    )
}

/// Re-send the current scroll window to the PTY so the snapshot's
/// `window_extra_rows` is recomputed after a fold/unfold action.
///
/// Folding does not change `view_state.scroll_offset`, but it does change how
/// many extra rows the renderer needs above the window. Without this resend
/// the new extra-row count would not take effect until the user's next scroll
/// event. Sends at the *current* offset.
pub(super) fn resend_scroll_window(
    snap: &TerminalSnapshot,
    view_state: &ViewState,
    input_tx: &Sender<InputEvent>,
) {
    send_or_log!(
        input_tx,
        scroll_event(snap, &view_state.folded_blocks, view_state.scroll_offset),
        "Failed to send scroll window to PTY consumer"
    );
}

/// Send the queued raw keys, or drop them while terminal input is held back.
///
/// `suppression` is the pane's decision for this frame
/// (`PaneRenderCache::raw_key_suppression`), which includes the one-frame tail
/// after an overlay closes or a border drag ends, and a search bar, command
/// history or right-click menu that closed in this frame. A held-back key is
/// discarded, not kept for later: it was pressed while something else owned
/// the keyboard, and replaying it afterwards would type it into the terminal
/// out of context. A key that went down while held back is remembered in the
/// window's record ([`RawKeyQueue`]), so its repeats and its release are not
/// sent once the terminal is free either.
///
/// In a frame a shortcut handed the keyboard on, the keys queued before it
/// and the releases of keys the program saw go down are still the pane's,
/// whatever `suppression` says of what it brought up, and the presses after
/// it are held back with their text kept (see
/// [`RawKeyQueue::admit_before_handoff`]).
///
/// Returns whether any key reached the pane ([`RawKeyDrain`]); dropped keys
/// never do.
pub(in crate::gui) fn deliver_pending_raw_keys(
    queue: RawKeyQueue<'_>,
    suppression: super::widget::InputSuppression,
    input_tx: &Sender<InputEvent>,
    snap: &TerminalSnapshot,
    key_broadcast_targets: &[BroadcastTarget],
    option_policy: MacosOptionAsAlt,
    pane_life: &mut PaneLife,
) -> RawKeyDrain {
    let admitted = match queue.admit_before_handoff() {
        Ok(earlier) => earlier,
        Err(queue) => match suppression {
            super::widget::InputSuppression::Suppressed => {
                queue.withhold();
                return RawKeyDrain::NothingSent;
            }
            super::widget::InputSuppression::Accepting => queue.admit(),
        },
    };
    drain_pending_raw_keys(
        admitted,
        input_tx,
        snap,
        key_broadcast_targets,
        option_policy,
        pane_life,
    )
}

/// Drain queued raw key events for the active pane, describing each as a
/// [`KeyEvent`](freminal_terminal_emulator::input::KeyEvent) with
/// [`build_key_event`] and sending it through the same [`KeySender`] as the
/// egui keys.
///
/// A raw key is one of the keys the windowing layer intercepts before egui
/// can see it: keypad keys, media keys, and print, pause and menu. The queue
/// holds the key's [`KeyRecord`](freminal_windowing::KeyRecord), so the key is
/// identified exactly as an egui key is, with the per-side modifier state of
/// the event itself.
///
/// ## Why this runs on the render path, not inside `on_raw_key_event`
///
/// `App::on_raw_key_event` fires at winit-event time, outside the render path
/// where the active pane and its snapshot are in scope. The raw events are
/// queued on `PerWindowState::pending_raw_keys` and this function is called
/// once per frame, after the active pane's `show()` (it needs that pane's
/// snapshot and the overlay and border-drag suppression state `show()` was
/// handed). A raw key is therefore sent after the pane's other input of the
/// same frame, not at its position among that input.
///
/// ## Encoding
///
/// The pane's modes decide the bytes (kitty flags, DECKPAM, DECCKM, S8C1T,
/// VT52). `NumLock` is read per keypad key from what the layout says the key
/// means: a digit is a digit and `Home` is `Home`, so a `NumLock`-on keypad
/// digit sends the digit even in application keypad mode.
///
/// A release the pane's kitty flags do not report encodes as nothing, and a
/// repeat is dropped while DECARM is reset, as for every other key.
///
/// ## Input suppression
///
/// The caller is responsible for NOT calling this while an overlay owns
/// keyboard input (global `ui_overlay_open`, or a per-pane search /
/// command-history / context-menu overlay), or while a pane-border
/// drag-to-resize is in progress (`border_drag_active`) — in any of these
/// cases it clears the queue instead of draining, so intercepted keys
/// cannot bypass the overlay/resize and reach the PTY. See the drain call
/// site in `app_impl.rs`.
///
/// The caller asks the pane's render cache
/// (`PaneRenderCache::raw_key_suppression`), which carries the decision `show()`
/// made this frame, so the one-frame tail after an overlay closes or a
/// border drag ends holds raw keys back exactly as it holds back the pane's
/// other input. It also carries whether a search bar, command history or
/// context menu was open as `show()` took the frame's input, so one that
/// `show()` then closed still holds them back.
///
/// ## Focus-synthesized keys
///
/// A press winit generates when the window gains focus, to describe a key
/// already held, is skipped: egui-winit ignores such presses, and sending one
/// would type a key the user did not press. A synthetic release is sent.
///
/// ## Bindings and recording
///
/// The binding map is not consulted: a raw key is never a binding. A raw key
/// is not recorded to a FREC recording.
///
/// ## Broadcast
///
/// Sends each key to every one of `key_broadcast_targets` when broadcast input
/// is active, encoded under that target's own modes and gated by that target's
/// DECARM, as other genuine keyboard input is fanned out elsewhere in this
/// module.
///
/// ## Held panes
///
/// A held pane's child has ended. Its keys are encoded under
/// [`encode_modes_for_pane`], so a release or a bare modifier press produces no
/// bytes; a key press that a plain terminal would type instead marks the pane
/// to close through `pane_life`, and is neither sent nor broadcast.
pub fn drain_pending_raw_keys(
    pending: &mut Vec<freminal_windowing::RawKeyEvent>,
    input_tx: &Sender<InputEvent>,
    snap: &TerminalSnapshot,
    key_broadcast_targets: &[BroadcastTarget],
    option_policy: MacosOptionAsAlt,
    pane_life: &mut PaneLife,
) -> RawKeyDrain {
    if pending.is_empty() {
        return RawKeyDrain::NothingSent;
    }
    let mut sender = KeySender {
        modes: encode_modes_for_pane(snap, *pane_life),
        input_tx,
        broadcast_targets: key_broadcast_targets,
        recording_ctx: None,
        repeat_characters: snap.repeat_keys,
        pane_life,
    };
    let mut drain = RawKeyDrain::NothingSent;
    for event in pending.drain(..) {
        let record = event.record;
        // winit generates a press at focus-in for each key already held.
        // egui-winit ignores it, and so does this path: the key was not
        // pressed now, and sending it would type a spurious key into the
        // application. A synthetic release is forwarded, as egui-winit
        // forwards it.
        if record.origin == KeyOrigin::FocusSynthesized && record.transition == KeyTransition::Press
        {
            continue;
        }
        if let Some(key_event) =
            build_key_event(&record, record.sides, HostPlatform::CURRENT, option_policy)
            && sender.send(&key_event, None) == KeyOutcome::Sent
        {
            drain = RawKeyDrain::Sent;
        }
    }
    drain
}

/// What [`drain_pending_raw_keys`] did for the pane itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawKeyDrain {
    /// At least one key was sent to the pane's PTY.
    Sent,
    /// No key reached the pane: none was queued, or each was skipped, encoded
    /// to nothing or closed a held pane. A broadcast copy does not count.
    NothingSent,
}

/// The per-side held-modifier state that should carry across a focus change.
///
/// On focus-loss we clear held-key tracking: the terminal may miss the
/// release of a key held at the moment focus left (the user releases it in
/// another window), so retaining a held side would report a phantom-held key
/// afterward. Per the transition-only binding decision no synthetic release is
/// emitted — the next real key press rebuilds tracking honestly. On focus-gain
/// the current value is preserved (real modifier state arrives via the
/// compositor's `ModifiersChanged`, or synthetic key presses).
pub(super) fn held_keys_after_focus_change(focused: bool, current: SideModifiers) -> SideModifiers {
    if focused {
        current
    } else {
        SideModifiers::default()
    }
}

/// Convert egui [`PointerButton`] to a recording button number
/// (0=left, 1=middle, 2=right, 3+=extra).
const fn pointer_button_to_u8(b: PointerButton) -> u8 {
    match b {
        PointerButton::Primary => 0,
        PointerButton::Secondary => 2,
        PointerButton::Middle => 1,
        PointerButton::Extra1 => 3,
        PointerButton::Extra2 => 4,
    }
}

/// Convert an egui [`Key`] to the keybinding layer's [`BindingKey`].
///
/// Returns `None` for keys that have no `BindingKey` equivalent (numpad
/// variants, media keys, etc.) — those fall through to the normal PTY
/// dispatch path unchanged.
pub(in crate::gui) const fn egui_key_to_binding_key(key: Key) -> Option<BindingKey> {
    match key {
        Key::A => Some(BindingKey::A),
        Key::B => Some(BindingKey::B),
        Key::C => Some(BindingKey::C),
        Key::D => Some(BindingKey::D),
        Key::E => Some(BindingKey::E),
        Key::F => Some(BindingKey::F),
        Key::G => Some(BindingKey::G),
        Key::H => Some(BindingKey::H),
        Key::I => Some(BindingKey::I),
        Key::J => Some(BindingKey::J),
        Key::K => Some(BindingKey::K),
        Key::L => Some(BindingKey::L),
        Key::M => Some(BindingKey::M),
        Key::N => Some(BindingKey::N),
        Key::O => Some(BindingKey::O),
        Key::P => Some(BindingKey::P),
        Key::Q => Some(BindingKey::Q),
        Key::R => Some(BindingKey::R),
        Key::S => Some(BindingKey::S),
        Key::T => Some(BindingKey::T),
        Key::U => Some(BindingKey::U),
        Key::V => Some(BindingKey::V),
        Key::W => Some(BindingKey::W),
        Key::X => Some(BindingKey::X),
        Key::Y => Some(BindingKey::Y),
        Key::Z => Some(BindingKey::Z),
        Key::Num0 => Some(BindingKey::Num0),
        Key::Num1 => Some(BindingKey::Num1),
        Key::Num2 => Some(BindingKey::Num2),
        Key::Num3 => Some(BindingKey::Num3),
        Key::Num4 => Some(BindingKey::Num4),
        Key::Num5 => Some(BindingKey::Num5),
        Key::Num6 => Some(BindingKey::Num6),
        Key::Num7 => Some(BindingKey::Num7),
        Key::Num8 => Some(BindingKey::Num8),
        Key::Num9 => Some(BindingKey::Num9),
        Key::F1 => Some(BindingKey::F1),
        Key::F2 => Some(BindingKey::F2),
        Key::F3 => Some(BindingKey::F3),
        Key::F4 => Some(BindingKey::F4),
        Key::F5 => Some(BindingKey::F5),
        Key::F6 => Some(BindingKey::F6),
        Key::F7 => Some(BindingKey::F7),
        Key::F8 => Some(BindingKey::F8),
        Key::F9 => Some(BindingKey::F9),
        Key::F10 => Some(BindingKey::F10),
        Key::F11 => Some(BindingKey::F11),
        Key::F12 => Some(BindingKey::F12),
        Key::ArrowUp => Some(BindingKey::ArrowUp),
        Key::ArrowDown => Some(BindingKey::ArrowDown),
        Key::ArrowLeft => Some(BindingKey::ArrowLeft),
        Key::ArrowRight => Some(BindingKey::ArrowRight),
        Key::Home => Some(BindingKey::Home),
        Key::End => Some(BindingKey::End),
        Key::PageUp => Some(BindingKey::PageUp),
        Key::PageDown => Some(BindingKey::PageDown),
        Key::Insert => Some(BindingKey::Insert),
        Key::Delete => Some(BindingKey::Delete),
        Key::Backspace => Some(BindingKey::Backspace),
        Key::Tab => Some(BindingKey::Tab),
        Key::Enter => Some(BindingKey::Enter),
        Key::Space => Some(BindingKey::Space),
        Key::Escape => Some(BindingKey::Escape),
        Key::Plus => Some(BindingKey::Plus),
        Key::Minus => Some(BindingKey::Minus),
        Key::Equals => Some(BindingKey::Equals),
        Key::Comma => Some(BindingKey::Comma),
        Key::Period => Some(BindingKey::Period),
        Key::Semicolon => Some(BindingKey::Semicolon),
        Key::Colon => Some(BindingKey::Colon),
        Key::Slash => Some(BindingKey::Slash),
        Key::Backslash => Some(BindingKey::Backslash),
        Key::OpenBracket => Some(BindingKey::OpenBracket),
        Key::CloseBracket => Some(BindingKey::CloseBracket),
        Key::Backtick => Some(BindingKey::Backtick),
        Key::Quote => Some(BindingKey::Quote),
        Key::Pipe => Some(BindingKey::Pipe),
        _ => None,
    }
}

/// Convert egui [`Modifiers`] to the keybinding layer's [`BindingModifiers`].
///
/// `m.command` (macOS Cmd) is mapped to `ctrl = true` — matching the
/// behaviour of [`egui_mods_to_key_modifiers`].
pub(in crate::gui) const fn egui_mods_to_binding_mods(m: Modifiers) -> BindingModifiers {
    BindingModifiers {
        ctrl: m.ctrl || m.command,
        shift: m.shift,
        alt: m.alt,
    }
}

/// Resolve which command block (if any) the `FoldPreviousCommand` action
/// should operate on.
///
/// Selection order:
///
/// 1. If the PTY cursor row falls inside a completed block's
///    `[command_start_row, end_row]` range, that block is chosen.  This is
///    the future-facing path for when scrollback-cursor navigation or
///    pane gutter clicks let the user point at a
///    specific historical block.
/// 2. Otherwise, the most recently completed block is chosen — i.e. the
///    last block in `command_blocks` whose `end_row` is set.  In normal
///    interactive use the PTY cursor lives on the active prompt line,
///    which is always *after* every completed block, so case 1 never
///    matches and this fallback is the path users actually exercise.
///
/// Blocks with no end row (running ones, and ones finished on the alternate
/// screen) and blocks that never saw an OSC
/// 133 `C` marker (`command_start_row.is_none()`) are not foldable and
/// are excluded from both passes.
///
/// Returns `None` only if no completed block exists in the snapshot at
/// all, in which case the keybinding silently no-ops.
fn find_fold_target(snap: &TerminalSnapshot) -> Option<CommandBlockId> {
    let cursor_row = cursor_buffer_row(snap);
    // Block rows are logical numbers; resolve them to the snapshot's buffer
    // indices (a block whose prompt row was evicted no longer exists).
    let rows_of = |b: &CommandBlock| BlockRows::resolve(b, snap.row_base);
    let is_completed = |b: &&CommandBlock| {
        rows_of(b).is_some_and(|r| r.command_start.is_some() && r.end.is_some())
    };

    // Pass 1: cursor inside a completed block's body.
    if let Some(block) = snap.command_blocks.iter().filter(is_completed).find(|b| {
        rows_of(b).is_some_and(|r| match (r.command_start, r.end) {
            (Some(start), Some(end)) => cursor_row >= start && cursor_row <= end,
            _ => false,
        })
    }) {
        return Some(block.id);
    }

    // Pass 2: most recent completed block (VecDeque pushes back, so newest
    // is last → iterate in reverse).
    snap.command_blocks
        .iter()
        .rev()
        .find(is_completed)
        .map(|b| b.id)
}

/// Return the output row range `[output_start_row, end_row]` for a
/// command block, if both bounds are present.
///
/// Blocks without an OSC 133 `C` marker (`output_start_row == None`) or
/// blocks with no end row (still running, or finished on the alternate screen)
/// cannot have their output copied and return `None`.
///
/// The bounds are buffer indices of the snapshot whose oldest retained row is
/// numbered `row_base` (the block stores logical row numbers).
pub(super) fn block_output_range(
    block: &CommandBlock,
    row_base: RowNumber,
) -> Option<(usize, usize)> {
    let rows = BlockRows::resolve(block, row_base)?;
    match (rows.output_start, rows.end) {
        (Some(start), Some(end)) if start <= end => Some((start, end)),
        _ => None,
    }
}

/// Find the most recently completed command block (newest first that has
/// a finished `end_row` *and* a captured `output_start_row`).
///
/// "Completed" here is stricter than [`find_fold_target`]'s notion: copy
/// actions require the C marker to have fired so we know where the
/// output region begins. Blocks missing `output_start_row` are skipped
/// even if `end_row` is set.
pub(super) fn find_last_copyable_block(snap: &TerminalSnapshot) -> Option<&CommandBlock> {
    snap.command_blocks
        .iter()
        .rev()
        .find(|b| block_output_range(b, snap.row_base).is_some())
}

/// Find the completed command block the PTY cursor is inside, if any.
///
/// Resolves the cursor to a buffer row first ([`cursor_buffer_row`]), then
/// defers to [`find_block_containing_row`].
fn find_block_at_cursor(snap: &TerminalSnapshot) -> Option<&CommandBlock> {
    find_block_containing_row(snap, cursor_buffer_row(snap))
}

/// Find the command block whose `[command_start_row, end_row]` row range
/// contains `row`, where `row` is a retained buffer index of `snap`.
///
/// Used by the right-click "Copy Command Output" menu entry and by
/// `CopyCommandOutputAtCursor` to map a visible row back to a block.
/// Blocks with no end row (running, or finished on the alternate screen) and blocks missing
/// `command_start_row` are skipped. If multiple blocks cover the same
/// row (which should not happen for well-formed OSC 133 streams), the
/// first match in insertion order wins.
pub(super) fn find_block_containing_row(
    snap: &TerminalSnapshot,
    row: usize,
) -> Option<&CommandBlock> {
    snap.command_blocks.iter().find(|b| {
        BlockRows::resolve(b, snap.row_base).is_some_and(|r| match (r.command_start, r.end) {
            (Some(start), Some(end)) => row >= start && row <= end,
            _ => false,
        })
    })
}

/// Send an `ExtractSelection` event covering the full-width rows
/// `[start_row, end_row]` to the PTY consumer.
///
/// The range ends at [`END_OF_ROW`], so each row is taken whole even where it
/// is stored wider than the screen; the buffer's `extract_text` clamps per row
/// to the cells it has.
///
/// On success the copy is registered as in flight on
/// `view_state.copy_request`; the reply is received by a later frame. The
/// selection is cleared when the copy completes only if it is still the one
/// that was current when the copy was requested. Failure to send is logged
/// at error level and nothing is registered.
fn request_output_range_copy(
    view_state: &mut ViewState,
    input_tx: &Sender<InputEvent>,
    snap: &TerminalSnapshot,
    start_row: usize,
    end_row: usize,
) {
    // `start_row` / `end_row` are retained indices of `snap`; the event
    // carries stable row numbers so the PTY thread extracts the same rows even
    // if it has evicted some since this snapshot.
    match input_tx.send(InputEvent::ExtractSelection {
        start_row: snap.row_number_at(start_row),
        start_col: 0,
        end_row: snap.row_number_at(end_row),
        end_col: END_OF_ROW,
        reflow: view_state.applied_reflow,
        shape: SelectionShape::Linear,
    }) {
        Ok(()) => view_state.copy_request.begin(
            CopyDestination::Clipboard,
            SelectionAfterCopy::ClearIfUnchanged(view_state.selection.clone()),
            Instant::now(),
        ),
        Err(e) => error!("Failed to send ExtractSelection (command output): {e}"),
    }
}

/// The retained index of the topmost row in view.
const fn window_start(snap: &TerminalSnapshot) -> usize {
    snap.total_rows
        .saturating_sub(snap.term_height)
        .saturating_sub(snap.scroll_offset)
}

/// The retained indices of the prompt rows that are still in the buffer.
fn prompt_indices(snap: &TerminalSnapshot) -> impl Iterator<Item = usize> + '_ {
    snap.prompt_rows
        .iter()
        .filter_map(|&row| snap.retained_index_of(row))
}

/// Whether folding every finished command block would draw a fold that is not
/// drawn now.
fn would_fold_more(view_state: &ViewState, snap: &TerminalSnapshot) -> bool {
    let mut folded = view_state.folded_blocks.clone();
    folded.extend(
        snap.command_blocks
            .iter()
            .filter(|block| block.end_row.is_some())
            .map(|block| block.id),
    );
    compute_fold_ranges(&snap.command_blocks, snap.row_base, &folded)
        .iter()
        .any(|range| !view_state.folded_blocks.contains(&range.command_block_id))
}

/// Whether `action`, run by [`dispatch_binding_action`] or on the pane's search
/// matches with the same arguments, would do anything useful in this pane.
///
/// `scroll_offset` is where a scroll would start from. It is separate from
/// `view_state`, whose own offset is stale until the frame's pane loop, or
/// whatever else dispatches the action, takes the snapshot's.
pub(in crate::gui) fn pane_action_applicability(
    action: PaneDecidedAction,
    view_state: &ViewState,
    scroll_offset: usize,
    snap: &TerminalSnapshot,
    pane_life: PaneLife,
) -> ActionApplicability {
    let would_scroll = |dir, steps| {
        scrolled_offset(snap, &view_state.folded_blocks, scroll_offset, dir, steps) != scroll_offset
    };
    ActionApplicability::when(match action {
        PaneDecidedAction::Copy => view_state.selection.normalised().is_some(),
        PaneDecidedAction::SearchNext | PaneDecidedAction::SearchPrev => {
            !view_state.search_state.matches.is_empty()
        }
        PaneDecidedAction::ScrollPageUp => would_scroll(ScrollDir::Up, snap.term_height),
        PaneDecidedAction::ScrollPageDown => would_scroll(ScrollDir::Down, snap.term_height),
        PaneDecidedAction::ScrollLineUp => would_scroll(ScrollDir::Up, 1),
        PaneDecidedAction::ScrollLineDown => would_scroll(ScrollDir::Down, 1),
        PaneDecidedAction::ScrollToTop => scroll_offset != snap.max_scroll_offset,
        PaneDecidedAction::ScrollToBottom => scroll_offset != 0,
        PaneDecidedAction::ResetTerminal => pane_life.accepts_reports(),
        PaneDecidedAction::FoldPreviousCommand => find_fold_target(snap).is_some(),
        PaneDecidedAction::FoldAll => would_fold_more(view_state, snap),
        PaneDecidedAction::UnfoldAll => !view_state.folded_blocks.is_empty(),
        PaneDecidedAction::PrevCommand => {
            let start = window_start(snap);
            prompt_indices(snap).any(|row| row < start)
        }
        PaneDecidedAction::NextCommand => {
            let start = window_start(snap);
            snap.scroll_offset > 0 && prompt_indices(snap).any(|row| row > start)
        }
        PaneDecidedAction::CopyLastCommandOutput => find_last_copyable_block(snap).is_some(),
        PaneDecidedAction::CopyCommandOutputAtCursor => find_block_at_cursor(snap)
            .is_some_and(|block| block_output_range(block, snap.row_base).is_some()),
    })
}

/// Dispatch a [`KeyAction`] that was resolved from the binding map.
///
/// Handles the subset of actions that can be executed inside
/// `write_input_to_terminal`: clipboard copy and all scrollback actions.
/// All other actions (zoom, open settings, tab management, etc.) cannot be
/// handled here — they require access to GUI state that is not available at
/// this call site.  Those actions are collected in `deferred_actions` so the
/// caller can propagate them to the GUI layer.
///
/// `view_state` must already have followed `snap`'s reflows and hold its scroll
/// offset, as the frame's pane loop leaves it.
///
/// **All bound keys are consumed** — they are never forwarded to the PTY,
/// regardless of whether the action is handled here or deferred.
///
/// Returns [`ResetRefusal::PaneHeld`] when the action was Reset Terminal and
/// the pane's program has exited, so nothing was sent.
// Clippy `too_many_lines` fires at 106 lines because the
// in-body `if let Err` blocks are `send_or_log!` macro calls (which rustfmt
// formats on multiple lines). The function is a flat `match` over
// `KeyAction` variants — splitting it would just move the match into helper
// functions that each forward one variant, which adds indirection without
// clarity. Suppressing for this specific function.
#[allow(clippy::too_many_lines)]
pub(in crate::gui) fn dispatch_binding_action(
    action: KeyAction,
    view_state: &mut ViewState,
    input_tx: &Sender<InputEvent>,
    snap: &TerminalSnapshot,
    pane_life: PaneLife,
    deferred_actions: &mut Vec<KeyAction>,
) -> ResetRefusal {
    let mut reset_refusal = ResetRefusal::NotRefused;
    match action {
        // `KeyAction::Paste` is intentionally NOT handled here. It is deferred
        // to `dispatch_deferred_action` (via the `other` arm below) so the
        // smart paste guard can analyze the clipboard with access to
        // the live config and the per-window confirm dialog, which are not
        // reachable at this input-layer call site.
        KeyAction::Copy if let Some((start, end)) = view_state.selection.normalised() => {
            if let Err(e) = input_tx.send(InputEvent::ExtractSelection {
                start_row: start.row,
                start_col: start.col,
                end_row: end.row,
                end_col: end.col,
                reflow: view_state.applied_reflow,
                shape: view_state.selection.shape,
            }) {
                error!("Failed to send ExtractSelection to PTY consumer: {e}");
            } else {
                view_state.copy_request.begin(
                    CopyDestination::Clipboard,
                    SelectionAfterCopy::ClearIfUnchanged(view_state.selection.clone()),
                    Instant::now(),
                );
            }
        }
        KeyAction::ScrollPageUp => {
            let new_offset = scrolled_offset(
                snap,
                &view_state.folded_blocks,
                view_state.scroll_offset,
                crate::gui::folding::ScrollDir::Up,
                snap.term_height,
            );
            if new_offset != view_state.scroll_offset {
                view_state.scroll_offset = new_offset;
                send_or_log!(
                    input_tx,
                    scroll_event(snap, &view_state.folded_blocks, new_offset),
                    "Failed to send scroll offset to PTY consumer"
                );
            }
        }
        KeyAction::ScrollPageDown => {
            let new_offset = scrolled_offset(
                snap,
                &view_state.folded_blocks,
                view_state.scroll_offset,
                crate::gui::folding::ScrollDir::Down,
                snap.term_height,
            );
            if new_offset != view_state.scroll_offset {
                view_state.scroll_offset = new_offset;
                send_or_log!(
                    input_tx,
                    scroll_event(snap, &view_state.folded_blocks, new_offset),
                    "Failed to send scroll offset to PTY consumer"
                );
            }
        }
        KeyAction::ScrollToTop => {
            let new_offset = snap.max_scroll_offset;
            if new_offset != view_state.scroll_offset {
                view_state.scroll_offset = new_offset;
                send_or_log!(
                    input_tx,
                    scroll_event(snap, &view_state.folded_blocks, new_offset),
                    "Failed to send scroll offset to PTY consumer"
                );
            }
        }
        KeyAction::ScrollToBottom
            if pane_action_applicability(
                PaneDecidedAction::ScrollToBottom,
                view_state,
                view_state.scroll_offset,
                snap,
                pane_life,
            ) == ActionApplicability::Applies =>
        {
            view_state.scroll_offset = 0;
            send_or_log!(
                input_tx,
                scroll_event(snap, &view_state.folded_blocks, 0),
                "Failed to send scroll offset to PTY consumer"
            );
        }
        KeyAction::ScrollLineUp => {
            let new_offset = scrolled_offset(
                snap,
                &view_state.folded_blocks,
                view_state.scroll_offset,
                crate::gui::folding::ScrollDir::Up,
                1,
            );
            if new_offset != view_state.scroll_offset {
                view_state.scroll_offset = new_offset;
                send_or_log!(
                    input_tx,
                    scroll_event(snap, &view_state.folded_blocks, new_offset),
                    "Failed to send scroll offset to PTY consumer"
                );
            }
        }
        KeyAction::ScrollLineDown => {
            let new_offset = scrolled_offset(
                snap,
                &view_state.folded_blocks,
                view_state.scroll_offset,
                crate::gui::folding::ScrollDir::Down,
                1,
            );
            if new_offset != view_state.scroll_offset {
                view_state.scroll_offset = new_offset;
                send_or_log!(
                    input_tx,
                    scroll_event(snap, &view_state.folded_blocks, new_offset),
                    "Failed to send scroll offset to PTY consumer"
                );
            }
        }
        KeyAction::ClearScrollback => {
            // Reset the local scroll offset so the next render pulls from the
            // live view — the PTY side will also drop its requested_scroll_offset
            // when it processes the ClearScrollback event. Doing it here
            // avoids one frame of stale rendering if the user was scrolled
            // back at the moment they pressed the key.
            view_state.scroll_offset = 0;
            send_or_log!(
                input_tx,
                InputEvent::ClearScrollback,
                "Failed to send ClearScrollback to PTY consumer"
            );
        }
        // Acts on this pane only: `input_tx` is the focused pane's own
        // channel, and the broadcast-input fan-out applies to typed bytes, not
        // to actions. A pane whose program has exited has no child to reset,
        // so the request is not sent and the refusal is returned for the
        // caller, which knows which pane this is, to say so in a toast; this
        // call site cannot raise one.
        KeyAction::ResetTerminal => {
            if request_terminal_reset(input_tx, pane_life) == TerminalResetRequest::PaneHeld {
                reset_refusal = ResetRefusal::PaneHeld;
            }
        }
        KeyAction::FoldPreviousCommand => {
            if let Some(id) = find_fold_target(snap) {
                view_state.toggle_fold(id);
                resend_scroll_window(snap, view_state, input_tx);
            }
        }
        KeyAction::FoldAll => {
            view_state.fold_all(snap.command_blocks.iter());
            resend_scroll_window(snap, view_state, input_tx);
        }
        KeyAction::UnfoldAll => {
            view_state.unfold_all();
            resend_scroll_window(snap, view_state, input_tx);
        }
        KeyAction::CopyLastCommandOutput => {
            if let Some(block) = find_last_copyable_block(snap)
                && let Some((start_row, end_row)) = block_output_range(block, snap.row_base)
            {
                request_output_range_copy(view_state, input_tx, snap, start_row, end_row);
            }
        }
        KeyAction::CopyCommandOutputAtCursor => {
            if let Some(block) = find_block_at_cursor(snap)
                && let Some((start_row, end_row)) = block_output_range(block, snap.row_base)
            {
                request_output_range_copy(view_state, input_tx, snap, start_row, end_row);
            }
        }
        // All other actions (zoom, settings, tabs, etc.) require GUI state
        // not available here.  Defer them to the GUI layer.
        other => deferred_actions.push(other),
    }
    reset_refusal
}

/// Ask a pane's PTY consumer to reset its terminal.
///
/// The one place the [`InputEvent::ResetTerminal`] request is made: the bound
/// key and the Edit menu entry both call it, so the two cannot diverge.
///
/// Once the pane's program has exited (the pane is held, or already marked to
/// close) there is nothing to reset: the request is not sent and
/// [`TerminalResetRequest::PaneHeld`] tells the caller to say so.
#[must_use]
pub fn request_terminal_reset(
    input_tx: &Sender<InputEvent>,
    pane_life: PaneLife,
) -> TerminalResetRequest {
    if !pane_life.accepts_reports() {
        return TerminalResetRequest::PaneHeld;
    }
    send_or_log!(
        input_tx,
        InputEvent::ResetTerminal,
        "Failed to send ResetTerminal to PTY consumer"
    );
    TerminalResetRequest::Sent
}

/// What [`request_terminal_reset`] did with a reset request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalResetRequest {
    /// The pane's PTY consumer was asked to reset its terminal.
    Sent,
    /// The pane's program has exited (the pane is held or closing): nothing
    /// was sent.
    PaneHeld,
}

/// Whether a Reset Terminal key was refused by the pane it was pressed in.
///
/// Reported by [`dispatch_binding_action`] and carried out of
/// [`write_input_to_terminal`] so the caller, which knows the pane, can say so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetRefusal {
    /// No Reset Terminal was refused.
    NotRefused,
    /// Reset Terminal was pressed in a pane whose program has exited: nothing
    /// was sent.
    PaneHeld,
}

/// The bytes an encoder payload stands for.
pub(super) fn payload_bytes(payload: TerminalInputPayload) -> Vec<u8> {
    match payload {
        TerminalInputPayload::Single(b) => vec![b],
        TerminalInputPayload::Many(bs) => bs.to_vec(),
        TerminalInputPayload::Owned(bs) => bs,
    }
}

/// Send an already-framed mouse report to the PTY consumer thread, raw.
///
/// A mouse report is not a key event, so it must not go through the key
/// encoder: with kitty keyboard flag 8 (report all keys as escape codes)
/// that would turn every byte of the report into its own `CSI u`.
pub(in crate::gui) fn send_mouse_report(bytes: Vec<u8>, input_tx: &Sender<InputEvent>) {
    if bytes.is_empty() {
        return;
    }
    send_or_log!(
        input_tx,
        InputEvent::PointerInput(bytes),
        "Failed to send mouse report to PTY consumer"
    );
}

/// Handle mouse scroll when mouse tracking is off.
///
/// On the **alternate screen** (less, vim, htop, ...) scroll events are
/// converted to `ArrowUp`/`ArrowDown` key presses sent to the PTY — this
/// matches the behaviour of every major terminal emulator (kitty, Alacritty,
/// `WezTerm`, GNOME Terminal, etc.).
///
/// The conversion is gated on the `?1007` (Alternate Scroll) DEC private
/// mode. The mode is set by default, so applications that never send `?1007`
/// (less, vim, htop) keep the arrows; one that resets it gets no wheel input
/// at all on the alternate screen, which has no scrollback to move.
///
/// On the **primary screen** scroll events adjust the scroll offset and send
/// the view it asks for to the PTY thread via `InputEvent::ScrollView`, which
/// names the row at the top of that view (see [`scroll_event`]).
pub(super) fn handle_scroll_fallback(
    scroll_amount_to_do: f32,
    character_size_y: f32,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
    view_state: &mut ViewState,
) {
    let lines = (scroll_amount_to_do / character_size_y).round();
    let abs_lines = lines.abs();

    if snap.active_screen == BufferType::Alternate {
        // With `?1007` reset the wheel does nothing here: there is no
        // scrollback to move, and the program asked for no arrows.
        if snap.alternate_scroll != AlternateScroll::Enabled {
            return;
        }
        // Convert scroll delta to arrow key presses, as xterm's
        // `alternateScroll` and Ghostty's `mouse-alternate-scroll` do.
        let count = abs_lines.approx_as::<usize>().unwrap_or(0).max(1);
        let arrow = KeyEvent {
            key: KeyId::Functional(if lines > 0.0 {
                FunctionalKey::Up
            } else {
                FunctionalKey::Down
            }),
            mods: KeyModifiers::NONE,
            event: KeyEventType::Press,
            text: None,
        };
        let bytes = payload_bytes(arrow.encode(&EncodeModes::from_snapshot(snap)));
        if !bytes.is_empty() {
            for _ in 0..count {
                send_or_log!(
                    input_tx,
                    // The wheel made these arrows, not typing, so they must not
                    // pull a scrolled-back view to the live bottom.
                    InputEvent::PointerInput(bytes.clone()),
                    "Failed to send key input to PTY consumer"
                );
            }
        }
    } else {
        // Primary screen: adjust scroll offset and send to PTY thread.
        // Multiply by 3 so each wheel tick scrolls 3 lines — matching the
        // default behavior of most terminal emulators (iTerm2, Alacritty,
        // kitty, GNOME Terminal, etc.).
        const SCROLL_MULTIPLIER: usize = 3;
        let n = abs_lines.approx_as::<usize>().unwrap_or(0).max(1) * SCROLL_MULTIPLIER;

        // Scroll by rendered (visible) rows so a tick over a collapsed fold
        // moves one visible line, not one hidden buffer row.
        let dir = if lines > 0.0 {
            crate::gui::folding::ScrollDir::Up
        } else {
            crate::gui::folding::ScrollDir::Down
        };
        let new_offset = scrolled_offset(
            snap,
            &view_state.folded_blocks,
            view_state.scroll_offset,
            dir,
            n,
        );

        if new_offset != view_state.scroll_offset {
            view_state.scroll_offset = new_offset;
            send_or_log!(
                input_tx,
                scroll_event(snap, &view_state.folded_blocks, new_offset),
                "Failed to send scroll offset to PTY consumer"
            );
        }
    }
}

/// Outcome of [`scroll_overlay_passthrough`].
pub(super) struct ScrollPassthrough {
    /// Sub-character-cell scroll remainder to carry into the next frame.
    pub(super) carry: f32,
    /// Whether the pane's scroll offset actually moved.
    pub(super) scrolled: bool,
    /// Zoom actions from Ctrl + wheel, for the caller to hand to the GUI
    /// layer exactly like the deferred actions of the normal input path.
    pub(super) deferred_actions: Vec<KeyAction>,
}

/// Apply mouse-wheel scrolling to the pane's scrollback while an overlay is
/// open that otherwise suppresses every pane input event.
///
/// The search overlay is a *find in this pane's scrollback* tool, so blocking
/// scroll makes it impossible to look around the matches it just found. The
/// blanket input suppression that stops keystrokes leaking to the PTY (see
/// `freminal-modal-input-suppression`) also swallowed wheel events, because
/// scroll is handled inside [`write_input_to_terminal`], which that
/// suppression bypasses wholesale.
///
/// This is deliberately **not** a general re-enable of input:
///
/// - Only wheel events are read; keys, clicks, drags and paste stay suppressed.
/// - Only the **primary screen** scrolls. On the alternate screen
///   [`handle_scroll_fallback`] translates scroll into arrow keys *sent to the
///   PTY*, which is application input, not view movement -- injecting that
///   while a modal holds focus would move the cursor in the running program.
///   The alternate screen has no scrollback to look through anyway.
/// - Nothing is reported to the terminal's mouse-tracking protocol, for the
///   same reason.
///
/// The one exception is Ctrl + wheel (see [`is_zoom_wheel`]), which zooms and
/// never scrolls, as it does without the overlay: the zoom keys are
/// suppressed here because they are typing input, but the wheel is not. Those
/// events are turned into zoom actions returned in
/// [`ScrollPassthrough::deferred_actions`], and nothing is written to the PTY
/// for them.
///
/// Returns the carry remainder to store back on the pane cache, and whether
/// the view moved (so the caller can request a repaint -- do that *outside*
/// the `ui.input` closure, which holds a read lock on the egui context).
pub(super) fn scroll_overlay_passthrough(
    input: &egui::InputState,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
    view_state: &mut ViewState,
    character_size_y: f32,
    carry: f32,
    key_identities: &KeyIdentityTable,
) -> ScrollPassthrough {
    let mut scroll_amount = carry;
    let mut deferred_actions: Vec<KeyAction> = Vec::new();

    // Releasing Ctrl ends a zoom gesture even on a frame with no wheel event.
    if !input.modifiers.ctrl {
        view_state.zoom_wheel.reset();
    }

    for (event_index, event) in input.raw.events.iter().enumerate() {
        if let Event::MouseWheel {
            delta,
            modifiers,
            unit,
            ..
        } = event
        {
            let super_pressed = key_identities.sides_at(event_index).super_key.is_held();
            if is_zoom_wheel(*modifiers, super_pressed) {
                dispatch_wheel_zoom(view_state, *unit, delta.y, &mut deferred_actions);
                continue;
            }
            view_state.zoom_wheel.reset();
            match unit {
                egui::MouseWheelUnit::Point => scroll_amount += delta.y,
                egui::MouseWheelUnit::Line => {
                    scroll_amount = delta.y.mul_add(character_size_y, scroll_amount);
                }
                // Matches `write_input_to_terminal`: page-unit wheels are not
                // produced by any backend freminal supports.
                egui::MouseWheelUnit::Page => {}
            }
        }
    }

    // Below one cell of travel there is nothing to do yet; keep accumulating.
    if scroll_amount.abs() < character_size_y {
        return ScrollPassthrough {
            carry: scroll_amount,
            scrolled: false,
            deferred_actions,
        };
    }

    // `trunc()` rounds toward zero so the remainder keeps its sign, matching
    // the main scroll path's trackpad-smoothing behaviour.
    let scroll_amount_to_do = scroll_amount.trunc();
    scroll_amount -= scroll_amount_to_do;

    if snap.active_screen == BufferType::Alternate {
        return ScrollPassthrough {
            carry: scroll_amount,
            scrolled: false,
            deferred_actions,
        };
    }

    let before = view_state.scroll_offset;
    handle_scroll_fallback(
        scroll_amount_to_do,
        character_size_y,
        snap,
        input_tx,
        view_state,
    );

    ScrollPassthrough {
        carry: scroll_amount,
        scrolled: view_state.scroll_offset != before,
        deferred_actions,
    }
}

/// Whether the pane [`write_input_to_terminal`] is processing input for is
/// the currently-focused (active) pane.
///
/// Per `freminal-state-representation` (which names this exact enum as its
/// own worked example): bool *parameters* are converted to a named domain
/// enum with no exceptions. `FreminalTerminalWidget::show`'s own
/// `is_active_pane: bool` parameter is a separate, wider public widget-API
/// boundary and is out of scope here — it stays a bool; this enum is
/// constructed from it at the single `write_input_to_terminal` call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneFocus {
    /// This pane currently has keyboard/mouse focus; all input routes to it.
    Active,
    /// This pane is not focused; only a primary left-click press is detected
    /// (for click-to-focus), all other input is suppressed.
    Inactive,
}

/// Per-frame input-handling state that [`write_input_to_terminal`] both
/// consumes (via [`WriteInputParams::carry`]) and produces (via
/// [`WriteInputResult::carry`]).
///
/// **Invariant:** every field here round-trips. The caller reads each field
/// off its owner before the call and writes the (possibly updated) value in
/// the result back onto the *same* field afterwards, ready for the next frame:
///
/// | Field                   | Owner and field                                   |
/// |--------------------------|---------------------------------------------------|
/// | `last_reported_mouse_pos` | `PaneRenderCache::previous_mouse_state`          |
/// | `scroll_amount`           | `PaneRenderCache::previous_scroll_amount`         |
/// | `held_keys`               | `FreminalTerminalWidget::held_keys` (the window)  |
///
/// Grouping them into one struct — appearing in both the params and result
/// types under the same name — states that invariant in the type rather
/// than leaving a future reader to infer it by matching up parameter and
/// return-tuple positions.
#[derive(Debug, Clone)]
pub(super) struct InputCarryState {
    /// Mouse-tracking state carried from the previous frame; updated with
    /// this frame's finishing state before being returned.
    pub(super) last_reported_mouse_pos: Option<PreviousMouseState>,
    /// Accumulated fractional scroll pixels not yet converted to full line
    /// units.
    pub(super) scroll_amount: f32,
    /// The keys that are down whose press the application never saw, so
    /// their release (and, for a key that went down while the terminal was
    /// held back, their repeats) is not sent to it.
    pub(super) held_keys: HeldKeys,
}

/// Parameters for [`write_input_to_terminal`].
///
/// `'a` bounds every borrow taken for the duration of the call, including
/// the reference to `recording_ctx` itself. `'rec` is `RecordingContext`'s
/// own internal lifetime (the lifetime of the [`RecordingHandle`] it
/// borrows) — kept distinct from `'a` because collapsing them would force
/// the recording session to live exactly as long as this one call, which
/// over-constrains the type for no reason.
///
/// `view_state: &'a mut ViewState` makes this struct invariant over `'a`.
/// That is fine: the struct is constructed and consumed within a single
/// `write_input_to_terminal` call and never stored.
///
/// [`RecordingHandle`]: freminal_terminal_emulator::recording::RecordingHandle
pub(super) struct WriteInputParams<'a, 'rec> {
    pub(super) input: &'a InputState,
    pub(super) snap: &'a TerminalSnapshot,
    pub(super) input_tx: &'a Sender<InputEvent>,
    pub(super) view_state: &'a mut ViewState,
    /// The pane's life state. Every key, text or dropped input this call would
    /// send to the child goes through [`PaneLife::gate_input`] first; a held
    /// pane (child ended) is marked to close instead and nothing is sent, and
    /// mouse reports and focus events are dropped for it.
    pub(super) pane_life: &'a mut PaneLife,
    pub(super) character_size_x: f32,
    pub(super) character_size_y: f32,
    /// `ctx.pixels_per_point()` for this frame. Needed to
    /// convert a logical-point pointer offset into the physical-pixel
    /// coordinates `MouseEncoding::SgrPixels` (`?1016`) reports; the
    /// button/wheel arms below still encode reports directly (motion
    /// reports moved to the out-of-frame immediate-report hook), so they
    /// still need this to build a pixel-precise `FreminalMousePosition`.
    pub(super) pixels_per_point: f32,
    pub(super) terminal_rect: Rect,
    pub(super) repeat_characters: Decarm,
    pub(super) binding_map: &'a BindingMap,
    pub(super) pane_focus: PaneFocus,
    pub(super) recording_ctx: Option<&'a RecordingContext<'rec>>,
    pub(super) placeholder_rects: &'a [(Rect, CommandBlockId)],
    pub(super) key_broadcast_targets: &'a [BroadcastTarget],
    /// The window's key identities and per-event modifier state for this
    /// pass, parallel to `input.raw.events`. Shared read-only by every pane:
    /// it is built once per window pass, never consumed per pane.
    pub(super) key_identities: &'a KeyIdentityTable,
    /// Which macOS Option keys act as the Alt prefix key for typed text
    /// (config `[keyboard] macos_option_as_alt`). Ignored on other hosts.
    pub(super) macos_option_as_alt: MacosOptionAsAlt,
    /// The platform whose Alt / Option rules apply to typed text. Production
    /// passes [`HostPlatform::CURRENT`].
    pub(super) host_platform: HostPlatform,
    /// Whether a selection that settles in this call is also published as the
    /// PRIMARY selection.
    pub(super) primary_selection: PrimarySelectionPolicy,
    /// Whether a middle press that the terminal keeps asks for a paste of the
    /// PRIMARY selection.
    pub(super) middle_click: MiddleClickPolicy,
    /// Whether a click on a shell prompt may move the shell's cursor.
    pub(super) prompt_click: PromptClickPolicy,
    /// The time of this call, read once by the caller. The focus grace, the
    /// click count and the prompt-click release all measure from it, so one
    /// frame sees one instant and a test can fix it.
    pub(super) now: Instant,
    pub(super) carry: InputCarryState,
}

/// Result of [`write_input_to_terminal`] — see its "Return value" doc
/// section for the meaning of each field.
///
/// `carry` mirrors [`WriteInputParams::carry`]: the same [`InputCarryState`]
/// fields, updated by this call, that the caller folds back onto the
/// matching `PaneRenderCache` fields for the next frame.
///
/// `left_mouse_button_pressed` stays a bare `bool` rather than becoming an
/// enum — by maintainer decision. It is an independent per-frame signal that
/// the caller composes with other frame-local state it already holds
/// (`left_mouse_button_pressed |= inner`), not two states of one concept —
/// the "independent simultaneous signals" exemption in
/// `freminal-state-representation`. Naming it as a struct field (rather than
/// a tuple position) already removes the positional-transport hazard that
/// skill exists to prevent; do not "fix" it into an enum.
pub(super) struct WriteInputResult {
    pub(super) carry: InputCarryState,
    pub(super) left_mouse_button_pressed: bool,
    /// A middle press the terminal kept asked for a PRIMARY paste into this
    /// pane (see [`MiddleClickPolicy::request_for`]).
    pub(super) middle_click_paste: MiddleClickPasteRequest,
    pub(super) deferred_actions: Vec<KeyAction>,
    /// A Reset Terminal key was pressed in this pane after its program had
    /// exited, so nothing was sent; the caller says so in a toast.
    pub(super) reset_refused: ResetRefusal,
}

/// Which kind of unit a double or triple click selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragUnitKind {
    /// A double click selected a word.
    Word,
    /// A triple click selected a line.
    Line,
}

/// The buffer index of the first row of the snapshot's flattened window: the
/// base the rows of `visible_chars` and `row_joins` are numbered from.
const fn flat_window_start(snap: &TerminalSnapshot) -> usize {
    visible_window_start(snap).saturating_sub(snap.window_extra_rows)
}

/// Where a drag after a double or triple click leaves the selection.
struct DragEndpoints {
    /// The fixed end.
    anchor: LogicalCell,
    /// The end under the pointer.
    end: LogicalCell,
    /// What to ask for when the pointer's unit reaches past the snapshot
    /// window on the side of the moving edge, so only part of it is in `end`.
    widen: Option<EdgeAsk>,
}

/// The selection endpoints for a pointer over `(end_row, x)` while dragging
/// after a double or triple click that selected `unit`.
///
/// The selection keeps the whole original unit and moves the edge on the
/// pointer's side, as xterm (`ComputeSelect`) and kitty (`initial_extent`)
/// do: the anchor is the unit's far edge, so dragging back across the unit
/// restores it. `snap_y` is the pointer's row as an index into the
/// snapshot's `visible_chars`. A line drag snaps the moving edge to the far
/// side of the pointer row's logical line, a word drag to the far side of the
/// pointer's word (continued over soft wraps).
fn unit_drag_endpoints(
    unit: SelectionUnit,
    kind: DragUnitKind,
    snap: &TerminalSnapshot,
    snap_y: usize,
    end_row: RowNumber,
    x: usize,
) -> DragEndpoints {
    let extent = match kind {
        DragUnitKind::Line => WindowUnit::line_around(snap, snap_y),
        DragUnitKind::Word => WindowUnit::word_around(snap, snap_y, x),
    };
    let unit_kind = match kind {
        DragUnitKind::Line => SelectionUnitKind::Line,
        DragUnitKind::Word => SelectionUnitKind::Word,
    };
    let window_start = flat_window_start(snap);
    // The unit stays whole; only the edge on the pointer's side moves to the
    // far side of the pointer's unit. A line is told apart by its row, a word
    // by where its cells sit against the clicked word.
    let (first, last) = extent.cells(snap, window_start);
    let side = match kind {
        DragUnitKind::Line if end_row < unit.start.row => Some((UnitSide::Before, unit.end)),
        DragUnitKind::Line if end_row > unit.end.row => Some((UnitSide::After, unit.start)),
        DragUnitKind::Word if (first.row, first.col) < (unit.start.row, unit.start.col) => {
            Some((UnitSide::Before, unit.end))
        }
        DragUnitKind::Word if (last.row, last.col) > (unit.end.row, unit.end.col) => {
            Some((UnitSide::After, unit.start))
        }
        DragUnitKind::Line | DragUnitKind::Word => None,
    };
    side.map_or(
        DragEndpoints {
            anchor: unit.start,
            end: unit.end,
            widen: None,
        },
        |(side, anchor)| DragEndpoints {
            anchor,
            end: extent.edge(snap, window_start, side),
            widen: extent
                .reach()
                .reaches_on(side)
                .then(|| extent.edge_ask(snap, window_start, side, unit_kind)),
        },
    )
}

/// The end of a drag whose selection holds no unit, for a pointer over
/// `(end_row, x)`, and the side it needs widening on.
///
/// A single-click drag tracks the exact cell. A word or line selection that
/// lost its unit (a reflow that dropped its cells) only moves the end, snapped
/// to the pointer's word or line; a line's edge is on another row than the
/// pointer's when the line wraps, and the side is returned when that line
/// reaches past the snapshot window there.
fn drag_end_without_unit(
    view_state: &ViewState,
    snap: &TerminalSnapshot,
    snap_y: usize,
    end_row: RowNumber,
    x: usize,
) -> (LogicalCell, Option<EdgeAsk>) {
    let anchor = view_state.selection.anchor;
    let on_row = |col: usize| LogicalCell { col, row: end_row };
    let window_start = flat_window_start(snap);
    let snapped = |extent: WindowUnit, kind: SelectionUnitKind, side: UnitSide| {
        (
            extent.edge(snap, window_start, side),
            extent
                .reach()
                .reaches_on(side)
                .then(|| extent.edge_ask(snap, window_start, side, kind)),
        )
    };
    if view_state.click_count >= 3 {
        let side = if end_row >= anchor.map_or(end_row, |a| a.row) {
            UnitSide::After
        } else {
            UnitSide::Before
        };
        snapped(
            WindowUnit::line_around(snap, snap_y),
            SelectionUnitKind::Line,
            side,
        )
    } else if view_state.click_count == 2 {
        let extent = WindowUnit::word_around(snap, snap_y, x);
        let (_, last) = extent.cells(snap, window_start);
        let side = match anchor {
            Some(a) if (last.row, last.col) >= (a.row, a.col) => UnitSide::After,
            Some(_) => UnitSide::Before,
            None => UnitSide::After,
        };
        snapped(extent, SelectionUnitKind::Word, side)
    } else {
        (on_row(x), None)
    }
}

/// Whether `to` is farther than a double click tolerates from `from`, on
/// either axis. Cells in different row namespaces have no distance and count
/// as outside.
fn left_double_click_radius(from: LogicalCell, to: LogicalCell) -> bool {
    let max = crate::gui::view_state::DOUBLE_CLICK_MAX_CELL_DISTANCE;
    from.col.abs_diff(to.col) > max || from.row_distance(to).is_none_or(|d| d > max)
}

/// Finalizes an in-progress text-selection drag on primary-button release.
///
/// Shared by both the in-rect release path and the out-of-rect
/// split-pane-boundary release path so the
/// finalize logic — collapse-or-keep, the per-frame commit flag, and the
/// selection-event recording — is not duplicated. Always uses the
/// already-tracked `view_state.selection.end` (set by the last in-rect
/// `PointerMoved`, or by the press handler for a no-drag click) rather
/// than deriving a coordinate from the release position, which may be
/// outside the terminal area entirely.
///
/// A selection that is kept is then offered to the PRIMARY selection
/// (see [`publish_settled_selection`]); one that collapsed is not.
fn finalize_selection_drag(
    view_state: &mut ViewState,
    snap: &TerminalSnapshot,
    recording_ctx: Option<&RecordingContext<'_>>,
    input_tx: &Sender<InputEvent>,
    primary_selection: PrimarySelectionPolicy,
) {
    view_state.selection.is_selecting = false;

    let Some(end_coord) = view_state.selection.end else {
        // No tracked end — nothing to finalize.
        view_state.selection.clear();
        return;
    };

    // Record selection event if a real selection exists. The recording format
    // (FREC `SelectionEvent`) carries `u32` buffer-row indices, so the stored
    // logical rows are resolved against the current snapshot; an endpoint whose
    // row is not retained (evicted since the last frame) has no index to
    // record and the event is skipped.
    if let Some(ctx) = recording_ctx
        && let Some(anchor) = view_state.selection.anchor
        && view_state.selection.has_selection()
        && let Some(anchor_at) = anchor.resolve(snap)
        && let Some(end_at) = end_coord.resolve(snap)
    {
        // Saturating `usize -> u32` for recording
        // row/col — any realistic terminal fits in u32.
        ctx.handle.emit(EventPayload::SelectionEvent {
            pane_id: ctx.pane_id,
            start_row: u32::try_from(anchor_at.row).unwrap_or(u32::MAX),
            start_col: u32::try_from(anchor_at.col).unwrap_or(u32::MAX),
            end_row: u32::try_from(end_at.row).unwrap_or(u32::MAX),
            end_col: u32::try_from(end_at.col).unwrap_or(u32::MAX),
            // The recording keeps the format's bool field.
            is_block: view_state.selection.shape == SelectionShape::Block,
        });
    }

    // If anchor == end the user clicked without dragging — there is no real
    // selection, unless the click selected a unit that holds text (a one-letter
    // word, a lone delimiter, a line of one character), which stays. An empty
    // click is cleared so the next click starts fresh rather than hitting the
    // "clear existing selection" path.
    if view_state.selection.anchor == Some(end_coord)
        && !view_state.selection.has_selection()
        && view_state.selection.pending_unit.is_some()
    {
        // The unit that was clicked reaches past the window and its answer has
        // not come: the text inside the window may be blank while the rest is
        // not, so the click is not yet known to select nothing. The answer
        // widens the selection, or collapses it when the whole unit is blank.
        // Mark it committed so the content-changed auto-clear leaves it be.
        view_state.selection_committed_this_frame = true;
    } else if view_state.selection.anchor == Some(end_coord)
        && !view_state.selection.has_selection()
    {
        view_state.selection.clear();
    } else {
        // A drag is not a click: the press that started it recorded a click
        // position, and a quick click near the drag's start must not read as
        // the second click of a double click that would replace the dragged
        // selection with a word. A wobble across a cell edge within the
        // double-click radius is still a click, so only a single-click drag
        // whose end left that radius ends the sequence. A kept word or line
        // selection (count 2 or 3) is the very selection the next click of
        // its sequence replaces.
        if view_state.click_count <= 1
            && view_state
                .last_click_pos
                .is_some_and(|start| left_double_click_radius(start, end_coord))
        {
            view_state.last_click_time = None;
            view_state.last_click_pos = None;
        }
        // A non-empty selection was just finalized
        // on this release. Mark the per-frame edge
        // flag so the content-changed auto-clear in
        // `show()` cannot wipe it if PTY output also
        // arrived on this same frame.
        view_state.selection_committed_this_frame = true;
        tracing::debug!(
            target: "freminal::selection",
            anchor = ?view_state.selection.anchor,
            end = ?view_state.selection.end,
            "selection committed on release"
        );
        publish_settled_selection(primary_selection, view_state, input_tx);
    }
}

/// Whether a wheel event made with `modifiers` is a zoom gesture: Ctrl held
/// and no other modifier.
///
/// egui's `Modifiers::ctrl` is the physical Control key on every platform
/// (on macOS it is distinct from `mac_cmd`, the Command key; `command` is the
/// one that aliases Ctrl off macOS and Command on it, and is deliberately not
/// used). Shift, Alt and Super/Command each leave the event to the ordinary
/// wheel path, which reports it or scrolls with the modifier bits it always
/// had. `super_pressed` is the physical Super key from the window's key
/// records, because egui has no modifier bit for Super off macOS.
const fn is_zoom_wheel(modifiers: Modifiers, super_pressed: bool) -> bool {
    modifiers.ctrl && !modifiers.shift && !modifiers.alt && !modifiers.mac_cmd && !super_pressed
}

/// The most zoom steps one wheel event may queue.
///
/// A wheel event's delta is not bounded by the hardware's usual one notch: a
/// driver, remote-desktop client or synthetic source can report a `Line` or
/// `Page` delta in the thousands, and each whole notch would queue one deferred
/// zoom action (each a font rebuild) for a single event. Real wheels and
/// trackpads stay far below this per event, so the cap never shortens a
/// genuine gesture, and the font-size range is far narrower than it anyway.
/// The notches beyond the cap are dropped, not carried to the next event.
const MAX_WHEEL_ZOOM_STEPS_PER_EVENT: usize = 10;

/// Turn one zoom-gesture wheel event into zoom actions: feed the pane's
/// [`ZoomWheelAccumulator`](crate::gui::view_state::ZoomWheelAccumulator) and
/// queue one `ZoomIn` (wheel up) or `ZoomOut` (wheel down) per whole notch on
/// `deferred_actions`. The zoom actions need the window's font state, which
/// this call site cannot reach, so they are deferred to `apply_deferred_action`
/// like the zoom keys.
///
/// Shared by the normal input path and the search-overlay wheel passthrough,
/// so Ctrl + wheel behaves identically whether or not the overlay is open.
/// Returns the number of zoom actions dispatched, at most
/// [`MAX_WHEEL_ZOOM_STEPS_PER_EVENT`]; whole notches beyond the cap are
/// discarded, not carried over to the next event.
fn dispatch_wheel_zoom(
    view_state: &mut ViewState,
    unit: egui::MouseWheelUnit,
    delta_y: f32,
    deferred_actions: &mut Vec<KeyAction>,
) -> usize {
    let steps = view_state
        .zoom_wheel
        .push(wheel_zoom_notches(unit, delta_y));
    let action = if steps > 0 {
        KeyAction::ZoomIn
    } else {
        KeyAction::ZoomOut
    };
    let count = usize::try_from(steps.unsigned_abs())
        .unwrap_or(0)
        .min(MAX_WHEEL_ZOOM_STEPS_PER_EVENT);
    deferred_actions.extend(std::iter::repeat_n(action, count));
    count
}

/// Convert a wheel delta to a fractional notch count for zoom.
///
/// A `Line` unit is one notch per `1.0` and a `Page` unit one notch per
/// page. A `Point` (pixel) delta is divided by egui's own pixels-per-line
/// factor, `InputOptions::line_scroll_speed` (40 on native), which is how
/// egui itself turns a notch into points and is never overridden here.
fn wheel_zoom_notches(unit: egui::MouseWheelUnit, delta_y: f32) -> f32 {
    match unit {
        egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => delta_y,
        egui::MouseWheelUnit::Point => delta_y / egui::InputOptions::default().line_scroll_speed,
    }
}

/// A log-safe description of `event`: the variants that carry typed, pasted
/// or IME-composed text name only the variant and the text's byte length, so
/// no user text reaches a log whatever its level. An accessibility action
/// (its data can carry text) names only the variant, and a pasted image only
/// its size. Every other event keeps its `Debug` form.
fn describe_event_for_log(event: &Event) -> String {
    let (name, text) = match event {
        Event::AccessKitActionRequest(_) => return "AccessKitActionRequest".to_owned(),
        Event::PasteImage(image) => {
            return format!("PasteImage ({}x{} pixels)", image.width(), image.height());
        }
        Event::MiddleClickPaste { text, .. } => ("MiddleClickPaste", text),
        Event::Text(text) => ("Text", text),
        Event::Paste(text) => ("Paste", text),
        Event::Ime(egui::ImeEvent::Preedit { text, .. }) => ("Ime Preedit", text),
        Event::Ime(egui::ImeEvent::Commit(text)) => ("Ime Commit", text),
        other => return format!("{other:?}"),
    };
    format!("{name} ({} bytes)", text.len())
}

/// The user typed into the pane showing `snap`: the `done` and `error`
/// program-status records it holds stop badging its tab. Only keyboard input
/// the pane itself received counts, never a broadcast copy of it.
pub(super) fn acknowledge_typing(view_state: &mut ViewState, snap: &TerminalSnapshot) {
    view_state
        .program_status_ack
        .acknowledge(&snap.program_status);
}

#[allow(clippy::cognitive_complexity, clippy::too_many_lines)]
/// Translate egui input events into terminal input and send them to the PTY.
///
/// ## Input routing
///
/// Each egui `Event` is classified and sent as a single
/// `InputEvent::Key(Vec<u8>)` (typing), `InputEvent::KeyReport(Vec<u8>)` (key
/// releases and modifier keys on their own) or `InputEvent::PointerInput(Vec<u8>)`
/// (mouse reports, the alternate screen's wheel arrows) via `input_tx`.
/// Sending all bytes in a single
/// message is critical for multi-byte sequences (mouse reports,
/// modifier-encoded arrows) — splitting across multiple sends would let the
/// PTY application see them as individual typed characters.
///
/// | egui event           | Routing                                               |
/// |----------------------|-------------------------------------------------------|
/// | `Key`, `Text`, `Copy`, `Cut` | One key event per key record, bound or encoded by the keyboard path (see `key_input`). |
/// | `PointerButton`      | Translated to X10/X11/SGR mouse report bytes when mouse tracking is active, except a Shift+left or Shift+middle press (and its release), which the terminal keeps (see `shift_override`). |
/// | `PointerMoved`       | Mouse-move report when button-motion or any-event tracking is active; updates text selection when tracking is off or while a Shift-override press is down. |
/// | `MouseWheel` (Ctrl alone) | Zoom: wheel up defers `ZoomIn`, down `ZoomOut`, one per notch. Consumed: never reported to the application, never scrolls. |
/// | `Scroll`             | Alternate screen: unconditionally converted to arrow-key bytes (matching kitty/Alacritty/WezTerm). Primary screen: updates `ViewState::scroll_offset` and sends `InputEvent::ScrollView`. |
/// | `WindowFocused`      | Sends `InputEvent::FocusChange` (active pane only); clears mouse position on unfocus. Gaining focus is recorded for every pane. |
/// | `Paste`              | Bracketed-paste wrapped if `RlBracket::Bracketed` is set. |
///
/// ## Mouse tracking suppression
///
/// When `view_state.scroll_offset > 0` (user scrolled into history), mouse
/// tracking is suppressed — `effective_mouse_tracking` is overridden to
/// `NoTracking`.  This matches the behavior of xterm/kitty/WezTerm: the
/// visible content is historical, not the live terminal the PTY application
/// expects mouse coordinates to reference.
///
/// ## Return value
///
/// Returns a [`WriteInputResult`]:
/// - `carry.last_reported_mouse_pos` — updated mouse tracking state for the next call.
/// - `carry.scroll_amount` — accumulated fractional scroll pixels not yet converted to full line units.
/// - `carry.held_keys` — the keys that are down whose press the application never saw.
/// - `left_mouse_button_pressed` — true if a primary left-click was pressed inside this pane's rect this frame (used for click-to-focus by the caller).
/// - `middle_click_paste` — [`MiddleClickPasteRequest::Requested`] if a middle press inside this pane's rect asked for the PRIMARY selection to be pasted (the caller focuses the pane and starts the read).
/// - `deferred_actions` — [`KeyAction`]s dispatched by the binding map this frame that the caller must still apply (e.g. actions that need state outside this function's scope).
/// - `reset_refused` — [`ResetRefusal::PaneHeld`] if a Reset Terminal key was refused because the pane's program has exited; the caller, which knows the pane, says so.
///
/// ## Active-pane gating
///
/// When `pane_focus` is [`PaneFocus::Inactive`], only primary left-click presses (to support
/// click-to-focus in the caller) and middle presses that ask for a PRIMARY paste are detected.
/// All keyboard, text, paste, copy, scroll, and mouse-tracking events are suppressed — they are
/// never forwarded to the inactive pane's PTY. An inactive pane never reports, so its middle
/// press asks for a paste by the same rule as an active pane's, from its own mouse-tracking
/// mode and Shift: a press the application would have received (reporting on, no Shift) does
/// not focus the pane and pastes nothing.
///
/// ## Broadcast input
///
/// `key_broadcast_targets` lists the *other* panes in the tab when broadcast
/// mode is active on the active pane. Each key (text, control keys, KKP
/// press/release, synthesized control sequences) is encoded once per target,
/// under that target's own modes, and a repeat is gated by that target's
/// DECARM; the active pane's modes play no part in what a target receives.
/// Mouse reports, scroll-derived input, resize, focus and selection events are
/// not mirrored: a mouse report reaches only the pane the pointer is over,
/// because its coordinates and mode mean nothing to another pane. A paste is
/// broadcast too, but not here: it is queued in the pane's `pending_pastes` by
/// this function and fanned out to the broadcast targets by `update()`, which
/// runs the paste guard first. The slice is empty when broadcast is off or this
/// is not the active pane.
pub(super) fn write_input_to_terminal(params: WriteInputParams<'_, '_>) -> WriteInputResult {
    let WriteInputParams {
        input,
        snap,
        input_tx,
        view_state,
        pane_life,
        character_size_x,
        character_size_y,
        pixels_per_point,
        terminal_rect,
        repeat_characters,
        binding_map,
        pane_focus,
        recording_ctx,
        placeholder_rects,
        key_broadcast_targets,
        key_identities,
        macos_option_as_alt,
        host_platform,
        primary_selection,
        middle_click,
        prompt_click,
        now,
        carry:
            InputCarryState {
                last_reported_mouse_pos,
                scroll_amount,
                held_keys,
            },
    } = params;

    // The answer to a request for the rest of a line that reaches past the
    // window arrives in a snapshot, not in an event, so it is applied before
    // the frame with no events returns early below.
    apply_resolved_unit(view_state, snap, input_tx, primary_selection);

    // Releasing Ctrl ends a zoom gesture even on a frame with no wheel event.
    if !input.modifiers.ctrl {
        view_state.zoom_wheel.reset();
    }

    // A key with no egui event (Hyper, Meta) leaves a frame with no events
    // that still has keyboard input to send.
    if input.raw.events.is_empty() && !key_identities.has_unemitted() {
        return WriteInputResult {
            carry: InputCarryState {
                last_reported_mouse_pos,
                scroll_amount,
                held_keys,
            },
            left_mouse_button_pressed: false,
            middle_click_paste: MiddleClickPasteRequest::NotRequested,
            deferred_actions: Vec::new(),
            reset_refused: ResetRefusal::NotRefused,
        };
    }

    let mut reset_refused = ResetRefusal::NotRefused;
    let mut state_changed = false;
    let mut last_reported_mouse_pos = last_reported_mouse_pos;
    let mut left_mouse_button_pressed = false;
    let mut middle_click_paste = MiddleClickPasteRequest::NotRequested;
    let mut scroll_amount = scroll_amount;
    let mut deferred_actions: Vec<KeyAction> = Vec::new();
    // Whether the pane's child can still read what is reported to it. Only a
    // running pane can, and a pane that stops running never runs again, so this
    // holds for the whole call even though a key may close a held pane.
    let child_reads_reports = pane_life.accepts_reports();
    // The keyboard path: one key event per key record, bound or sent.
    let mut keys = KeyInput {
        events: &input.raw.events,
        identities: key_identities,
        modes: encode_modes_for_pane(snap, *pane_life),
        binding_map,
        input_tx,
        broadcast_targets: key_broadcast_targets,
        recording_ctx,
        frame_modifiers: input.modifiers,
        repeat_characters,
        platform: host_platform,
        option_policy: macos_option_as_alt,
        pane_life,
        held_keys,
    };

    // Derive the terminal origin from the rect.  Pointer events whose
    // position falls outside `terminal_rect` are ignored — they belong to
    // other UI panels (e.g. the tab bar).
    let terminal_origin = terminal_rect.min;

    // When the user is scrolled back into history, suppress mouse forwarding
    // to the PTY — the visible content is historical, not the live terminal
    // output the PTY application expects mouse coordinates to refer to.
    // Standard terminal emulator behavior (xterm, kitty, WezTerm, etc.).
    //
    // A held pane's program has ended, so whatever tracking mode it left on
    // has no listener: the pane is treated as having the value the input
    // reporting reset gives, which leaves clicks, drags and selection to the
    // terminal and reports nothing.
    let effective_mouse_tracking = if !child_reads_reports {
        &InputReportingReset::MOUSE_TRACKING
    } else if view_state.scroll_offset > 0 {
        &MouseTrack::NoTracking
    } else {
        &snap.mouse_tracking
    };

    let mouse_encoding = if child_reads_reports {
        &snap.mouse_encoding
    } else {
        &InputReportingReset::MOUSE_ENCODING
    };

    for (event_index, event) in input.raw.events.iter().enumerate() {
        // `trace`, not `info`, and text-carrying events are logged by length
        // only: `Event::Text` / `Event::Paste` / IME events hold typed text
        // and clipboard contents, and this runs before active-pane
        // filtering. Keep raw input out of the log at every level.
        trace!("event: {}", describe_event_for_log(event));

        // Every pane learns that the window gained focus, active or not: the
        // click that focuses the window may land on an inactive pane, which
        // becomes the active one before the next frame, and that click must
        // still count as the one that focused the window.
        if matches!(event, Event::WindowFocused(true)) {
            view_state.note_window_focus_gained(now);
        }

        // Non-active panes: only detect the primary left-click press, so the
        // caller can implement click-to-focus, and the middle press that asks
        // for a PRIMARY paste.  All other events (keyboard, scroll, paste,
        // mouse tracking) are suppressed — they belong to the active pane.
        if matches!(pane_focus, PaneFocus::Inactive) {
            // A release that lands while the window is unfocused may not be
            // delivered, so an inactive pane forgets its presses too, as the
            // active pane does: a press reported before the pane stopped being
            // active would otherwise owe a release that may never come, so the
            // program is sent that release now.
            if matches!(event, Event::WindowFocused(false)) {
                view_state.override_presses.clear();
                release_forgotten_presses(view_state, snap, input_tx, *keys.pane_life);
            }
            if let Event::PointerButton {
                button,
                pressed,
                pos,
                modifiers,
            } = event
            {
                if !*pressed {
                    // The release of a press the terminal holds (taken by the
                    // override, or a focus click), in this frame or an earlier
                    // one, ends it. An inactive pane reports nothing for the
                    // real release, but a release that lands here ends a press
                    // this pane reported before it stopped being active, so
                    // the child is sent that release now, at the last position
                    // it was told, and nothing is owed later.
                    view_state.override_presses.release(*button);
                    release_forgotten_press(view_state, snap, input_tx, *keys.pane_life, *button);
                } else if terminal_rect.contains(*pos) {
                    if *button == PointerButton::Primary {
                        left_mouse_button_pressed = true;
                        // The click focuses this pane and is never reported,
                        // so neither are the drag and the release that follow
                        // it once the pane is active. Record the press for the
                        // terminal, Shift or not, so the release pairs with it.
                        view_state.override_presses.record(*button);
                    } else if *button == PointerButton::Middle
                        && middle_click.request_for(*modifiers, effective_mouse_tracking)
                            == MiddleClickPasteRequest::Requested
                    {
                        middle_click_paste = MiddleClickPasteRequest::Requested;
                        // Same for the middle press: when reporting is on only
                        // the Shift override reaches here.
                        route_pointer_button(
                            &mut view_state.override_presses,
                            *button,
                            ButtonPhase::Press,
                            *modifiers,
                            effective_mouse_tracking,
                        );
                    }
                }
            }
            continue;
        }

        // The keys that produced no egui event were queued before this event.
        if keys.handle_unemitted(event_index) == KeyOutcome::Sent {
            state_changed = true;
            acknowledge_typing(view_state, snap);
        }

        match keys.handle(event_index) {
            KeyOutcome::NotKeyboard => {}
            KeyOutcome::Bound(action) => {
                if dispatch_binding_action(
                    action,
                    view_state,
                    input_tx,
                    snap,
                    *keys.pane_life,
                    &mut deferred_actions,
                ) == ResetRefusal::PaneHeld
                {
                    reset_refused = ResetRefusal::PaneHeld;
                }
                if keyboard_after(action) == KeyboardAfter::MayMove {
                    keys.hand_on(event_index);
                }
                state_changed = true;
                continue;
            }
            KeyOutcome::Sent => {
                state_changed = true;
                acknowledge_typing(view_state, snap);
                continue;
            }
            KeyOutcome::ClosesHeldPane => {
                state_changed = true;
                continue;
            }
            KeyOutcome::Dropped => continue,
        }

        // A finished mouse report (`Event::PointerButton`), sent as-is rather
        // than encoded as keys.
        let report: Vec<u8> = match event {
            Event::Paste(text) => {
                // The windowing layer already read the clipboard and injected
                // this event. Queue the text for handling in `update()` with
                // access to the config and confirm dialog; do not read the
                // clipboard again here. Appended, not stored over: a batch can
                // carry several pastes (an autorepeating Paste key) and each
                // is the user's.
                //
                // This is a paste the user made without the binding map: the
                // Paste key, macOS Cmd+V or Windows Shift+Insert with nothing
                // bound to it, or the context menu. (A paste requested through
                // the binding map is queued with its own guard mode when its
                // read finishes.)
                // Alt held with Cmd (Cmd+Alt+V) skips the guard.
                view_state.pending_pastes.push(PendingPaste {
                    text: text.clone(),
                    guard_mode: PasteGuardMode::for_unrecorded_paste(input.modifiers),
                    origin: PasteOrigin::Injected,
                    audience: PasteAudience::everyone(),
                });
                continue;
            }
            Event::PointerGone => {
                view_state.mouse_position = None;
                last_reported_mouse_pos = None;
                continue;
            }
            Event::WindowFocused(focused) => {
                // Forward focus change to the PTY consumer thread so it can
                // send the focus-reporting escape sequence if enabled. A held
                // pane's child has ended, so there is nobody to tell.
                if child_reads_reports {
                    send_or_log!(
                        input_tx,
                        InputEvent::FocusChange(*focused),
                        "Failed to send focus change event"
                    );
                }

                if !*focused {
                    view_state.mouse_position = None;
                    last_reported_mouse_pos = None;
                    keys.forget_held_keys();
                    // A release that lands while unfocused may not be
                    // delivered, so the presses the override holds are
                    // forgotten with the rest of the gesture.
                    view_state.override_presses.clear();
                    // The same for the presses reported to the child: their
                    // releases may not be delivered, so the child is sent each
                    // release now. `PointerGone` does not forget them: a held
                    // button's release is delivered after the pointer leaves
                    // and returns.
                    release_forgotten_presses(view_state, snap, input_tx, *keys.pane_life);
                }
                // The held-key tracking (physical Super) is cleared on
                // focus-loss by the window's key-identity table, which sees
                // this same event (see `held_keys_after_focus_change`), so
                // stale "held" state cannot leak into a later key report.

                continue;
            }
            Event::PointerMoved(pos) => {
                view_state.mouse_position = Some(*pos);

                // Ignore pointer moves outside the terminal area (e.g. over
                // the tab bar) so they do not pollute mouse-tracking state or
                // start spurious text selections.
                if !terminal_rect.contains(*pos) {
                    continue;
                }

                let position = encode_egui_mouse_pos(
                    *pos,
                    (character_size_x, character_size_y),
                    terminal_origin,
                    pixels_per_point,
                );
                let x = position.x_as_character_column;
                let y = position.y_as_character_row;

                let (previous, current) = last_reported_mouse_pos.as_mut().map_or_else(
                    || {
                        (
                            PreviousMouseState::default(),
                            PreviousMouseState::new(
                                PointerButton::Primary,
                                false,
                                position,
                                Modifiers::default(),
                            ),
                        )
                    },
                    |last_mouse_position| {
                        (
                            last_mouse_position.clone(),
                            last_mouse_position.new_from_previous_mouse_state(position),
                        )
                    },
                );

                // PTY motion-report encoding and sending moved
                // out of this arm into the out-of-frame immediate-report
                // hook (`terminal::pty_mouse_report::on_pointer_moved`).
                // This arm keeps only the terminal-owned bookkeeping that
                // hook does not do: the `last_reported_mouse_pos` carry
                // (also read by the wheel arm below when it falls back to
                // the last-known position), recording, and — when this
                // motion does not qualify for a report — selection-drag
                // extension. `motion_position_changed` +
                // `motion_track_wants_report` are the SAME predicate
                // `handle_pointer_moved` uses, reused (not duplicated) here
                // purely to decide whether a report WOULD have been sent,
                // without asking it to encode bytes nobody sends from this
                // arm. A single physical motion event must still produce
                // at most one PTY report; this arm now never produces one.
                //
                // This must compare at the SAME
                // granularity `handle_pointer_moved` would use for the
                // active encoding (pixel for `SgrPixels`, cell otherwise)
                // — always comparing cell coordinates here, regardless of
                // `mouse_encoding`, would silently diverge from the hook's
                // own decision for the one encoding this task exists to
                // fix.
                let position_change =
                    motion_position_changed(Some(&previous), &current, mouse_encoding);
                let button_hold = if current.button_pressed {
                    PointerButtonHold::Held
                } else {
                    PointerButtonHold::NotHeld
                };
                // A press the Shift override took keeps the terminal in charge
                // of that button's whole gesture: its motion extends the
                // selection and is never a report. Only the held button's own
                // press counts, so another button's override press does not
                // silence this drag. A selection drag in progress is the left
                // button's even if the carried button state was lost.
                let moving_button = if current.button_pressed {
                    Some(current.button)
                } else if view_state.selection.is_selecting {
                    Some(PointerButton::Primary)
                } else {
                    None
                };
                // "The active tracking mode would report this motion", not
                // "this motion will be reported": the out-of-frame hook decides
                // that, and may still decline (the press is not one this pane
                // reported, the press began over chrome). This only keeps the
                // arm from also extending the selection.
                let report_wanted = !view_state.override_presses.owns_motion(moving_button)
                    && motion_track_wants_report(
                        effective_mouse_tracking,
                        button_hold,
                        position_change,
                    );

                last_reported_mouse_pos = Some(current);

                // Record mouse move event (every move — debouncing is a future optimization).
                if let Some(ctx) = recording_ctx {
                    // Saturating `usize -> u32` for recording coords: any
                    // realistic window size fits in u32; clamp on overflow.
                    ctx.handle.emit(EventPayload::MouseMove {
                        window_id: ctx.window_id,
                        pane_id: ctx.pane_id,
                        x: u32::try_from(x).unwrap_or(u32::MAX),
                        y: u32::try_from(y).unwrap_or(u32::MAX),
                        coalesced_count: 1,
                    });
                }

                if report_wanted {
                    // The immediate-report hook handles delivery; nothing
                    // more for this arm to do.
                    continue;
                }

                // Mouse tracking is off (or this motion did not qualify for
                // a report) — update text selection if a drag is in progress.
                if view_state.selection.is_selecting {
                    let abs_row = screen_row_to_buffer_row(snap, &view_state.folded_blocks, y);
                    // The selection stores stable row numbers; compare the
                    // pointer's row with the anchor's in that space so an
                    // anchor evicted since the last frame still orders
                    // correctly (it is simply earlier).
                    let end_row = snap.row_number_at(abs_row);
                    // Snapshot-row index for `visible_chars` lookups (word and
                    // line boundaries), accounting for the extra-row fold
                    // window; the screen row `y` is not an index into it.
                    let snap_y = abs_row.saturating_sub(
                        visible_window_start(snap).saturating_sub(snap.window_extra_rows),
                    );
                    let unit = if view_state.click_count >= 2 {
                        view_state.selection.unit
                    } else {
                        None
                    };
                    // The side of the selection the moving edge is on when the
                    // pointer's line reaches past the snapshot window there:
                    // only the part inside the window is known, and the rest
                    // is asked for below.
                    let widen_edge = if let Some(unit) = unit {
                        let kind = if view_state.click_count >= 3 {
                            DragUnitKind::Line
                        } else {
                            DragUnitKind::Word
                        };
                        let endpoints = unit_drag_endpoints(unit, kind, snap, snap_y, end_row, x);
                        view_state.selection.anchor = Some(endpoints.anchor);
                        view_state.selection.end = Some(endpoints.end);
                        endpoints.widen
                    } else {
                        let (end, widen) =
                            drag_end_without_unit(view_state, snap, snap_y, end_row, x);
                        view_state.selection.end = Some(end);
                        widen
                    };
                    track_edge_request(view_state, snap, input_tx, widen_edge);
                    // Keep block mode in sync with the current Alt state so
                    // releasing or pressing Alt mid-drag switches mode live.
                    if view_state.click_count <= 1 {
                        view_state.selection.shape = if input.modifiers.alt {
                            SelectionShape::Block
                        } else {
                            SelectionShape::Linear
                        };
                    }
                    state_changed = true;
                }
                continue;
            }
            Event::PointerButton {
                button,
                pressed,
                modifiers,
                pos,
            } => {
                // Ignore clicks outside the terminal area (e.g. tab bar
                // buttons) so they do not start text selections or generate
                // spurious mouse reports at row 0.
                //
                // Split-pane boundary: the one
                // exception is a primary-button RELEASE that is finalizing
                // an in-progress selection drag. A drag that started in
                // this pane can be released after the pointer has moved
                // outside this pane's `terminal_rect` (e.g. across a split
                // boundary into a sibling pane). If we `continue` here as
                // usual, the release-finalize branch below never runs for
                // the origin pane, leaving `is_selecting == true` and the
                // selection frozen forever — no further in-rect event will
                // ever arrive to finalize it. Detect that case and finalize
                // directly using the already-tracked `selection.end`
                // (updated by the last in-rect `PointerMoved`), without
                // deriving a position from the out-of-rect `pos` and
                // without running it through the mouse-report /
                // `handle_pointer_button` machinery below (which would
                // otherwise clamp the out-of-rect `pos` into this pane's
                // grid and could emit a spurious mouse-tracking report to
                // the PTY at a bogus position). Every other out-of-rect
                // case — presses, secondary button, and releases while not
                // selecting — is still ignored exactly as before.
                if !terminal_rect.contains(*pos) {
                    // The release of a press the override took ends the
                    // override wherever it lands, so the record cannot outlive
                    // the gesture.
                    if !*pressed {
                        view_state.override_presses.release(*button);
                        // The release's own position is outside the pane and
                        // is never reported, so a release owed for its press
                        // is sent now at the last position the child was
                        // told.
                        release_forgotten_press(
                            view_state,
                            snap,
                            input_tx,
                            *keys.pane_life,
                            *button,
                        );
                    }
                    if *button == PointerButton::Primary
                        && !*pressed
                        && view_state.selection.is_selecting
                    {
                        finalize_selection_drag(
                            view_state,
                            snap,
                            recording_ctx,
                            input_tx,
                            primary_selection,
                        );
                        state_changed = true;
                    }
                    continue;
                }

                state_changed = true;

                let mouse_pos = encode_egui_mouse_pos(
                    *pos,
                    (character_size_x, character_size_y),
                    terminal_origin,
                    pixels_per_point,
                );
                let x = mouse_pos.x_as_character_column;
                let y = mouse_pos.y_as_character_row;
                let new_mouse_position =
                    PreviousMouseState::new(*button, *pressed, mouse_pos, *modifiers);

                // Shift+right-click escape hatch: when mouse tracking is
                // active, holding Shift overrides PTY forwarding so the user
                // can access the terminal emulator's context menu even inside
                // mouse-aware applications (tmux, vim, etc.).
                let shift_right_click = *button == PointerButton::Secondary
                    && *pressed
                    && modifiers.shift
                    && *effective_mouse_tracking != MouseTrack::NoTracking;

                // Shift+left and Shift+middle take the press for the terminal
                // while reporting is on, and the release of such a press stays
                // the terminal's. Neither is reported. Shift+right is the
                // escape hatch above and stays on its own path.
                let route = route_pointer_button(
                    &mut view_state.override_presses,
                    *button,
                    ButtonPhase::from_pressed(*pressed),
                    *modifiers,
                    effective_mouse_tracking,
                );

                // A release is reported only for a press this pane reported.
                // Reading the record clears it, so every release ends its
                // gesture whichever way it is handled.
                let release_owed = if *pressed {
                    PressReport::NotReported
                } else {
                    view_state.reported_presses.take_release(*button)
                };

                let response = if shift_right_click
                    || route != ButtonRoute::Normal
                    || (!*pressed && release_owed == PressReport::NotReported)
                {
                    None
                } else {
                    handle_pointer_button(
                        *button,
                        &new_mouse_position,
                        effective_mouse_tracking,
                        mouse_encoding,
                        snap.s8c1t,
                    )
                };

                last_reported_mouse_pos = Some(new_mouse_position);

                // Record mouse button event.
                if let Some(ctx) = recording_ctx {
                    // Saturating `usize -> u32` for recording coords.
                    ctx.handle.emit(EventPayload::MouseButton {
                        window_id: ctx.window_id,
                        pane_id: ctx.pane_id,
                        button: pointer_button_to_u8(*button),
                        pressed: *pressed,
                        x: u32::try_from(x).unwrap_or(u32::MAX),
                        y: u32::try_from(y).unwrap_or(u32::MAX),
                    });
                }

                if *button == PointerButton::Primary && *pressed {
                    left_mouse_button_pressed = true;
                }

                // A middle press the terminal kept (reporting off, or taken by
                // the Shift override above) asks for the PRIMARY paste. The
                // caller owns the window handle and starts the read.
                if *button == PointerButton::Middle
                    && *pressed
                    && middle_click.request_for(*modifiers, effective_mouse_tracking)
                        == MiddleClickPasteRequest::Requested
                {
                    middle_click_paste = MiddleClickPasteRequest::Requested;
                }

                // Fold placeholder click: if this primary press landed on a
                // fold placeholder row, unfold it and consume the event so
                // it does not start a text selection or get reported to the
                // PTY via mouse tracking. Active-pane gating is respected by
                // the surrounding event loop (inactive panes only reach this
                // point for click-to-focus, but unfolding on focus-click is
                // acceptable and matches user intent).
                if *button == PointerButton::Primary
                    && *pressed
                    && let Some(block_id) = hit_test_placeholder(placeholder_rects, *pos)
                {
                    view_state.unfold(block_id);
                    resend_scroll_window(snap, view_state, input_tx);
                    // The press is consumed, not reported.
                    view_state
                        .reported_presses
                        .note_press(*button, PressReport::NotReported);
                    continue;
                }

                if *pressed {
                    view_state.reported_presses.note_press(
                        *button,
                        if response.is_some() {
                            PressReport::Reported
                        } else {
                            PressReport::NotReported
                        },
                    );
                }
                if response.is_some() {
                    // The program has now seen the pointer at this position
                    // (a press or a release; xterm moves its baseline after
                    // every report it sends), so the next motion is judged
                    // against it: one that has not left the cell reports
                    // nothing. A press or release that sends no report leaves
                    // the baseline alone.
                    view_state.immediate_mouse_report.note_sent(mouse_pos);
                }

                if let Some(report) = response {
                    // Not a key event: carried to the send below as raw
                    // bytes so the key encoder never sees it.
                    report
                } else {
                    // No report: tracking is off, the press was the terminal's
                    // (Shift override, a selection begun while tracking was
                    // off), or this release's press was not reported by this
                    // pane. The child gets nothing for an unpaired release; the
                    // terminal finishes whatever gesture it holds, and a
                    // release with none changes nothing here.
                    if *button == PointerButton::Secondary && *pressed {
                        // Record the right-clicked cell so the widget layer
                        // can open the context menu and detect URLs.
                        let abs_row = screen_row_to_buffer_row(snap, &view_state.folded_blocks, y);
                        view_state.context_menu_cell = Some(LogicalCell {
                            col: x,
                            row: snap.row_number_at(abs_row),
                        });
                        view_state.context_menu_pos = Some(*pos);
                    } else if *button == PointerButton::Primary {
                        if *pressed {
                            // Stored by logical row number so the selection
                            // survives scroll offset changes and eviction.
                            let abs_row =
                                screen_row_to_buffer_row(snap, &view_state.folded_blocks, y);
                            // Snapshot-row index for `visible_chars` lookups
                            // (word/line boundaries), accounting for the
                            // extra-row fold window.
                            let snap_y = abs_row.saturating_sub(
                                visible_window_start(snap).saturating_sub(snap.window_extra_rows),
                            );
                            // Stored as a stable row number so the
                            // selection stays on its text while scrollback
                            // rows are evicted.
                            let row = snap.row_number_at(abs_row);
                            let coord = LogicalCell { col: x, row };
                            let click_count = view_state.register_click(coord, now);
                            view_state.note_primary_press(*modifiers, now);

                            // A single click on an existing selection ONLY
                            // clears it — it does not start a new one, and
                            // it does not seed a multi-click sequence: the
                            // user clicks again to begin selecting, so a
                            // stray click never starts a new selection.
                            // The click is counted first so that
                            // the second and third clicks of a sequence,
                            // which land while the previous click's word or
                            // line selection is still active, replace that
                            // selection instead of being swallowed by this
                            // dismissal. Other actions between clicks (a
                            // right-click copy, select-all, a key press)
                            // do not break a quick click sequence, as in
                            // xterm, whose click count depends only on the
                            // time since the last button release
                            // (`EvalSelectUnit` in xterm's button.c).
                            if click_count == 1 && view_state.selection.has_selection() {
                                view_state.selection.clear();
                                // 0 means "no sequence": the next press counts
                                // as 1, and the drag arm treats any count of
                                // 1 or less as a single-click drag (a
                                // dismissal never sets `is_selecting`
                                // anyway).
                                view_state.click_count = 0;
                                view_state.last_click_time = None;
                                view_state.last_click_pos = None;
                                continue;
                            }

                            if click_count >= 3 {
                                // Triple-click — select the whole logical line:
                                // every row joined to the clicked one by a soft
                                // wrap. The part inside the snapshot window is
                                // selected now; a line that continues past the
                                // window is widened when the PTY thread's
                                // answer arrives.
                                let extent = WindowUnit::line_around(snap, snap_y);
                                let line = extent.unit(snap, flat_window_start(snap));
                                view_state.selection.anchor = Some(line.start);
                                view_state.selection.end = Some(line.end);
                                view_state.selection.unit = Some(line);
                                view_state.selection.edge_widening = None;
                                view_state.selection.pending_unit = if extent.reach().reaches_past()
                                {
                                    request_unit(
                                        view_state,
                                        snap,
                                        input_tx,
                                        UnitAsk {
                                            kind: SelectionUnitKind::Line,
                                            cell: coord,
                                        },
                                        UnitRequestSlot::ClickedUnit,
                                    )
                                    .map(|request| PendingUnit { request })
                                } else {
                                    None
                                };
                                // A line is never a rectangle, whatever shape
                                // the selection it replaces had.
                                view_state.selection.shape = SelectionShape::Linear;
                            } else if click_count == 2 {
                                // Double-click — select the word under the
                                // cursor, continued over soft wraps. The part
                                // inside the snapshot window is selected now;
                                // a word that continues past the window is
                                // widened when the PTY thread's answer
                                // arrives.
                                let extent = WindowUnit::word_around(snap, snap_y, x);
                                let window_start = flat_window_start(snap);
                                let word = extent.unit(snap, window_start);
                                view_state.selection.anchor = Some(word.start);
                                view_state.selection.end = Some(word.end);
                                view_state.selection.unit = Some(word);
                                // A word is never a rectangle, whatever shape
                                // the selection it replaces had.
                                view_state.selection.shape = SelectionShape::Linear;
                                view_state.selection.edge_widening = None;
                                view_state.selection.pending_unit = if extent.reach().reaches_past()
                                {
                                    request_unit(
                                        view_state,
                                        snap,
                                        input_tx,
                                        extent.ask(snap, window_start, SelectionUnitKind::Word),
                                        UnitRequestSlot::ClickedUnit,
                                    )
                                    .map(|request| PendingUnit { request })
                                } else {
                                    None
                                };
                            } else {
                                // Single click — start point selection.
                                // Alt+drag activates rectangular block selection.
                                view_state.selection.anchor = Some(coord);
                                view_state.selection.end = Some(coord);
                                view_state.selection.unit = None;
                                view_state.selection.pending_unit = None;
                                view_state.selection.edge_widening = None;
                                view_state.selection.shape = if modifiers.alt {
                                    SelectionShape::Block
                                } else {
                                    SelectionShape::Linear
                                };
                            }
                            view_state.selection.is_selecting = true;
                        } else if view_state.selection.is_selecting {
                            // Mouse released inside the terminal area —
                            // finalize the selection using the end
                            // coordinate already tracked by the
                            // `PointerMoved` handler (and, for the no-drag
                            // case, the press handler above). Re-deriving
                            // the end coordinate from the raw release
                            // position would recompute through
                            // `screen_row_to_buffer_row` ->
                            // `visible_window_start` -> `snap.total_rows`,
                            // which can shift if PTY output arrived between
                            // the last `PointerMoved` and this release,
                            // causing the recomputed row to spuriously
                            // collide with the anchor and wipe a real
                            // selection. Sharing the coordinate space across
                            // press/drag/release avoids that race. Shared
                            // with the out-of-rect split-pane-boundary
                            // release path above via
                            // `finalize_selection_drag`.
                            //
                            // A click on a shell prompt is decided first: the
                            // finalize clears the selection state that says
                            // the gesture was one click on one cell.
                            PromptClickRelease {
                                snap,
                                view_state,
                                release_modifiers: *modifiers,
                                now,
                                policy: prompt_click,
                                pane_focus,
                                pane_life: *keys.pane_life,
                                mouse_tracking: effective_mouse_tracking,
                                input_tx,
                                recording_ctx,
                            }
                            .send();
                            finalize_selection_drag(
                                view_state,
                                snap,
                                recording_ctx,
                                input_tx,
                                primary_selection,
                            );
                        }
                    }
                    continue;
                }
            }
            Event::MouseWheel {
                delta,
                modifiers,
                unit,
                ..
            } => {
                // Ctrl + wheel zooms and is consumed here: no wheel report
                // reaches the application (mouse tracking on or off), nothing
                // scrolls, and nothing is recorded, like any other bound key.
                // The zoom goes through the same binding dispatch as the zoom
                // keys, so it reaches `apply_deferred_action` and its
                // follow-up frame request.
                let super_pressed = key_identities.sides_at(event_index).super_key.is_held();
                if is_zoom_wheel(*modifiers, super_pressed) {
                    let steps =
                        dispatch_wheel_zoom(view_state, *unit, delta.y, &mut deferred_actions);
                    if steps > 0 {
                        state_changed = true;
                    }
                    continue;
                }
                // Any other wheel event ends a zoom gesture.
                view_state.zoom_wheel.reset();

                match unit {
                    egui::MouseWheelUnit::Point => {
                        scroll_amount += delta.y;
                    }
                    egui::MouseWheelUnit::Line => {
                        scroll_amount = delta.y.mul_add(character_size_y, scroll_amount);
                    }
                    egui::MouseWheelUnit::Page => {
                        error!("Unhandled MouseWheelUnit: {:?}", unit);
                        continue;
                    }
                }
                // Horizontal (x-axis) scroll is intentionally ignored — the terminal
                // mouse protocol has no horizontal wheel events (see mouse.rs).

                if scroll_amount.abs() < character_size_y {
                    continue;
                }

                // The amount scrolled should be in increments of the character size.
                // The remainder is carried to the next scroll event.
                //
                // `trunc()` rounds toward zero so the remainder preserves its
                // sign.  `floor()` would overshoot for negative values (e.g.
                // floor(-20.3) = -21), leaving a positive remainder that delays
                // the next downward event and makes trackpad scrolling feel
                // uneven.
                let scroll_amount_to_do = scroll_amount.trunc();
                scroll_amount -= scroll_amount_to_do;

                state_changed = true;

                // Record scroll event.
                if let Some(ctx) = recording_ctx {
                    ctx.handle.emit(EventPayload::MouseScroll {
                        window_id: ctx.window_id,
                        pane_id: ctx.pane_id,
                        delta_x: delta.x,
                        delta_y: delta.y,
                    });
                }

                // Resolve the mouse position for scroll reporting.  Prefer
                // `last_reported_mouse_pos` (set by PointerMoved), but fall
                // back to egui's `latest_pos()` when the tracked position was
                // cleared (e.g. by PointerGone or window unfocus).  Without
                // this fallback, scrolling after re-focusing the window would
                // bypass mouse tracking and send arrow keys instead.
                if last_reported_mouse_pos.is_none()
                    && let Some(hover) = input.pointer.latest_pos()
                    && terminal_rect.contains(hover)
                {
                    let position = encode_egui_mouse_pos(
                        hover,
                        (character_size_x, character_size_y),
                        terminal_origin,
                        pixels_per_point,
                    );
                    last_reported_mouse_pos = Some(PreviousMouseState::new(
                        PointerButton::Primary,
                        false,
                        position,
                        *modifiers,
                    ));
                }

                if let Some(last_mouse_position) = &mut last_reported_mouse_pos {
                    // update the modifiers if necessary
                    if last_mouse_position.modifiers != *modifiers {
                        last_mouse_position.modifiers = *modifiers;
                        *last_mouse_position = last_mouse_position.clone();
                    }

                    // Compute how many discrete scroll lines this delta
                    // represents and the unit direction (+1.0 up, -1.0 down).
                    let lines_f = scroll_amount_to_do / character_size_y;
                    let line_count = lines_f
                        .abs()
                        .round()
                        .max(1.0)
                        .approx_as::<usize>()
                        .unwrap_or(1);
                    let direction = lines_f.signum(); // +1.0 or -1.0
                    let unit_delta = egui::Vec2::new(0.0, direction);

                    // Probe once to see if the active mouse-tracking mode
                    // handles scroll events.
                    if handle_pointer_scroll(
                        unit_delta,
                        last_mouse_position,
                        effective_mouse_tracking,
                        mouse_encoding,
                        snap.s8c1t,
                    )
                    .is_some()
                    {
                        // Mouse tracking is active — send one escape sequence
                        // per line, matching xterm / kitty / WezTerm behavior.
                        for _ in 0..line_count {
                            if let Some(response) = handle_pointer_scroll(
                                unit_delta,
                                last_mouse_position,
                                effective_mouse_tracking,
                                mouse_encoding,
                                snap.s8c1t,
                            ) {
                                send_mouse_report(response, input_tx);
                                // The wheel report carries this position, so
                                // the program has seen the pointer there.
                                view_state
                                    .immediate_mouse_report
                                    .note_sent(last_mouse_position.mouse_position);
                            }
                        }
                        continue;
                    }
                }

                // Mouse tracking is off or no mouse position tracked — handle
                // scroll ourselves. On the alternate screen that means turning
                // the wheel into arrow keys for the program, which a held pane
                // no longer has: the wheel is dropped there without closing
                // the pane (the primary screen still scrolls its scrollback).
                if snap.active_screen == BufferType::Alternate && !child_reads_reports {
                    continue;
                }
                handle_scroll_fallback(
                    scroll_amount_to_do,
                    character_size_y,
                    snap,
                    input_tx,
                    view_state,
                );
                continue;
            }
            _ => {
                continue;
            }
        };

        state_changed = true;

        if !report.is_empty()
            && let Err(e) = input_tx.send(InputEvent::PointerInput(report.clone()))
        {
            error!("Failed to send mouse report to PTY consumer: {e}");
        }

        // Emit recording event for the report.
        if let Some(ctx) = recording_ctx {
            ctx.emit_input(EventPayload::KeyboardInput {
                window_id: ctx.window_id,
                pane_id: ctx.pane_id,
                key_name: String::new(),
                modifiers: 0,
                encoded: report,
            });
        }
    }

    // The keys that produced no egui event and were queued after the last one.
    if matches!(pane_focus, PaneFocus::Active)
        && keys.handle_unemitted(input.raw.events.len()) == KeyOutcome::Sent
    {
        state_changed = true;
        acknowledge_typing(view_state, snap);
    }

    if state_changed {
        debug!("Inputs detected, forwarding to PTY consumer thread");
    }

    WriteInputResult {
        carry: InputCarryState {
            last_reported_mouse_pos,
            scroll_amount,
            held_keys: keys.into_held_keys(),
        },
        left_mouse_button_pressed,
        middle_click_paste,
        deferred_actions,
        reset_refused,
    }
}

#[cfg(test)]
mod fold_target_tests {
    //! Tests for [`find_fold_target`].
    //!
    //! These cover the selection logic in isolation from the dispatcher and
    //! from PTY/clipboard side effects.  The dispatcher itself requires a
    //! live `Sender<InputEvent>` and is exercised by integration tests; the
    //! interesting behaviour here is purely "given a snapshot, which block
    //! should we fold?".

    use super::*;
    use freminal_common::buffer_states::command_block::{CommandBlock, CommandBlockId};
    use freminal_common::buffer_states::cursor::CursorPos;
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use std::sync::Arc;
    use std::time::SystemTime;

    /// A row number for an index-valued test fixture (base 0, so number ==
    /// index).
    fn rn(n: usize) -> RowNumber {
        RowNumber::new(u64::try_from(n).unwrap())
    }

    /// Build a completed command block occupying rows `[prompt..=end]`.
    fn completed(id: u64, prompt: usize, end: usize) -> CommandBlock {
        CommandBlock {
            id: CommandBlockId(id),
            key: MarkerKey::freminal(format!("test-{id}")),
            prompt_start_row: rn(prompt),
            command_start_row: Some(rn(prompt)),
            output_start_row: Some(rn(prompt + 1)),
            end_row: Some(rn(end)),
            exit_code: Some(0),
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: Some(SystemTime::UNIX_EPOCH),
            finished_at: Some(SystemTime::UNIX_EPOCH),
            verdict: freminal_common::buffer_states::command_block::FinishVerdict::FromExitCode,
        }
    }

    /// Build a running (still-open) block — no `end_row`.
    fn running(id: u64, prompt: usize) -> CommandBlock {
        CommandBlock {
            id: CommandBlockId(id),
            key: MarkerKey::freminal(format!("test-{id}")),
            prompt_start_row: rn(prompt),
            command_start_row: Some(rn(prompt)),
            output_start_row: Some(rn(prompt + 1)),
            end_row: None,
            exit_code: None,
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: None,
            finished_at: None,
            verdict: freminal_common::buffer_states::command_block::FinishVerdict::FromExitCode,
        }
    }

    fn snap_with(blocks: Vec<CommandBlock>, cursor_row: usize) -> TerminalSnapshot {
        let mut s = TerminalSnapshot::empty();
        s.command_blocks = Arc::from(blocks);
        s.cursor_pos = CursorPos {
            x: 0,
            y: cursor_row,
        };
        s
    }

    #[test]
    fn block_lookups_resolve_rows_against_the_snapshot_row_base() {
        // The block stores logical numbers 105..=110; at a row
        // base of 100 those are buffer indices 5..=10.
        let mut snap = snap_with(vec![completed(1, 105, 110)], 7);
        snap.row_base = RowNumber::new(100);

        assert_eq!(find_fold_target(&snap), Some(CommandBlockId(1)));
        assert_eq!(
            find_block_containing_row(&snap, 7).map(|b| b.id),
            Some(CommandBlockId(1))
        );
        assert!(
            find_block_containing_row(&snap, 105).is_none(),
            "the NUMBER 105 is not a buffer index here"
        );
        let block = find_last_copyable_block(&snap).unwrap();
        assert_eq!(block_output_range(block, snap.row_base), Some((6, 10)));
    }

    /// `cursor_pos.y` is relative to the live window, not an
    /// index into the buffer. With scrollback the cursor's buffer row is
    /// `total_rows - term_height + cursor_pos.y`.
    #[test]
    fn cursor_lookup_resolves_the_cursor_through_the_live_window() {
        // 100 buffer rows, 24 visible: the live window starts at row 76.
        // Block 1 (rows 5..=10) is deep in scrollback; block 2 (rows 80..=90)
        // holds the cursor, which sits on screen row 8 -> buffer row 84.
        let mut snap = snap_with(vec![completed(1, 5, 10), completed(2, 80, 90)], 8);
        snap.total_rows = 100;
        snap.term_height = 24;

        assert_eq!(cursor_buffer_row(&snap), 84);
        assert_eq!(
            find_block_at_cursor(&snap).map(|b| b.id),
            Some(CommandBlockId(2)),
            "the block under the cursor, not the block at buffer row 8"
        );
    }

    #[test]
    fn cursor_lookup_does_not_match_a_block_at_the_raw_screen_row() {
        // Screen row 7 would be inside block 1 (5..=10) if it were compared
        // as a buffer index; the cursor's real buffer row (83) is in no block.
        let mut snap = snap_with(vec![completed(1, 5, 10)], 7);
        snap.total_rows = 100;
        snap.term_height = 24;

        assert!(find_block_at_cursor(&snap).is_none());
    }

    #[test]
    fn cursor_lookup_ignores_the_gui_scroll_offset() {
        // The PTY cursor stays in the live window however far the user has
        // scrolled back, so the lookup must not move with `scroll_offset`.
        let mut snap = snap_with(vec![completed(2, 80, 90)], 8);
        snap.total_rows = 100;
        snap.term_height = 24;
        snap.scroll_offset = 30;

        assert_eq!(cursor_buffer_row(&snap), 84);
        assert_eq!(
            find_block_at_cursor(&snap).map(|b| b.id),
            Some(CommandBlockId(2))
        );
    }

    #[test]
    fn cursor_lookup_resolves_against_the_row_base() {
        // Blocks store logical numbers; at base 100 the number 185 is
        // retained index 85, which holds the cursor (76 + 9).
        let mut snap = snap_with(vec![completed(3, 185, 190)], 9);
        snap.row_base = RowNumber::new(100);
        snap.total_rows = 100;
        snap.term_height = 24;

        assert_eq!(
            find_block_at_cursor(&snap).map(|b| b.id),
            Some(CommandBlockId(3))
        );
    }

    #[test]
    fn fold_target_pass_one_uses_the_cursor_buffer_row() {
        // Block 1 holds the raw screen row 7; block 2 holds the cursor's real
        // buffer row (83); block 3 is the newest, so the pass-2 fallback would
        // pick block 3. Only a correct pass 1 yields block 2.
        let mut snap = snap_with(
            vec![
                completed(1, 5, 10),
                completed(2, 80, 90),
                completed(3, 95, 99),
            ],
            7,
        );
        snap.total_rows = 100;
        snap.term_height = 24;

        assert_eq!(find_fold_target(&snap), Some(CommandBlockId(2)));
    }

    #[test]
    fn block_whose_prompt_was_evicted_is_not_selectable() {
        let mut snap = snap_with(vec![completed(1, 50, 60)], 0);
        snap.row_base = RowNumber::new(100);
        assert_eq!(find_fold_target(&snap), None);
        assert!(find_last_copyable_block(&snap).is_none());
        assert!(find_block_containing_row(&snap, 0).is_none());
    }

    #[test]
    fn cursor_inside_completed_block_selects_that_block() {
        // Cursor lives at row 7, which is inside block 1's [5..=10].  The
        // most-recent fallback would pick block 2 (rows 15..=20) — but the
        // cursor-inside rule wins.
        let snap = snap_with(vec![completed(1, 5, 10), completed(2, 15, 20)], 7);
        assert_eq!(find_fold_target(&snap), Some(CommandBlockId(1)));
    }

    #[test]
    fn cursor_outside_all_blocks_falls_back_to_most_recent_completed() {
        // The realistic case: cursor sits on the active prompt line (row
        // 25), which is past every completed block.  We expect the
        // newest-appended completed block (id 2).
        let snap = snap_with(vec![completed(1, 5, 10), completed(2, 15, 20)], 25);
        assert_eq!(find_fold_target(&snap), Some(CommandBlockId(2)));
    }

    #[test]
    fn running_block_is_never_selected() {
        // Cursor is inside the running block's rows, but running blocks
        // are not foldable.  The fallback picks the completed block.
        let snap = snap_with(vec![completed(1, 5, 10), running(2, 15)], 17);
        assert_eq!(find_fold_target(&snap), Some(CommandBlockId(1)));
    }

    #[test]
    fn running_block_does_not_shadow_completed_in_recency_fallback() {
        // Even when the most recently *appended* block is still running,
        // the recency fallback must skip it and return the most recent
        // *completed* block.
        let snap = snap_with(vec![completed(1, 5, 10), running(2, 15)], 25);
        assert_eq!(find_fold_target(&snap), Some(CommandBlockId(1)));
    }

    #[test]
    fn no_completed_blocks_returns_none() {
        // A snapshot with only running blocks (or none at all) yields
        // no fold target — the keybinding silently no-ops.
        let snap = snap_with(vec![running(1, 5)], 7);
        assert_eq!(find_fold_target(&snap), None);

        let snap = snap_with(vec![], 0);
        assert_eq!(find_fold_target(&snap), None);
    }

    #[test]
    fn block_missing_command_start_row_is_skipped() {
        // A block that saw `A` (prompt_start_row) but never `C`
        // (command_start_row) has no foldable body and must be excluded
        // from both passes.  The next completed block wins.
        let mut partial = completed(2, 15, 20);
        partial.command_start_row = None;
        let snap = snap_with(vec![completed(1, 5, 10), partial], 25);
        assert_eq!(find_fold_target(&snap), Some(CommandBlockId(1)));
    }

    // ---- find_last_copyable_block ----

    #[test]
    fn last_copyable_picks_newest_completed_block() {
        // Two completed blocks; the most recently appended (id 2) wins.
        let snap = snap_with(vec![completed(1, 5, 10), completed(2, 15, 20)], 0);
        assert_eq!(
            find_last_copyable_block(&snap).map(|b| b.id),
            Some(CommandBlockId(2))
        );
    }

    #[test]
    fn last_copyable_skips_running_blocks() {
        // The newest block is still running (no end_row); we must fall
        // back to the previous completed block.
        let snap = snap_with(vec![completed(1, 5, 10), running(2, 15)], 0);
        assert_eq!(
            find_last_copyable_block(&snap).map(|b| b.id),
            Some(CommandBlockId(1))
        );
    }

    #[test]
    fn last_copyable_skips_block_missing_output_start_row() {
        // A completed block that never saw the `C` marker has no
        // copyable output range and must be skipped.
        let mut partial = completed(2, 15, 20);
        partial.output_start_row = None;
        let snap = snap_with(vec![completed(1, 5, 10), partial], 0);
        assert_eq!(
            find_last_copyable_block(&snap).map(|b| b.id),
            Some(CommandBlockId(1))
        );
    }

    #[test]
    fn last_copyable_empty_snapshot_returns_none() {
        let snap = snap_with(vec![], 0);
        assert!(find_last_copyable_block(&snap).is_none());

        let snap = snap_with(vec![running(1, 5)], 0);
        assert!(find_last_copyable_block(&snap).is_none());
    }

    // ---- find_block_containing_row ----

    #[test]
    fn containing_row_inside_block_returns_that_block() {
        let snap = snap_with(vec![completed(1, 5, 10), completed(2, 15, 20)], 0);
        assert_eq!(
            find_block_containing_row(&snap, 7).map(|b| b.id),
            Some(CommandBlockId(1))
        );
        assert_eq!(
            find_block_containing_row(&snap, 18).map(|b| b.id),
            Some(CommandBlockId(2))
        );
    }

    #[test]
    fn containing_row_on_boundary_is_inclusive() {
        // Both the command_start_row and end_row endpoints belong to
        // the block.
        let snap = snap_with(vec![completed(1, 5, 10)], 0);
        assert_eq!(
            find_block_containing_row(&snap, 5).map(|b| b.id),
            Some(CommandBlockId(1))
        );
        assert_eq!(
            find_block_containing_row(&snap, 10).map(|b| b.id),
            Some(CommandBlockId(1))
        );
    }

    #[test]
    fn containing_row_outside_all_blocks_returns_none() {
        let snap = snap_with(vec![completed(1, 5, 10), completed(2, 15, 20)], 0);
        assert!(find_block_containing_row(&snap, 12).is_none());
        assert!(find_block_containing_row(&snap, 25).is_none());
    }

    #[test]
    fn containing_row_skips_running_block() {
        // The cursor row falls within the running block's prompt..end
        // span, but running blocks have no end_row and must be excluded.
        let snap = snap_with(vec![running(1, 5)], 0);
        assert!(find_block_containing_row(&snap, 7).is_none());
    }

    #[test]
    fn containing_row_skips_block_missing_command_start_row() {
        // Blocks without a `C` marker have no usable start row.
        let mut partial = completed(1, 5, 10);
        partial.command_start_row = None;
        let snap = snap_with(vec![partial], 0);
        assert!(find_block_containing_row(&snap, 7).is_none());
    }
}

#[cfg(test)]
mod scroll_window_tests {
    //! Tests for the fold-aware scroll helpers [`scroll_event`] and
    //! [`screen_row_to_buffer_row`].

    use super::*;
    use freminal_common::buffer_states::command_block::{CommandBlock, CommandBlockId};
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_terminal_emulator::ReflowGeneration;
    use std::collections::HashSet;
    use std::sync::Arc;
    use std::time::SystemTime;

    /// A row number for an index-valued test fixture (base 0, so number ==
    /// index).
    fn rn(n: usize) -> RowNumber {
        RowNumber::new(u64::try_from(n).unwrap())
    }

    fn completed(id: u64, prompt: usize, end: usize) -> CommandBlock {
        CommandBlock {
            id: CommandBlockId(id),
            key: MarkerKey::freminal(format!("test-{id}")),
            prompt_start_row: rn(prompt),
            command_start_row: Some(rn(prompt)),
            output_start_row: Some(rn(prompt + 1)),
            end_row: Some(rn(end)),
            exit_code: Some(0),
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: Some(SystemTime::UNIX_EPOCH),
            finished_at: Some(SystemTime::UNIX_EPOCH),
            verdict: freminal_common::buffer_states::command_block::FinishVerdict::FromExitCode,
        }
    }

    /// Snapshot with `total_rows` buffer rows, `term_height` visible rows, the
    /// given scroll offset, and the supplied command blocks.
    fn snap_geo(
        total_rows: usize,
        term_height: usize,
        scroll_offset: usize,
        blocks: Vec<CommandBlock>,
    ) -> TerminalSnapshot {
        let mut s = TerminalSnapshot::empty();
        s.total_rows = total_rows;
        s.term_height = term_height;
        s.scroll_offset = scroll_offset;
        s.max_scroll_offset = total_rows.saturating_sub(term_height);
        s.command_blocks = Arc::from(blocks);
        s
    }

    fn folded(ids: &[u64]) -> HashSet<CommandBlockId> {
        ids.iter().copied().map(CommandBlockId).collect()
    }

    #[test]
    fn scroll_event_no_folds_has_zero_extra() {
        // total 100, height 24, at live bottom. No folds → extra 0.
        let snap = snap_geo(100, 24, 0, vec![]);
        match scroll_event(&snap, &HashSet::new(), 0) {
            InputEvent::ScrollView { target, extra_rows } => {
                assert_eq!(target, ScrollTarget::LiveBottom);
                assert_eq!(extra_rows, 0);
            }
            other => panic!("expected ScrollView, got {other:?}"),
        }
    }

    #[test]
    fn scroll_event_fold_in_window_requests_extra() {
        // total 100, height 24, live bottom → window [76, 100).
        // Block 80..=89: the prompt/command line (row 80) stays visible and
        // only the OUTPUT rows 81..=89 (9 rows) are folded; collapsing them to
        // one placeholder frees 8 rows of screen.
        let snap = snap_geo(100, 24, 0, vec![completed(1, 80, 89)]);
        match scroll_event(&snap, &folded(&[1]), 0) {
            InputEvent::ScrollView { target, extra_rows } => {
                assert_eq!(target, ScrollTarget::LiveBottom);
                assert_eq!(extra_rows, 8, "9 folded output rows free 8 rows of screen");
            }
            other => panic!("expected ScrollView, got {other:?}"),
        }
    }

    #[test]
    fn scroll_event_unfolded_block_no_extra() {
        // The block exists but is not in the folded set → no extra rows.
        let snap = snap_geo(100, 24, 0, vec![completed(1, 80, 89)]);
        match scroll_event(&snap, &HashSet::new(), 0) {
            InputEvent::ScrollView { extra_rows, .. } => assert_eq!(extra_rows, 0),
            other => panic!("expected ScrollView, got {other:?}"),
        }
    }

    #[test]
    fn scroll_event_uses_target_offset_window() {
        // At a scrolled-back offset the window moves; the fold must be
        // evaluated against the *target* window, not the snapshot's current
        // one. Offset 20 → window [56, 80). Block 80..=89 is below the window
        // (its end is at the live bottom edge) — only its overlap counts.
        let snap = snap_geo(100, 24, 0, vec![completed(1, 60, 69)]);
        // Target offset 20 → window [56, 80). Block 60..=69: output rows
        // 61..=69 (9 rows) folded → frees 8.
        match scroll_event(&snap, &folded(&[1]), 20) {
            InputEvent::ScrollView { target, extra_rows } => {
                assert_eq!(
                    target,
                    ScrollTarget::TopRow {
                        row: rn(56),
                        numbered_in: snap.reflow_latest,
                        history: snap.history_epoch,
                    }
                );
                assert_eq!(extra_rows, 8);
            }
            other => panic!("expected ScrollView, got {other:?}"),
        }
    }

    #[test]
    fn scroll_event_names_the_top_row_and_generation_of_a_scrolled_view() {
        // 100 rows retained from row 1000 on, a 24-row window: 20 up is
        // window [56, 80) in the snapshot, so row 1056 at the top.
        let mut snap = snap_geo(100, 24, 0, vec![]);
        snap.row_base = RowNumber::new(1000);
        snap.reflow_latest = ReflowGeneration::ZERO.next();
        match scroll_event(&snap, &HashSet::new(), 20) {
            InputEvent::ScrollView { target, .. } => assert_eq!(
                target,
                ScrollTarget::TopRow {
                    row: RowNumber::new(1056),
                    numbered_in: ReflowGeneration::ZERO.next(),
                    history: snap.history_epoch,
                }
            ),
            other => panic!("expected ScrollView, got {other:?}"),
        }
    }

    #[test]
    fn scroll_event_clamps_an_offset_past_the_scrollback_to_the_oldest_row() {
        let mut snap = snap_geo(100, 24, 0, vec![]);
        snap.row_base = RowNumber::new(1000);
        match scroll_event(&snap, &HashSet::new(), 500) {
            InputEvent::ScrollView { target, .. } => assert_eq!(
                target,
                ScrollTarget::TopRow {
                    row: RowNumber::new(1000),
                    numbered_in: snap.reflow_latest,
                    history: snap.history_epoch,
                }
            ),
            other => panic!("expected ScrollView, got {other:?}"),
        }
    }

    #[test]
    fn scroll_event_asks_for_the_live_bottom_when_nothing_can_scroll() {
        // Fewer rows than the window: the offset clamps to 0, so the request
        // is the live bottom and not a view pinned on the live top row.
        let mut snap = snap_geo(10, 24, 0, vec![]);
        snap.row_base = RowNumber::new(1000);
        assert_eq!(snap.max_scroll_offset, 0, "fixture: nothing to scroll");
        match scroll_event(&snap, &HashSet::new(), 5) {
            InputEvent::ScrollView { target, .. } => {
                assert_eq!(target, ScrollTarget::LiveBottom);
            }
            other => panic!("expected ScrollView, got {other:?}"),
        }
    }

    #[test]
    fn scroll_event_carries_the_snapshots_history() {
        let mut snap = snap_geo(100, 24, 0, vec![]);
        let before = snap.history_epoch;
        let (mut emu, _write_rx) =
            freminal_terminal_emulator::interface::TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"\x1b[3J");
        snap.history_epoch = emu.build_snapshot().history_epoch;
        assert_ne!(snap.history_epoch, before, "fixture: a different history");
        match scroll_event(&snap, &HashSet::new(), 20) {
            InputEvent::ScrollView {
                target: ScrollTarget::TopRow { history, .. },
                ..
            } => assert_eq!(history, snap.history_epoch),
            other => panic!("expected a TopRow ScrollView, got {other:?}"),
        }
    }

    #[test]
    fn screen_row_to_buffer_no_folds_is_window_start_plus_row() {
        // No folds → screen row maps directly: win_start (76) + screen.
        let snap = snap_geo(100, 24, 0, vec![]);
        assert_eq!(screen_row_to_buffer_row(&snap, &HashSet::new(), 0), 76);
        assert_eq!(screen_row_to_buffer_row(&snap, &HashSet::new(), 5), 81);
    }

    #[test]
    fn screen_row_to_buffer_with_fold_skips_collapsed_rows() {
        // Window [76, 100); fold block 80..=89 (output 81..=89 folded, 9 rows)
        // collapses to a placeholder. Screen rows above the fold map 1:1;
        // rows below the placeholder jump past the hidden rows.
        let snap = snap_geo(100, 24, 0, vec![completed(1, 80, 89)]);
        let f = folded(&[1]);
        // Row 0 is buffer row 76 (well above the fold which starts at output
        // row 81).
        assert_eq!(screen_row_to_buffer_row(&snap, &f, 0), 76);
        // A row well past the placeholder must map beyond the folded span
        // (>= 90), proving the hidden rows are skipped.
        let late = screen_row_to_buffer_row(&snap, &f, 20);
        assert!(
            late >= 90,
            "rows after the fold placeholder must skip the hidden span, got {late}"
        );
    }
}

#[cfg(test)]
mod mouse_report_scope_tests {
    //! A mouse report goes to the pane the pointer is over and to no other
    //! pane, even while keyboard broadcast has targets.

    use super::*;
    use crate::gui::terminal::key_input::BroadcastTarget;
    use freminal_common::buffer_states::modes::mouse::{MouseEncoding, MouseTrack};

    fn tracking_snapshot() -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = MouseTrack::XtMseAny;
        snap.mouse_encoding = MouseEncoding::Sgr;
        snap.term_width = 80;
        snap.term_height = 24;
        snap.total_rows = 24;
        snap
    }

    /// Cell (4, 2) at 8x16 px cells, aimed at its centre.
    fn click(pressed: bool) -> Event {
        Event::PointerButton {
            pos: egui::pos2(36.0, 40.0),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        }
    }

    #[test]
    fn a_click_reaches_the_active_pane_only_while_broadcast_has_targets() {
        let snap = tracking_snapshot();
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let (target, target_rx) = BroadcastTarget::with_snapshot(tracking_snapshot());
        let mut view_state = ViewState::new();
        let mut input_state = InputState::default();
        input_state.raw.events.push(click(true));
        input_state.raw.events.push(click(false));
        let binding_map = BindingMap::default();

        let _ = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap: &snap,
            input_tx: &input_tx,
            view_state: &mut view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[target],
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: PrimarySelectionPolicy::DISABLED,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                scroll_amount: 0.0,
                held_keys: HeldKeys::default(),
            },
        });

        let own: Vec<Vec<u8>> = input_rx
            .try_iter()
            .map(|event| match event {
                InputEvent::PointerInput(bytes) => bytes,
                other => panic!("unexpected input event: {other:?}"),
            })
            .collect();
        assert_eq!(
            own,
            vec![b"\x1b[<0;5;3M".to_vec(), b"\x1b[<0;5;3m".to_vec()],
            "the active pane gets its own press and release reports"
        );
        assert!(
            target_rx.try_recv().is_err(),
            "no mouse report reaches another pane"
        );
    }
}

#[cfg(test)]
mod key_modifiers_tests {
    //! Tests for [`held_keys_after_focus_change`], the per-side hold-state
    //! that focus changes clear or keep.

    use super::*;
    use freminal_windowing::ModifierSide;

    fn held_super() -> SideModifiers {
        SideModifiers {
            super_key: ModifierSide::Left,
            ..SideModifiers::default()
        }
    }

    #[test]
    fn focus_loss_clears_held_super() {
        // On focus-loss, held-key tracking (physical Super) is
        // cleared so a phantom-held Super cannot leak into a later report.
        assert!(
            !held_keys_after_focus_change(false, held_super())
                .super_key
                .is_held()
        );
        assert!(
            !held_keys_after_focus_change(false, SideModifiers::default())
                .super_key
                .is_held()
        );
    }

    #[test]
    fn focus_gain_preserves_held_super() {
        // Focus-gain does not fabricate or drop held state — the
        // current value carries through (real modifiers arrive via the
        // compositor's ModifiersChanged).
        assert!(
            held_keys_after_focus_change(true, held_super())
                .super_key
                .is_held()
        );
        assert!(
            !held_keys_after_focus_change(true, SideModifiers::default())
                .super_key
                .is_held()
        );
    }
}

#[cfg(test)]
mod input_modes_s8c1t_tests {
    //! S8C1T reaches `EncodeModes` through the snapshot.

    use super::raw_key_fixtures::numlock_on_key;
    use super::*;
    use freminal_common::buffer_states::modes::{mouse::MouseEncoding, s8c1t::S8c1t};
    use freminal_terminal_emulator::{
        input::{FunctionKeyNumber, TextKey},
        interface::TerminalEmulator,
    };
    use winit::keyboard::KeyCode;

    #[test]
    fn from_snapshot_carries_s8c1t_set_by_the_emulator() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        assert_eq!(
            EncodeModes::from_snapshot(&emu.build_snapshot()).s8c1t,
            S8c1t::SevenBit
        );

        emu.handle_incoming_data(b"\x1b G");
        assert_eq!(
            EncodeModes::from_snapshot(&emu.build_snapshot()).s8c1t,
            S8c1t::EightBit
        );

        emu.handle_incoming_data(b"\x1b F");
        assert_eq!(
            EncodeModes::from_snapshot(&emu.build_snapshot()).s8c1t,
            S8c1t::SevenBit
        );
    }

    // The encoders honour it, end to end from the snapshot.

    fn snapshot_after(select_mode: &[u8]) -> TerminalSnapshot {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(select_mode);
        emu.build_snapshot()
    }

    fn encode_for(snap: &TerminalSnapshot, key: &KeyEvent) -> Vec<u8> {
        payload_bytes(key.encode(&EncodeModes::from_snapshot(snap)))
    }

    fn press(key: KeyId, mods: KeyModifiers, text: Option<&str>) -> KeyEvent {
        KeyEvent {
            key,
            mods,
            event: KeyEventType::Press,
            text: text.map(Into::into),
        }
    }

    #[test]
    fn keys_use_the_eight_bit_introducer_after_s8c1t() {
        let seven = snapshot_after(b"\x1b F");
        let eight = snapshot_after(b"\x1b G");
        let up = press(
            KeyId::Functional(FunctionalKey::Up),
            KeyModifiers::NONE,
            None,
        );
        assert_eq!(encode_for(&seven, &up), b"\x1b[A");
        assert_eq!(encode_for(&eight, &up), b"\x9bA");
        let f1 = press(
            KeyId::Functional(FunctionalKey::F(
                FunctionKeyNumber::new(1).expect("F1 is a function key"),
            )),
            KeyModifiers::NONE,
            None,
        );
        assert_eq!(encode_for(&seven, &f1), b"\x1bOP");
        assert_eq!(encode_for(&eight, &f1), b"\x8fP");
    }

    #[test]
    fn alt_prefixed_bracket_is_not_an_introducer_in_either_mode() {
        let alt = KeyModifiers {
            alt: true,
            ..KeyModifiers::NONE
        };
        let alt_shift = KeyModifiers { shift: true, ..alt };
        let alt_bracket = press(
            KeyId::Text(TextKey {
                unshifted: '[',
                shifted: None,
                base_layout: None,
            }),
            alt,
            Some("["),
        );
        let alt_o = press(
            KeyId::Text(TextKey {
                unshifted: 'o',
                shifted: Some('O'),
                base_layout: None,
            }),
            alt_shift,
            Some("O"),
        );
        for select_mode in [&b"\x1b F"[..], b"\x1b G"] {
            let snap = snapshot_after(select_mode);
            for (key, text) in [(&alt_bracket, b'['), (&alt_o, b'O')] {
                assert_eq!(
                    encode_for(&snap, key),
                    [0x1b, text],
                    "{select_mode:?} Alt+{}",
                    char::from(text)
                );
            }
        }
    }

    #[test]
    fn mouse_report_reaches_the_pty_with_the_eight_bit_introducer() {
        use crate::gui::mouse::{FreminalMousePosition, PreviousMouseState, handle_pointer_button};

        let state = PreviousMouseState::new(
            PointerButton::Primary,
            true,
            FreminalMousePosition::new(4, 2),
            Modifiers::default(),
        );
        for (select_mode, expected) in [
            (&b"\x1b F"[..], &b"\x1b[<0;5;3M"[..]),
            (b"\x1b G", b"\x9b<0;5;3M"),
        ] {
            let snap = snapshot_after(select_mode);
            let report = handle_pointer_button(
                PointerButton::Primary,
                &state,
                &MouseTrack::XtMseX11,
                &MouseEncoding::Sgr,
                snap.s8c1t,
            )
            .expect("button press is reported");
            assert_eq!(report, expected);
        }
    }

    #[test]
    fn kitty_csi_u_follows_s8c1t_through_the_raw_key_path() {
        let mut snap = snapshot_after(b"\x1b G");
        snap.kitty_keyboard_flags = 8;
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut pending = vec![numlock_on_key(KeyCode::Numpad1, "1")];

        drain_pending_raw_keys(
            &mut pending,
            &tx,
            &snap,
            &[],
            MacosOptionAsAlt::None,
            &mut PaneLife::Running,
        );

        let Ok(InputEvent::Key(bytes)) = rx.try_recv() else {
            panic!("expected one key report");
        };
        assert_eq!(bytes, b"\x9b57400u");
    }
}

#[cfg(test)]
mod raw_key_fixtures {
    //! The records the windowing layer builds for the keys it intercepts, as
    //! the raw-key tests queue them.

    use freminal_windowing::{
        EmittedEvents, EventIndex, KeyOrigin, KeyRecord, KeyRepeat, KeyTransition, RawKeyEvent,
        SideModifiers,
    };
    use winit::keyboard::{Key, KeyCode, KeyLocation, NamedKey, PhysicalKey, SmolStr};

    fn raw_key(
        code: KeyCode,
        location: KeyLocation,
        logical_key: Key,
        text: Option<&str>,
    ) -> RawKeyEvent {
        RawKeyEvent {
            record: KeyRecord {
                physical_key: PhysicalKey::Code(code),
                location,
                key_without_modifiers: logical_key.clone(),
                logical_key,
                text: text.map(SmolStr::new),
                text_with_all_modifiers: text.map(SmolStr::new),
                transition: KeyTransition::Press,
                repeat: KeyRepeat::First,
                origin: KeyOrigin::Physical,
                sides: SideModifiers::default(),
                emitted: EmittedEvents::default(),
                queued_at: EventIndex::new(0),
            },
        }
    }

    /// A keypad key with `NumLock` on: the layout's meaning is the character
    /// `typed`, which the key also produces as text.
    pub(super) fn numlock_on_key(code: KeyCode, typed: &str) -> RawKeyEvent {
        raw_key(
            code,
            KeyLocation::Numpad,
            Key::Character(SmolStr::new(typed)),
            Some(typed),
        )
    }

    /// A keypad key whose layout meaning is a named key and which produces no
    /// text: Enter, or a navigation key with `NumLock` off.
    pub(super) fn numpad_named_key(code: KeyCode, named: NamedKey) -> RawKeyEvent {
        raw_key(code, KeyLocation::Numpad, Key::Named(named), None)
    }

    /// A key that is not on the keypad and produces no text (a media key, or
    /// print, pause and menu).
    pub(super) fn system_key(code: KeyCode, named: NamedKey) -> RawKeyEvent {
        raw_key(code, KeyLocation::Standard, Key::Named(named), None)
    }

    /// The release of `event`'s key.
    pub(super) fn released(mut event: RawKeyEvent) -> RawKeyEvent {
        event.record.transition = KeyTransition::Release;
        event
    }

    /// An auto-repeat of `event`'s key.
    pub(super) fn repeated(mut event: RawKeyEvent) -> RawKeyEvent {
        event.record.repeat = KeyRepeat::Repeat;
        event
    }

    /// `event`'s key with `sides` held.
    pub(super) fn with_sides(mut event: RawKeyEvent, sides: SideModifiers) -> RawKeyEvent {
        event.record.sides = sides;
        event
    }
}

#[cfg(test)]
mod raw_key_tests {
    //! Tests for the egui-blocked raw-key delivery path: what
    //! [`drain_pending_raw_keys`] sends for the keys the windowing layer
    //! intercepts, identified by their key records.

    use super::raw_key_fixtures::{
        numlock_on_key, numpad_named_key, released, repeated, system_key, with_sides,
    };
    use super::*;
    use freminal_windowing::{KeyRepeat, KeyTransition, ModifierSide};
    use winit::keyboard::{Key as WinitKey, KeyCode, KeyLocation, NamedKey, PhysicalKey};

    fn snap_with_kkp_flags(flags: u32) -> TerminalSnapshot {
        let mut s = TerminalSnapshot::empty();
        s.kitty_keyboard_flags = flags;
        s
    }

    /// Every message the drain sent for `events`, in order.
    fn drained(
        snap: &TerminalSnapshot,
        events: Vec<freminal_windowing::RawKeyEvent>,
    ) -> Vec<Vec<u8>> {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut pending = events;
        drain_pending_raw_keys(
            &mut pending,
            &tx,
            snap,
            &[],
            MacosOptionAsAlt::None,
            &mut PaneLife::Running,
        );
        assert!(pending.is_empty(), "the drain empties the queue");
        rx.try_iter()
            .filter_map(|event| match event {
                InputEvent::Key(bytes) | InputEvent::KeyReport(bytes) => Some(bytes),
                _ => None,
            })
            .collect()
    }

    /// A media key queued as the window queues it.
    fn queued_media_key() -> Vec<freminal_windowing::RawKeyEvent> {
        vec![system_key(
            KeyCode::MediaPlayPause,
            NamedKey::MediaPlayPause,
        )]
    }

    /// The key messages on the harness pane's input channel.
    fn keys_sent(harness: &crate::gui::test_support::ShowHarness) -> Vec<Vec<u8>> {
        harness
            .input_rx
            .try_iter()
            .filter_map(|event| match event {
                InputEvent::Key(bytes) | InputEvent::KeyReport(bytes) => Some(bytes),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_raw_key_queued_in_the_frame_after_a_menu_closes_is_dropped_and_the_next_is_sent() {
        use crate::gui::terminal::widget::InputSuppression;
        let mut harness = crate::gui::test_support::ShowHarness::new();
        let snap = harness.feed(b"");

        // A menu is open, then closes: nothing holds the next frame, but the
        // widget still holds input back in it.
        harness.show_frame_with_overlay(&snap, InputSuppression::Suppressed);
        harness.show_frame_with_overlay(&snap, InputSuppression::Accepting);
        let mut pending = queued_media_key();
        harness.deliver_raw_keys(&snap, &mut pending);
        assert!(pending.is_empty(), "the queue is cleared");
        assert!(keys_sent(&harness).is_empty(), "nothing reaches the PTY");

        // The frame after, input flows again.
        harness.show_frame_with_overlay(&snap, InputSuppression::Accepting);
        let mut pending = queued_media_key();
        harness.deliver_raw_keys(&snap, &mut pending);
        assert_eq!(keys_sent(&harness), vec![b"\x1b[57430u".to_vec()]);
    }

    #[test]
    fn a_raw_key_queued_while_a_dialog_is_open_is_dropped() {
        use crate::gui::terminal::widget::InputSuppression;
        let mut harness = crate::gui::test_support::ShowHarness::new();
        let snap = harness.feed(b"");
        harness.show_frame_with_overlay(&snap, InputSuppression::Suppressed);
        let mut pending = queued_media_key();
        harness.deliver_raw_keys(&snap, &mut pending);
        assert_eq!(pending.len(), 0);
        assert_eq!(keys_sent(&harness).len(), 0);
    }

    fn held(side: ModifierSide) -> SideModifiers {
        SideModifiers {
            shift: ModifierSide::None,
            control: ModifierSide::None,
            alt: ModifierSide::None,
            super_key: side,
            hyper: ModifierSide::None,
            meta: ModifierSide::None,
        }
    }

    #[test]
    fn a_media_key_without_a_kitty_flag_is_sent_as_csi_u() {
        // A media key has no legacy form; the spec's legacy rule sends such a
        // key as `CSI u`, so the key is no longer dropped.
        let snap = snap_with_kkp_flags(0);
        let sent = drained(
            &snap,
            vec![system_key(
                KeyCode::MediaPlayPause,
                NamedKey::MediaPlayPause,
            )],
        );
        assert_eq!(sent, vec![b"\x1b[57430u".to_vec()]);
    }

    #[test]
    fn menu_without_a_kitty_flag_is_the_legacy_tilde_key() {
        let snap = snap_with_kkp_flags(0);
        let sent = drained(
            &snap,
            vec![system_key(KeyCode::ContextMenu, NamedKey::ContextMenu)],
        );
        assert_eq!(sent, vec![b"\x1b[29~".to_vec()]);
    }

    #[test]
    fn print_screen_is_reported_under_a_kitty_flag() {
        let snap = snap_with_kkp_flags(1);
        let sent = drained(
            &snap,
            vec![system_key(KeyCode::PrintScreen, NamedKey::PrintScreen)],
        );
        assert_eq!(sent, vec![b"\x1b[57361u".to_vec()]);
    }

    /// Kitty keyboard protocol: a release is reported only when
    /// `REPORT_EVENT_TYPES` (bit 1) is set. Without it the encoder falls back
    /// to the legacy press encoding, so forwarding the release would emit a
    /// second byte-identical copy and the application would see the key twice.
    #[test]
    fn drain_does_not_duplicate_a_key_when_event_types_are_not_reported() {
        // Flag sets that enable KKP but leave bit 1 clear. Flag 1
        // (disambiguate) on its own is the single most commonly requested
        // configuration.
        for flags in [1u32, 8, 9] {
            let snap = snap_with_kkp_flags(flags);
            let key = numlock_on_key(KeyCode::Numpad1, "1");
            let sent = drained(&snap, vec![key.clone(), released(key)]);
            assert_eq!(
                sent.len(),
                1,
                "flags {flags}: one press must produce exactly one report, got {sent:?}"
            );
        }
    }

    /// With `REPORT_EVENT_TYPES` set, the release IS reported -- and is
    /// distinguishable from the press by its `:3` event-type field.
    #[test]
    fn drain_reports_a_distinguishable_release_when_event_types_are_on() {
        let snap = snap_with_kkp_flags(10);
        let key = numlock_on_key(KeyCode::Numpad1, "1");
        let sent = drained(&snap, vec![key.clone(), released(key)]);
        assert_eq!(
            sent,
            vec![b"\x1b[57400u".to_vec(), b"\x1b[57400;1:3u".to_vec()]
        );
    }

    /// With KKP off entirely the legacy keypad byte is emitted once, on press
    /// only -- the release has no legacy encoding.
    #[test]
    fn drain_emits_one_legacy_byte_per_keypad_press() {
        let snap = snap_with_kkp_flags(0);
        let key = numlock_on_key(KeyCode::Numpad1, "1");
        let sent = drained(&snap, vec![key.clone(), released(key)]);
        assert_eq!(sent, vec![b"1".to_vec()]);
    }

    #[test]
    fn a_keypad_key_with_no_identity_is_skipped() {
        // A keypad key the layout gives no meaning to has no identity in the
        // protocol; it is dropped without sending anything, and the queue
        // still empties.
        let mut key = numlock_on_key(KeyCode::Numpad7, "7");
        key.record.logical_key = WinitKey::Unidentified(winit::keyboard::NativeKey::Unidentified);
        key.record.key_without_modifiers = key.record.logical_key.clone();
        key.record.text = None;
        let snap = snap_with_kkp_flags(8);
        assert_eq!(drained(&snap, vec![key]), Vec::<Vec<u8>>::new());
    }

    #[test]
    fn empty_queue_is_a_noop() {
        let snap = snap_with_kkp_flags(8);
        assert_eq!(drained(&snap, Vec::new()), Vec::<Vec<u8>>::new());
    }

    #[test]
    fn drain_emits_legacy_keypad_byte_when_kkp_off() {
        // With KKP off, a keypad key that the windowing intercept removed
        // from egui must still reach the PTY, not become a no-op.
        let snap = snap_with_kkp_flags(0);
        let sent = drained(&snap, vec![numlock_on_key(KeyCode::Numpad7, "7")]);
        assert_eq!(sent, vec![b"7".to_vec()]);
    }

    #[test]
    fn drain_legacy_fallback_ignores_key_release() {
        // Releases have no legacy encoding.
        let snap = snap_with_kkp_flags(0);
        let enter = released(numpad_named_key(KeyCode::NumpadEnter, NamedKey::Enter));
        assert_eq!(drained(&snap, vec![enter]), Vec::<Vec<u8>>::new());
    }

    #[test]
    fn numlock_is_read_from_the_logical_key_of_each_keypad_key() {
        // The same physical key is a digit with NumLock on and a navigation
        // key with it off; the record's logical key says which.
        let snap = snap_with_kkp_flags(0);
        let sent = drained(
            &snap,
            vec![
                numlock_on_key(KeyCode::Numpad7, "7"),
                numpad_named_key(KeyCode::Numpad7, NamedKey::Home),
                numlock_on_key(KeyCode::NumpadDecimal, "."),
                numpad_named_key(KeyCode::NumpadDecimal, NamedKey::Delete),
            ],
        );
        assert_eq!(
            sent,
            vec![
                b"7".to_vec(),
                b"\x1b[H".to_vec(),
                b".".to_vec(),
                b"\x1b[3~".to_vec(),
            ]
        );
    }

    #[test]
    fn the_modifiers_are_the_record_sides_not_the_window_state() {
        let snap = snap_with_kkp_flags(8);
        let plain = numpad_named_key(KeyCode::NumpadEnter, NamedKey::Enter);
        let super_held = with_sides(plain.clone(), held(ModifierSide::Left));
        let sent = drained(&snap, vec![plain, super_held]);
        assert_eq!(
            sent,
            vec![b"\x1b[57414u".to_vec(), b"\x1b[57414;9u".to_vec()]
        );
    }

    #[test]
    fn a_repeat_is_dropped_while_decarm_is_reset_and_sent_while_it_is_set() {
        let key = repeated(numlock_on_key(KeyCode::Numpad1, "1"));

        let mut set = snap_with_kkp_flags(0);
        set.repeat_keys = Decarm::RepeatKey;
        assert_eq!(drained(&set, vec![key.clone()]), vec![b"1".to_vec()]);

        let mut reset = snap_with_kkp_flags(0);
        reset.repeat_keys = Decarm::NoRepeatKey;
        assert_eq!(drained(&reset, vec![key]), Vec::<Vec<u8>>::new());
    }

    #[test]
    fn each_broadcast_target_encodes_a_raw_key_under_its_own_modes() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (plain, plain_rx) = BroadcastTarget::with_snapshot(snap_with_kkp_flags(0));
        let (reporting, reporting_rx) = BroadcastTarget::with_snapshot(snap_with_kkp_flags(10));
        let mut no_repeat = snap_with_kkp_flags(0);
        no_repeat.repeat_keys = Decarm::NoRepeatKey;
        let (no_repeat, no_repeat_rx) = BroadcastTarget::with_snapshot(no_repeat);
        let mut pending = vec![
            numlock_on_key(KeyCode::Numpad1, "1"),
            repeated(numlock_on_key(KeyCode::Numpad1, "1")),
        ];

        drain_pending_raw_keys(
            &mut pending,
            &tx,
            &snap_with_kkp_flags(0),
            &[plain, reporting, no_repeat],
            MacosOptionAsAlt::None,
            &mut PaneLife::Running,
        );

        let sent = |rx: &crossbeam_channel::Receiver<InputEvent>| -> Vec<Vec<u8>> {
            rx.try_iter()
                .filter_map(|event| match event {
                    InputEvent::Key(bytes) | InputEvent::KeyReport(bytes) => Some(bytes),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(sent(&rx), vec![b"1".to_vec(), b"1".to_vec()]);
        assert_eq!(sent(&plain_rx), vec![b"1".to_vec(), b"1".to_vec()]);
        assert_eq!(
            sent(&reporting_rx),
            vec![b"\x1b[57400u".to_vec(), b"\x1b[57400;1:2u".to_vec()],
            "a target in flags 10 reports the keypad key and its repeat as escape codes"
        );
        assert_eq!(
            sent(&no_repeat_rx),
            vec![b"1".to_vec()],
            "a target with DECARM reset drops the repeat"
        );
    }

    #[test]
    fn a_press_synthesized_at_focus_in_is_not_sent_but_a_synthetic_release_is() {
        // Under flag 10 a release is reported, so the release is visible.
        let snap = snap_with_kkp_flags(10);
        let mut press = numlock_on_key(KeyCode::Numpad1, "1");
        press.record.origin = KeyOrigin::FocusSynthesized;
        let release = released(press.clone());
        let physical = numlock_on_key(KeyCode::Numpad1, "1");

        assert_eq!(
            drained(&snap, vec![press.clone()]),
            Vec::<Vec<u8>>::new(),
            "a synthetic press is not a keystroke"
        );
        assert_eq!(
            drained(&snap, vec![release]),
            vec![b"\x1b[57400;1:3u".to_vec()],
            "a synthetic release is forwarded"
        );
        // The same press from the keyboard is sent.
        assert_eq!(
            drained(&snap_with_kkp_flags(0), vec![physical]),
            vec![b"1".to_vec()]
        );
        // And a synthetic press is dropped at flag 0 too.
        assert_eq!(
            drained(&snap_with_kkp_flags(0), vec![press]),
            Vec::<Vec<u8>>::new()
        );
    }

    #[test]
    fn a_record_is_read_whatever_its_origin_and_position() {
        // The drain reads the identity of the record, nothing of the frame's
        // event list: a record positioned anywhere is encoded the same.
        let snap = snap_with_kkp_flags(0);
        let mut key = numlock_on_key(KeyCode::Numpad3, "3");
        key.record.queued_at = freminal_windowing::EventIndex::new(41);
        assert_eq!(key.record.repeat, KeyRepeat::First);
        assert_eq!(key.record.transition, KeyTransition::Press);
        assert_eq!(key.record.location, KeyLocation::Numpad);
        assert_eq!(key.record.physical_key, PhysicalKey::Code(KeyCode::Numpad3));
        assert_eq!(drained(&snap, vec![key]), vec![b"3".to_vec()]);
    }

    #[test]
    fn super_key_state_tracks_sides_independently() {
        use freminal_windowing::ModifierSide;

        let mut s = SideModifiers::default();
        assert!(!s.super_key.is_held());
        s.super_key = ModifierSide::Both;
        assert!(s.super_key.is_held());
        // Releasing one side keeps the modifier held while the other is held.
        s.super_key = ModifierSide::Right;
        assert!(s.super_key.is_held(), "right Super still held");
        s.super_key = ModifierSide::None;
        assert!(!s.super_key.is_held());
    }
}

#[cfg(test)]
mod application_keypad_tests {
    //! Application keypad mode (DECKPAM) on the live raw-key path, honouring
    //! S8C1T. A `NumLock`-on digit and the decimal point send their character
    //! even under DECKPAM (xterm's default); the operators and Enter send the
    //! VT220 `SS3` form.

    use super::raw_key_fixtures::{numlock_on_key, numpad_named_key, system_key};
    use super::*;
    use freminal_common::terminfo_source::{FREMINAL_TI, parse_terminfo_entry};
    use freminal_terminal_emulator::interface::TerminalEmulator;
    use freminal_windowing::RawKeyEvent;
    use winit::keyboard::{KeyCode, NamedKey};

    /// One press of `key` drained against `snap`; the bytes sent to the PTY.
    fn press(snap: &TerminalSnapshot, key: RawKeyEvent) -> Vec<u8> {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut pending = vec![key];
        drain_pending_raw_keys(
            &mut pending,
            &tx,
            snap,
            &[],
            MacosOptionAsAlt::None,
            &mut PaneLife::Running,
        );
        let mut sent = Vec::new();
        while let Ok(InputEvent::Key(bytes) | InputEvent::KeyReport(bytes)) = rx.try_recv() {
            sent.extend(bytes);
        }
        sent
    }

    fn snapshot_after(input: &[u8]) -> TerminalSnapshot {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(input);
        emu.build_snapshot()
    }

    /// The `NumLock`-on keys: the digits and the decimal point, with the
    /// character each types.
    const NUMLOCK_ON: [(KeyCode, &str); 11] = [
        (KeyCode::Numpad0, "0"),
        (KeyCode::Numpad1, "1"),
        (KeyCode::Numpad2, "2"),
        (KeyCode::Numpad3, "3"),
        (KeyCode::Numpad4, "4"),
        (KeyCode::Numpad5, "5"),
        (KeyCode::Numpad6, "6"),
        (KeyCode::Numpad7, "7"),
        (KeyCode::Numpad8, "8"),
        (KeyCode::Numpad9, "9"),
        (KeyCode::NumpadDecimal, "."),
    ];

    /// The operators, with the character each types and its application
    /// `SS3` final.
    const OPERATORS: [(KeyCode, &str, u8); 7] = [
        (KeyCode::NumpadSubtract, "-", b'm'),
        (KeyCode::NumpadComma, ",", b'l'),
        (KeyCode::NumpadAdd, "+", b'k'),
        (KeyCode::NumpadMultiply, "*", b'j'),
        (KeyCode::NumpadDivide, "/", b'o'),
        (KeyCode::NumpadEqual, "=", b'X'),
        (KeyCode::NumpadStar, "*", b'j'),
    ];

    fn enter() -> RawKeyEvent {
        numpad_named_key(KeyCode::NumpadEnter, NamedKey::Enter)
    }

    #[test]
    fn numlock_on_keys_send_their_character_in_application_mode() {
        let snap = snapshot_after(b"\x1b=");
        for (code, typed) in NUMLOCK_ON {
            assert_eq!(
                press(&snap, numlock_on_key(code, typed)),
                typed.as_bytes(),
                "{code:?}"
            );
        }
    }

    #[test]
    fn operators_and_enter_send_ss3_in_application_mode() {
        let snap = snapshot_after(b"\x1b=");
        for (code, typed, fin) in OPERATORS {
            assert_eq!(
                press(&snap, numlock_on_key(code, typed)),
                [0x1b, b'O', fin],
                "{code:?}"
            );
        }
        assert_eq!(press(&snap, enter()), b"\x1bOM");
    }

    #[test]
    fn application_mode_uses_the_eight_bit_ss3_after_s8c1t() {
        let snap = snapshot_after(b"\x1b G\x1b=");
        for (code, typed, fin) in OPERATORS {
            assert_eq!(
                press(&snap, numlock_on_key(code, typed)),
                [0x8f, fin],
                "{code:?}"
            );
        }
        assert_eq!(press(&snap, enter()), b"\x8fM");
        // A NumLock-on digit has no introducer to frame.
        assert_eq!(press(&snap, numlock_on_key(KeyCode::Numpad5, "5")), b"5");
    }

    #[test]
    fn numeric_mode_sends_the_character_of_every_keypad_key() {
        for snap in [snapshot_after(b""), snapshot_after(b"\x1b G")] {
            for (code, typed) in NUMLOCK_ON {
                assert_eq!(
                    press(&snap, numlock_on_key(code, typed)),
                    typed.as_bytes(),
                    "{code:?}"
                );
            }
            for (code, typed, _) in OPERATORS {
                assert_eq!(
                    press(&snap, numlock_on_key(code, typed)),
                    typed.as_bytes(),
                    "{code:?}"
                );
            }
            assert_eq!(press(&snap, enter()), b"\r");
        }
    }

    #[test]
    fn numlock_off_navigation_keys_ignore_the_application_keypad() {
        // xterm folds the NumLock-off keys into the cursor and editing keys
        // before the keypad branch, so DECKPAM does not change them.
        for input in [&b""[..], b"\x1b="] {
            let snap = snapshot_after(input);
            assert_eq!(
                press(&snap, numpad_named_key(KeyCode::Numpad7, NamedKey::Home)),
                b"\x1b[H"
            );
            assert_eq!(
                press(
                    &snap,
                    numpad_named_key(KeyCode::NumpadDecimal, NamedKey::Delete)
                ),
                b"\x1b[3~"
            );
        }
    }

    #[test]
    fn kitty_mode_is_unchanged_in_application_mode() {
        let mut snap = snapshot_after(b"\x1b=");
        snap.kitty_keyboard_flags = 8;
        assert_eq!(
            press(&snap, numlock_on_key(KeyCode::Numpad1, "1")),
            b"\x1b[57400u"
        );
        assert_eq!(press(&snap, enter()), b"\x1b[57414u");
    }

    #[test]
    fn disambiguate_sends_the_text_of_a_text_producing_keypad_key() {
        // Under flag 1 a keypad key that types text sends the text, not
        // `CSI 57413u`.
        let mut snap = snapshot_after(b"");
        snap.kitty_keyboard_flags = 1;
        assert_eq!(press(&snap, numlock_on_key(KeyCode::NumpadAdd, "+")), b"+");
        assert_eq!(press(&snap, numlock_on_key(KeyCode::Numpad1, "1")), b"1");
        assert_eq!(press(&snap, enter()), b"\x1b[57414u");
    }

    #[test]
    fn deckpam_then_deckpnm_switches_the_encoding_of_the_operators() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let plus = || numlock_on_key(KeyCode::NumpadAdd, "+");
        assert_eq!(press(&emu.build_snapshot(), plus()), b"+");

        emu.handle_incoming_data(b"\x1b=");
        assert_eq!(press(&emu.build_snapshot(), plus()), b"\x1bOk");

        emu.handle_incoming_data(b"\x1b>");
        assert_eq!(press(&emu.build_snapshot(), plus()), b"+");
    }

    /// The table-of-truth check for terminfo's `kent`: keypad Enter in
    /// application keypad mode (non-kitty, 7-bit) must send exactly the value
    /// `res/freminal.ti` declares. Compared against the parsed terminfo
    /// source, not a literal, so a change to either side fails here. This
    /// checks the GUI's raw keypad path; the emulator crate's
    /// `terminfo_truth_tests` checks the same value against the key encoder.
    #[test]
    fn keypad_enter_matches_terminfo_kent() {
        let (_, entry) = parse_terminfo_entry(FREMINAL_TI, "xterm-freminal");
        let kent = entry
            .get("kent")
            .expect("res/freminal.ti declares kent for xterm-freminal");

        let snap = snapshot_after(b"\x1b=");
        assert_eq!(snap.kitty_keyboard_flags, 0, "legacy (non-kitty) encoding");
        assert_eq!(press(&snap, enter()), kent.as_bytes());
    }

    #[test]
    fn a_system_key_without_a_kitty_flag_is_not_a_keypad_key() {
        // Application keypad mode does not touch the non-keypad keys the raw
        // path carries.
        let snap = snapshot_after(b"\x1b=");
        assert_eq!(
            press(
                &snap,
                system_key(KeyCode::ContextMenu, NamedKey::ContextMenu)
            ),
            b"\x1b[29~"
        );
    }
}

#[cfg(test)]
mod finalize_selection_drag_tests {
    //! Regression tests for [`finalize_selection_drag`] and
    //! [`SelectionState::finalize_interrupted_drag`] reachability.
    //! `finalize_selection_drag` takes no `TerminalSnapshot`
    //! and no x/y — it always uses the already-tracked
    //! `view_state.selection.end`, so these tests build synthetic
    //! `ViewState`s directly rather than deriving a release position.

    use super::*;

    #[test]
    fn finalize_selection_drag_keeps_tracked_end_and_sets_committed_flag() {
        // The tracked `selection.end`
        // must survive finalize verbatim (no re-derivation), and finalizing
        // a real (non-empty) selection must set the per-frame commit flag
        // so the content-changed auto-clear cannot wipe it this frame.
        let mut vs = ViewState::new();
        let (input_tx, _input_rx) = crossbeam_channel::unbounded();
        vs.selection.anchor = Some(LogicalCell {
            col: 0,
            row: RowNumber::new(0),
        });
        vs.selection.end = Some(LogicalCell {
            col: 7,
            row: RowNumber::new(2),
        });
        vs.selection.is_selecting = true;
        vs.selection_committed_this_frame = false;

        finalize_selection_drag(
            &mut vs,
            &TerminalSnapshot::empty(),
            None,
            &input_tx,
            PrimarySelectionPolicy::DISABLED,
        );

        assert_eq!(
            vs.selection.end,
            Some(LogicalCell {
                col: 7,
                row: RowNumber::new(2)
            }),
            "tracked end must be unchanged — no re-derivation from a release position"
        );
        assert!(!vs.selection.is_selecting, "drag must be finished");
        assert!(vs.selection.has_selection(), "real selection must survive");
        assert!(
            vs.selection_committed_this_frame,
            "commit flag must be set when a real selection is kept"
        );
    }

    #[test]
    fn finalize_selection_drag_collapses_click_without_drag() {
        // A click without any drag (anchor == end) has no real selection
        // and must be fully cleared. The commit flag must NOT be set — it
        // exists to protect a kept selection, not a cleared one.
        let mut vs = ViewState::new();
        let (input_tx, _input_rx) = crossbeam_channel::unbounded();
        vs.selection.anchor = Some(LogicalCell {
            col: 4,
            row: RowNumber::new(1),
        });
        vs.selection.end = Some(LogicalCell {
            col: 4,
            row: RowNumber::new(1),
        });
        vs.selection.is_selecting = true;
        vs.selection_committed_this_frame = false;

        finalize_selection_drag(
            &mut vs,
            &TerminalSnapshot::empty(),
            None,
            &input_tx,
            PrimarySelectionPolicy::DISABLED,
        );

        assert!(vs.selection.anchor.is_none(), "point selection must clear");
        assert!(vs.selection.end.is_none(), "point selection must clear");
        assert!(!vs.selection.is_selecting);
        assert!(
            !vs.selection_committed_this_frame,
            "commit flag must not be set when the selection was collapsed"
        );
    }

    #[test]
    fn finalize_selection_drag_clears_when_end_none() {
        // No tracked end (e.g. release before any `PointerMoved`) means
        // there is nothing to finalize — fully clear rather than leave a
        // dangling anchor.
        let mut vs = ViewState::new();
        let (input_tx, _input_rx) = crossbeam_channel::unbounded();
        vs.selection.anchor = Some(LogicalCell {
            col: 1,
            row: RowNumber::new(1),
        });
        vs.selection.end = None;
        vs.selection.is_selecting = true;
        vs.selection_committed_this_frame = false;

        finalize_selection_drag(
            &mut vs,
            &TerminalSnapshot::empty(),
            None,
            &input_tx,
            PrimarySelectionPolicy::DISABLED,
        );

        assert!(vs.selection.anchor.is_none());
        assert!(vs.selection.end.is_none());
        assert!(!vs.selection.is_selecting);
        assert!(!vs.selection_committed_this_frame);
    }

    #[test]
    fn finalize_selection_drag_is_snapshot_independent() {
        // Core defect-1 regression: `finalize_selection_drag` takes no
        // `TerminalSnapshot` and no x/y, so the finalized `end` can never
        // be perturbed by PTY output (and the `total_rows` shift it may
        // cause) arriving between the last drag-move and the release. The
        // end value below is preserved verbatim from the tracked state.
        let mut vs = ViewState::new();
        let (input_tx, _input_rx) = crossbeam_channel::unbounded();
        vs.selection.anchor = Some(LogicalCell {
            col: 2,
            row: RowNumber::new(0),
        });
        vs.selection.end = Some(LogicalCell {
            col: 9,
            row: RowNumber::new(0),
        });
        vs.selection.is_selecting = true;

        finalize_selection_drag(
            &mut vs,
            &TerminalSnapshot::empty(),
            None,
            &input_tx,
            PrimarySelectionPolicy::DISABLED,
        );

        assert_eq!(
            vs.selection.end,
            Some(LogicalCell {
                col: 9,
                row: RowNumber::new(0)
            }),
            "end must be preserved verbatim regardless of any snapshot state"
        );
    }
}

/// A selection that settles on a pointer release is offered to PRIMARY through
/// the real input path, from the in-rect release and the release outside the
/// pane's rect (a drag that ended over a sibling pane).
#[cfg(test)]
mod primary_on_release_tests {
    use super::*;
    use crate::gui::terminal::primary_selection::PrimarySupport;
    use freminal_common::buffer_states::modes::mouse::{MouseEncoding, MouseTrack};
    use freminal_common::selection_policy::PrimaryOnSelect;

    const ENABLED: PrimarySelectionPolicy = PrimarySelectionPolicy {
        on_select: PrimaryOnSelect::Enabled,
        support: PrimarySupport::Available,
    };

    /// The instant every frame in this module runs at: read once, so a click
    /// sequence split across drives cannot straddle the double-click timeout
    /// however long the test takes.
    fn frame_now() -> Instant {
        static NOW: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *NOW.get_or_init(Instant::now)
    }

    fn snapshot() -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = MouseTrack::NoTracking;
        snap.mouse_encoding = MouseEncoding::Sgr;
        snap.term_width = 80;
        snap.term_height = 24;
        snap.total_rows = 24;
        snap
    }

    /// Cell `(col, row)` at 8x16 px cells, aimed at its centre.
    fn cell_centre(col: u16, row: u16) -> egui::Pos2 {
        egui::pos2(
            f32::from(col).mul_add(8.0, 4.0),
            f32::from(row).mul_add(16.0, 8.0),
        )
    }

    fn button(pressed: bool, pos: egui::Pos2) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        }
    }

    /// Run `events` through the input path as the active pane and return what
    /// reached the PTY.
    fn drive(
        policy: PrimarySelectionPolicy,
        view_state: &mut ViewState,
        events: Vec<Event>,
    ) -> Vec<InputEvent> {
        drive_on(&snapshot(), policy, view_state, events)
    }

    fn drive_on(
        snap: &TerminalSnapshot,
        policy: PrimarySelectionPolicy,
        view_state: &mut ViewState,
        events: Vec<Event>,
    ) -> Vec<InputEvent> {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut input_state = InputState::default();
        input_state.raw.events.extend(events);
        let binding_map = BindingMap::default();
        let _ = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap,
            input_tx: &input_tx,
            view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: policy,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: frame_now(),
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                scroll_amount: 0.0,
                held_keys: HeldKeys::default(),
            },
        });
        input_rx.try_iter().collect()
    }

    fn extractions(sent: &[InputEvent]) -> usize {
        sent.iter()
            .filter(|e| matches!(e, InputEvent::ExtractSelection { .. }))
            .count()
    }

    fn drag_to(release: egui::Pos2) -> Vec<Event> {
        vec![
            button(true, cell_centre(2, 4)),
            Event::PointerMoved(cell_centre(9, 8)),
            button(false, release),
        ]
    }

    #[test]
    fn a_drag_released_inside_the_pane_publishes_once() {
        let mut vs = ViewState::new();
        let sent = drive(ENABLED, &mut vs, drag_to(cell_centre(9, 8)));

        assert_eq!(extractions(&sent), 1, "{sent:?}");
        assert!(vs.copy_request.is_in_flight());
        assert!(vs.selection.has_selection(), "the selection is kept");
    }

    #[test]
    fn a_drag_released_outside_the_pane_publishes_once() {
        let mut vs = ViewState::new();
        // x = 900 is outside the 800 px wide pane rect.
        let sent = drive(ENABLED, &mut vs, drag_to(egui::pos2(900.0, 50.0)));

        assert_eq!(extractions(&sent), 1, "{sent:?}");
        assert!(vs.copy_request.is_in_flight());
    }

    #[test]
    fn the_config_off_publishes_nothing_on_release() {
        let policy = PrimarySelectionPolicy {
            on_select: PrimaryOnSelect::Disabled,
            support: PrimarySupport::Available,
        };
        let mut vs = ViewState::new();
        let sent = drive(policy, &mut vs, drag_to(cell_centre(9, 8)));

        assert_eq!(extractions(&sent), 0, "{sent:?}");
        assert!(vs.selection.has_selection(), "the selection itself is kept");
        assert!(!vs.copy_request.is_in_flight());
    }

    #[test]
    fn primary_unavailable_publishes_nothing_on_release() {
        let policy = PrimarySelectionPolicy {
            on_select: PrimaryOnSelect::Enabled,
            support: PrimarySupport::Unavailable,
        };
        let mut vs = ViewState::new();
        let sent = drive(policy, &mut vs, drag_to(egui::pos2(900.0, 50.0)));

        assert_eq!(extractions(&sent), 0, "{sent:?}");
        assert!(!vs.copy_request.is_in_flight());
    }

    #[test]
    fn a_click_without_a_drag_publishes_nothing() {
        let mut vs = ViewState::new();
        let sent = drive(
            ENABLED,
            &mut vs,
            vec![
                button(true, cell_centre(2, 4)),
                button(false, cell_centre(2, 4)),
            ],
        );

        assert_eq!(extractions(&sent), 0, "{sent:?}");
        assert!(!vs.selection.has_selection());
        assert!(!vs.copy_request.is_in_flight());
    }

    /// A snapshot whose rows 4 and 5 hold a two-row text sizing block over
    /// columns 2 to 15, between spaces.
    fn block_snapshot() -> TerminalSnapshot {
        use freminal_common::buffer_states::multicell_span::MulticellSpan;
        use freminal_common::buffer_states::row_number::RowNumber;
        use freminal_common::buffer_states::tchar::TChar;
        use freminal_common::buffer_states::text_sizing::{TextScale, TextSizing};

        let mut snap = snapshot();
        let mut chars = vec![TChar::NewLine; 4];
        let mut widths = vec![1_u8; 4];
        for _ in 0..2 {
            chars.extend([TChar::Ascii(b' '), TChar::Ascii(b' '), TChar::Ascii(b'X')]);
            chars.extend([TChar::Ascii(b' '), TChar::NewLine]);
            widths.extend([1, 1, 14, 1, 1]);
        }
        snap.visible_chars = std::sync::Arc::new(chars);
        snap.visible_widths = std::sync::Arc::new(widths);
        let span = |row: u64, dy: u8| MulticellSpan {
            row: RowNumber::new(row),
            col: 2,
            columns: 14,
            dy,
            sizing: TextSizing {
                scale: TextScale::clamped(2),
                ..TextSizing::default()
            },
            text: TChar::Ascii(b'X'),
        };
        snap.multicells = Some(std::sync::Arc::from(vec![span(4, 0), span(5, 1)]));
        snap
    }

    /// The block rows a selection paints as selected on `snap`, as
    /// `(row, first column, last column)`.
    fn painted_block(snap: &TerminalSnapshot, vs: &ViewState) -> Vec<(usize, usize, usize)> {
        use freminal_common::buffer_states::row_number::RowNumber;

        let selection = vs.selection.normalised().and_then(|(start, end)| {
            Some((
                start.col,
                start.row.rows_after(RowNumber::ZERO)?,
                end.col,
                end.row.rows_after(RowNumber::ZERO)?,
            ))
        });
        crate::gui::renderer::selected_block_rows(
            snap.multicells(),
            RowNumber::ZERO,
            selection,
            vs.selection.shape,
            Some,
        )
        .iter()
        .map(|slice| (slice.row, slice.col_begin, slice.col_end))
        .collect()
    }

    const WHOLE_BLOCK: [(usize, usize, usize); 2] = [(4, 2, 15), (5, 2, 15)];

    #[test]
    fn a_press_inside_a_block_paints_no_more_than_its_cell() {
        let snap = block_snapshot();
        let mut vs = ViewState::new();
        let _ = drive_on(
            &snap,
            ENABLED,
            &mut vs,
            vec![button(true, cell_centre(5, 4))],
        );

        assert!(vs.selection.is_selecting, "fixture: the button is held");
        assert_eq!(vs.selection.anchor, vs.selection.end);
        assert_eq!(painted_block(&snap, &vs), []);
    }

    #[test]
    fn a_drag_across_a_cell_boundary_inside_a_block_keeps_the_whole_block() {
        let snap = block_snapshot();
        let mut vs = ViewState::new();
        let sent = drive_on(
            &snap,
            ENABLED,
            &mut vs,
            vec![
                button(true, cell_centre(5, 4)),
                Event::PointerMoved(cell_centre(6, 4)),
                button(false, cell_centre(6, 4)),
            ],
        );

        assert!(vs.selection.has_selection(), "the selection is kept");
        assert_eq!(painted_block(&snap, &vs), WHOLE_BLOCK);
        assert_eq!(extractions(&sent), 1, "{sent:?}");
        assert!(vs.copy_request.is_in_flight());
    }

    #[test]
    fn a_click_inside_a_block_clears_and_copies_nothing() {
        let snap = block_snapshot();
        let mut vs = ViewState::new();
        let sent = drive_on(
            &snap,
            ENABLED,
            &mut vs,
            vec![
                button(true, cell_centre(5, 4)),
                button(false, cell_centre(5, 4)),
            ],
        );

        assert!(!vs.selection.has_selection());
        assert_eq!(vs.selection.anchor, None);
        assert_eq!(extractions(&sent), 0, "{sent:?}");
    }

    #[test]
    fn a_wobble_within_one_cell_of_a_block_is_a_click() {
        let snap = block_snapshot();
        let mut vs = ViewState::new();
        let inside = cell_centre(5, 4);
        let sent = drive_on(
            &snap,
            ENABLED,
            &mut vs,
            vec![
                button(true, inside),
                Event::PointerMoved(inside + egui::vec2(2.0, 1.0)),
                button(false, inside + egui::vec2(2.0, 1.0)),
            ],
        );

        assert_eq!(vs.selection.anchor, None, "cleared, as for ordinary text");
        assert_eq!(extractions(&sent), 0, "{sent:?}");
    }

    #[test]
    fn a_double_click_on_a_block_selects_all_of_it_and_copies() {
        let snap = block_snapshot();
        let mut vs = ViewState::new();
        let at = cell_centre(5, 4);
        let sent = drive_on(
            &snap,
            ENABLED,
            &mut vs,
            vec![
                button(true, at),
                button(false, at),
                button(true, at),
                button(false, at),
            ],
        );

        let (start, end) = vs.selection.normalised().expect("a word is selected");
        assert_eq!((start.col, end.col), (2, 15), "the block's columns");
        assert_eq!(painted_block(&snap, &vs), WHOLE_BLOCK);
        assert_eq!(extractions(&sent), 1, "{sent:?}");
    }

    #[test]
    fn a_third_click_on_a_block_selects_its_line() {
        use freminal_common::buffer_states::row_number::RowNumber;

        let snap = block_snapshot();
        let mut vs = ViewState::new();
        let at = cell_centre(5, 4);
        // One click per drive, each continuing the previous: every drive runs
        // at the same instant, so the previous click is pinned to it.
        let mut sent = Vec::new();
        for n in 0..3 {
            if n > 0 {
                vs.last_click_time = Some(frame_now());
            }
            sent.extend(drive_on(
                &snap,
                ENABLED,
                &mut vs,
                vec![button(true, at), button(false, at)],
            ));
        }

        // The word the second click selected is replaced by the row the
        // third click is on, from column 0 to its last non-blank cell (the
        // block's last column; the space after it is a blank).
        let (start_col, end_col) = (0, 15);
        assert_eq!(
            vs.selection.normalised(),
            Some((
                crate::gui::view_state::LogicalCell {
                    col: start_col,
                    row: RowNumber::new(4),
                },
                crate::gui::view_state::LogicalCell {
                    col: end_col,
                    row: RowNumber::new(4),
                },
            ))
        );
        assert_eq!(painted_block(&snap, &vs), WHOLE_BLOCK);
        // One extraction for the word the second release settled, one for
        // the line the third release settled.
        assert_eq!(extractions(&sent), 2, "{sent:?}");
    }

    #[test]
    fn a_line_selection_through_a_block_row_paints_the_whole_block() {
        use freminal_common::buffer_states::row_number::RowNumber;

        // A triple click selects the row from column 0 to its last column
        // (`line_boundaries`); the block's lower row is not selected itself.
        let snap = block_snapshot();
        let (start_col, end_col) =
            crate::gui::view_state::line_boundaries(&snap.visible_chars, &snap.visible_widths, 4);
        let mut vs = ViewState::new();
        vs.selection.anchor = Some(crate::gui::view_state::LogicalCell {
            col: start_col,
            row: RowNumber::new(4),
        });
        vs.selection.end = Some(crate::gui::view_state::LogicalCell {
            col: end_col,
            row: RowNumber::new(4),
        });

        assert_eq!((start_col, end_col), (0, 16));
        assert_eq!(painted_block(&snap, &vs), WHOLE_BLOCK);
    }

    #[test]
    fn a_drag_still_in_progress_publishes_nothing() {
        let mut vs = ViewState::new();
        let sent = drive(
            ENABLED,
            &mut vs,
            vec![
                button(true, cell_centre(2, 4)),
                Event::PointerMoved(cell_centre(9, 8)),
            ],
        );

        assert_eq!(extractions(&sent), 0, "{sent:?}");
        assert!(vs.selection.is_selecting, "fixture: still dragging");
        assert!(!vs.copy_request.is_in_flight());
    }
}

/// Double and triple clicks through the real press handler: the click is
/// counted before an existing selection is dismissed, so the third click of a
/// sequence replaces the word the second one selected with the clicked row, for
/// words of any width.
#[cfg(test)]
mod multi_click_selection_tests {
    use super::*;
    use crate::gui::terminal::primary_selection::PrimarySupport;
    use crate::gui::view_state::DOUBLE_CLICK_TIMEOUT;
    use freminal_common::buffer_states::modes::mouse::{MouseEncoding, MouseTrack};
    use freminal_common::buffer_states::tchar::TChar;
    use freminal_common::selection_policy::PrimaryOnSelect;
    use std::time::{Duration, Instant};

    const ENABLED: PrimarySelectionPolicy = PrimarySelectionPolicy {
        on_select: PrimaryOnSelect::Enabled,
        support: PrimarySupport::Available,
    };

    /// The cells of one row: each character with the columns it spans.
    type Cells = Vec<(TChar, u8)>;

    /// The instant every frame in this module runs at: read once, so a click
    /// sequence split across drives cannot straddle the double-click timeout
    /// however long the test takes.
    fn frame_now() -> Instant {
        static NOW: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *NOW.get_or_init(Instant::now)
    }

    fn snapshot() -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = MouseTrack::NoTracking;
        snap.mouse_encoding = MouseEncoding::Sgr;
        snap.term_width = 80;
        snap.term_height = 24;
        snap.total_rows = 24;
        snap
    }

    /// One-column ASCII cells for `text`.
    fn ascii(text: &str) -> Cells {
        text.bytes().map(|b| (TChar::Ascii(b), 1)).collect()
    }

    /// Cells for each character of `text`, each spanning `span` columns.
    fn spanning(text: &str, span: u8) -> Cells {
        text.chars().map(|c| (TChar::from(c), span)).collect()
    }

    /// Set the snapshot's visible rows from `rows`, one entry per row.
    fn with_rows(mut snap: TerminalSnapshot, rows: &[Cells]) -> TerminalSnapshot {
        let mut chars = Vec::new();
        let mut widths = Vec::new();
        for row in rows {
            for (c, w) in row {
                chars.push(*c);
                widths.push(*w);
            }
            chars.push(TChar::NewLine);
            widths.push(1);
        }
        snap.visible_chars = std::sync::Arc::new(chars);
        snap.visible_widths = std::sync::Arc::new(widths);
        snap
    }

    /// `content` on snapshot row `at`, with empty rows above it.
    fn with_row_at(snap: TerminalSnapshot, at: usize, content: Cells) -> TerminalSnapshot {
        let mut rows = vec![Cells::new(); at];
        rows.push(content);
        with_rows(snap, &rows)
    }

    /// A snapshot whose rows 4 and 5 hold a two-row text sizing block over
    /// columns 2 to 15, between spaces.
    fn block_snapshot() -> TerminalSnapshot {
        use freminal_common::buffer_states::multicell_span::MulticellSpan;
        use freminal_common::buffer_states::text_sizing::{TextScale, TextSizing};

        let mut snap = snapshot();
        let mut chars = vec![TChar::NewLine; 4];
        let mut widths = vec![1_u8; 4];
        for _ in 0..2 {
            chars.extend([TChar::Ascii(b' '), TChar::Ascii(b' '), TChar::Ascii(b'X')]);
            chars.extend([TChar::Ascii(b' '), TChar::NewLine]);
            widths.extend([1, 1, 14, 1, 1]);
        }
        snap.visible_chars = std::sync::Arc::new(chars);
        snap.visible_widths = std::sync::Arc::new(widths);
        let span = |row: u64, dy: u8| MulticellSpan {
            row: RowNumber::new(row),
            col: 2,
            columns: 14,
            dy,
            sizing: TextSizing {
                scale: TextScale::clamped(2),
                ..TextSizing::default()
            },
            text: TChar::Ascii(b'X'),
        };
        snap.multicells = Some(std::sync::Arc::from(vec![span(4, 0), span(5, 1)]));
        snap
    }

    /// Cell `(col, row)` at 8x16 px cells, aimed at its centre.
    fn cell_centre(col: u16, row: u16) -> egui::Pos2 {
        egui::pos2(
            f32::from(col).mul_add(8.0, 4.0),
            f32::from(row).mul_add(16.0, 8.0),
        )
    }

    fn button(pressed: bool, pos: egui::Pos2) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        }
    }

    /// A press and release at `at`.
    fn click(at: egui::Pos2) -> Vec<Event> {
        vec![button(true, at), button(false, at)]
    }

    fn drive_on(
        snap: &TerminalSnapshot,
        view_state: &mut ViewState,
        events: Vec<Event>,
    ) -> Vec<InputEvent> {
        drive_with(snap, view_state, Modifiers::default(), events)
    }

    /// Like [`drive_on`], with `modifiers` held for the whole frame (the drag
    /// arm reads the held Alt from the frame's input state).
    fn drive_with(
        snap: &TerminalSnapshot,
        view_state: &mut ViewState,
        modifiers: Modifiers,
        events: Vec<Event>,
    ) -> Vec<InputEvent> {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut input_state = InputState::default();
        input_state.modifiers = modifiers;
        input_state.raw.events.extend(events);
        let binding_map = BindingMap::default();
        let _ = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap,
            input_tx: &input_tx,
            view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: ENABLED,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: frame_now(),
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                scroll_amount: 0.0,
                held_keys: HeldKeys::default(),
            },
        });
        input_rx.try_iter().collect()
    }

    fn extractions(sent: &[InputEvent]) -> usize {
        sent.iter()
            .filter(|e| matches!(e, InputEvent::ExtractSelection { .. }))
            .count()
    }

    fn logical(col: usize, row: u64) -> crate::gui::view_state::LogicalCell {
        crate::gui::view_state::LogicalCell {
            col,
            row: RowNumber::new(row),
        }
    }

    /// Double-click at `at`, then press and release the third click,
    /// returning what the third click sent to the PTY.
    fn triple_click(
        snap: &TerminalSnapshot,
        view_state: &mut ViewState,
        at: egui::Pos2,
    ) -> Vec<InputEvent> {
        double_click(snap, view_state, at);
        pin_previous_click_to_now(view_state);
        drive_on(snap, view_state, click(at))
    }

    /// Two clicks at `at`, one per drive, the second continuing the first.
    fn double_click(snap: &TerminalSnapshot, view_state: &mut ViewState, at: egui::Pos2) {
        let _ = drive_on(snap, view_state, click(at));
        pin_previous_click_to_now(view_state);
        let _ = drive_on(snap, view_state, click(at));
    }

    /// Every drive runs at [`frame_now`]; this puts the previous click at that
    /// same instant so the next click continues the sequence.
    fn pin_previous_click_to_now(view_state: &mut ViewState) {
        view_state.last_click_time = Some(frame_now());
    }

    /// Triple-click at `(col, screen_row)` on `snap` and check that the row's
    /// extent, column 0 to `end_col` (its last non-blank cell), is selected,
    /// kept by the release, and offered once. `row` is the row's logical number.
    fn assert_triple_click_selects_row(
        snap: &TerminalSnapshot,
        (col, screen_row): (u16, u16),
        row: u64,
        end_col: usize,
    ) {
        let mut vs = ViewState::new();
        let sent = triple_click(snap, &mut vs, cell_centre(col, screen_row));

        assert_eq!(
            vs.selection.anchor,
            Some(logical(0, row)),
            "the row starts at column 0"
        );
        assert_eq!(
            vs.selection.end,
            Some(logical(end_col, row)),
            "the row ends at column {end_col}"
        );
        assert!(!vs.selection.is_selecting, "the release settled it");
        assert_eq!(extractions(&sent), 1, "{sent:?}");
        assert!(vs.copy_request.is_in_flight());
    }

    #[test]
    fn a_triple_click_on_an_ascii_word_selects_the_row() {
        let snap = with_row_at(snapshot(), 4, ascii("hello world"));
        assert_triple_click_selects_row(&snap, (2, 4), 4, 10);
    }

    #[test]
    fn a_triple_click_on_a_cjk_word_selects_the_row() {
        // Three double-width characters, then a narrow word.
        let mut row = spanning("中文字", 2);
        row.extend(ascii(" abc"));
        let snap = with_row_at(snapshot(), 4, row);
        assert_triple_click_selects_row(&snap, (2, 4), 4, 9);
    }

    #[test]
    fn a_triple_click_on_a_wide_emoji_selects_the_row() {
        let mut row = ascii(" ");
        row.extend(spanning("🎉🎉", 2));
        row.extend(ascii(" x"));
        let snap = with_row_at(snapshot(), 4, row);
        assert_triple_click_selects_row(&snap, (2, 4), 4, 6);
    }

    #[test]
    fn a_triple_click_on_a_word_with_combining_marks_selects_the_row() {
        // "e" + U+0301 stored as one inline grapheme, one column.
        let accented = TChar::from_inline_bytes("e\u{301}".as_bytes()).expect("a short grapheme");
        let mut row = vec![(accented, 1), (TChar::Ascii(b't'), 1), (accented, 1)];
        row.extend(ascii(" ok"));
        let snap = with_row_at(snapshot(), 4, row);
        assert_triple_click_selects_row(&snap, (1, 4), 4, 5);
    }

    #[test]
    fn a_triple_click_on_a_block_top_row_selects_the_row() {
        assert_triple_click_selects_row(&block_snapshot(), (5, 4), 4, 15);
    }

    #[test]
    fn a_triple_click_on_a_block_lower_row_selects_that_row() {
        assert_triple_click_selects_row(&block_snapshot(), (5, 5), 5, 15);
    }

    #[test]
    fn a_triple_click_on_a_row_in_scrollback_selects_it_by_row_number() {
        // 100 retained rows numbered from 50, scrolled back by 10: the window
        // starts at index 66, so screen row 3 is retained row 69 = number 119.
        let mut snap = snapshot();
        snap.total_rows = 100;
        snap.max_scroll_offset = 76;
        snap.scroll_offset = 10;
        snap.row_base = RowNumber::new(50);
        let snap = with_row_at(snap, 3, ascii("hello world"));

        let mut vs = ViewState::new();
        vs.scroll_offset = 10;
        let sent = triple_click(&snap, &mut vs, cell_centre(2, 3));

        assert_eq!(vs.selection.anchor, Some(logical(0, 119)));
        assert_eq!(vs.selection.end, Some(logical(10, 119)));
        assert_eq!(extractions(&sent), 1, "{sent:?}");
    }

    #[test]
    fn a_triple_click_with_fold_rows_in_the_window_selects_the_clicked_row() {
        // The window carries 3 extra rows above the screen's first, so screen
        // row 2 is snapshot row 5. Snapshot row 2 is a longer, different row:
        // reading the row under the wrong index would select its extent.
        let mut snap = snapshot();
        snap.total_rows = 100;
        snap.window_extra_rows = 3;
        let mut rows = vec![Cells::new(); 6];
        rows[2] = ascii("aa bb cc dd ee ff gg");
        rows[5] = ascii("hello world");
        let snap = with_rows(snap, &rows);

        // Window start 76 on screen row 2 is buffer row 78.
        assert_triple_click_selects_row(&snap, (2, 2), 78, 10);
    }

    #[test]
    fn a_double_click_drag_with_fold_rows_snaps_to_the_word_under_the_pointer() {
        // The window carries 3 extra rows above the screen's first, so screen
        // row `y` is snapshot row `y + 3`. Screen row 2 is snapshot row 5 and
        // screen row 4 is snapshot row 7. Snapshot row 4 (what screen row 4
        // would be if it were read as a snapshot row) holds a delimiter at the
        // pointer's column, so reading the wrong row ends the drag at column 8
        // instead of the word's end at column 9.
        let mut snap = snapshot();
        snap.total_rows = 100;
        snap.window_extra_rows = 3;
        let mut rows = vec![Cells::new(); 8];
        rows[4] = ascii("aa bb cc dd ee ff");
        rows[5] = ascii("hello world");
        rows[7] = ascii("foo barbaz");
        let snap = with_rows(snap, &rows);

        let mut vs = ViewState::new();
        let _ = drive_on(&snap, &mut vs, click(cell_centre(2, 2)));
        pin_previous_click_to_now(&mut vs);
        let drop_at = cell_centre(8, 4);
        let sent = drive_on(
            &snap,
            &mut vs,
            vec![
                button(true, cell_centre(2, 2)),
                Event::PointerMoved(drop_at),
                button(false, drop_at),
            ],
        );

        // Window start 76: screen row 2 is buffer row 78, screen row 4 is 80.
        assert_eq!(vs.selection.anchor, Some(logical(0, 78)), "the first word");
        assert_eq!(
            vs.selection.end,
            Some(logical(9, 80)),
            "the end of `barbaz` on the pointer's row"
        );
        assert!(!vs.selection.is_selecting, "the release settled it");
        assert_eq!(extractions(&sent), 1, "{sent:?}");
    }

    /// A snapshot with a real fold in view: a completed block whose output
    /// rows 81 to 89 are folded into one placeholder, in a 100-row buffer.
    /// The fold frees 8 screen rows, so the window carries 8 extra rows and
    /// starts at snapshot row 0 = buffer row 68. Screen rows 0 to 12 are
    /// buffer rows 68 to 80, screen row 13 is the placeholder, and screen
    /// row `y >= 14` is buffer row `76 + y`, snapshot row `8 + y`.
    fn folded_snapshot(rows: &[Cells]) -> (TerminalSnapshot, ViewState) {
        use freminal_common::buffer_states::command_block::{
            CommandBlock, CommandBlockId, FinishVerdict,
        };
        use freminal_common::buffer_states::ftcs::MarkerKey;
        use std::time::SystemTime;

        let block = CommandBlock {
            id: CommandBlockId(1),
            key: MarkerKey::freminal("fold".to_owned()),
            prompt_start_row: RowNumber::new(80),
            command_start_row: Some(RowNumber::new(80)),
            output_start_row: Some(RowNumber::new(81)),
            end_row: Some(RowNumber::new(89)),
            exit_code: Some(0),
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: Some(SystemTime::UNIX_EPOCH),
            finished_at: Some(SystemTime::UNIX_EPOCH),
            verdict: FinishVerdict::FromExitCode,
        };
        let mut snap = snapshot();
        snap.total_rows = 100;
        snap.window_extra_rows = 8;
        snap.command_blocks = std::sync::Arc::from(vec![block]);
        let mut vs = ViewState::new();
        vs.folded_blocks.insert(CommandBlockId(1));
        (with_rows(snap, rows), vs)
    }

    /// Rows for [`folded_snapshot`]: the rows read under a screen row taken
    /// as a snapshot row are decoys with different words and extents.
    fn folded_rows() -> Vec<Cells> {
        let mut rows = vec![Cells::new(); 32];
        rows[14] = ascii("aa bb cc dd ee ff");
        rows[15] = ascii("aa bb cc dd ee ff gg");
        rows[16] = ascii("aa bb cc dd ee ff");
        rows[22] = ascii("hello world");
        rows[23] = ascii("one two three");
        rows[24] = ascii("foo barbaz");
        rows
    }

    #[test]
    fn a_triple_click_below_a_fold_selects_the_row_under_the_pointer() {
        let (snap, mut vs) = folded_snapshot(&folded_rows());

        // Screen row 15 is buffer row 91 and snapshot row 23.
        let sent = triple_click(&snap, &mut vs, cell_centre(2, 15));

        assert_eq!(vs.selection.anchor, Some(logical(0, 91)));
        assert_eq!(vs.selection.end, Some(logical(12, 91)), "`one two three`");
        assert_eq!(extractions(&sent), 1, "{sent:?}");
    }

    #[test]
    fn a_double_click_drag_below_a_fold_snaps_to_the_word_under_the_pointer() {
        let (snap, mut vs) = folded_snapshot(&folded_rows());

        // Double-click `hello` on screen row 14 (buffer row 90, snapshot row
        // 22), then drag onto screen row 16 (buffer row 92, snapshot row 24)
        // at column 8: `barbaz` ends at column 9. Read as a snapshot row,
        // screen row 16 has a space at column 8.
        let _ = drive_on(&snap, &mut vs, click(cell_centre(2, 14)));
        pin_previous_click_to_now(&mut vs);
        let drop_at = cell_centre(8, 16);
        let sent = drive_on(
            &snap,
            &mut vs,
            vec![
                button(true, cell_centre(2, 14)),
                Event::PointerMoved(drop_at),
                button(false, drop_at),
            ],
        );

        assert_eq!(vs.selection.anchor, Some(logical(0, 90)));
        assert_eq!(vs.selection.end, Some(logical(9, 92)));
        assert_eq!(extractions(&sent), 1, "{sent:?}");
    }

    #[test]
    fn a_double_click_selects_the_word_and_the_release_keeps_it() {
        let snap = with_row_at(snapshot(), 4, ascii("hello world"));
        let at = cell_centre(1, 4);
        let mut vs = ViewState::new();
        let _ = drive_on(&snap, &mut vs, click(at));
        pin_previous_click_to_now(&mut vs);
        let sent = drive_on(&snap, &mut vs, click(at));

        // The release does not collapse the word to the raw column.
        assert_eq!(vs.selection.anchor, Some(logical(0, 4)));
        assert_eq!(vs.selection.end, Some(logical(4, 4)), "`hello`");
        assert!(!vs.selection.is_selecting);
        assert_eq!(extractions(&sent), 1, "{sent:?}");
    }

    #[test]
    fn a_double_click_drag_upward_keeps_the_anchor_word() {
        let rows = [
            vec![Cells::new(); 4],
            vec![ascii("foo bar"), ascii("baz qux")],
        ]
        .concat();
        let snap = with_rows(snapshot(), &rows);
        let mut vs = ViewState::new();

        // Double-click `qux` (row 5), drag up into `foo` (row 4).
        let _ = drive_on(&snap, &mut vs, click(cell_centre(5, 5)));
        pin_previous_click_to_now(&mut vs);
        let up = cell_centre(1, 4);
        let _ = drive_on(
            &snap,
            &mut vs,
            vec![
                button(true, cell_centre(5, 5)),
                Event::PointerMoved(up),
                button(false, up),
            ],
        );

        // From the start of `foo` to the end of `qux`: the whole anchor word.
        assert_eq!(
            vs.selection.normalised(),
            Some((logical(0, 4), logical(6, 5)))
        );
        assert!(!vs.selection.is_selecting);
    }

    #[test]
    fn a_triple_click_drag_upward_keeps_the_anchor_line() {
        let rows = [vec![Cells::new(); 4], vec![ascii("hello"), ascii("world")]].concat();
        let snap = with_rows(snapshot(), &rows);
        let mut vs = ViewState::new();

        // Triple-click row 5, drag up onto row 4.
        double_click(&snap, &mut vs, cell_centre(2, 5));
        pin_previous_click_to_now(&mut vs);
        let up = cell_centre(3, 4);
        let _ = drive_on(
            &snap,
            &mut vs,
            vec![
                button(true, cell_centre(2, 5)),
                Event::PointerMoved(up),
                button(false, up),
            ],
        );

        // From the start of row 4 to the end of row 5: the whole anchor line.
        assert_eq!(
            vs.selection.normalised(),
            Some((logical(0, 4), logical(4, 5)))
        );
        assert!(!vs.selection.is_selecting);
    }

    /// Frame events that move the pointer to `to`.
    fn moved(to: egui::Pos2) -> Vec<Event> {
        vec![Event::PointerMoved(to)]
    }

    /// One drag move: the pointer's destination, the selection's expected
    /// `(col, row)` start and end after it, and a label for failures.
    type DragStep<'a> = (egui::Pos2, (usize, u64), (usize, u64), &'a str);

    /// Drive a multi-click drag over `snap`: the second click of a sequence at
    /// `at` (after one click, pinned), then each move in turn, asserting the
    /// whole normalised selection after each, then the release at the last
    /// move. Returns what the release sent.
    fn drag_through(
        snap: &TerminalSnapshot,
        vs: &mut ViewState,
        at: egui::Pos2,
        steps: &[DragStep],
    ) -> Vec<InputEvent> {
        for (n, (to, from_cell, to_cell, what)) in steps.iter().enumerate() {
            let events = if n == 0 {
                vec![button(true, at), Event::PointerMoved(*to)]
            } else {
                moved(*to)
            };
            let _ = drive_on(snap, vs, events);
            assert_eq!(
                vs.selection.normalised(),
                Some((
                    logical(from_cell.0, from_cell.1),
                    logical(to_cell.0, to_cell.1)
                )),
                "{what}"
            );
            assert!(vs.selection.is_selecting, "{what}: still dragging");
        }
        let last = steps.last().map_or(at, |step| step.0);
        drive_on(snap, vs, vec![button(false, last)])
    }

    #[test]
    fn a_word_drag_that_reverses_keeps_the_whole_anchor_word() {
        let rows = [
            vec![Cells::new(); 4],
            vec![
                ascii("aa bb cc"),
                ascii("dd ee ff"),
                ascii("gg hh ii"),
                ascii("jj kk ll"),
            ],
        ]
        .concat();
        let snap = with_rows(snapshot(), &rows);
        let mut vs = ViewState::new();
        // Double-click `ee` (row 5, columns 3 and 4).
        let _ = drive_on(&snap, &mut vs, click(cell_centre(4, 5)));
        pin_previous_click_to_now(&mut vs);

        let sent = drag_through(
            &snap,
            &mut vs,
            cell_centre(4, 5),
            &[
                (cell_centre(3, 6), (3, 5), (4, 6), "down onto `hh`"),
                (
                    cell_centre(3, 4),
                    (3, 4),
                    (4, 5),
                    "up past the word onto `bb`",
                ),
                (cell_centre(6, 7), (3, 5), (7, 7), "down onto `ll`"),
                (cell_centre(3, 5), (3, 5), (4, 5), "back inside the word"),
            ],
        );

        assert!(!vs.selection.is_selecting);
        assert_eq!(extractions(&sent), 1, "{sent:?}");
    }

    #[test]
    fn a_line_drag_that_reverses_keeps_the_whole_anchor_line() {
        let rows = [
            vec![Cells::new(); 4],
            vec![
                ascii("above"),
                ascii("mid row"),
                ascii("below row!"),
                ascii("x"),
            ],
        ]
        .concat();
        let snap = with_rows(snapshot(), &rows);
        let mut vs = ViewState::new();
        // Triple-click `mid row` (row 5), then drag.
        double_click(&snap, &mut vs, cell_centre(2, 5));
        pin_previous_click_to_now(&mut vs);

        let sent = drag_through(
            &snap,
            &mut vs,
            cell_centre(2, 5),
            &[
                (cell_centre(1, 6), (0, 5), (9, 6), "down onto `below row!`"),
                (
                    cell_centre(1, 4),
                    (0, 4),
                    (6, 5),
                    "up past the line onto `above`",
                ),
                (cell_centre(0, 7), (0, 5), (0, 7), "down onto `x`"),
                (cell_centre(5, 5), (0, 5), (6, 5), "back inside the line"),
            ],
        );

        assert!(!vs.selection.is_selecting);
        assert_eq!(extractions(&sent), 1, "{sent:?}");
    }

    #[test]
    fn a_wide_word_drag_that_reverses_keeps_the_whole_anchor_word() {
        // Each CJK character spans two columns: `中文` is columns 0 to 3.
        let cjk = |text: &str, tail: &str| {
            let mut row = spanning(text, 2);
            row.extend(ascii(tail));
            row
        };
        let rows = [
            vec![Cells::new(); 4],
            vec![cjk("字字", " q"), cjk("中文", " ab"), ascii("xx yy")],
        ]
        .concat();
        let snap = with_rows(snapshot(), &rows);
        let mut vs = ViewState::new();
        // Double-click `文` (row 5, columns 2 and 3): the word is columns 0 to 3.
        let _ = drive_on(&snap, &mut vs, click(cell_centre(3, 5)));
        pin_previous_click_to_now(&mut vs);

        let sent = drag_through(
            &snap,
            &mut vs,
            cell_centre(3, 5),
            &[
                (cell_centre(3, 6), (0, 5), (4, 6), "down onto `yy`"),
                (
                    cell_centre(1, 4),
                    (0, 4),
                    (3, 5),
                    "up onto `字字`, to the span's far edge",
                ),
                (cell_centre(2, 5), (0, 5), (3, 5), "back inside the word"),
            ],
        );

        assert_eq!(extractions(&sent), 1, "{sent:?}");
    }

    #[test]
    fn a_quick_click_at_the_start_of_a_finished_drag_only_dismisses_it() {
        let snap = with_row_at(snapshot(), 4, ascii("hello world"));
        let at = cell_centre(2, 4);
        let mut vs = ViewState::new();
        let far = cell_centre(9, 8);
        let _ = drive_on(
            &snap,
            &mut vs,
            vec![
                button(true, at),
                Event::PointerMoved(far),
                button(false, far),
            ],
        );
        assert!(
            vs.selection.has_selection(),
            "fixture: the dragged selection"
        );

        // A drag is not a click, so the press that began it does not make this
        // one a double click, however recent it is.
        pin_previous_click_to_now(&mut vs);
        let sent = drive_on(&snap, &mut vs, vec![button(true, at)]);

        assert_eq!(vs.selection.anchor, None, "dismissed, not a word");
        assert_eq!(extractions(&sent), 0, "{sent:?}");
    }

    /// An Alt-held press on `(2, 4)` that wobbles one cell and releases: a
    /// two-cell block selection, still within the double-click radius, so the
    /// click sequence stays alive.
    fn alt_wobble_block_selection(snap: &TerminalSnapshot) -> ViewState {
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        let pointer = |pressed: bool, pos: egui::Pos2| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: alt,
        };
        let (at, wobble) = (cell_centre(2, 4), cell_centre(3, 4));
        let mut vs = ViewState::new();
        let _ = drive_with(
            snap,
            &mut vs,
            alt,
            vec![
                pointer(true, at),
                Event::PointerMoved(wobble),
                pointer(false, wobble),
            ],
        );
        assert_eq!(vs.selection.shape, SelectionShape::Block, "fixture");
        assert!(vs.selection.has_selection(), "fixture: two cells");
        assert_eq!(vs.click_count, 1, "fixture: the sequence is alive");
        vs
    }

    fn press_drag_release_across_rows(
        snap: &TerminalSnapshot,
        vs: &mut ViewState,
    ) -> Vec<InputEvent> {
        let at = cell_centre(2, 4);
        let down = cell_centre(9, 6);
        drive_on(
            snap,
            vs,
            vec![
                button(true, at),
                Event::PointerMoved(down),
                button(false, down),
            ],
        )
    }

    #[test]
    fn a_double_click_after_a_block_selection_selects_a_linear_word() {
        let snap = with_row_at(snapshot(), 4, ascii("hello world"));
        let mut vs = alt_wobble_block_selection(&snap);

        pin_previous_click_to_now(&mut vs);
        let _ = press_drag_release_across_rows(&snap, &mut vs);

        assert_eq!(vs.click_count, 2, "the second click");
        // `hello` through the (empty) row 6 at the pointer's column.
        assert_eq!(
            vs.selection.normalised(),
            Some((logical(0, 4), logical(9, 6)))
        );
        assert_eq!(vs.selection.shape, SelectionShape::Linear);
    }

    #[test]
    fn a_triple_click_after_a_block_selection_selects_a_linear_line() {
        let snap = with_row_at(snapshot(), 4, ascii("hello world"));
        let mut vs = alt_wobble_block_selection(&snap);

        pin_previous_click_to_now(&mut vs);
        let _ = drive_on(&snap, &mut vs, click(cell_centre(2, 4)));
        pin_previous_click_to_now(&mut vs);
        let _ = press_drag_release_across_rows(&snap, &mut vs);

        assert_eq!(vs.click_count, 3, "the third click");
        // Row 4 through the (empty) row 6.
        assert_eq!(
            vs.selection.normalised(),
            Some((logical(0, 4), logical(0, 6)))
        );
        assert_eq!(vs.selection.shape, SelectionShape::Linear);
    }

    #[test]
    fn a_wobble_within_a_cell_of_the_first_click_keeps_the_double_click() {
        let snap = with_row_at(snapshot(), 4, ascii("hello world"));
        let at = cell_centre(2, 4);
        let wobble = cell_centre(3, 4);
        let mut vs = ViewState::new();
        let _ = drive_on(
            &snap,
            &mut vs,
            vec![
                button(true, at),
                Event::PointerMoved(wobble),
                button(false, wobble),
            ],
        );
        pin_previous_click_to_now(&mut vs);
        let _ = drive_on(&snap, &mut vs, click(at));

        assert_eq!(vs.selection.anchor, Some(logical(0, 4)), "the word");
        assert_eq!(vs.selection.end, Some(logical(4, 4)));
    }

    /// `snap` with `row_joins` set from `joins` (one per window row).
    fn with_joins(
        mut snap: TerminalSnapshot,
        joins: &[freminal_terminal_emulator::RowJoin],
    ) -> TerminalSnapshot {
        snap.row_joins = std::sync::Arc::from(joins);
        snap
    }

    #[test]
    fn a_triple_click_on_a_wrapped_row_selects_the_whole_logical_line() {
        use freminal_terminal_emulator::RowJoin::{
            ContinueLogicalLine as Cont, NewLogicalLine as New,
        };

        // A word that fills row 4 and runs on into row 5 is one logical line:
        // the snapshot says row 5 continues row 4.
        let mut continuation = ascii("aaaa");
        continuation.extend(ascii(" tail"));
        let rows = [
            vec![Cells::new(); 4],
            vec![ascii(&"a".repeat(80)), continuation],
        ]
        .concat();
        let mut joins = vec![New; 24];
        joins[5] = Cont;
        let snap = with_joins(with_rows(snapshot(), &rows), &joins);

        // Row 4 spans all 80 columns; row 5 ends at its ninth column. A click
        // on either row selects from column 0 of row 4 to the end of row 5.
        for screen_row in [4_u16, 5] {
            let mut vs = ViewState::new();
            let _ = triple_click(&snap, &mut vs, cell_centre(2, screen_row));
            assert_eq!(vs.selection.anchor, Some(logical(0, 4)), "row {screen_row}");
            assert_eq!(vs.selection.end, Some(logical(8, 5)), "row {screen_row}");
        }
    }

    #[test]
    fn a_fourth_rapid_click_cycles_to_a_single_click_that_dismisses_the_line() {
        let snap = with_row_at(snapshot(), 4, ascii("hello world"));
        let at = cell_centre(2, 4);
        let mut vs = ViewState::new();
        let _ = triple_click(&snap, &mut vs, at);
        assert!(vs.selection.has_selection(), "fixture: the line");

        pin_previous_click_to_now(&mut vs);
        let sent = drive_on(&snap, &mut vs, click(at));

        assert_eq!(vs.selection.anchor, None, "the line is dismissed");
        assert!(!vs.selection.has_selection());
        assert_eq!(extractions(&sent), 0, "{sent:?}");
        assert_eq!(vs.click_count, 0, "a dismissal does not seed a sequence");
        assert_eq!(vs.last_click_time, None);
        assert_eq!(vs.last_click_pos, None);
    }

    #[test]
    fn the_click_after_a_dismissal_starts_a_fresh_single_click() {
        let snap = with_row_at(snapshot(), 4, ascii("hello world"));
        let at = cell_centre(2, 4);
        let mut vs = ViewState::new();
        let _ = triple_click(&snap, &mut vs, at);
        pin_previous_click_to_now(&mut vs);
        let _ = drive_on(&snap, &mut vs, click(at));
        assert_eq!(
            vs.last_click_time, None,
            "fixture: the dismissal cleared it"
        );

        // No refresh here: the dismissal left no previous click, so this
        // press cannot continue a sequence whatever the clock does.
        let _ = drive_on(&snap, &mut vs, vec![button(true, at)]);

        assert_eq!(vs.click_count, 1, "not a double click");
        assert_eq!(vs.selection.anchor, Some(logical(2, 4)));
        assert_eq!(vs.selection.end, Some(logical(2, 4)), "a point, not a word");
    }

    #[test]
    fn a_click_after_the_timeout_on_a_selection_only_dismisses_it() {
        let snap = with_row_at(snapshot(), 4, ascii("hello world"));
        let at = cell_centre(2, 4);
        let mut vs = ViewState::new();
        double_click(&snap, &mut vs, at);
        assert!(vs.selection.has_selection(), "fixture: the word");

        vs.last_click_time =
            frame_now().checked_sub(DOUBLE_CLICK_TIMEOUT + Duration::from_millis(50));
        assert!(vs.last_click_time.is_some(), "fixture: an expired click");
        let sent = drive_on(&snap, &mut vs, click(at));

        assert_eq!(vs.selection.anchor, None, "the word is dismissed");
        assert_eq!(extractions(&sent), 0, "{sent:?}");
        assert_eq!(vs.click_count, 0);
        assert_eq!(vs.last_click_time, None);

        // The dismissing press did not seed a sequence, so the next press is
        // a single click, not the second click of a double.
        let _ = drive_on(&snap, &mut vs, vec![button(true, at)]);
        assert_eq!(vs.click_count, 1);
        assert_eq!(vs.selection.end, Some(logical(2, 4)), "a point, not a word");
    }

    // ── Against a real emulator ──────────────────────────────────────────
    //
    // Wraps, scrollback and the answer to a request for the rest of a line all
    // come from a headless emulator, and the request travels the same way it
    // does in the window: the handler sends it, the "PTY thread" answers it,
    // and the next snapshot carries the answer.

    use freminal_terminal_emulator::{
        interface::TerminalEmulator,
        io::{PtyWrite, SelectionUnitKind, UnitRequestId},
    };

    /// `Z`, a 25-character line that wraps over three 10-column rows, then
    /// `Why`. Rows: `Z`, `abcdefghij`, `klmnopqrst`, `uvwxy`, `Why`.
    const WRAPPED: &str = "Z\r\nabcdefghijklmnopqrstuvwxy\r\nWhy";

    /// The wrapped line's text, with no newline inside it.
    const WRAPPED_LINE: &str = "abcdefghijklmnopqrstuvwxy";

    /// A pane backed by a real headless emulator.
    struct LivePane {
        emu: TerminalEmulator,
        view: ViewState,
        /// The channel the reflow acknowledgements travel on.
        tx: Sender<InputEvent>,
        rx: crossbeam_channel::Receiver<InputEvent>,
        _pty_rx: crossbeam_channel::Receiver<PtyWrite>,
    }

    impl LivePane {
        /// A `cols` x `rows` pane that has been fed `text`.
        fn new(cols: usize, rows: usize, text: &str) -> Self {
            Self::with_scrollback(cols, rows, None, text)
        }

        fn with_scrollback(cols: usize, rows: usize, limit: Option<usize>, text: &str) -> Self {
            let (mut emu, pty_rx) = TerminalEmulator::new_headless(limit);
            let _ = emu.set_win_size(cols, rows, 8, 16);
            emu.handle_incoming_data(text.as_bytes());
            let (tx, rx) = crossbeam_channel::unbounded();
            Self {
                emu,
                view: ViewState::new(),
                tx,
                rx,
                _pty_rx: pty_rx,
            }
        }

        /// One frame of the window: snapshot the emulator, bring the pane's
        /// anchors up to its reflows, run `events` through the input handler.
        /// Returns the snapshot and what the handler sent to the PTY thread.
        fn frame(&mut self, events: Vec<Event>) -> (TerminalSnapshot, Vec<InputEvent>) {
            let snap = self.emu.build_snapshot();
            crate::gui::panes::reflow_anchors::follow_reflow(&mut self.view, &snap, &self.tx);
            for acknowledged in self.rx.try_iter() {
                if let InputEvent::ReflowApplied(generation) = acknowledged {
                    self.emu.acknowledge_reflow(generation);
                }
            }
            let sent = drive_on(&snap, &mut self.view, events);
            (snap, sent)
        }

        /// A press and release at `(col, row)`, continuing the click sequence.
        fn click(&mut self, col: u16, row: u16) -> (TerminalSnapshot, Vec<InputEvent>) {
            let frame = self.frame(click(cell_centre(col, row)));
            pin_previous_click_to_now(&mut self.view);
            frame
        }

        /// Three quick clicks at `(col, row)`; what the third sent.
        fn triple_click(&mut self, col: u16, row: u16) -> Vec<InputEvent> {
            let _ = self.click(col, row);
            let _ = self.click(col, row);
            self.click(col, row).1
        }

        /// Two quick clicks at `(col, row)`; what the second sent.
        fn double_click(&mut self, col: u16, row: u16) -> Vec<InputEvent> {
            let _ = self.click(col, row);
            self.click(col, row).1
        }

        /// A click, then a second press at `(col, row)` dragged to
        /// `(to_col, to_row)` and released there.
        fn double_drag(
            &mut self,
            (col, row): (u16, u16),
            (to_col, to_row): (u16, u16),
        ) -> Vec<InputEvent> {
            let _ = self.click(col, row);
            let to = cell_centre(to_col, to_row);
            let sent = self
                .frame(vec![
                    button(true, cell_centre(col, row)),
                    Event::PointerMoved(to),
                    button(false, to),
                ])
                .1;
            pin_previous_click_to_now(&mut self.view);
            sent
        }

        /// Two clicks, then a third that is dragged to `(to_col, to_row)` and
        /// released there.
        fn triple_drag(
            &mut self,
            (col, row): (u16, u16),
            (to_col, to_row): (u16, u16),
        ) -> Vec<InputEvent> {
            let _ = self.click(col, row);
            let _ = self.click(col, row);
            let to = cell_centre(to_col, to_row);
            let sent = self
                .frame(vec![
                    button(true, cell_centre(col, row)),
                    Event::PointerMoved(to),
                    button(false, to),
                ])
                .1;
            pin_previous_click_to_now(&mut self.view);
            sent
        }

        /// Answer every unit request in `sent` as the PTY thread does.
        fn serve(&mut self, sent: &[InputEvent]) {
            for event in sent {
                if let InputEvent::ResolveSelectionUnit {
                    request,
                    slot,
                    kind,
                    row,
                    col,
                    reflow,
                } = event
                {
                    self.emu
                        .resolve_selection_unit(*request, *slot, *kind, *row, *col, *reflow);
                }
            }
        }

        /// Serve `sent`, then run a frame with no events, so the pane sees the
        /// answer. Returns what that frame sent.
        fn answered(&mut self, sent: &[InputEvent]) -> Vec<InputEvent> {
            self.serve(sent);
            self.frame(Vec::new()).1
        }

        /// The text the selection covers, as a copy would carry it.
        fn selected_text(&self) -> String {
            self.view
                .selection
                .normalised()
                .map_or_else(String::new, |(start, end)| {
                    self.emu.extract_selection_text(
                        start.row,
                        start.col,
                        end.row,
                        end.col,
                        SelectionShape::Linear,
                    )
                })
        }
    }

    fn requests(sent: &[InputEvent]) -> Vec<&InputEvent> {
        sent.iter()
            .filter(|e| matches!(e, InputEvent::ResolveSelectionUnit { .. }))
            .collect()
    }

    /// The row number of buffer row `index` of `pane`'s current snapshot.
    fn row_at(pane: &mut LivePane, index: usize) -> RowNumber {
        pane.emu.build_snapshot().row_number_at(index)
    }

    #[test]
    fn every_row_of_a_three_row_wrapped_line_selects_the_whole_line() {
        for click_row in [1_u16, 2, 3] {
            let mut pane = LivePane::new(10, 5, WRAPPED);
            let sent = pane.triple_click(3, click_row);

            let (first, last) = (row_at(&mut pane, 1), row_at(&mut pane, 3));
            assert_eq!(
                pane.view.selection.normalised(),
                Some((
                    crate::gui::view_state::LogicalCell { col: 0, row: first },
                    crate::gui::view_state::LogicalCell { col: 4, row: last },
                )),
                "clicked row {click_row}"
            );
            assert_eq!(pane.selected_text(), WRAPPED_LINE, "no newline inside");
            assert!(requests(&sent).is_empty(), "the line is inside the window");
            assert_eq!(extractions(&sent), 1, "the release offers it once");
        }
    }

    #[test]
    fn a_hard_break_ends_the_logical_line() {
        let mut pane = LivePane::new(10, 5, "Zed\r\nabcdefghijklmnopqrstuvwxy\r\nWhy");
        // The row of `Zed` and the row of `Why` select just themselves.
        let _ = pane.triple_click(1, 0);
        assert_eq!(pane.selected_text(), "Zed");

        let mut pane = LivePane::new(10, 5, "Zed\r\nabcdefghijklmnopqrstuvwxy\r\nWhy");
        let _ = pane.triple_click(1, 4);
        assert_eq!(pane.selected_text(), "Why");
    }

    #[test]
    fn a_line_starting_in_scrollback_widens_when_the_answer_arrives() {
        // The window is `klmnopqrst`, `uvwxy`, `Why`: the line's first row is
        // in scrollback above it.
        let mut pane = LivePane::new(10, 3, WRAPPED);
        let sent = pane.triple_click(3, 0);

        let asked = requests(&sent);
        assert_eq!(asked.len(), 1, "{sent:?}");
        let InputEvent::ResolveSelectionUnit { kind, row, col, .. } = asked[0] else {
            panic!("a unit request");
        };
        let snap = pane.emu.build_snapshot();
        assert_eq!(
            (*kind, *row, *col),
            (SelectionUnitKind::Line, snap.row_number_at(2), 3),
            "the request names the clicked cell"
        );
        // Until the answer arrives the part inside the window is selected.
        assert_eq!(pane.selected_text(), "klmnopqrstuvwxy");

        let after = pane.answered(&sent);
        assert_eq!(pane.selected_text(), WRAPPED_LINE);
        assert_eq!(
            pane.view
                .selection
                .unit
                .map(|unit| (unit.start.row, unit.start.col)),
            Some((row_at(&mut pane, 1), 0)),
            "the unit is the whole line"
        );
        assert_eq!(pane.view.selection.pending_unit, None);
        // The selection settled before the answer, so it was offered to
        // PRIMARY again, now covering the whole line.
        let reoffered: Vec<_> = after
            .iter()
            .filter_map(|e| match e {
                InputEvent::ExtractSelection {
                    start_row,
                    start_col,
                    ..
                } => Some((*start_row, *start_col)),
                _ => None,
            })
            .collect();
        assert_eq!(reoffered, vec![(row_at(&mut pane, 1), 0)], "{after:?}");
    }

    #[test]
    fn a_line_continuing_below_a_scrolled_back_viewport_widens_when_the_answer_arrives() {
        let mut pane = LivePane::new(10, 3, WRAPPED);
        // Scrolled back by two the window is `Z`, `abcdefghij`, `klmnopqrst`.
        pane.emu.set_requested_scroll_offset(2);
        let sent = pane.triple_click(3, 1);

        assert_eq!(requests(&sent).len(), 1, "{sent:?}");
        assert_eq!(pane.selected_text(), "abcdefghijklmnopqrst");
        let _ = pane.answered(&sent);
        assert_eq!(pane.selected_text(), WRAPPED_LINE);
    }

    #[test]
    fn a_line_whose_rows_the_extra_window_rows_hold_is_found_without_a_request() {
        // Two extra rows above the window (the rows a folded block's
        // placeholder frees) bring the line's first row into the snapshot.
        let mut pane = LivePane::new(10, 3, WRAPPED);
        pane.emu.set_requested_scroll_window(0, 2);
        let sent = pane.triple_click(3, 0);

        assert!(requests(&sent).is_empty(), "{sent:?}");
        assert_eq!(pane.selected_text(), WRAPPED_LINE);
    }

    #[test]
    fn written_trailing_blanks_are_not_selected_and_indentation_is_kept() {
        let mut pane = LivePane::new(20, 4, "   indented   \r\nnext");
        let _ = pane.triple_click(5, 0);

        let first = row_at(&mut pane, 0);
        assert_eq!(
            pane.view.selection.normalised(),
            Some((
                crate::gui::view_state::LogicalCell { col: 0, row: first },
                crate::gui::view_state::LogicalCell {
                    col: 10,
                    row: first
                },
            ))
        );
        assert_eq!(pane.selected_text(), "   indented");
    }

    #[test]
    fn a_blank_tail_of_a_wrapped_line_ends_the_selection_at_the_last_text() {
        // 10 characters of text, then 10 spaces that wrap onto a second row.
        let mut pane = LivePane::new(10, 4, "abcdefghij          \r\nnext");
        let _ = pane.triple_click(2, 1);

        let first = row_at(&mut pane, 0);
        assert_eq!(
            pane.view.selection.normalised(),
            Some((
                crate::gui::view_state::LogicalCell { col: 0, row: first },
                crate::gui::view_state::LogicalCell { col: 9, row: first },
            ))
        );
        assert_eq!(pane.selected_text(), "abcdefghij");
    }

    #[test]
    fn a_line_with_no_text_collapses_on_release_like_an_empty_row() {
        let mut pane = LivePane::new(10, 4, "x\r\n          \r\ny");
        let sent = pane.triple_click(2, 1);

        assert!(!pane.view.selection.has_selection());
        assert_eq!(extractions(&sent), 0, "{sent:?}");
    }

    #[test]
    fn a_trailing_wide_glyph_is_selected_through_its_right_half() {
        let mut pane = LivePane::new(10, 4, "x中中  \r\nnext");
        let _ = pane.triple_click(0, 0);

        let first = row_at(&mut pane, 0);
        assert_eq!(
            pane.view.selection.end,
            Some(crate::gui::view_state::LogicalCell { col: 4, row: first })
        );
        assert_eq!(pane.selected_text(), "x中中");
    }

    #[test]
    fn dragging_a_wrapped_line_keeps_it_whole_and_snaps_to_the_far_lines() {
        // Rows: `aaaaaaaaaa`, `bbbbb` | `cccccccccc`, `dddddddddd`, `eeeee` |
        // `ffffffffff`, `gg`.
        let text = "aaaaaaaaaabbbbb\r\nccccccccccddddddddddeeeee\r\nffffffffffgg";
        let whole = "ccccccccccddddddddddeeeee";

        // Up into the first line: both of its rows, the unit's end stays.
        let mut pane = LivePane::new(10, 7, text);
        let _ = pane.triple_drag((3, 3), (2, 1));
        assert_eq!(
            pane.selected_text(),
            "aaaaaaaaaabbbbb\nccccccccccddddddddddeeeee"
        );

        // Down into the last line: both of its rows, the unit's start stays.
        let mut pane = LivePane::new(10, 7, text);
        let _ = pane.triple_drag((3, 3), (0, 5));
        assert_eq!(pane.selected_text(), format!("{whole}\nffffffffffgg"));

        // Dragged back over the clicked line, the whole line is selected again.
        let mut pane = LivePane::new(10, 7, text);
        let _ = pane.triple_drag((3, 3), (1, 2));
        assert_eq!(pane.selected_text(), whole);
    }

    #[test]
    fn a_drag_that_lost_its_unit_still_snaps_to_the_pointer_lines_edge() {
        let text = "aaaaaaaaaabbbbb\r\nccccccccccddddddddddeeeee\r\nffffffffffgg";
        let mut pane = LivePane::new(10, 7, text);
        // Three clicks, the third held down; then the unit is lost, as when a
        // reflow drops its cells, and the pointer moves down.
        let _ = pane.click(3, 3);
        let _ = pane.click(3, 3);
        let _ = pane.frame(vec![button(true, cell_centre(3, 3))]);
        pane.view.selection.unit = None;
        let _ = pane.frame(vec![
            Event::PointerMoved(cell_centre(0, 5)),
            button(false, cell_centre(0, 5)),
        ]);

        // The anchor is where the line was selected from; the end is the last
        // text of the line the pointer is on.
        assert_eq!(
            pane.selected_text(),
            "ccccccccccddddddddddeeeee\nffffffffffgg"
        );
    }

    #[test]
    fn a_drag_over_a_line_reaching_past_the_window_widens_the_moving_edge() {
        // The window is `klmnopqrst`, `uvwxy`, `Why`; the line above `Why`
        // starts in scrollback.
        let mut pane = LivePane::new(10, 3, WRAPPED);
        let sent = pane.triple_drag((1, 2), (3, 0));

        assert_eq!(requests(&sent).len(), 1, "{sent:?}");
        assert_eq!(pane.selected_text(), "klmnopqrstuvwxy\nWhy");
        let _ = pane.answered(&sent);
        assert_eq!(pane.selected_text(), format!("{WRAPPED_LINE}\nWhy"));
    }

    #[test]
    fn a_drag_back_off_a_line_reaching_past_the_window_forgets_its_request() {
        let mut pane = LivePane::new(10, 3, WRAPPED);
        let _ = pane.click(1, 2);
        let _ = pane.click(1, 2);
        // Over the line that starts in scrollback (a request), then back onto
        // the clicked line, where the edge needs nothing.
        let sent = pane
            .frame(vec![
                button(true, cell_centre(1, 2)),
                Event::PointerMoved(cell_centre(3, 0)),
                Event::PointerMoved(cell_centre(1, 2)),
                button(false, cell_centre(1, 2)),
            ])
            .1;
        assert_eq!(requests(&sent).len(), 1, "{sent:?}");
        assert_eq!(pane.view.selection.pending_unit, None);

        // The answer to the request for the edge the pointer left must not
        // drag the edge up to the line it is no longer over.
        let _ = pane.answered(&sent);
        assert_eq!(pane.selected_text(), "Why");
    }

    #[test]
    fn an_answer_that_arrives_mid_drag_widens_the_unit_and_keeps_the_far_edge() {
        let mut pane = LivePane::new(10, 3, WRAPPED);
        let _ = pane.click(3, 0);
        let _ = pane.click(3, 0);
        // The third click is dragged down to `Why`, and the drag has not been
        // released when the answer for the clicked line arrives.
        let sent = pane
            .frame(vec![
                button(true, cell_centre(3, 0)),
                Event::PointerMoved(cell_centre(1, 2)),
            ])
            .1;
        assert_eq!(requests(&sent).len(), 1, "{sent:?}");
        assert!(pane.view.selection.is_selecting, "setup: still dragging");
        assert_eq!(pane.selected_text(), "klmnopqrstuvwxy\nWhy");

        let after = pane.answered(&sent);
        assert_eq!(pane.selected_text(), format!("{WRAPPED_LINE}\nWhy"));
        assert!(pane.view.selection.is_selecting, "the drag goes on");
        assert_eq!(extractions(&after), 0, "nothing settled, nothing offered");

        // Dragged back over the clicked line, the whole line is selected.
        let _ = pane.frame(vec![
            Event::PointerMoved(cell_centre(2, 1)),
            button(false, cell_centre(2, 1)),
        ]);
        assert_eq!(pane.selected_text(), WRAPPED_LINE);
    }

    /// Two 25-character lines, each wrapped over three 10-column rows. Scrolled
    /// back by two, a three-row window shows the end of the first line (rows
    /// `klmnopqrst`, `uvwxy`) and the start of the second (`ABCDEFGHIJ`): the
    /// first line starts above the window and the second continues below it.
    const TWO_LINES: &str = "abcdefghijklmnopqrstuvwxy\r\nABCDEFGHIJKLMNOPQRSTUVWXY";
    const SECOND_LINE: &str = "ABCDEFGHIJKLMNOPQRSTUVWXY";

    fn two_lines_pane() -> LivePane {
        let mut pane = LivePane::new(10, 3, TWO_LINES);
        pane.emu.set_requested_scroll_offset(2);
        pane
    }

    /// The press of a triple click on the first line, dragged to the second and
    /// released, with the first two clicks already made. Returns the unit
    /// requests that went out, the clicked line's first.
    fn drag_between_two_lines(pane: &mut LivePane) -> Vec<InputEvent> {
        let _ = pane.click(3, 0);
        let _ = pane.click(3, 0);
        let sent = pane
            .frame(vec![
                button(true, cell_centre(3, 0)),
                Event::PointerMoved(cell_centre(3, 2)),
                button(false, cell_centre(3, 2)),
            ])
            .1;
        requests(&sent).into_iter().cloned().collect()
    }

    #[test]
    fn a_drag_before_the_clicked_lines_answer_keeps_both_requests_in_either_order() {
        for order in [[0_usize, 1], [1, 0]] {
            let mut pane = two_lines_pane();
            let asked = drag_between_two_lines(&mut pane);
            assert_eq!(asked.len(), 2, "the clicked line and the edge: {asked:?}");
            assert!(pane.view.selection.pending_unit.is_some());
            assert!(pane.view.selection.edge_widening.is_some());

            for index in order {
                pane.serve(&asked[index..=index]);
                let _ = pane.frame(Vec::new());
            }

            assert_eq!(
                pane.selected_text(),
                format!("{FIRST_LINE}\n{SECOND_LINE}"),
                "answered in order {order:?}"
            );
            assert_eq!(pane.view.selection.pending_unit, None);
        }
    }

    const FIRST_LINE: &str = "abcdefghijklmnopqrstuvwxy";

    #[test]
    fn both_answers_in_one_snapshot_select_the_clicked_line_and_the_dragged_to_line() {
        let mut pane = two_lines_pane();
        let asked = drag_between_two_lines(&mut pane);
        assert_eq!(asked.len(), 2, "{asked:?}");

        // Both requests are served before the pane sees another snapshot.
        pane.serve(&asked);
        let _ = pane.frame(Vec::new());

        assert_eq!(pane.selected_text(), format!("{FIRST_LINE}\n{SECOND_LINE}"));
        assert_eq!(pane.view.selection.pending_unit, None);
    }

    #[test]
    fn pointer_moves_within_one_row_send_one_edge_request() {
        let mut pane = two_lines_pane();
        let _ = pane.click(3, 0);
        let _ = pane.click(3, 0);
        let sent = pane
            .frame(vec![
                button(true, cell_centre(3, 0)),
                Event::PointerMoved(cell_centre(3, 2)),
                Event::PointerMoved(cell_centre(4, 2)),
                Event::PointerMoved(cell_centre(5, 2)),
                Event::PointerMoved(cell_centre(6, 2)),
            ])
            .1;

        // One for the clicked line, one for the edge, however far it moved.
        assert_eq!(requests(&sent).len(), 2, "{sent:?}");
    }

    #[test]
    fn a_move_within_the_row_after_the_answer_keeps_the_widened_edge() {
        let mut pane = two_lines_pane();
        let _ = pane.click(3, 0);
        let _ = pane.click(3, 0);
        let sent = pane
            .frame(vec![
                button(true, cell_centre(3, 0)),
                Event::PointerMoved(cell_centre(3, 2)),
            ])
            .1;
        // The emulator keeps only the newest answer, so each is delivered in
        // a snapshot of its own.
        for request in requests(&sent) {
            let _ = pane.answered(std::slice::from_ref(request));
        }
        assert_eq!(pane.selected_text(), format!("{FIRST_LINE}\n{SECOND_LINE}"));

        let after = pane.frame(vec![Event::PointerMoved(cell_centre(5, 2))]).1;
        assert!(requests(&after).is_empty(), "nothing new to ask: {after:?}");
        assert_eq!(
            pane.selected_text(),
            format!("{FIRST_LINE}\n{SECOND_LINE}"),
            "the edge does not snap back to the window"
        );
    }

    #[test]
    fn a_move_to_another_row_asks_again() {
        let mut pane = two_lines_pane();
        let _ = pane.click(3, 0);
        let _ = pane.click(3, 0);
        let _ = pane.frame(vec![
            button(true, cell_centre(3, 0)),
            Event::PointerMoved(cell_centre(3, 2)),
        ]);
        // Back inside the clicked line forgets the edge; out again asks anew.
        let _ = pane.frame(vec![Event::PointerMoved(cell_centre(3, 1))]);
        assert_eq!(pane.view.selection.edge_widening, None);
        let sent = pane.frame(vec![Event::PointerMoved(cell_centre(3, 2))]).1;
        assert_eq!(requests(&sent).len(), 1, "{sent:?}");
    }

    /// `abcdefghij`, 20 spaces that wrap over two more rows, then `Q`. The
    /// live three-row window shows only blank rows of the first line, which
    /// starts in scrollback.
    const BLANK_WINDOW_OVER_TEXT: &str = "abcdefghij                    \r\nQ";

    /// A line made only of spaces over three rows, then `Q`. The live window
    /// shows the line's last two rows.
    const ALL_BLANK_LINE: &str = "x\r\n                              \r\nQ";

    #[test]
    fn a_blank_window_part_of_a_line_with_text_above_is_not_collapsed_and_widens() {
        let mut pane = LivePane::new(10, 3, BLANK_WINDOW_OVER_TEXT);
        let sent = pane.triple_click(2, 0);

        assert_eq!(requests(&sent).len(), 1, "{sent:?}");
        assert!(
            pane.view.selection.anchor.is_some(),
            "the release keeps the selection while the answer is awaited"
        );
        assert!(pane.view.selection.pending_unit.is_some());

        let _ = pane.answered(&sent);
        assert_eq!(pane.selected_text(), "abcdefghij");
        assert!(pane.view.selection.has_selection());
    }

    #[test]
    fn an_all_blank_line_reaching_past_the_window_collapses_when_the_answer_arrives() {
        let mut pane = LivePane::new(10, 3, ALL_BLANK_LINE);
        let sent = pane.triple_click(2, 0);
        assert_eq!(requests(&sent).len(), 1, "setup: {sent:?}");
        assert!(pane.view.selection.pending_unit.is_some(), "setup");

        let after = pane.answered(&sent);

        assert_eq!(pane.view.selection.anchor, None, "nothing is selected");
        assert_eq!(pane.view.selection.pending_unit, None);
        assert_eq!(extractions(&after), 0, "{after:?}");
    }

    #[test]
    fn a_gone_answer_collapses_a_selection_that_was_only_waiting_for_it() {
        let mut pane = LivePane::new(10, 3, ALL_BLANK_LINE);
        let sent = pane.triple_click(2, 0);
        let InputEvent::ResolveSelectionUnit {
            request, reflow, ..
        } = requests(&sent)[0]
        else {
            panic!("a unit request");
        };
        pane.emu.resolve_selection_unit(
            *request,
            UnitRequestSlot::ClickedUnit,
            SelectionUnitKind::Line,
            RowNumber::new(1_000_000),
            0,
            *reflow,
        );
        let _ = pane.frame(Vec::new());

        assert_eq!(pane.view.selection.anchor, None);
        assert_eq!(pane.view.selection.pending_unit, None);
    }

    /// `quickbrown` split over a wrap between `quickb` and `rown`.
    const SPLIT_WORD: &str = "say quickbrown end";

    #[test]
    fn a_word_split_across_a_wrap_selects_whole_from_either_half() {
        for (col, row) in [(6_u16, 0_u16), (1, 1)] {
            let mut pane = LivePane::new(10, 5, SPLIT_WORD);
            let sent = pane.double_click(col, row);

            assert_eq!(pane.selected_text(), "quickbrown", "clicked ({col}, {row})");
            assert!(requests(&sent).is_empty(), "inside the window: {sent:?}");
            assert_eq!(extractions(&sent), 1, "the release offers it once");
            let first = row_at(&mut pane, 0);
            assert_eq!(
                pane.view.selection.unit.map(|u| (u.start.row, u.start.col)),
                Some((first, 4))
            );
        }
    }

    #[test]
    fn a_word_continuing_into_scrollback_widens_when_the_answer_arrives() {
        // The window is `rown end`, `x`, `y`: the word's first half is in the
        // row above it.
        let mut pane = LivePane::new(10, 3, "say quickbrown end\r\nx\r\ny");
        let sent = pane.double_click(1, 0);

        let asked = requests(&sent);
        assert_eq!(asked.len(), 1, "{sent:?}");
        let InputEvent::ResolveSelectionUnit { slot, kind, .. } = asked[0] else {
            panic!("a unit request");
        };
        assert_eq!(
            (*slot, *kind),
            (UnitRequestSlot::ClickedUnit, SelectionUnitKind::Word)
        );
        assert_eq!(pane.selected_text(), "rown", "until the answer arrives");

        let _ = pane.answered(&sent);
        assert_eq!(pane.selected_text(), "quickbrown");
        assert_eq!(pane.view.selection.pending_unit, None);
    }

    #[test]
    fn a_word_continuing_below_a_scrolled_back_viewport_widens_when_the_answer_arrives() {
        // Scrolled back the window is `q` and `say quickb`; the word's second
        // half is in the row below it.
        let mut pane = LivePane::new(10, 2, "q\r\nsay quickbrown end\r\nx\r\ny");
        pane.emu.set_requested_scroll_offset(3);
        let sent = pane.double_click(6, 1);

        assert_eq!(requests(&sent).len(), 1, "{sent:?}");
        assert_eq!(pane.selected_text(), "quickb");
        let _ = pane.answered(&sent);
        assert_eq!(pane.selected_text(), "quickbrown");
    }

    #[test]
    fn a_click_on_a_delimiter_selects_its_cell_and_asks_nothing() {
        // The window's top row continues the one above, and the click is on the
        // space inside it.
        let mut pane = LivePane::new(10, 3, "say quickbrown end\r\nx\r\ny");
        let sent = pane.double_click(4, 0);

        assert!(requests(&sent).is_empty(), "{sent:?}");
        assert_eq!(pane.view.selection.pending_unit, None);
    }

    #[test]
    fn a_space_at_the_wrap_stops_the_word() {
        // The space is the last cell of the first row.
        for (col, row, word) in [(6_u16, 0_u16, "hello"), (2, 1, "world")] {
            let mut pane = LivePane::new(10, 5, "say hello world");
            let sent = pane.double_click(col, row);

            assert_eq!(pane.selected_text(), word);
            assert!(requests(&sent).is_empty(), "{sent:?}");
        }
    }

    #[test]
    fn a_word_continues_over_a_wide_glyph_that_did_not_fit_as_the_buffer_does() {
        // The wide glyph needs two columns and only one is left on the first
        // row, so it wraps and leaves that column unused.
        let mut pane = LivePane::new(10, 5, "abcdefghi\u{4e2d}z end");
        let sent = pane.double_click(2, 0);
        assert!(requests(&sent).is_empty(), "{sent:?}");
        let selected = pane.selected_text();

        // The emulator's own resolution of the same cell agrees.
        let snap = pane.emu.build_snapshot();
        pane.emu.resolve_selection_unit(
            UnitRequestId::FIRST,
            UnitRequestSlot::ClickedUnit,
            SelectionUnitKind::Word,
            snap.row_number_at(0),
            2,
            snap.reflow_latest,
        );
        let answer = pane.emu.build_snapshot().resolved_units.clicked_unit;
        let Some(freminal_terminal_emulator::snapshot::UnitResolution::Resolved(extent)) =
            answer.map(|a| a.resolution)
        else {
            panic!("an answer: {answer:?}");
        };
        let by_buffer = pane.emu.extract_selection_text(
            extent.start.row,
            extent.start.col,
            extent.end.row,
            extent.end.col,
            SelectionShape::Linear,
        );
        assert_eq!(selected, by_buffer);
        assert!(selected.ends_with('z'), "the word runs on: {selected:?}");
    }

    #[test]
    fn dragging_a_split_word_keeps_it_whole_and_snaps_to_the_pointers_word() {
        // Clicked on `quickbrown`; `say` is before it and `end` after it.
        let whole = "quickbrown";

        let mut pane = LivePane::new(10, 5, SPLIT_WORD);
        let _ = pane.double_drag((6, 0), (6, 1));
        assert_eq!(pane.selected_text(), "quickbrown end", "dragged to `end`");

        let mut pane = LivePane::new(10, 5, SPLIT_WORD);
        let _ = pane.double_drag((1, 1), (1, 0));
        assert_eq!(pane.selected_text(), "say quickbrown", "dragged to `say`");

        // Dragged back over the clicked word, in either half, it is restored.
        for to in [(6, 0), (1, 1)] {
            let mut pane = LivePane::new(10, 5, SPLIT_WORD);
            let _ = pane.click(1, 1);
            let _ = pane.frame(vec![
                button(true, cell_centre(1, 1)),
                Event::PointerMoved(cell_centre(6, 1)),
                Event::PointerMoved(cell_centre(to.0, to.1)),
                button(false, cell_centre(to.0, to.1)),
            ]);
            assert_eq!(pane.selected_text(), whole, "back on {to:?}");
        }
    }

    #[test]
    fn dragging_a_word_that_lost_its_unit_still_snaps_to_the_pointers_word() {
        let mut pane = LivePane::new(10, 5, SPLIT_WORD);
        let _ = pane.click(6, 0);
        let _ = pane.frame(vec![button(true, cell_centre(6, 0))]);
        pane.view.selection.unit = None;
        let _ = pane.frame(vec![
            Event::PointerMoved(cell_centre(1, 1)),
            button(false, cell_centre(1, 1)),
        ]);

        assert_eq!(pane.selected_text(), "quickbrown");
    }

    #[test]
    fn a_narrowing_and_a_widening_reflow_keep_the_same_word_selected() {
        let mut pane = LivePane::new(10, 5, SPLIT_WORD);
        let _ = pane.double_click(6, 0);
        assert_eq!(pane.selected_text(), "quickbrown");

        // At 7 columns the wrap falls inside `quickbrown` at another place,
        // and at 40 there is no wrap.
        for (cols, label) in [(7, "narrower"), (40, "wider"), (10, "back")] {
            let _ = pane.emu.set_win_size(cols, 5, 8, 16);
            let _ = pane.frame(Vec::new());
            assert_eq!(pane.selected_text(), "quickbrown", "{label}");
        }
    }

    #[test]
    fn a_word_with_only_one_cell_inside_the_window_is_not_collapsed_and_widens() {
        // Scrolled back the window is `q` and `12345678 z`; the word `zzzz`
        // starts in the window's last cell and runs into the row below.
        let mut pane = LivePane::new(10, 2, "q\r\n12345678 zzzz");
        pane.emu.set_requested_scroll_offset(1);
        let sent = pane.double_click(9, 1);

        assert_eq!(requests(&sent).len(), 1, "{sent:?}");
        assert!(
            pane.view.selection.anchor.is_some(),
            "the release keeps it while the answer is awaited"
        );
        let _ = pane.answered(&sent);
        assert_eq!(pane.selected_text(), "zzzz");
    }

    #[test]
    fn a_word_that_turns_out_to_be_one_cell_stays_selected_when_the_answer_arrives() {
        // The row below starts with a space, so `z` does not continue: the
        // word is the one letter, which holds text.
        let mut pane = LivePane::new(10, 2, "q\r\n12345678 z abc");
        pane.emu.set_requested_scroll_offset(1);
        let sent = pane.double_click(9, 1);
        assert_eq!(requests(&sent).len(), 1, "setup: {sent:?}");

        let _ = pane.answered(&sent);

        assert_eq!(pane.selected_text(), "z");
        assert!(pane.view.selection.has_selection());
        assert_eq!(pane.view.selection.pending_unit, None);
    }

    #[test]
    fn a_one_letter_word_stays_selected_and_is_offered_once() {
        let mut pane = LivePane::new(10, 4, "a b\r\nnext");
        let sent = pane.double_click(0, 0);

        assert_eq!(pane.selected_text(), "a");
        assert!(pane.view.selection.has_selection());
        assert_eq!(extractions(&sent), 1, "{sent:?}");
    }

    #[test]
    fn a_double_click_on_a_delimiter_keeps_just_that_cell() {
        let mut pane = LivePane::new(10, 4, "a - b\r\nnext");
        let _ = pane.double_click(2, 0);

        assert_eq!(pane.selected_text(), "-");
        assert!(pane.view.selection.has_selection());
    }

    #[test]
    fn a_double_click_on_a_blank_cell_collapses() {
        let mut pane = LivePane::new(10, 4, "a  b\r\nnext");
        let sent = pane.double_click(1, 0);

        assert!(!pane.view.selection.has_selection());
        assert_eq!(pane.view.selection.anchor, None);
        assert_eq!(extractions(&sent), 0, "{sent:?}");
    }

    #[test]
    fn a_line_of_one_character_stays_selected() {
        let mut pane = LivePane::new(10, 4, "x\r\nnext");
        let sent = pane.triple_click(0, 0);

        assert_eq!(pane.selected_text(), "x");
        assert!(pane.view.selection.has_selection());
        assert_eq!(extractions(&sent), 1, "{sent:?}");
    }

    #[test]
    fn a_prompt_row_with_trailing_spaces_stays_selected() {
        let mut pane = LivePane::new(10, 4, "$ \r\nnext");
        let _ = pane.triple_click(0, 0);

        assert_eq!(pane.selected_text(), "$");
        assert!(pane.view.selection.has_selection());
    }

    #[test]
    fn dragging_down_before_the_answer_keeps_a_blank_window_part_and_the_dragged_to_line() {
        // The window shows only blank rows of the first line, which has text
        // above it, and then `Q`.
        let mut pane = LivePane::new(10, 3, BLANK_WINDOW_OVER_TEXT);
        let sent = pane.triple_drag((2, 0), (0, 2));
        assert_eq!(requests(&sent).len(), 1, "{sent:?}");

        let _ = pane.answered(&sent);

        // The line's blank tail rows lie between its text and `Q`, so the copy
        // carries them; the line itself is whole, from its first cell.
        let copied = pane.selected_text();
        let lines: Vec<&str> = copied.split('\n').map(str::trim_end).collect();
        assert_eq!(lines, ["abcdefghij", "Q"], "{copied:?}");
    }

    #[test]
    fn dragging_up_before_the_answer_keeps_a_one_cell_word_and_the_dragged_to_row() {
        let mut pane = LivePane::new(10, 2, "q\r\n12345678 zzzz");
        pane.emu.set_requested_scroll_offset(1);
        let sent = pane.double_drag((9, 1), (0, 0));
        assert_eq!(requests(&sent).len(), 1, "{sent:?}");

        let _ = pane.answered(&sent);

        assert_eq!(pane.selected_text(), "q\n12345678 zzzz");
    }

    /// A line of 35 characters (four rows) after `x`, then `y`. Scrolled back
    /// by two a four-row window shows `x` and the line's first three rows; the
    /// line continues below it.
    const FAR_LINE_BELOW: &str = "x\r\nabcdefghijklmnopqrstuvwxyz0123456789\r\ny";

    #[test]
    fn moving_across_rows_of_one_far_unit_after_its_answer_asks_nothing_and_keeps_the_edge() {
        let mut pane = LivePane::new(10, 4, FAR_LINE_BELOW);
        pane.emu.set_requested_scroll_offset(2);
        let _ = pane.click(0, 0);
        let _ = pane.click(0, 0);
        let sent = pane
            .frame(vec![
                button(true, cell_centre(0, 0)),
                Event::PointerMoved(cell_centre(3, 1)),
            ])
            .1;
        assert_eq!(requests(&sent).len(), 1, "the edge only: {sent:?}");
        let _ = pane.answered(&sent);
        let whole = "x\nabcdefghijklmnopqrstuvwxyz0123456789";
        assert_eq!(pane.selected_text(), whole, "setup: widened");

        for row in [2_u16, 3, 1] {
            let after = pane.frame(vec![Event::PointerMoved(cell_centre(3, row))]).1;
            assert!(requests(&after).is_empty(), "row {row}: {after:?}");
            assert_eq!(pane.selected_text(), whole, "row {row}");
        }
    }

    #[test]
    fn an_edge_answered_with_nothing_is_not_asked_for_again_over_the_same_unit() {
        let mut pane = LivePane::new(10, 4, FAR_LINE_BELOW);
        pane.emu.set_requested_scroll_offset(2);
        let _ = pane.click(0, 0);
        let _ = pane.click(0, 0);
        let sent = pane
            .frame(vec![
                button(true, cell_centre(0, 0)),
                Event::PointerMoved(cell_centre(3, 1)),
            ])
            .1;
        let edge = requests(&sent)
            .into_iter()
            .find(|e| {
                matches!(
                    e,
                    InputEvent::ResolveSelectionUnit {
                        slot: UnitRequestSlot::MovingEdge,
                        ..
                    }
                )
            })
            .expect("an edge request");
        let InputEvent::ResolveSelectionUnit {
            request, reflow, ..
        } = edge
        else {
            panic!("a unit request");
        };
        // The unit's rows are gone by the time the request is looked up.
        pane.emu.resolve_selection_unit(
            *request,
            UnitRequestSlot::MovingEdge,
            SelectionUnitKind::Line,
            RowNumber::new(1_000_000),
            0,
            *reflow,
        );
        let _ = pane.frame(Vec::new());

        for row in [2_u16, 3] {
            let after = pane.frame(vec![Event::PointerMoved(cell_centre(3, row))]).1;
            assert!(requests(&after).is_empty(), "row {row}: {after:?}");
        }
        // Leaving the unit forgets the failure; coming back asks again.
        let _ = pane.frame(vec![Event::PointerMoved(cell_centre(0, 0))]);
        let again = pane.frame(vec![Event::PointerMoved(cell_centre(3, 1))]).1;
        assert_eq!(requests(&again).len(), 1, "{again:?}");
    }

    /// The answer to a request that finds nothing: its rows are long gone.
    fn serve_gone(pane: &mut LivePane, sent: &[InputEvent]) {
        let InputEvent::ResolveSelectionUnit {
            request,
            slot,
            kind,
            reflow,
            ..
        } = *requests(sent)[0]
        else {
            panic!("a unit request");
        };
        pane.emu
            .resolve_selection_unit(request, slot, kind, RowNumber::new(1_000_000), 0, reflow);
    }

    #[test]
    fn a_selection_widened_by_an_answer_is_offered_to_primary_once() {
        let mut pane = LivePane::new(10, 3, WRAPPED);
        let sent = pane.triple_click(3, 0);
        assert_eq!(requests(&sent).len(), 1, "setup: {sent:?}");

        let on_answer = pane.answered(&sent);
        assert_eq!(pane.selected_text(), WRAPPED_LINE, "setup: widened");
        assert_eq!(extractions(&on_answer), 1, "{on_answer:?}");

        let after = pane.frame(Vec::new()).1;
        assert_eq!(extractions(&after), 0, "{after:?}");
    }

    #[test]
    fn an_answer_that_finds_nothing_offers_nothing_more() {
        let mut pane = LivePane::new(10, 3, WRAPPED);
        let sent = pane.triple_click(3, 0);
        let before = pane.selected_text();
        serve_gone(&mut pane, &sent);

        let on_answer = pane.frame(Vec::new()).1;

        assert_eq!(pane.selected_text(), before, "the selection is unchanged");
        assert_eq!(extractions(&on_answer), 0, "{on_answer:?}");
        assert_eq!(pane.view.selection.pending_unit, None);
    }

    #[test]
    fn an_offer_owed_to_a_selection_that_was_replaced_is_not_made() {
        let mut pane = LivePane::new(10, 3, WRAPPED);
        let sent = pane.triple_click(3, 0);
        pane.serve(&sent);
        // The answer is applied by the reflow follow, which owes the offer.
        let snap = pane.emu.build_snapshot();
        crate::gui::panes::reflow_anchors::follow_reflow(&mut pane.view, &snap, &pane.tx);
        assert!(pane.view.selection.has_selection(), "setup");
        // The selection is cleared (the content under it changed) before the
        // pane's input handling runs.
        pane.view.selection.clear();
        // The user then selects something else.
        let cell = |col| crate::gui::view_state::LogicalCell {
            col,
            row: RowNumber::new(0),
        };
        pane.view.selection.anchor = Some(cell(0));
        pane.view.selection.end = Some(cell(2));

        let on_frame = pane.frame(Vec::new()).1;

        assert_eq!(extractions(&on_frame), 0, "{on_frame:?}");
    }

    #[test]
    fn a_one_letter_word_selection_is_dismissed_by_a_single_click() {
        let mut pane = LivePane::new(10, 4, "a b\r\nnext");
        let _ = pane.double_click(0, 0);
        assert!(pane.view.selection.has_selection(), "setup");

        let _ = pane.click(5, 2);

        assert!(!pane.view.selection.has_selection());
        assert_eq!(pane.view.selection.anchor, None);
    }

    #[test]
    fn a_moving_end_past_the_in_window_unit_but_inside_the_resolved_one_keeps_the_whole_unit() {
        let mut pane = LivePane::new(10, 4, FAR_LINE_BELOW);
        pane.emu.set_requested_scroll_offset(2);
        let sent = pane.triple_click(0, 1);
        assert_eq!(requests(&sent).len(), 1, "setup: {sent:?}");
        // The pointer is on a row of the line below the window by the time the
        // answer arrives.
        let unit = pane.view.selection.unit.expect("a unit");
        pane.view.selection.end = Some(crate::gui::view_state::LogicalCell {
            col: 3,
            row: RowNumber::new(unit.end.row.get() + 1),
        });

        let _ = pane.answered(&sent);

        assert_eq!(pane.selected_text(), "abcdefghijklmnopqrstuvwxyz0123456789");
    }

    #[test]
    fn a_settled_edge_keeps_the_generation_its_key_was_made_in() {
        let mut pane = LivePane::new(10, 4, FAR_LINE_BELOW);
        pane.emu.set_requested_scroll_offset(2);
        let _ = pane.click(0, 0);
        let _ = pane.click(0, 0);
        let sent = pane
            .frame(vec![
                button(true, cell_centre(0, 0)),
                Event::PointerMoved(cell_centre(3, 1)),
            ])
            .1;
        let requested = pane
            .view
            .selection
            .edge_widening
            .expect("an edge request")
            .reflow;
        pane.serve(&sent);
        // A reflow lands between the request and the frame that sees its answer.
        let _ = pane.emu.set_win_size(12, 4, 8, 16);

        let _ = pane.frame(Vec::new());

        let widening = pane.view.selection.edge_widening.expect("still tracked");
        assert!(
            matches!(
                widening.state,
                crate::gui::view_state::EdgeState::Resolved(_)
            ),
            "setup: {widening:?}"
        );
        assert_eq!(widening.reflow, requested);
    }

    // ── A drag over the clicked line itself, before the answers arrive ──

    /// `x`, a line of 60 characters over six rows, then `y`: in a four-row
    /// window, scrolled back by one the window holds rows 3 to 6 of the line
    /// (it continues above), by two rows 2 to 5 (above and below), by three
    /// rows 1 to 4 (below).
    const SIX_ROW_LINE: &str = "x\r\n\
        abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWX\
        \r\ny";
    const SIX_ROW_TEXT: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWX";

    /// The order the two answers reach the pane in.
    #[derive(Debug, Clone, Copy)]
    enum AnswerOrder {
        ClickedFirst,
        EdgeFirst,
        SameSnapshot,
    }

    /// The text each `ExtractSelection` in `sent` asks for, as the PTY thread
    /// would extract it.
    fn extracted_texts(pane: &LivePane, sent: &[InputEvent]) -> Vec<String> {
        sent.iter()
            .filter_map(|event| match event {
                InputEvent::ExtractSelection {
                    start_row,
                    start_col,
                    end_row,
                    end_col,
                    ..
                } => Some(pane.emu.extract_selection_text(
                    *start_row,
                    *start_col,
                    *end_row,
                    *end_col,
                    SelectionShape::Linear,
                )),
                _ => None,
            })
            .collect()
    }

    /// A 132 column pane showing the top of a history whose 95 column command
    /// output was left wider than the screen by a switch to 80 columns.
    fn pane_with_wide_command_output() -> LivePane {
        let text = format!(
            "\x1b]133;A\x07\x1b]133;B\x07\x1b]133;C\x07{}\x1b]133;D;0\x07{}",
            "o".repeat(95),
            "\r\n".repeat(60)
        );
        let mut pane = LivePane::new(132, 6, &text);
        pane.emu.handle_incoming_data(b"\x1b[?3l");
        pane.emu.set_requested_scroll_offset(usize::MAX);
        pane
    }

    #[test]
    fn copying_the_last_commands_output_takes_a_wider_history_row_whole() {
        let mut pane = pane_with_wide_command_output();
        let (snap, _) = pane.frame(Vec::new());
        let (tx, rx) = crossbeam_channel::unbounded();

        let _ = super::dispatch_binding_action(
            KeyAction::CopyLastCommandOutput,
            &mut pane.view,
            &tx,
            &snap,
            PaneLife::Running,
            &mut Vec::new(),
        );

        let sent: Vec<InputEvent> = rx.try_iter().collect();
        assert_eq!(extracted_texts(&pane, &sent), ["o".repeat(95)]);
    }

    /// A `cols` x 6 pane holding `text` above sixty blank lines, switched with
    /// `switch` and shown from the top of the history.
    fn pane_after_a_switch(cols: usize, text: &str, switch: &str) -> LivePane {
        let mut pane = LivePane::new(cols, 6, &format!("{text}\r\n{}", "\r\n".repeat(60)));
        pane.emu
            .handle_incoming_data(format!("\x1b[?40h{switch}").as_bytes());
        pane.emu.set_requested_scroll_offset(usize::MAX);
        pane
    }

    /// The selection after the PTY thread has answered what `sent` asked.
    fn selected_once_answered(pane: &mut LivePane, sent: &[InputEvent]) -> String {
        let _ = pane.answered(sent);
        pane.selected_text()
    }

    /// Scroll so that the line starting with "o" begins on the window's
    /// bottom row.
    fn show_the_o_line_on_the_bottom_row(pane: &mut LivePane) {
        let (snap, _) = pane.frame(Vec::new());
        let line = (0..snap.total_rows)
            .find(|&index| {
                let row = snap.row_number_at(index);
                pane.emu
                    .extract_selection_text(row, 0, row, 0, SelectionShape::Linear)
                    == "o"
            })
            .expect("the line");
        pane.emu
            .set_requested_scroll_offset(snap.total_rows - 6 - (line - 5));
    }

    #[test]
    fn a_double_click_takes_a_whole_word_over_history_rows_narrower_than_the_screen() {
        for row in [0, 1] {
            let mut pane = pane_after_a_switch(80, &"a".repeat(100), "\x1b[?3h");
            let sent = pane.double_click(3, row);
            assert_eq!(
                selected_once_answered(&mut pane, &sent),
                "a".repeat(100),
                "row {row}"
            );
        }
    }

    #[test]
    fn a_double_click_takes_no_more_than_its_word_on_a_cut_history_row() {
        let text = format!("{} {}", "a".repeat(90), "b".repeat(60));
        for (row, word) in [(0, "a".repeat(90)), (1, "b".repeat(60))] {
            let mut pane = pane_after_a_switch(132, &text, "\x1b[?3l");
            let sent = pane.double_click(3, row);
            assert_eq!(selected_once_answered(&mut pane, &sent), word, "row {row}");
        }
    }

    #[test]
    fn a_triple_click_takes_the_whole_of_a_cut_history_row() {
        let mut pane = pane_after_a_switch(132, &"o".repeat(95), "\x1b[?3l");
        let sent = pane.triple_click(3, 0);
        assert_eq!(selected_once_answered(&mut pane, &sent), "o".repeat(95));
    }

    #[test]
    fn a_line_answered_past_the_window_ends_past_the_screens_width() {
        let text = format!("{}{}", "x\r\n".repeat(20), "o".repeat(227));
        let mut pane = pane_after_a_switch(132, &text, "\x1b[?3l");
        show_the_o_line_on_the_bottom_row(&mut pane);
        let sent = pane.triple_click(3, 5);
        assert_eq!(selected_once_answered(&mut pane, &sent), "o".repeat(227));
    }

    #[test]
    fn a_selection_past_the_screens_width_is_carried_through_a_splice() {
        let mut pane = LivePane::new(
            132,
            6,
            &format!("{}\r\n{}", "o".repeat(95), "\r\n".repeat(60)),
        );
        pane.emu.set_requested_scroll_offset(usize::MAX);
        let sent = pane.triple_click(3, 0);
        assert_eq!(selected_once_answered(&mut pane, &sent), "o".repeat(95));

        // A line feed on a region from the top row splices rows in below it.
        pane.emu
            .handle_incoming_data(b"\x1b[?40h\x1b[?3l\x1b[1;5r\x1b[5;1H\n\x1b[r");
        let _ = pane.frame(Vec::new());

        assert_eq!(pane.selected_text(), "o".repeat(95));
    }

    #[test]
    fn select_all_takes_the_whole_of_a_cut_last_row() {
        let text = format!("{}{}", "x\r\n".repeat(20), "o".repeat(95));
        let mut pane = pane_after_a_switch(132, &text, "\x1b[?3l");
        show_the_o_line_on_the_bottom_row(&mut pane);
        let (snap, _) = pane.frame(Vec::new());
        pane.view.selection.select_all(&snap);
        assert!(pane.selected_text().ends_with(&"o".repeat(95)));
    }

    /// Triple-click row `click_row` with the view scrolled back by
    /// `click_offset`, scroll to `drag_offset` and move the held pointer to
    /// `(3, drag_row)`, then let the two answers arrive in `order`. Returns the
    /// pane and everything it sent to the PTY thread after the answers.
    fn drag_over_the_clicked_line(
        click_offset: usize,
        click_row: u16,
        drag_offset: usize,
        drag_row: u16,
        order: AnswerOrder,
    ) -> (LivePane, Vec<InputEvent>) {
        let mut pane = LivePane::new(10, 4, SIX_ROW_LINE);
        pane.emu.set_requested_scroll_offset(click_offset);
        let _ = pane.click(0, click_row);
        let _ = pane.click(0, click_row);
        let clicked = pane.frame(vec![button(true, cell_centre(0, click_row))]).1;
        assert_eq!(requests(&clicked).len(), 1, "setup: {clicked:?}");
        // An autoscroll brings more of the line in, and the held pointer is on
        // a row of the same line that is not part of what was clicked.
        pane.emu.set_requested_scroll_offset(drag_offset);
        let edge = pane
            .frame(vec![Event::PointerMoved(cell_centre(3, drag_row))])
            .1;
        assert_eq!(requests(&edge).len(), 1, "setup: {edge:?}");

        let mut after = Vec::new();
        match order {
            AnswerOrder::ClickedFirst => {
                after.extend(pane.answered(&clicked));
                after.extend(pane.answered(&edge));
            }
            AnswerOrder::EdgeFirst => {
                after.extend(pane.answered(&edge));
                after.extend(pane.answered(&clicked));
            }
            AnswerOrder::SameSnapshot => {
                pane.serve(&clicked);
                pane.serve(&edge);
                after.extend(pane.frame(Vec::new()).1);
            }
        }
        // Releasing the pointer publishes the settled selection to PRIMARY.
        after.extend(pane.frame(vec![button(false, cell_centre(3, drag_row))]).1);
        (pane, after)
    }

    #[test]
    fn answers_for_a_drag_over_the_clicked_line_select_the_whole_line_in_any_order() {
        for order in [
            AnswerOrder::ClickedFirst,
            AnswerOrder::EdgeFirst,
            AnswerOrder::SameSnapshot,
        ] {
            // Above: the pointer is on a row above what was clicked.
            // Below: the pointer is on a row below it.
            for (name, click, drag) in [("above", (1, 1), (2, 0)), ("below", (3, 1), (2, 3))] {
                let (pane, after) =
                    drag_over_the_clicked_line(click.0, click.1, drag.0, drag.1, order);
                let case = format!("{name}, {order:?}");
                assert_eq!(pane.selected_text(), SIX_ROW_TEXT, "{case}");
                let offered = extracted_texts(&pane, &after);
                assert_eq!(
                    offered.last().map(String::as_str),
                    Some(SIX_ROW_TEXT),
                    "{case}: what PRIMARY is offered"
                );
            }
        }
    }

    #[test]
    fn a_word_answer_that_is_late_for_a_triple_click_is_ignored_and_the_line_answer_applies() {
        // The window is `rown end`, `x`, `y`; the word and the line both start
        // in the row above it.
        let mut pane = LivePane::new(10, 3, "say quickbrown end\r\nx\r\ny");
        let word = pane.double_click(1, 0);
        assert_eq!(requests(&word).len(), 1, "setup: {word:?}");
        let line = pane.click(1, 0).1;
        assert_eq!(requests(&line).len(), 1, "setup: {line:?}");

        let _ = pane.answered(&word);
        assert_eq!(
            pane.selected_text(),
            "rown end",
            "the word answer is ignored"
        );
        assert!(pane.view.selection.pending_unit.is_some());

        let _ = pane.answered(&line);
        assert_eq!(pane.selected_text(), "say quickbrown end");
    }

    #[test]
    fn an_answer_that_arrives_while_the_pane_is_not_shown_is_applied_by_the_reflow_follow() {
        let mut pane = LivePane::new(10, 3, WRAPPED);
        let sent = pane.triple_click(3, 0);
        pane.serve(&sent);
        // A reflow lands with the answer. Only the reflow follow runs for the
        // pane (as for a hidden tab), then the PTY thread has the
        // acknowledgement.
        let _ = pane.emu.set_win_size(5, 3, 8, 16);
        let snap = pane.emu.build_snapshot();
        crate::gui::panes::reflow_anchors::follow_reflow(&mut pane.view, &snap, &pane.tx);
        for acknowledged in pane.rx.try_iter() {
            if let InputEvent::ReflowApplied(generation) = acknowledged {
                pane.emu.acknowledge_reflow(generation);
            }
        }
        assert_eq!(
            pane.view.selection.pending_unit, None,
            "applied by the follow"
        );

        // Another reflow, after the acknowledgement: the answer's own
        // translation log may be gone, but it was already applied.
        let _ = pane.emu.set_win_size(8, 3, 8, 16);
        let _ = pane.frame(Vec::new());
        assert_eq!(pane.selected_text(), WRAPPED_LINE);
    }

    #[test]
    fn an_answer_for_another_word_request_is_ignored() {
        let mut pane = LivePane::new(10, 3, "say quickbrown end\r\nx\r\ny");
        let sent = pane.double_click(1, 0);
        let InputEvent::ResolveSelectionUnit {
            row, col, reflow, ..
        } = requests(&sent)[0]
        else {
            panic!("a unit request");
        };

        let stale = UnitRequestId::FIRST.next().next().next();
        pane.emu.resolve_selection_unit(
            stale,
            UnitRequestSlot::ClickedUnit,
            SelectionUnitKind::Word,
            *row,
            *col,
            *reflow,
        );
        let _ = pane.frame(Vec::new());

        assert_eq!(pane.selected_text(), "rown");
        assert!(pane.view.selection.pending_unit.is_some(), "still waiting");
    }

    #[test]
    fn both_word_answers_in_one_snapshot_select_the_clicked_word_and_the_dragged_to_word() {
        // Scrolled back by two the window is `klmnopqrst`, `uvwxy`,
        // `ABCDEFGHIJ`: the first word starts above it, the second continues
        // below it.
        let mut pane = two_lines_pane();
        let _ = pane.click(3, 0);
        let sent = pane
            .frame(vec![
                button(true, cell_centre(3, 0)),
                Event::PointerMoved(cell_centre(3, 2)),
                button(false, cell_centre(3, 2)),
            ])
            .1;
        let asked: Vec<InputEvent> = requests(&sent).into_iter().cloned().collect();
        assert_eq!(asked.len(), 2, "the clicked word and the edge: {asked:?}");

        pane.serve(&asked);
        let _ = pane.frame(Vec::new());

        assert_eq!(pane.selected_text(), format!("{FIRST_LINE}\n{SECOND_LINE}"));
        assert_eq!(pane.view.selection.pending_unit, None);
    }

    #[test]
    fn pointer_moves_within_one_word_send_one_word_edge_request() {
        let mut pane = two_lines_pane();
        let _ = pane.click(3, 0);
        let sent = pane
            .frame(vec![
                button(true, cell_centre(3, 0)),
                Event::PointerMoved(cell_centre(3, 2)),
                Event::PointerMoved(cell_centre(4, 2)),
                Event::PointerMoved(cell_centre(5, 2)),
            ])
            .1;

        // One for the clicked word, one for the edge.
        assert_eq!(requests(&sent).len(), 2, "{sent:?}");
    }

    #[test]
    fn a_narrowing_and_a_widening_reflow_keep_the_line_selected() {
        let mut pane = LivePane::new(10, 5, WRAPPED);
        let _ = pane.triple_click(3, 2);
        assert_eq!(pane.selected_text(), WRAPPED_LINE);

        let _ = pane.emu.set_win_size(5, 5, 8, 16);
        let _ = pane.frame(Vec::new());
        assert_eq!(pane.selected_text(), WRAPPED_LINE, "narrower");

        let _ = pane.emu.set_win_size(40, 5, 8, 16);
        let _ = pane.frame(Vec::new());
        assert_eq!(pane.selected_text(), WRAPPED_LINE, "wider");
    }

    #[test]
    fn a_reflow_between_the_request_and_the_answer_still_selects_the_whole_line() {
        let mut pane = LivePane::new(10, 3, WRAPPED);
        let sent = pane.triple_click(3, 0);
        assert_eq!(requests(&sent).len(), 1, "{sent:?}");

        // The window narrows before the PTY thread answers the request, which
        // names a cell numbered before the reflow.
        let _ = pane.emu.set_win_size(5, 3, 8, 16);
        let _ = pane.answered(&sent);

        assert_eq!(pane.selected_text(), WRAPPED_LINE);
    }

    #[test]
    fn a_reflow_after_the_answer_carries_the_answer_to_the_new_rows() {
        let mut pane = LivePane::new(10, 3, WRAPPED);
        let sent = pane.triple_click(3, 0);

        // The answer is numbered for ten columns; the window narrows before the
        // pane looks at the snapshot that carries it.
        pane.serve(&sent);
        let _ = pane.emu.set_win_size(5, 3, 8, 16);
        let _ = pane.frame(Vec::new());

        assert_eq!(pane.selected_text(), WRAPPED_LINE);
    }

    #[test]
    fn a_line_whose_first_rows_were_evicted_widens_to_the_oldest_retained_row() {
        // Five rows of one line, then `A`: the scrollback limit evicts the
        // line's first two rows, one retained row is left above the window,
        // and the window shows the last two rows of the line and `A`.
        let mut pane = LivePane::with_scrollback(
            10,
            3,
            Some(2),
            "aaaaaaaaaabbbbbbbbbbccccccccccddddddddddeeeee\r\nA",
        );
        let snap = pane.emu.build_snapshot();
        assert_eq!(snap.row_base.get(), 2, "setup: the first rows were evicted");

        let sent = pane.triple_click(3, 0);
        assert_eq!(requests(&sent).len(), 1, "{sent:?}");
        assert_eq!(pane.selected_text(), "ddddddddddeeeee", "inside the window");

        let _ = pane.answered(&sent);
        // The line now starts at the oldest retained row, not at the row
        // numbered like the evicted head.
        assert_eq!(
            pane.view.selection.anchor.map(|c| (c.row, c.col)),
            Some((snap.row_base, 0))
        );
        assert_eq!(pane.selected_text(), "bbbbbbbbbbccccccccccddddddddddeeeee");
    }

    #[test]
    fn an_answer_for_another_request_is_ignored() {
        let mut pane = LivePane::new(10, 3, WRAPPED);
        let sent = pane.triple_click(3, 0);
        let InputEvent::ResolveSelectionUnit {
            row, col, reflow, ..
        } = requests(&sent)[0]
        else {
            panic!("a unit request");
        };
        let before = pane.view.selection.clone();

        // Answered under an id the pane never asked for.
        let stale = UnitRequestId::FIRST.next().next().next();
        pane.emu.resolve_selection_unit(
            stale,
            UnitRequestSlot::ClickedUnit,
            SelectionUnitKind::Line,
            *row,
            *col,
            *reflow,
        );
        let _ = pane.frame(Vec::new());

        assert_eq!(pane.view.selection.anchor, before.anchor);
        assert_eq!(pane.view.selection.end, before.end);
        assert_eq!(pane.view.selection.unit, before.unit);
        assert!(
            pane.view.selection.pending_unit.is_some(),
            "still waiting for its own answer"
        );
        assert_eq!(pane.selected_text(), "klmnopqrstuvwxy");
    }

    #[test]
    fn a_gone_answer_leaves_the_part_of_the_line_inside_the_window_selected() {
        let mut pane = LivePane::new(10, 3, WRAPPED);
        let sent = pane.triple_click(3, 0);
        let InputEvent::ResolveSelectionUnit {
            request, reflow, ..
        } = requests(&sent)[0]
        else {
            panic!("a unit request");
        };

        // The clicked row no longer exists by the time it is looked up.
        pane.emu.resolve_selection_unit(
            *request,
            UnitRequestSlot::ClickedUnit,
            SelectionUnitKind::Line,
            RowNumber::new(1_000_000),
            0,
            *reflow,
        );
        let _ = pane.frame(Vec::new());

        assert_eq!(pane.selected_text(), "klmnopqrstuvwxy");
        assert_eq!(pane.view.selection.pending_unit, None, "no longer waiting");
    }

    #[test]
    fn a_new_click_while_a_request_is_pending_drops_it_and_the_late_answer_is_ignored() {
        let mut pane = LivePane::new(10, 3, WRAPPED);
        let sent = pane.triple_click(3, 0);
        assert!(pane.view.selection.pending_unit.is_some(), "setup");

        // A fourth quick click dismisses the selection and its request.
        let _ = pane.click(3, 0);
        assert!(!pane.view.selection.has_selection(), "setup: dismissed");
        assert_eq!(pane.view.selection.pending_unit, None);

        // The answer to the dropped request arrives and changes nothing.
        let _ = pane.answered(&sent);
        assert_eq!(pane.view.selection.anchor, None);
        assert_eq!(pane.view.selection.unit, None);
    }

    #[test]
    fn a_late_answer_for_a_cleared_selections_request_does_not_touch_the_new_selection() {
        let mut pane = LivePane::new(10, 3, WRAPPED);
        let first = pane.triple_click(3, 0);
        // Let the sequence lapse so the next three clicks are a fresh sequence
        // on another row of the same line.
        pane.view.selection.clear();
        pane.view.click_count = 0;
        pane.view.last_click_time = None;
        pane.view.last_click_pos = None;
        let second = pane.triple_click(2, 1);

        let (
            InputEvent::ResolveSelectionUnit { request: a, .. },
            InputEvent::ResolveSelectionUnit { request: b, .. },
        ) = (requests(&first)[0], requests(&second)[0])
        else {
            panic!("two unit requests");
        };
        assert_ne!(a, b, "an id is never reused");
        assert_eq!(
            pane.view.selection.pending_unit.map(|p| p.request),
            Some(*b)
        );

        // The first request's late answer does not touch the second selection.
        pane.serve(&first);
        let _ = pane.frame(Vec::new());
        assert_eq!(pane.selected_text(), "klmnopqrstuvwxy", "still provisional");
        let _ = pane.answered(&second);
        assert_eq!(pane.selected_text(), WRAPPED_LINE);
    }
}

/// Proves `write_input_to_terminal`'s `Event::PointerMoved`
/// arm never sends a PTY motion report anymore — that responsibility moved
/// entirely to the out-of-frame immediate-report hook
/// (`terminal::pty_mouse_report`, see its own tests for the delivery side).
/// This is the "no duplicate frame-time report" half of the
/// requirement: the OLD frame-path site is proven to send nothing, so it
/// can never fire alongside the hook for the same motion.
#[cfg(test)]
mod pointer_moved_frame_path_tests {
    use super::*;
    use freminal_common::buffer_states::modes::mouse::{MouseEncoding, MouseTrack};

    fn snapshot_with_tracking(track: MouseTrack, encoding: MouseEncoding) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = track;
        snap.mouse_encoding = encoding;
        snap.term_width = 80;
        snap.term_height = 24;
        snap.total_rows = 24;
        snap
    }

    /// Drive `write_input_to_terminal` with a single `Event::PointerMoved`
    /// and return whatever bytes (if any) it sent to the PTY.
    fn run_pointer_moved(snap: &TerminalSnapshot, pos: egui::Pos2) -> Vec<InputEvent> {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut view_state = ViewState::new();
        let mut input_state = InputState::default();
        input_state.raw.events.push(Event::PointerMoved(pos));
        let binding_map = BindingMap::default();

        let _ = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap,
            input_tx: &input_tx,
            view_state: &mut view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: PrimarySelectionPolicy::DISABLED,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                scroll_amount: 0.0,
                held_keys: HeldKeys::default(),
            },
        });

        input_rx.try_iter().collect()
    }

    #[test]
    fn xtmseany_motion_sends_no_pty_bytes_from_the_frame_path() {
        // Under mouse tracking that WOULD have reported this motion
        // before the immediate-report hook existed, the frame path must now send nothing at all — the
        // immediate-report hook is the sole sender.
        let snap = snapshot_with_tracking(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        let sent = run_pointer_moved(&snap, egui::pos2(16.0, 16.0));
        assert!(
            sent.is_empty(),
            "the frame-path PointerMoved arm must never send a PTY motion report, got: {sent:?}"
        );
    }

    #[test]
    fn xtmsebtn_motion_sends_no_pty_bytes_from_the_frame_path() {
        let snap = snapshot_with_tracking(MouseTrack::XtMseBtn, MouseEncoding::Sgr);
        let sent = run_pointer_moved(&snap, egui::pos2(16.0, 16.0));
        assert!(sent.is_empty());
    }

    #[test]
    fn no_tracking_motion_still_updates_selection_when_dragging() {
        // Regression: with mouse tracking off, the frame path must still
        // do its terminal-owned bookkeeping (selection-drag extension) —
        // only the PTY report was removed, nothing else.
        let snap = snapshot_with_tracking(MouseTrack::NoTracking, MouseEncoding::Sgr);
        let (input_tx, _input_rx) = crossbeam_channel::unbounded();
        let mut view_state = ViewState::new();
        view_state.selection.is_selecting = true;
        view_state.selection.anchor = Some(LogicalCell {
            col: 0,
            row: RowNumber::new(0),
        });
        view_state.click_count = 1;
        let mut input_state = InputState::default();
        input_state
            .raw
            .events
            .push(Event::PointerMoved(egui::pos2(32.0, 8.0)));
        let binding_map = BindingMap::default();

        let _ = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap: &snap,
            input_tx: &input_tx,
            view_state: &mut view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: PrimarySelectionPolicy::DISABLED,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                scroll_amount: 0.0,
                held_keys: HeldKeys::default(),
            },
        });

        assert_eq!(
            view_state.selection.end,
            Some(LogicalCell {
                col: 4,
                row: RowNumber::new(0)
            }),
            "selection-drag extension must still run when mouse tracking is off"
        );
    }

    /// `report_wanted`'s position-change comparison
    /// must be encoding-aware, matching `handle_pointer_moved`'s own
    /// granularity choice, not always cell-based. Under
    /// `MouseEncoding::SgrPixels`, two positions within the SAME cell but
    /// at different pixel offsets must still be treated as "changed" —
    /// which, under `XtMseAny` tracking, means `report_wanted` is `true`
    /// and this arm must NOT fall through to extend the selection (that
    /// only happens when a motion does not qualify for a report). A
    /// cell-only comparison would wrongly say "unchanged" here and let
    /// selection extend instead.
    #[test]
    fn sgr_pixels_sub_cell_move_is_treated_as_changed_and_does_not_extend_selection() {
        let snap = snapshot_with_tracking(MouseTrack::XtMseAny, MouseEncoding::SgrPixels);
        let (input_tx, _input_rx) = crossbeam_channel::unbounded();
        let mut view_state = ViewState::new();
        let binding_map = BindingMap::default();
        let terminal_rect = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0));

        // First motion: establishes `last_reported_mouse_pos` at cell (1, 0),
        // pixel (10, 10).
        let mut input_state = InputState::default();
        input_state
            .raw
            .events
            .push(Event::PointerMoved(egui::pos2(10.0, 10.0)));
        let result = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap: &snap,
            input_tx: &input_tx,
            view_state: &mut view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect,
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: PrimarySelectionPolicy::DISABLED,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                scroll_amount: 0.0,
                held_keys: HeldKeys::default(),
            },
        });

        // Now stage a selection drag and move within the SAME cell but a
        // different pixel offset.
        view_state.selection.is_selecting = true;
        view_state.selection.anchor = Some(LogicalCell {
            col: 0,
            row: RowNumber::new(0),
        });
        view_state.click_count = 1;
        let mut input_state = InputState::default();
        input_state
            .raw
            .events
            .push(Event::PointerMoved(egui::pos2(11.0, 10.0)));

        let _ = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap: &snap,
            input_tx: &input_tx,
            view_state: &mut view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect,
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: PrimarySelectionPolicy::DISABLED,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry: result.carry,
        });

        assert_eq!(
            view_state.selection.end, None,
            "a pixel-granular position change under SgrPixels must be treated as \
             \"reportable\", so this arm must not fall through to extend the selection"
        );
    }
}

/// Alt and typed text reach the PTY through the real key path: the egui events
/// and the window's key records, as the platform delivers them, with the
/// `?1036` state the snapshot carries.
#[cfg(test)]
mod alt_text_tests {
    use super::*;
    use freminal_common::keybindings::KeyCombo;
    use freminal_terminal_emulator::interface::TerminalEmulator;
    use freminal_windowing::{
        EmittedEvents, EventIndex, KeyOrigin, KeyRecord, KeyRepeat, KeyTransition, ModifierSide,
    };
    use winit::keyboard::PhysicalKey;
    use winit::keyboard::{Key as WinitKey, KeyCode, KeyLocation, NativeKeyCode, SmolStr};

    const ALT: Modifiers = Modifiers {
        alt: true,
        ..Modifiers::NONE
    };

    /// The platform and Option-as-Alt policy a test drives the text path
    /// under.
    #[derive(Clone, Copy)]
    struct OptionRules {
        host_platform: HostPlatform,
        policy: MacosOptionAsAlt,
    }

    fn snapshot_after(sequence: &[u8]) -> TerminalSnapshot {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(sequence);
        emu.build_snapshot()
    }

    /// The bytes Alt contributes in front of its text on this host under the
    /// default `none` policy: the `ESC` prefix everywhere but macOS, where
    /// Option composes and sends none.
    fn alt_prefix() -> &'static [u8] {
        match HostPlatform::CURRENT {
            HostPlatform::MacOs => b"",
            HostPlatform::Windows | HostPlatform::Other => b"\x1b",
        }
    }

    /// The bytes for `text` typed with Alt on this host.
    fn alt_typed(text: &[u8]) -> Vec<u8> {
        [alt_prefix(), text].concat()
    }

    fn key_press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn text(s: &str) -> Event {
        Event::Text(s.to_owned())
    }

    /// The per-side state a Linux or Windows host reports for `mods`: each
    /// held modifier on its left key.
    fn sides_for(mods: Modifiers) -> SideModifiers {
        let side = |held: bool| {
            if held {
                ModifierSide::Left
            } else {
                ModifierSide::None
            }
        };
        SideModifiers {
            shift: side(mods.shift),
            control: side(mods.ctrl),
            alt: side(mods.alt),
            super_key: ModifierSide::None,
            hyper: ModifierSide::None,
            meta: ModifierSide::None,
        }
    }

    /// Per-side state with only Alt held, on `alt`.
    fn alt_on(alt: ModifierSide) -> SideModifiers {
        SideModifiers {
            alt,
            ..SideModifiers::default()
        }
    }

    /// A record for one press of the physical key `physical`, whose layout
    /// meaning without modifiers is `base` and which typed `typed`, with
    /// `sides` held. `emitted` says which of the pass's events it produced.
    fn record(
        physical: PhysicalKey,
        base: &str,
        typed: &str,
        sides: SideModifiers,
        emitted: EmittedEvents,
    ) -> KeyRecord {
        KeyRecord {
            physical_key: physical,
            location: KeyLocation::Standard,
            logical_key: WinitKey::Character(SmolStr::new(typed)),
            key_without_modifiers: WinitKey::Character(SmolStr::new(base)),
            text: Some(SmolStr::new(typed)),
            text_with_all_modifiers: Some(SmolStr::new(typed)),
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin: KeyOrigin::Physical,
            sides,
            emitted,
            queued_at: EventIndex::new(0),
        }
    }

    /// The events a record produced at `key_index` and `text_index`.
    fn emitted_at(key_index: usize, text_index: usize) -> EmittedEvents {
        EmittedEvents {
            key: Some(EventIndex::new(key_index)),
            text: Some(EventIndex::new(text_index)),
            ..EmittedEvents::default()
        }
    }

    /// The events and record of one press of the `b` key that types `typed`
    /// with `sides` held while egui reports `mods`.
    fn typed_b(typed: &str, mods: Modifiers, sides: SideModifiers) -> (Vec<Event>, Vec<KeyRecord>) {
        (
            vec![key_press(Key::B, mods), text(typed)],
            vec![record(
                PhysicalKey::Code(KeyCode::KeyB),
                "b",
                typed,
                sides,
                emitted_at(0, 1),
            )],
        )
    }

    /// Give a frame's `events` and `records` to the pane and return each
    /// message sent to the PTY.
    fn drive(
        binding_map: &BindingMap,
        snap: &TerminalSnapshot,
        rules: OptionRules,
        events: Vec<Event>,
        records: Vec<KeyRecord>,
    ) -> Vec<Vec<u8>> {
        let table = KeyIdentityTable::build(&events, SideModifiers::default(), records);
        drive_with_table(
            binding_map,
            snap,
            rules,
            &table,
            events,
            Modifiers::NONE,
            Vec::new(),
        )
        .0
    }

    /// [`drive`] with the pass's identity table built by the caller, the
    /// frame's final modifiers and the bound keys carried in; also returns
    /// the bound keys carried out.
    fn drive_with_table(
        binding_map: &BindingMap,
        snap: &TerminalSnapshot,
        rules: OptionRules,
        key_identities: &KeyIdentityTable,
        events: Vec<Event>,
        final_mods: Modifiers,
        bound_keys: Vec<PhysicalKey>,
    ) -> (Vec<Vec<u8>>, Vec<PhysicalKey>) {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut view_state = ViewState::new();
        let mut input_state = InputState::default();
        input_state.raw.events.extend(events);
        input_state.modifiers = final_mods;
        let result = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap,
            input_tx: &input_tx,
            view_state: &mut view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map,
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities,
            macos_option_as_alt: rules.policy,
            host_platform: rules.host_platform,
            primary_selection: PrimarySelectionPolicy::DISABLED,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                scroll_amount: 0.0,
                held_keys: HeldKeys::with_bound(bound_keys),
            },
        });
        let sent = input_rx
            .try_iter()
            .filter_map(|event| match event {
                InputEvent::Key(bytes) | InputEvent::KeyReport(bytes) => Some(bytes),
                _ => None,
            })
            .collect();
        (sent, result.carry.held_keys.bound_keys().to_vec())
    }

    /// The default rules for the host the tests run on.
    const HOST: OptionRules = OptionRules {
        host_platform: HostPlatform::CURRENT,
        policy: MacosOptionAsAlt::None,
    };

    #[test]
    fn the_snapshot_carries_1036_and_it_defaults_to_set() {
        use freminal_common::buffer_states::modes::meta_sends_escape::MetaSendsEscape;
        assert_eq!(
            snapshot_after(b"").meta_sends_escape,
            MetaSendsEscape::Set,
            "default"
        );
        assert_eq!(
            snapshot_after(b"\x1b[?1036l").meta_sends_escape,
            MetaSendsEscape::Reset
        );
        assert_eq!(
            snapshot_after(b"\x1b[?1036l\x1b[?1036h").meta_sends_escape,
            MetaSendsEscape::Set
        );
    }

    #[test]
    fn alt_b_sends_esc_b_while_1036_is_set_and_b_while_it_is_reset() {
        let (events, records) = typed_b("b", ALT, sides_for(ALT));
        assert_eq!(
            drive(
                &BindingMap::default(),
                &snapshot_after(b""),
                HOST,
                events.clone(),
                records.clone()
            ),
            vec![alt_typed(b"b")]
        );
        assert_eq!(
            drive(
                &BindingMap::default(),
                &snapshot_after(b"\x1b[?1036l"),
                HOST,
                events,
                records
            ),
            vec![b"b".to_vec()]
        );
    }

    /// The bytes sent for one `b` key that typed `b`, held with `recorded`
    /// sides under `rules`, while the window held `window_sides` before the
    /// frame and egui reported `egui_mods` on the key event.
    fn drive_recorded_text(
        rules: OptionRules,
        recorded: SideModifiers,
        window_sides: SideModifiers,
        egui_mods: Modifiers,
    ) -> Vec<Vec<u8>> {
        let (events, records) = typed_b("b", egui_mods, recorded);
        let table = KeyIdentityTable::build(&events, window_sides, records);
        drive_with_table(
            &BindingMap::default(),
            &snapshot_after(b""),
            rules,
            &table,
            events,
            Modifiers::NONE,
            Vec::new(),
        )
        .0
    }

    const MACOS_ALT_B: [(MacosOptionAsAlt, ModifierSide, &[u8]); 8] = [
        (MacosOptionAsAlt::None, ModifierSide::Left, b"b"),
        (MacosOptionAsAlt::None, ModifierSide::Right, b"b"),
        (MacosOptionAsAlt::Both, ModifierSide::Left, b"\x1bb"),
        (MacosOptionAsAlt::Both, ModifierSide::Right, b"\x1bb"),
        (MacosOptionAsAlt::Left, ModifierSide::Left, b"\x1bb"),
        (MacosOptionAsAlt::Left, ModifierSide::Right, b"b"),
        (MacosOptionAsAlt::Right, ModifierSide::Left, b"b"),
        (MacosOptionAsAlt::Right, ModifierSide::Right, b"\x1bb"),
    ];

    #[test]
    fn the_configured_policy_and_recorded_alt_side_reach_the_text_decision_on_macos() {
        for (policy, side, expected) in MACOS_ALT_B {
            let sent = drive_recorded_text(
                OptionRules {
                    host_platform: HostPlatform::MacOs,
                    policy,
                },
                alt_on(side),
                SideModifiers::default(),
                ALT,
            );
            assert_eq!(
                sent,
                vec![expected.to_vec()],
                "policy {policy:?}, recorded Alt side {side:?}"
            );
        }
    }

    #[test]
    fn other_platforms_ignore_the_policy_and_read_alt_from_the_recorded_sides() {
        // Off macOS the record's own state decides: Alt held in it is the
        // prefix whatever the policy or the side says, and no Alt in it is
        // plain text even when egui's modifiers still say Alt is held.
        for (policy, side, _) in MACOS_ALT_B {
            let rules = OptionRules {
                host_platform: HostPlatform::Other,
                policy,
            };
            assert_eq!(
                drive_recorded_text(rules, alt_on(side), SideModifiers::default(), ALT),
                vec![b"\x1bb".to_vec()],
                "policy {policy:?}, recorded Alt side {side:?}"
            );
            assert_eq!(
                drive_recorded_text(rules, SideModifiers::default(), alt_on(side), ALT),
                vec![b"b".to_vec()],
                "policy {policy:?}, no recorded Alt, window Alt side {side:?}"
            );
        }
    }

    /// The bytes sent for Option+B typed as `typed` (`∫` when Option
    /// composes, `b` when winit rewrote it) with Option on `side`, under
    /// `policy` and with `?1036` in the state `sequence` selects.
    fn macos_option_b(
        policy: MacosOptionAsAlt,
        side: ModifierSide,
        typed: &str,
        sequence: &[u8],
    ) -> Vec<Vec<u8>> {
        let events = vec![key_press(Key::B, ALT), text(typed)];
        let records = vec![record(
            PhysicalKey::Code(KeyCode::KeyB),
            "b",
            typed,
            alt_on(side),
            emitted_at(0, 1),
        )];
        drive(
            &BindingMap::default(),
            &snapshot_after(sequence),
            OptionRules {
                host_platform: HostPlatform::MacOs,
                policy,
            },
            events,
            records,
        )
    }

    #[test]
    fn option_text_on_macos_is_plain_under_the_default_policy_whatever_1036_says() {
        for sequence in [&b""[..], b"\x1b[?1036l"] {
            for typed in ["\u{222b}", "b"] {
                for side in [
                    ModifierSide::Left,
                    ModifierSide::Right,
                    ModifierSide::Both,
                    ModifierSide::Unknown,
                ] {
                    assert_eq!(
                        macos_option_b(MacosOptionAsAlt::None, side, typed, sequence),
                        vec![typed.as_bytes().to_vec()],
                        "{typed:?} {side:?} {sequence:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn right_option_under_left_policy_sends_the_composed_text() {
        assert_eq!(
            macos_option_b(MacosOptionAsAlt::Left, ModifierSide::Right, "\u{222b}", b""),
            vec!["\u{222b}".as_bytes().to_vec()]
        );
    }

    #[test]
    fn left_option_under_right_policy_sends_the_composed_text() {
        assert_eq!(
            macos_option_b(MacosOptionAsAlt::Right, ModifierSide::Left, "\u{222b}", b""),
            vec!["\u{222b}".as_bytes().to_vec()]
        );
    }

    #[test]
    fn macos_reads_the_side_from_the_texts_own_record_not_the_window_state() {
        let left_policy = OptionRules {
            host_platform: HostPlatform::MacOs,
            policy: MacosOptionAsAlt::Left,
        };
        // The window was holding the right Option before the frame, but this
        // text's record says the left one: the record decides.
        assert_eq!(
            drive_recorded_text(
                left_policy,
                alt_on(ModifierSide::Left),
                alt_on(ModifierSide::Right),
                ALT
            ),
            vec![b"\x1bb".to_vec()]
        );
        // And the other way round.
        assert_eq!(
            drive_recorded_text(
                left_policy,
                alt_on(ModifierSide::Right),
                alt_on(ModifierSide::Left),
                ALT
            ),
            vec![b"b".to_vec()]
        );
    }

    #[test]
    fn macos_text_is_plain_when_the_record_says_option_is_not_held_whatever_egui_says() {
        // egui's key event still says Alt, but the record has no Option
        // held: the text is plain.
        let rules = OptionRules {
            host_platform: HostPlatform::MacOs,
            policy: MacosOptionAsAlt::Both,
        };
        assert_eq!(
            drive_recorded_text(
                rules,
                SideModifiers::default(),
                alt_on(ModifierSide::Left),
                ALT
            ),
            vec![b"b".to_vec()]
        );
    }

    #[test]
    fn macos_text_is_prefixed_from_the_record_even_when_egui_reports_no_alt() {
        let rules = OptionRules {
            host_platform: HostPlatform::MacOs,
            policy: MacosOptionAsAlt::Both,
        };
        assert_eq!(
            drive_recorded_text(
                rules,
                alt_on(ModifierSide::Left),
                SideModifiers::default(),
                Modifiers::NONE
            ),
            vec![b"\x1bb".to_vec()]
        );
    }

    #[test]
    fn macos_command_or_control_in_the_record_keeps_that_modifier_and_drops_the_option() {
        let rules = OptionRules {
            host_platform: HostPlatform::MacOs,
            policy: MacosOptionAsAlt::Both,
        };
        let with_command = SideModifiers {
            super_key: ModifierSide::Left,
            ..alt_on(ModifierSide::Left)
        };
        let with_control = SideModifiers {
            control: ModifierSide::Left,
            ..alt_on(ModifierSide::Left)
        };
        // Option composed the text, so it is not reported. Command and
        // Control are not composing modifiers on macOS: they stay held, and
        // the key is encoded with them (Control+B is the control code).
        assert_eq!(
            drive_recorded_text(rules, with_command, SideModifiers::default(), ALT),
            vec![b"\x1b[98;9u".to_vec()],
            "{with_command:?}"
        );
        assert_eq!(
            drive_recorded_text(rules, with_control, SideModifiers::default(), ALT),
            vec![b"\x02".to_vec()],
            "{with_control:?}"
        );
    }

    #[test]
    fn macos_control_and_option_with_printable_text_is_the_control_encoding_of_the_key() {
        // Control+Option with text `@` on the `q` key (the shape an AltGr
        // chord has on Windows). On macOS Option composes and is dropped,
        // but Control does not compose: it stays, and the key `q` is
        // encoded with it, whatever the text says.
        let rules = OptionRules {
            host_platform: HostPlatform::MacOs,
            policy: MacosOptionAsAlt::Both,
        };
        let ctrl_alt = SideModifiers {
            control: ModifierSide::Left,
            ..alt_on(ModifierSide::Left)
        };
        let events = vec![
            key_press(
                Key::Q,
                Modifiers {
                    ctrl: true,
                    alt: true,
                    ..Modifiers::NONE
                },
            ),
            text("@"),
        ];
        let records = vec![record(
            PhysicalKey::Code(KeyCode::KeyQ),
            "q",
            "@",
            ctrl_alt,
            emitted_at(0, 1),
        )];
        assert_eq!(
            drive(
                &BindingMap::default(),
                &snapshot_after(b""),
                rules,
                events,
                records
            ),
            vec![b"\x11".to_vec()]
        );
    }

    #[test]
    fn a_records_text_is_consumed_with_its_key_so_the_keystroke_is_sent_once() {
        let (events, records) = typed_b("b", ALT, sides_for(ALT));
        assert_eq!(
            drive(
                &BindingMap::default(),
                &snapshot_after(b""),
                HOST,
                events,
                records
            ),
            vec![alt_typed(b"b")]
        );
    }

    fn alt_b_bound_to_next_tab() -> BindingMap {
        let mut map = BindingMap::default();
        let _ = map.bind(
            KeyCombo::new(
                BindingKey::B,
                BindingModifiers {
                    alt: true,
                    ..BindingModifiers::NONE
                },
            ),
            KeyAction::NextTab,
        );
        map
    }

    #[test]
    fn a_bound_alt_letter_does_not_leak_its_text_to_the_pty() {
        let (events, records) = typed_b("b", ALT, sides_for(ALT));
        assert_eq!(
            drive(
                &alt_b_bound_to_next_tab(),
                &snapshot_after(b""),
                HOST,
                events,
                records
            ),
            Vec::<Vec<u8>>::new()
        );
    }

    #[test]
    fn a_bound_alt_letter_suppresses_only_its_own_text() {
        // The bound press's text is dropped; the next keystroke is typed as usual.
        // Zooming leaves the keyboard with the pane.
        let mut alt_b_bound_to_zoom_in = BindingMap::default();
        let _ = alt_b_bound_to_zoom_in.bind(
            KeyCombo::new(
                BindingKey::B,
                BindingModifiers {
                    ctrl: false,
                    shift: false,
                    alt: true,
                },
            ),
            KeyAction::ZoomIn,
        );
        let events = vec![
            key_press(Key::B, ALT),
            text("b"),
            key_press(Key::C, ALT),
            text("c"),
        ];
        let records = vec![
            record(
                PhysicalKey::Code(KeyCode::KeyB),
                "b",
                "b",
                sides_for(ALT),
                emitted_at(0, 1),
            ),
            record(
                PhysicalKey::Code(KeyCode::KeyC),
                "c",
                "c",
                sides_for(ALT),
                emitted_at(2, 3),
            ),
        ];
        assert_eq!(
            drive(
                &alt_b_bound_to_zoom_in,
                &snapshot_after(b""),
                HOST,
                events,
                records
            ),
            vec![alt_typed(b"c")]
        );
    }

    #[test]
    fn an_unbound_alt_letter_still_sends_esc_letter() {
        let events = vec![key_press(Key::C, ALT), text("c")];
        let records = vec![record(
            PhysicalKey::Code(KeyCode::KeyC),
            "c",
            "c",
            sides_for(ALT),
            emitted_at(0, 1),
        )];
        assert_eq!(
            drive(
                &alt_b_bound_to_next_tab(),
                &snapshot_after(b""),
                HOST,
                events,
                records
            ),
            vec![alt_typed(b"c")]
        );
    }

    #[test]
    fn text_without_alt_is_plain() {
        let (events, records) = typed_b("b", Modifiers::NONE, SideModifiers::default());
        assert_eq!(
            drive(
                &BindingMap::default(),
                &snapshot_after(b""),
                HOST,
                events,
                records
            ),
            vec![b"b".to_vec()]
        );
        // Text with no key and no record at all is typed as it is.
        assert_eq!(
            drive(
                &BindingMap::default(),
                &snapshot_after(b""),
                HOST,
                vec![text("b")],
                Vec::new()
            ),
            vec![b"b".to_vec()]
        );
    }

    /// One press of a key that types `é`, with Alt held, on a host with
    /// `physical` as the physical key.
    fn alt_e_acute(physical: PhysicalKey) -> (Vec<Event>, Vec<KeyRecord>) {
        (
            vec![key_press(Key::Num2, ALT), text("\u{e9}")],
            vec![record(
                physical,
                "\u{e9}",
                "\u{e9}",
                sides_for(ALT),
                emitted_at(0, 1),
            )],
        )
    }

    #[test]
    fn alt_text_with_no_ascii_base_key_is_one_csi_u_key() {
        // The physical key has no US counterpart, so the key is `é` itself.
        let (events, records) = alt_e_acute(PhysicalKey::Unidentified(NativeKeyCode::Unidentified));
        let rules = OptionRules {
            host_platform: HostPlatform::Other,
            policy: MacosOptionAsAlt::None,
        };
        assert_eq!(
            drive(
                &BindingMap::default(),
                &snapshot_after(b""),
                rules,
                events,
                records
            ),
            vec![b"\x1b[233;3u".to_vec()]
        );
    }

    #[test]
    fn alt_text_with_an_ascii_base_key_is_that_key_with_the_escape_prefix() {
        // On a French layout `é` sits where the US layout has `2`.
        let (events, records) = alt_e_acute(PhysicalKey::Code(KeyCode::Digit2));
        let rules = OptionRules {
            host_platform: HostPlatform::Other,
            policy: MacosOptionAsAlt::None,
        };
        assert_eq!(
            drive(
                &BindingMap::default(),
                &snapshot_after(b""),
                rules,
                events,
                records
            ),
            vec![b"\x1b2".to_vec()]
        );
    }

    #[test]
    fn kitty_flags_report_alt_text_as_a_modified_key() {
        for flags in [1_u32, 2, 8, 1 | 2 | 8] {
            let mut snap = snapshot_after(b"");
            snap.kitty_keyboard_flags = flags;
            let (events, records) = typed_b("b", ALT, sides_for(ALT));
            let rules = OptionRules {
                host_platform: HostPlatform::Other,
                policy: MacosOptionAsAlt::None,
            };
            assert_eq!(
                drive(&BindingMap::default(), &snap, rules, events, records),
                vec![b"\x1b[98;3u".to_vec()],
                "kitty flags {flags}"
            );
        }
    }

    #[test]
    fn altgr_as_ctrl_alt_is_never_prefixed() {
        let ctrl_alt = Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::NONE
        };
        // AltGr+Q types `@` on a German layout and arrives as Ctrl+Alt.
        let events = vec![key_press(Key::Q, ctrl_alt), text("@")];
        let records = vec![record(
            PhysicalKey::Code(KeyCode::KeyQ),
            "q",
            "@",
            sides_for(ctrl_alt),
            emitted_at(0, 1),
        )];
        let rules = OptionRules {
            host_platform: HostPlatform::Windows,
            policy: MacosOptionAsAlt::None,
        };
        assert_eq!(
            drive(
                &BindingMap::default(),
                &snapshot_after(b""),
                rules,
                events,
                records
            ),
            vec![b"@".to_vec()]
        );
    }

    #[test]
    fn alt_prefixed_bracket_is_not_an_introducer_in_either_c1_mode() {
        for select_mode in [&b"\x1b F"[..], b"\x1b G"] {
            let snap = snapshot_after(select_mode);
            for (key, code, ch, mods) in [
                (Key::OpenBracket, KeyCode::BracketLeft, "[", ALT),
                (Key::O, KeyCode::KeyO, "O", Modifiers { shift: true, ..ALT }),
            ] {
                let events = vec![key_press(key, mods), text(ch)];
                let records = vec![record(
                    PhysicalKey::Code(code),
                    &ch.to_lowercase(),
                    ch,
                    sides_for(mods),
                    emitted_at(0, 1),
                )];
                let rules = OptionRules {
                    host_platform: HostPlatform::Other,
                    policy: MacosOptionAsAlt::None,
                };
                assert_eq!(
                    drive(&BindingMap::default(), &snap, rules, events, records),
                    vec![[b"\x1b", ch.as_bytes()].concat()],
                    "{select_mode:?} Alt+{ch}"
                );
            }
        }
    }

    #[test]
    fn a_records_own_sides_decide_not_the_frames_final_modifiers() {
        // Alt+B and its text, then Alt released within the same frame: the
        // key was pressed with Alt held.
        let (events, records) = typed_b("b", ALT, sides_for(ALT));
        let table = KeyIdentityTable::build(&events, SideModifiers::default(), records);
        let (sent, _) = drive_with_table(
            &BindingMap::default(),
            &snapshot_after(b""),
            HOST,
            &table,
            events,
            Modifiers::NONE,
            Vec::new(),
        );
        assert_eq!(sent, vec![alt_typed(b"b")]);

        // A plain `b`, then Alt pressed later in the frame: it was typed
        // without Alt.
        let (events, records) = typed_b("b", Modifiers::NONE, SideModifiers::default());
        let table = KeyIdentityTable::build(&events, SideModifiers::default(), records);
        let (sent, _) = drive_with_table(
            &BindingMap::default(),
            &snapshot_after(b""),
            HOST,
            &table,
            events,
            ALT,
            Vec::new(),
        );
        assert_eq!(sent, vec![b"b".to_vec()]);
    }

    /// A release of the `b` key as the window records it, produced by the
    /// event at index 0.
    fn release_of_b() -> (Vec<Event>, Vec<KeyRecord>) {
        let release = Event::Key {
            key: Key::B,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: ALT,
        };
        let mut record = record(
            PhysicalKey::Code(KeyCode::KeyB),
            "b",
            "b",
            sides_for(ALT),
            EmittedEvents {
                key: Some(EventIndex::new(0)),
                ..EmittedEvents::default()
            },
        );
        record.transition = KeyTransition::Release;
        record.text = None;
        (vec![release], vec![record])
    }

    #[test]
    fn a_bound_key_is_carried_to_the_next_frame_so_its_release_is_not_sent() {
        // Report event types: a release of an unbound key is sent.
        let mut snap = snapshot_after(b"");
        snap.kitty_keyboard_flags = 2 | 8;
        let map = alt_b_bound_to_next_tab();

        let (events, records) = typed_b("b", ALT, sides_for(ALT));
        let table = KeyIdentityTable::build(&events, SideModifiers::default(), records);
        let (sent, bound) = drive_with_table(&map, &snap, HOST, &table, events, ALT, Vec::new());
        assert_eq!(sent, Vec::<Vec<u8>>::new(), "the press is a binding");
        assert_eq!(bound, vec![PhysicalKey::Code(KeyCode::KeyB)]);

        let (events, records) = release_of_b();
        let table = KeyIdentityTable::build(&events, SideModifiers::default(), records);
        let (sent, bound_after) =
            drive_with_table(&map, &snap, HOST, &table, events.clone(), ALT, bound);
        assert_eq!(sent, Vec::<Vec<u8>>::new(), "the bound key's release");
        assert_eq!(
            bound_after,
            Vec::<PhysicalKey>::new(),
            "the release forgets the key"
        );

        // With nothing carried the same release is a key event the
        // application asked for.
        let records = release_of_b().1;
        let table = KeyIdentityTable::build(&events, SideModifiers::default(), records);
        let (sent, _) = drive_with_table(&map, &snap, HOST, &table, events, ALT, Vec::new());
        assert_eq!(sent.len(), 1, "an unbound release is sent");
    }

    #[test]
    fn losing_focus_forgets_the_bound_keys() {
        let events = vec![Event::WindowFocused(false)];
        let (sent, bound) = drive_with_table(
            &BindingMap::default(),
            &snapshot_after(b""),
            HOST,
            &KeyIdentityTable::default(),
            events,
            Modifiers::NONE,
            vec![PhysicalKey::Code(KeyCode::KeyB)],
        );
        assert_eq!(sent, Vec::<Vec<u8>>::new());
        assert_eq!(bound, Vec::<PhysicalKey>::new());
    }

    #[test]
    fn bound_keys_pass_through_a_frame_with_no_events() {
        let (sent, bound) = drive_with_table(
            &BindingMap::default(),
            &snapshot_after(b""),
            HOST,
            &KeyIdentityTable::default(),
            Vec::new(),
            Modifiers::NONE,
            vec![PhysicalKey::Code(KeyCode::KeyB)],
        );
        assert_eq!(sent, Vec::<Vec<u8>>::new());
        assert_eq!(bound, vec![PhysicalKey::Code(KeyCode::KeyB)]);
    }
}

/// Mouse reports are not key events, so they reach the PTY as
/// the exact report bytes whatever the kitty keyboard flags are. Under flag 8
/// (report all keys as escape codes) the key encoder would otherwise turn each
/// byte of a report into its own `CSI u`.
#[cfg(test)]
mod mouse_report_raw_path_tests {
    use super::*;
    use crate::gui::mouse::FreminalMousePosition;
    use freminal_common::buffer_states::modes::{decckm::Decckm, mouse::MouseEncoding};

    /// The flag combinations that make the key encoder rewrite plain bytes:
    /// 8 alone, and 8 with press/repeat/release event types (1 | 2 | 8).
    const REPORT_ALL_KEYS_FLAGS: [u32; 2] = [8, 1 | 2 | 8];

    fn snapshot(encoding: MouseEncoding, kitty_flags: u32) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = MouseTrack::XtMseAny;
        snap.mouse_encoding = encoding;
        snap.kitty_keyboard_flags = kitty_flags;
        snap.term_width = 80;
        snap.term_height = 24;
        snap.total_rows = 24;
        snap
    }

    /// Cell (4, 2) at 8x16 px cells, aimed at its centre.
    const CELL_4_2: egui::Pos2 = egui::pos2(36.0, 40.0);

    fn drive(snap: &TerminalSnapshot, events: Vec<Event>, carry: InputCarryState) -> Vec<Vec<u8>> {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut view_state = ViewState::new();
        let mut input_state = InputState::default();
        input_state.raw.events.extend(events);
        let binding_map = BindingMap::default();
        let _ = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap,
            input_tx: &input_tx,
            view_state: &mut view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: PrimarySelectionPolicy::DISABLED,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry,
        });
        input_rx
            .try_iter()
            .map(|event| match event {
                InputEvent::PointerInput(bytes) => bytes,
                other => panic!("unexpected input event: {other:?}"),
            })
            .collect()
    }

    fn fresh_carry() -> InputCarryState {
        InputCarryState {
            last_reported_mouse_pos: None,
            scroll_amount: 0.0,
            held_keys: HeldKeys::default(),
        }
    }

    fn button(pressed: bool) -> Event {
        Event::PointerButton {
            pos: CELL_4_2,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        }
    }

    #[test]
    fn click_and_release_reports_are_sent_raw_under_report_all_keys() {
        for flags in REPORT_ALL_KEYS_FLAGS {
            for (encoding, press, release) in [
                (
                    MouseEncoding::Sgr,
                    &b"\x1b[<0;5;3M"[..],
                    &b"\x1b[<0;5;3m"[..],
                ),
                (MouseEncoding::X11, b"\x1b[M %#", b"\x1b[M#%#"),
            ] {
                let snap = snapshot(encoding.clone(), flags);
                assert_eq!(
                    drive(&snap, vec![button(true)], fresh_carry()),
                    vec![press.to_vec()],
                    "press, kitty flags {flags}, {encoding:?}"
                );
                // A release is reported only after the press it ends.
                assert_eq!(
                    drive(&snap, vec![button(true), button(false)], fresh_carry()),
                    vec![press.to_vec(), release.to_vec()],
                    "press and release, kitty flags {flags}, {encoding:?}"
                );
            }
        }
    }

    #[test]
    fn wheel_reports_are_sent_raw_under_report_all_keys() {
        for flags in REPORT_ALL_KEYS_FLAGS {
            for (encoding, expected) in [
                (MouseEncoding::Sgr, &b"\x1b[<64;5;3M"[..]),
                (MouseEncoding::X11, b"\x1b[M`%#"),
            ] {
                let snap = snapshot(encoding.clone(), flags);
                let carry = InputCarryState {
                    last_reported_mouse_pos: Some(PreviousMouseState::new(
                        PointerButton::Primary,
                        false,
                        FreminalMousePosition::new(4, 2),
                        Modifiers::default(),
                    )),
                    ..fresh_carry()
                };
                let wheel = Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, 16.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: Modifiers::default(),
                };
                assert_eq!(
                    drive(&snap, vec![wheel], carry),
                    vec![expected.to_vec()],
                    "wheel, kitty flags {flags}, {encoding:?}"
                );
            }
        }
    }

    /// The alternate-screen wheel-to-arrow conversion sends cursor KEYS, so
    /// it stays on the key encoder: it honours application cursor-key mode and
    /// the kitty keyboard flags.
    #[test]
    fn alternate_scroll_arrows_still_go_through_the_key_encoder() {
        let mut snap = snapshot(MouseEncoding::Sgr, 0);
        snap.mouse_tracking = MouseTrack::NoTracking;
        snap.alternate_scroll = AlternateScroll::Enabled;
        snap.active_screen = BufferType::Alternate;
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut view_state = ViewState::new();

        // Wheel up is Up, wheel down is Down.
        handle_scroll_fallback(16.0, 16.0, &snap, &input_tx, &mut view_state);
        handle_scroll_fallback(-16.0, 16.0, &snap, &input_tx, &mut view_state);
        snap.cursor_key_app_mode = Decckm::Application;
        handle_scroll_fallback(16.0, 16.0, &snap, &input_tx, &mut view_state);
        // Under kitty flag 1 the cursor keys are `CSI`, never `SS3`, whatever
        // DECCKM says.
        snap.kitty_keyboard_flags = 1;
        handle_scroll_fallback(16.0, 16.0, &snap, &input_tx, &mut view_state);

        let sent: Vec<Vec<u8>> = input_rx
            .try_iter()
            .map(|event| match event {
                InputEvent::PointerInput(bytes) => bytes,
                other => panic!("unexpected input event: {other:?}"),
            })
            .collect();
        assert_eq!(
            sent,
            vec![
                b"\x1b[A".to_vec(),
                b"\x1b[B".to_vec(),
                b"\x1bOA".to_vec(),
                b"\x1b[A".to_vec()
            ]
        );
    }
}

/// `?1007`: whether the wheel becomes arrow keys on the alternate screen.
#[cfg(test)]
mod alternate_scroll_gate_tests {
    use super::*;
    use freminal_common::buffer_states::modes::mouse::{MouseEncoding, MouseTrack};

    fn wheel_sent(snap: &TerminalSnapshot) -> (Vec<Vec<u8>>, Vec<InputEvent>) {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut view_state = ViewState::new();
        handle_scroll_fallback(16.0, 16.0, snap, &input_tx, &mut view_state);
        let mut arrows = Vec::new();
        let mut others = Vec::new();
        for event in input_rx.try_iter() {
            match event {
                InputEvent::PointerInput(bytes) => arrows.push(bytes),
                other => others.push(other),
            }
        }
        (arrows, others)
    }

    fn snap_on(screen: BufferType, mode: AlternateScroll) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = MouseTrack::NoTracking;
        snap.mouse_encoding = MouseEncoding::Sgr;
        snap.active_screen = screen;
        snap.alternate_scroll = mode;
        snap
    }

    #[test]
    fn a_reset_mode_ignores_the_wheel_on_the_alternate_screen() {
        let snap = snap_on(BufferType::Alternate, AlternateScroll::Disabled);
        let (arrows, others) = wheel_sent(&snap);
        assert!(arrows.is_empty(), "no arrows: {arrows:?}");
        assert!(others.is_empty(), "no scroll request: {others:?}");
    }

    #[test]
    fn a_set_mode_turns_the_wheel_into_arrows_on_the_alternate_screen() {
        let snap = snap_on(BufferType::Alternate, AlternateScroll::Enabled);
        let (arrows, others) = wheel_sent(&snap);
        assert_eq!(arrows, vec![b"\x1b[A".to_vec()]);
        assert!(others.is_empty());
    }

    #[test]
    fn the_default_snapshot_translates_the_wheel() {
        let snap = TerminalSnapshot::empty();
        assert_eq!(snap.alternate_scroll, AlternateScroll::Enabled);
    }

    #[test]
    fn the_primary_screen_scrolls_whatever_the_mode_says() {
        for mode in [AlternateScroll::Enabled, AlternateScroll::Disabled] {
            let mut snap = snap_on(BufferType::Primary, mode);
            // 100 rows on a 24-row screen: 76 rows of scrollback.
            snap.total_rows = 100;
            snap.term_height = 24;
            snap.max_scroll_offset = 76;
            let (arrows, others) = wheel_sent(&snap);
            assert!(
                arrows.is_empty(),
                "{mode:?}: the primary screen sends no arrows"
            );
            // One wheel tick is three lines up: the top row of the view is
            // 100 - 24 - 3 = 73 rows below the oldest.
            let [InputEvent::ScrollView { target, extra_rows }] = others.as_slice() else {
                panic!("{mode:?}: expected one ScrollView, got {others:?}");
            };
            assert_eq!(*extra_rows, 0, "{mode:?}");
            assert_eq!(
                *target,
                ScrollTarget::TopRow {
                    row: snap.row_base.saturating_add(73),
                    numbered_in: snap.reflow_latest,
                    history: snap.history_epoch,
                },
                "{mode:?}"
            );
        }
    }
}

/// Selection endpoints, the last click, the context-menu cell and
/// the copy requests built from them are stable logical rows, converted from
/// screen coordinates at the `snap.row_base` seam.
#[cfg(test)]
mod logical_row_seam_tests {
    use super::*;
    use freminal_common::buffer_states::command_block::CommandBlock;
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_common::buffer_states::modes::mouse::{MouseEncoding, MouseTrack};
    use std::time::SystemTime;

    /// A 24-row snapshot with no scrollback (`visible_window_start == 0`, so
    /// screen row `r` is retained index `r`) whose oldest row is numbered
    /// `row_base` -- the state of a buffer that has evicted `row_base` rows.
    fn snapshot_at_base(row_base: u64) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = MouseTrack::NoTracking;
        snap.mouse_encoding = MouseEncoding::Sgr;
        snap.term_width = 80;
        snap.term_height = 24;
        snap.total_rows = 24;
        snap.row_base = RowNumber::new(row_base);
        snap
    }

    /// Cell `(col, row)` at 8x16 px cells, aimed at its centre.
    fn cell_centre(col: u16, row: u16) -> egui::Pos2 {
        egui::pos2(
            f32::from(col).mul_add(8.0, 4.0),
            f32::from(row).mul_add(16.0, 8.0),
        )
    }

    fn drive(
        snap: &TerminalSnapshot,
        view_state: &mut ViewState,
        events: Vec<Event>,
    ) -> Vec<InputEvent> {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut input_state = InputState::default();
        input_state.raw.events.extend(events);
        let binding_map = BindingMap::default();
        let _ = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap,
            input_tx: &input_tx,
            view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: PrimarySelectionPolicy::DISABLED,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                scroll_amount: 0.0,
                held_keys: HeldKeys::default(),
            },
        });
        input_rx.try_iter().collect()
    }

    fn press(button: PointerButton, pos: egui::Pos2) -> Event {
        Event::PointerButton {
            pos,
            button,
            pressed: true,
            modifiers: Modifiers::default(),
        }
    }

    fn logical(col: usize, row: u64) -> LogicalCell {
        LogicalCell {
            col,
            row: RowNumber::new(row),
        }
    }

    #[test]
    fn primary_press_stores_selection_and_click_as_logical_rows() {
        // Screen row 5 of a window whose oldest row is numbered 100.
        let snap = snapshot_at_base(100);
        let mut vs = ViewState::new();
        let _ = drive(
            &snap,
            &mut vs,
            vec![press(PointerButton::Primary, cell_centre(3, 5))],
        );

        assert_eq!(vs.selection.anchor, Some(logical(3, 105)));
        assert_eq!(vs.selection.end, Some(logical(3, 105)));
        assert_eq!(vs.last_click_pos, Some(logical(3, 105)));
        assert!(vs.selection.is_selecting);
    }

    #[test]
    fn secondary_press_stores_the_context_menu_cell_as_a_logical_row() {
        let snap = snapshot_at_base(250);
        let mut vs = ViewState::new();
        let _ = drive(
            &snap,
            &mut vs,
            vec![press(PointerButton::Secondary, cell_centre(10, 7))],
        );

        assert_eq!(vs.context_menu_cell, Some(logical(10, 257)));
    }

    #[test]
    fn drag_extends_the_selection_to_a_logical_row() {
        let snap = snapshot_at_base(100);
        let mut vs = ViewState::new();
        let _ = drive(
            &snap,
            &mut vs,
            vec![
                press(PointerButton::Primary, cell_centre(2, 4)),
                Event::PointerMoved(cell_centre(9, 8)),
            ],
        );

        assert_eq!(vs.selection.anchor, Some(logical(2, 104)));
        assert_eq!(vs.selection.end, Some(logical(9, 108)));
    }

    /// A click stays "the same cell" for multi-click detection however far
    /// the window has slid between the clicks, because both are numbered in
    /// the same stable space. Under retained indices a second click on the
    /// same text after an eviction would land one row away -- still within
    /// the one-cell tolerance by luck -- but two rows of eviction would not.
    #[test]
    fn double_click_on_the_same_text_survives_eviction_between_clicks() {
        let mut vs = ViewState::new();
        // First click on text at logical row 105 (window base 100).
        let first = snapshot_at_base(100);
        let _ = drive(
            &first,
            &mut vs,
            vec![press(PointerButton::Primary, cell_centre(3, 5))],
        );
        assert_eq!(vs.click_count, 1);
        // Release so the next press is not swallowed by "clear selection".
        vs.selection.clear();

        // Three rows evicted: the same text is now on screen row 2.
        let second = snapshot_at_base(103);
        let _ = drive(
            &second,
            &mut vs,
            vec![press(PointerButton::Primary, cell_centre(3, 2))],
        );
        assert_eq!(
            vs.click_count, 2,
            "a click on the same logical cell is a double click"
        );
        assert_eq!(vs.last_click_pos, Some(logical(3, 105)));
    }

    /// The copy request carries logical rows, so the PTY thread extracts the
    /// same text whichever snapshot the GUI formed it from.
    #[test]
    fn copy_requests_the_selection_by_logical_rows() {
        let mut vs = ViewState::new();
        vs.selection.anchor = Some(logical(1, 105));
        vs.selection.end = Some(logical(6, 107));
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut deferred = Vec::new();

        // Whatever the snapshot's base, the request is the stored numbers.
        for base in [100, 104] {
            dispatch_binding_action(
                KeyAction::Copy,
                &mut vs,
                &tx,
                &snapshot_at_base(base),
                PaneLife::Running,
                &mut deferred,
            );
            let sent: Vec<InputEvent> = rx.try_iter().collect();
            assert!(
                matches!(
                    sent.as_slice(),
                    [InputEvent::ExtractSelection {
                        start_row,
                        start_col: 1,
                        end_row,
                        end_col: 6,
                        shape: SelectionShape::Linear,
                        ..
                    }] if *start_row == RowNumber::new(105) && *end_row == RowNumber::new(107)
                ),
                "base {base}: unexpected request {sent:?}"
            );
        }
        // The request is registered as in flight; nothing waited for a reply.
        assert!(vs.copy_request.is_in_flight());
    }

    /// The bound reset key asks the pane's PTY consumer for a reset and does
    /// nothing else: no deferred action, no other event, no local view change.
    #[test]
    fn reset_terminal_sends_only_the_reset_event() {
        let mut vs = ViewState::new();
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut deferred = Vec::new();

        dispatch_binding_action(
            KeyAction::ResetTerminal,
            &mut vs,
            &tx,
            &snapshot_at_base(100),
            PaneLife::Running,
            &mut deferred,
        );

        let sent: Vec<InputEvent> = rx.try_iter().collect();
        assert!(
            matches!(sent.as_slice(), [InputEvent::ResetTerminal]),
            "unexpected events {sent:?}"
        );
        assert!(
            deferred.is_empty(),
            "the reset is handled at the input layer"
        );
    }

    /// A reset key on a pane whose program has exited sends nothing and
    /// returns the refusal; a running pane returns none.
    #[test]
    fn reset_terminal_on_an_ended_pane_returns_the_refusal_and_sends_nothing() {
        for (life, expected_refusal, expected_events) in [
            (PaneLife::Running, ResetRefusal::NotRefused, 1),
            (PaneLife::Held, ResetRefusal::PaneHeld, 0),
            (PaneLife::CloseRequested, ResetRefusal::PaneHeld, 0),
        ] {
            let mut vs = ViewState::new();
            let (tx, rx) = crossbeam_channel::unbounded();
            let mut deferred = Vec::new();

            let refusal = dispatch_binding_action(
                KeyAction::ResetTerminal,
                &mut vs,
                &tx,
                &snapshot_at_base(100),
                life,
                &mut deferred,
            );

            assert_eq!(refusal, expected_refusal, "{life:?}");
            assert_eq!(rx.try_iter().count(), expected_events, "{life:?}");
            assert!(deferred.is_empty(), "{life:?}: never deferred");
        }
    }

    /// A finished command block over rows 102 to 106.
    fn finished_block() -> CommandBlock {
        CommandBlock {
            id: CommandBlockId::next(),
            key: MarkerKey::freminal("t"),
            prompt_start_row: RowNumber::new(102),
            command_start_row: Some(RowNumber::new(102)),
            output_start_row: Some(RowNumber::new(103)),
            end_row: Some(RowNumber::new(106)),
            exit_code: Some(0),
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: Some(SystemTime::UNIX_EPOCH),
            finished_at: Some(SystemTime::UNIX_EPOCH),
            verdict: freminal_common::buffer_states::command_block::FinishVerdict::FromExitCode,
        }
    }

    /// The actions decided from the pane that apply in this state. For every
    /// one that does not, dispatching it must change and send nothing.
    fn applying(
        view_state: &mut ViewState,
        snap: &TerminalSnapshot,
        life: PaneLife,
    ) -> Vec<KeyAction> {
        let mut applying = Vec::new();
        for &decided in PaneDecidedAction::ALL {
            let action = decided.action();
            if pane_action_applicability(decided, view_state, view_state.scroll_offset, snap, life)
                == ActionApplicability::Applies
            {
                applying.push(action);
                continue;
            }
            let offset_before = view_state.scroll_offset;
            let folded_before = view_state.folded_blocks.clone();
            let (tx, rx) = crossbeam_channel::unbounded();
            // The search and command jumps run in the GUI layer; this is what
            // they do there.
            match action {
                KeyAction::SearchNext => view_state.search_state.next_match(),
                KeyAction::SearchPrev => view_state.search_state.prev_match(),
                KeyAction::PrevCommand | KeyAction::NextCommand => {
                    let jump = if action == KeyAction::PrevCommand {
                        crate::gui::search::jump_to_prev_command
                    } else {
                        crate::gui::search::jump_to_next_command
                    };
                    if let Some(offset) = jump(view_state, snap) {
                        tx.send(scroll_event(snap, &view_state.folded_blocks, offset))
                            .unwrap_or_else(|e| panic!("send: {e}"));
                    }
                }
                _ => {
                    dispatch_binding_action(action, view_state, &tx, snap, life, &mut Vec::new());
                }
            }
            if matches!(action, KeyAction::SearchNext | KeyAction::SearchPrev) {
                crate::gui::search::scroll_to_match_and_send(view_state, snap, &tx);
            }
            // Fold All and Unfold All re-send the scroll window whatever is
            // folded; the window is the one already in effect.
            let sent = rx.try_iter().count();
            assert_eq!(
                sent,
                usize::from(matches!(action, KeyAction::FoldAll | KeyAction::UnfoldAll)),
                "{action:?}"
            );
            assert_eq!(view_state.scroll_offset, offset_before, "{action:?}");
            // Fold All also records finished blocks that draw no fold, so what
            // must stay as it was is what is drawn.
            let drawn = |folded| compute_fold_ranges(&snap.command_blocks, snap.row_base, folded);
            assert_eq!(
                drawn(&view_state.folded_blocks),
                drawn(&folded_before),
                "{action:?}"
            );
            if action != KeyAction::FoldAll {
                assert_eq!(view_state.folded_blocks, folded_before, "{action:?}");
            }
            assert!(!view_state.copy_request.is_in_flight(), "{action:?}");
        }
        applying
    }

    #[test]
    fn with_nothing_to_act_on_only_a_reset_applies_and_not_once_the_program_ended() {
        let mut snap = snapshot_at_base(100);
        snap.max_scroll_offset = 0;
        let mut vs = ViewState::new();
        assert_eq!(
            applying(&mut vs, &snap, PaneLife::Running),
            [KeyAction::ResetTerminal]
        );
        assert_eq!(applying(&mut vs, &snap, PaneLife::Held), []);
    }

    #[test]
    fn scroll_actions_apply_in_the_directions_the_view_can_move() {
        let up = [
            KeyAction::ScrollPageUp,
            KeyAction::ScrollLineUp,
            KeyAction::ScrollToTop,
        ];
        let down = [
            KeyAction::ScrollPageDown,
            KeyAction::ScrollLineDown,
            KeyAction::ScrollToBottom,
        ];
        let mut snap = snapshot_at_base(100);
        snap.max_scroll_offset = 50;
        for (offset, can_go_up, can_go_down) in
            [(0, true, false), (20, true, true), (50, false, true)]
        {
            let mut vs = ViewState::new();
            vs.scroll_offset = offset;
            let applying = applying(&mut vs, &snap, PaneLife::Running);
            for action in up {
                assert_eq!(applying.contains(&action), can_go_up, "{offset} {action:?}");
            }
            for action in down {
                assert_eq!(
                    applying.contains(&action),
                    can_go_down,
                    "{offset} {action:?}"
                );
            }
        }
    }

    #[test]
    fn selection_search_and_block_actions_apply_once_there_is_something_to_act_on() {
        let block = finished_block();
        let mut snap = snapshot_at_base(100);
        snap.max_scroll_offset = 0;
        snap.command_blocks = std::sync::Arc::from(vec![block.clone()]);
        // The cursor is on row 100, above the block.
        let mut vs = ViewState::new();
        assert_eq!(
            applying(&mut vs, &snap, PaneLife::Running),
            [
                KeyAction::ResetTerminal,
                KeyAction::FoldPreviousCommand,
                KeyAction::FoldAll,
                KeyAction::CopyLastCommandOutput,
            ]
        );

        vs.toggle_fold(block.id);
        assert!(
            !applying(&mut vs, &snap, PaneLife::Running).contains(&KeyAction::FoldAll),
            "the only finished block is folded already"
        );
        vs.selection.anchor = Some(logical(1, 105));
        vs.selection.end = Some(logical(6, 107));
        vs.search_state
            .matches
            .push(crate::gui::search_engine::MatchSpan {
                row: RowNumber::new(105),
                col_start: 0,
                col_end: 3,
            });
        for action in [
            KeyAction::UnfoldAll,
            KeyAction::Copy,
            KeyAction::SearchNext,
            KeyAction::SearchPrev,
        ] {
            assert!(
                applying(&mut vs, &snap, PaneLife::Running).contains(&action),
                "{action:?}"
            );
        }

        // With the cursor inside the block, its output can be copied from there.
        snap.cursor_pos.y = 4;
        assert!(
            applying(&mut ViewState::new(), &snap, PaneLife::Running)
                .contains(&KeyAction::CopyCommandOutputAtCursor)
        );
    }

    /// 100 rows in a window of 24, with prompts on the rows at `prompts` (and
    /// on one that is no longer in the buffer), scrolled `offset` rows up.
    fn prompted(offset: usize, prompts: &[u64]) -> (ViewState, TerminalSnapshot) {
        let mut snap = snapshot_at_base(100);
        snap.total_rows = 100;
        snap.max_scroll_offset = 76;
        snap.scroll_offset = offset;
        let rows: Vec<RowNumber> = std::iter::once(RowNumber::new(3))
            .chain(prompts.iter().map(|&row| RowNumber::new(100 + row)))
            .collect();
        snap.prompt_rows = std::sync::Arc::from(rows);
        let mut vs = ViewState::new();
        vs.scroll_offset = offset;
        (vs, snap)
    }

    #[test]
    fn command_jumps_apply_where_there_is_a_prompt_to_go_to() {
        // The window starts at row 76 minus the offset.
        for (offset, prompts, previous, next) in [
            (0, &[][..], false, false),
            (0, &[10][..], true, false),
            // A prompt on the screen: nothing below it to scroll to.
            (0, &[90][..], false, false),
            (20, &[10][..], true, false),
            (20, &[70][..], false, true),
            // The window starts on the only prompt.
            (20, &[56][..], false, false),
            (20, &[10, 70][..], true, true),
        ] {
            let (mut vs, snap) = prompted(offset, prompts);
            let applying = applying(&mut vs, &snap, PaneLife::Running);
            assert_eq!(
                (
                    applying.contains(&KeyAction::PrevCommand),
                    applying.contains(&KeyAction::NextCommand)
                ),
                (previous, next),
                "{offset} {prompts:?}"
            );
        }
    }

    #[test]
    fn fold_all_applies_only_to_a_block_that_would_draw_a_fold() {
        let mut unfinished = finished_block();
        unfinished.end_row = None;
        // It ends before its output starts, so folding it draws nothing.
        let mut empty = finished_block();
        empty.end_row = Some(RowNumber::new(102));
        for block in [unfinished, empty] {
            let mut snap = snapshot_at_base(100);
            snap.command_blocks = std::sync::Arc::from(vec![block]);
            let applying = applying(&mut ViewState::new(), &snap, PaneLife::Running);
            assert!(!applying.contains(&KeyAction::FoldAll));
        }
    }

    /// `CopyLastCommandOutput` resolves the block's boundary rows against the
    /// snapshot and sends them as row numbers, not buffer indices.
    #[test]
    fn copy_command_output_requests_the_block_rows_as_numbers() {
        let mut snap = snapshot_at_base(100);
        snap.command_blocks = std::sync::Arc::from(vec![CommandBlock {
            id: CommandBlockId::next(),
            key: MarkerKey::freminal("t"),
            prompt_start_row: RowNumber::new(102),
            command_start_row: Some(RowNumber::new(102)),
            output_start_row: Some(RowNumber::new(103)),
            end_row: Some(RowNumber::new(106)),
            exit_code: Some(0),
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: Some(SystemTime::UNIX_EPOCH),
            finished_at: Some(SystemTime::UNIX_EPOCH),
            verdict: freminal_common::buffer_states::command_block::FinishVerdict::FromExitCode,
        }]);
        let mut vs = ViewState::new();
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut deferred = Vec::new();

        dispatch_binding_action(
            KeyAction::CopyLastCommandOutput,
            &mut vs,
            &tx,
            &snap,
            PaneLife::Running,
            &mut deferred,
        );

        let sent: Vec<InputEvent> = rx.try_iter().collect();
        assert!(
            matches!(
                sent.as_slice(),
                [InputEvent::ExtractSelection { start_row, end_row, start_col: 0, .. }]
                    if *start_row == RowNumber::new(103) && *end_row == RowNumber::new(106)
            ),
            "unexpected request {sent:?}"
        );
        assert!(vs.copy_request.is_in_flight());
    }
}

/// The window-level Super hold-state reaches the pane input path through the
/// key-identity table, whichever pane is active and whether or not earlier
/// frames ran any pane's input path.
#[cfg(test)]
mod super_hold_state_tests {
    use super::*;
    use freminal_windowing::{
        EmittedEvents, EventIndex, KeyOrigin, KeyRecord, KeyRepeat, KeyTransition, ModifierSide,
    };
    use winit::keyboard::{KeyCode, KeyLocation, NamedKey, PhysicalKey};

    /// Up arrow with Super held: modifier parameter 1 + 8.
    const ARROW_UP_WITH_SUPER: &[u8] = b"\x1b[1;9A";
    const ARROW_UP_PLAIN: &[u8] = b"\x1b[A";

    fn sides_with_super(side: ModifierSide) -> SideModifiers {
        SideModifiers {
            super_key: side,
            ..SideModifiers::default()
        }
    }

    fn key_event(key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn record(
        key: winit::keyboard::Key,
        code: KeyCode,
        origin: KeyOrigin,
        sides: SideModifiers,
        key_index: Option<usize>,
    ) -> KeyRecord {
        KeyRecord {
            physical_key: PhysicalKey::Code(code),
            location: KeyLocation::Standard,
            key_without_modifiers: key.clone(),
            logical_key: key,
            text: None,
            text_with_all_modifiers: None,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin,
            sides,
            emitted: EmittedEvents {
                key: key_index.map(EventIndex::new),
                ..EmittedEvents::default()
            },
            queued_at: EventIndex::new(0),
        }
    }

    fn super_record(sides: SideModifiers, key_index: Option<usize>) -> KeyRecord {
        record(
            winit::keyboard::Key::Named(NamedKey::Super),
            KeyCode::SuperLeft,
            KeyOrigin::Physical,
            sides,
            key_index,
        )
    }

    fn arrow_record(sides: SideModifiers, key_index: usize) -> KeyRecord {
        record(
            winit::keyboard::Key::Named(NamedKey::ArrowUp),
            KeyCode::ArrowUp,
            KeyOrigin::Physical,
            sides,
            Some(key_index),
        )
    }

    /// Run one pass the way `update` does and then give the events to a pane
    /// with `pane_focus`. Returns the key bytes the pane sent.
    fn pass(
        events: Vec<Event>,
        records: Vec<KeyRecord>,
        window_sides: &mut SideModifiers,
        pane_focus: PaneFocus,
    ) -> Vec<Vec<u8>> {
        let mut pending = records;
        let table = KeyIdentityTable::resolve_pass(&events, &mut pending, window_sides);
        assert!(pending.is_empty(), "the queue is taken once per pass");
        run_pane(events, &table, pane_focus)
    }

    /// Give a frame's `events` to one pane under an already-built `table`,
    /// as every pane of a window receives the same table. Returns the key
    /// bytes the pane sent.
    fn run_pane(
        events: Vec<Event>,
        table: &KeyIdentityTable,
        pane_focus: PaneFocus,
    ) -> Vec<Vec<u8>> {
        let snap = TerminalSnapshot::empty();
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut view_state = ViewState::new();
        let mut input_state = InputState::default();
        input_state.raw.events.extend(events);
        let binding_map = BindingMap::default();
        let _ = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap: &snap,
            input_tx: &input_tx,
            view_state: &mut view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: table,
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: PrimarySelectionPolicy::DISABLED,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                scroll_amount: 0.0,
                held_keys: HeldKeys::default(),
            },
        });
        input_rx
            .try_iter()
            .filter_map(|event| match event {
                InputEvent::Key(bytes) | InputEvent::KeyReport(bytes) => Some(bytes),
                _ => None,
            })
            .collect()
    }

    fn arrow_up() -> Vec<Event> {
        vec![key_event(Key::ArrowUp, true)]
    }

    /// A press of the media play key, which egui has no event for.
    fn media_play_record() -> KeyRecord {
        let mut play = record(
            winit::keyboard::Key::Named(NamedKey::MediaPlay),
            KeyCode::MediaPlayPause,
            KeyOrigin::Physical,
            SideModifiers::default(),
            None,
        );
        play.physical_key = PhysicalKey::Unidentified(winit::keyboard::NativeKeyCode::Unidentified);
        play
    }

    #[test]
    fn a_key_with_no_egui_event_is_sent_by_the_active_pane_in_a_frame_with_no_events() {
        let mut window = SideModifiers::default();
        let sent = pass(
            vec![],
            vec![media_play_record()],
            &mut window,
            PaneFocus::Active,
        );
        assert_eq!(sent, vec![b"\x1b[57428u".to_vec()]);
    }

    #[test]
    fn a_key_with_no_egui_event_is_sent_before_the_event_that_followed_it() {
        let mut window = SideModifiers::default();
        let mut play = media_play_record();
        play.queued_at = EventIndex::new(0);
        let sent = pass(
            arrow_up(),
            vec![play, arrow_record(SideModifiers::default(), 0)],
            &mut window,
            PaneFocus::Active,
        );
        assert_eq!(
            sent,
            vec![b"\x1b[57428u".to_vec(), ARROW_UP_PLAIN.to_vec()],
            "the media key was queued before the arrow"
        );

        // Queued after the arrow, it is sent after it.
        let mut play = media_play_record();
        play.queued_at = EventIndex::new(1);
        let sent = pass(
            arrow_up(),
            vec![arrow_record(SideModifiers::default(), 0), play],
            &mut window,
            PaneFocus::Active,
        );
        assert_eq!(sent, vec![ARROW_UP_PLAIN.to_vec(), b"\x1b[57428u".to_vec()]);
    }

    #[test]
    fn an_inactive_pane_sends_no_key_that_had_no_egui_event() {
        let mut window = SideModifiers::default();
        let sent = pass(
            vec![],
            vec![media_play_record()],
            &mut window,
            PaneFocus::Inactive,
        );
        assert_eq!(sent, Vec::<Vec<u8>>::new());

        let mut play = media_play_record();
        play.queued_at = EventIndex::new(0);
        let sent = pass(
            vec![Event::PointerGone],
            vec![play],
            &mut window,
            PaneFocus::Inactive,
        );
        assert_eq!(sent, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn pane_activated_while_super_is_held_sees_it_held() {
        // Super went down while another pane was active; this pane's first
        // key press after activation still carries it.
        let mut window = sides_with_super(ModifierSide::Left);
        let sent = pass(
            arrow_up(),
            vec![arrow_record(window, 0)],
            &mut window,
            PaneFocus::Active,
        );
        assert_eq!(sent, vec![ARROW_UP_WITH_SUPER.to_vec()]);

        // The same key with nothing held is the unmodified arrow.
        let mut window = SideModifiers::default();
        let sent = pass(
            arrow_up(),
            vec![arrow_record(window, 0)],
            &mut window,
            PaneFocus::Active,
        );
        assert_eq!(sent, vec![ARROW_UP_PLAIN.to_vec()]);
    }

    #[test]
    fn super_press_and_release_in_a_frame_without_pane_input_are_not_lost() {
        let mut window = SideModifiers::default();

        // A frame in which no pane runs its input path (modal, search
        // overlay, scrollbar drag): the pass still resolves the records.
        let held = sides_with_super(ModifierSide::Left);
        let events = vec![key_event(Key::SuperLeft, true)];
        let mut pending = vec![super_record(held, Some(0))];
        let _ = KeyIdentityTable::resolve_pass(&events, &mut pending, &mut window);
        assert_eq!(window, held, "the press was recorded by the window");

        let sent = pass(arrow_up(), Vec::new(), &mut window, PaneFocus::Active);
        assert_eq!(sent, vec![ARROW_UP_WITH_SUPER.to_vec()]);

        // The release arrives in another suppressed frame.
        let events = vec![key_event(Key::SuperLeft, false)];
        let mut pending = vec![super_record(SideModifiers::default(), Some(0))];
        let _ = KeyIdentityTable::resolve_pass(&events, &mut pending, &mut window);
        assert_eq!(window, SideModifiers::default());

        let sent = pass(arrow_up(), Vec::new(), &mut window, PaneFocus::Active);
        assert_eq!(sent, vec![ARROW_UP_PLAIN.to_vec()]);
    }

    #[test]
    fn super_already_held_at_focus_in_is_held() {
        // X11 and Windows report a key already held at focus-in as a
        // synthetic press, which egui-winit drops: the record has no event.
        let held = sides_with_super(ModifierSide::Left);
        let synthetic = record(
            winit::keyboard::Key::Named(NamedKey::Super),
            KeyCode::SuperLeft,
            KeyOrigin::FocusSynthesized,
            held,
            None,
        );

        // The next key has a record of its own, which carries the state.
        let mut window = SideModifiers::default();
        let sent = pass(
            vec![Event::WindowFocused(true), key_event(Key::ArrowUp, true)],
            vec![synthetic.clone(), arrow_record(held, 1)],
            &mut window,
            PaneFocus::Active,
        );
        assert_eq!(sent, vec![ARROW_UP_WITH_SUPER.to_vec()]);
        assert_eq!(window, held);

        // Even a key event without a record of its own sees it, and so does
        // the window afterwards.
        let mut window = SideModifiers::default();
        let sent = pass(
            vec![Event::WindowFocused(true), key_event(Key::ArrowUp, true)],
            vec![synthetic],
            &mut window,
            PaneFocus::Active,
        );
        assert_eq!(sent, vec![ARROW_UP_WITH_SUPER.to_vec()]);
        assert_eq!(window, held);
    }

    #[test]
    fn super_pressed_while_another_pane_was_active_is_held_after_activation() {
        let held = sides_with_super(ModifierSide::Left);
        let mut window = SideModifiers::default();

        // Frame 1: Super goes down while pane 1 is active. Both panes see
        // the same table; the inactive pane's input path runs too and sends
        // nothing.
        let events = vec![key_event(Key::SuperLeft, true)];
        let mut pending = vec![super_record(held, Some(0))];
        let table = KeyIdentityTable::resolve_pass(&events, &mut pending, &mut window);
        assert_eq!(window, held);
        let _ = run_pane(events.clone(), &table, PaneFocus::Active);
        let pane_two = run_pane(events.clone(), &table, PaneFocus::Inactive);
        assert_eq!(pane_two, Vec::<Vec<u8>>::new());

        // Frame 2: pane 2 became active and Up is pressed with Super still
        // down. Its record carries the window's side state.
        let events = arrow_up();
        let mut pending = vec![arrow_record(held, 0)];
        let table = KeyIdentityTable::resolve_pass(&events, &mut pending, &mut window);
        let pane_one = run_pane(events.clone(), &table, PaneFocus::Inactive);
        let pane_two = run_pane(events.clone(), &table, PaneFocus::Active);
        assert_eq!(pane_one, Vec::<Vec<u8>>::new());
        assert_eq!(pane_two, vec![ARROW_UP_WITH_SUPER.to_vec()]);
    }

    #[test]
    fn unknown_side_counts_as_held() {
        let mut window = SideModifiers::default();
        let unknown = sides_with_super(ModifierSide::Unknown);
        let sent = pass(
            arrow_up(),
            vec![arrow_record(unknown, 0)],
            &mut window,
            PaneFocus::Active,
        );
        assert_eq!(sent, vec![ARROW_UP_WITH_SUPER.to_vec()]);
    }

    #[test]
    fn inactive_pane_sends_nothing_but_the_window_still_tracks_super() {
        let mut window = SideModifiers::default();
        let held = sides_with_super(ModifierSide::Right);
        let sent = pass(
            vec![key_event(Key::SuperRight, true)],
            vec![super_record(held, Some(0))],
            &mut window,
            PaneFocus::Inactive,
        );
        assert_eq!(sent, Vec::<Vec<u8>>::new());
        assert_eq!(window, held);
    }

    #[test]
    fn super_press_then_key_in_one_frame_sees_super_held() {
        let held = sides_with_super(ModifierSide::Left);
        let mut window = SideModifiers::default();
        let sent = pass(
            vec![
                key_event(Key::SuperLeft, true),
                key_event(Key::ArrowUp, true),
            ],
            vec![super_record(held, Some(0)), arrow_record(held, 1)],
            &mut window,
            PaneFocus::Active,
        );
        assert_eq!(sent, vec![ARROW_UP_WITH_SUPER.to_vec()]);
    }

    #[test]
    fn super_release_then_key_in_one_frame_sees_super_released() {
        let held = sides_with_super(ModifierSide::Left);
        let mut window = held;
        let none = SideModifiers::default();
        let sent = pass(
            vec![
                key_event(Key::SuperLeft, false),
                key_event(Key::ArrowUp, true),
            ],
            vec![super_record(none, Some(0)), arrow_record(none, 1)],
            &mut window,
            PaneFocus::Active,
        );
        assert_eq!(sent, vec![ARROW_UP_PLAIN.to_vec()]);
        assert_eq!(window, none);
    }

    #[test]
    fn releasing_one_super_side_keeps_super_held_while_the_other_is_down() {
        let mut window = sides_with_super(ModifierSide::Both);
        let right_only = sides_with_super(ModifierSide::Right);
        let sent = pass(
            vec![
                key_event(Key::SuperLeft, false),
                key_event(Key::ArrowUp, true),
            ],
            vec![
                super_record(right_only, Some(0)),
                arrow_record(right_only, 1),
            ],
            &mut window,
            PaneFocus::Active,
        );
        assert_eq!(sent, vec![ARROW_UP_WITH_SUPER.to_vec()]);
    }

    #[test]
    fn focus_loss_clears_super_for_later_events_and_the_window() {
        let mut window = sides_with_super(ModifierSide::Left);
        let sent = pass(
            vec![Event::WindowFocused(false), key_event(Key::ArrowUp, true)],
            Vec::new(),
            &mut window,
            PaneFocus::Active,
        );
        assert_eq!(sent, vec![ARROW_UP_PLAIN.to_vec()]);
        assert_eq!(window, SideModifiers::default());
    }

    #[test]
    fn second_pass_of_a_frame_leaves_the_window_state_alone() {
        let mut window = sides_with_super(ModifierSide::Left);
        // Records were already taken by the first pass; the events are gone.
        let sent = pass(Vec::new(), Vec::new(), &mut window, PaneFocus::Active);
        assert_eq!(sent, Vec::<Vec<u8>>::new());
        assert_eq!(window, sides_with_super(ModifierSide::Left));
    }
}

/// Ctrl + wheel zooms: one `ZoomIn` / `ZoomOut` per notch, deferred like the
/// zoom keys, consumed (never reported to the application, never scrolling),
/// and with any other modifier combination left on the ordinary wheel path.
#[cfg(test)]
mod zoom_wheel_tests {
    use super::*;
    use crate::gui::mouse::FreminalMousePosition;
    use freminal_common::buffer_states::modes::mouse::MouseEncoding;
    use freminal_windowing::ModifierSide;

    const CTRL: Modifiers = Modifiers {
        ctrl: true,
        ..Modifiers::NONE
    };

    /// A primary-screen snapshot with scrollback to scroll through and the
    /// given mouse-tracking mode.
    fn snapshot(tracking: MouseTrack) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = tracking;
        snap.mouse_encoding = MouseEncoding::Sgr;
        snap.term_width = 80;
        snap.term_height = 24;
        snap.total_rows = 124;
        snap.max_scroll_offset = 100;
        snap
    }

    fn wheel(unit: egui::MouseWheelUnit, y: f32, modifiers: Modifiers) -> Event {
        Event::MouseWheel {
            unit,
            delta: egui::vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers,
        }
    }

    fn line(y: f32, modifiers: Modifiers) -> Event {
        wheel(egui::MouseWheelUnit::Line, y, modifiers)
    }

    /// 10 points is a quarter notch: exactly representable, so four of them
    /// are exactly one notch.
    fn quarter_notch(sign: f32, modifiers: Modifiers) -> Event {
        wheel(egui::MouseWheelUnit::Point, 10.0 * sign, modifiers)
    }

    fn tracked_mouse() -> PreviousMouseState {
        PreviousMouseState::new(
            PointerButton::Primary,
            false,
            FreminalMousePosition::new(4, 2),
            Modifiers::default(),
        )
    }

    struct Outcome {
        sent: Vec<InputEvent>,
        deferred: Vec<KeyAction>,
        carry_scroll: f32,
    }

    /// One frame through the real input path. `held` is the window's
    /// modifier state at the end of the frame (what `InputState::modifiers`
    /// reports); `sides` the physical Super state.
    fn frame(
        snap: &TerminalSnapshot,
        view_state: &mut ViewState,
        held: Modifiers,
        sides: SideModifiers,
        events: Vec<Event>,
    ) -> Outcome {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut input_state = InputState::default();
        input_state.modifiers = held;
        let mut sides = sides;
        let table = KeyIdentityTable::resolve_pass(&events, &mut Vec::new(), &mut sides);
        input_state.raw.events.extend(events);
        let binding_map = BindingMap::default();
        let result = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap,
            input_tx: &input_tx,
            view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: &table,
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: PrimarySelectionPolicy::DISABLED,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry: InputCarryState {
                last_reported_mouse_pos: Some(tracked_mouse()),
                scroll_amount: 0.0,
                held_keys: HeldKeys::default(),
            },
        });
        Outcome {
            sent: input_rx.try_iter().collect(),
            deferred: result.deferred_actions,
            carry_scroll: result.carry.scroll_amount,
        }
    }

    fn ctrl_frame(
        snap: &TerminalSnapshot,
        view_state: &mut ViewState,
        events: Vec<Event>,
    ) -> Outcome {
        frame(snap, view_state, CTRL, SideModifiers::default(), events)
    }

    #[test]
    fn ctrl_wheel_defers_one_zoom_step_per_line_notch() {
        let snap = snapshot(MouseTrack::NoTracking);
        let mut view_state = ViewState::new();

        let up = ctrl_frame(&snap, &mut view_state, vec![line(1.0, CTRL)]);
        assert_eq!(up.deferred, vec![KeyAction::ZoomIn]);
        let down = ctrl_frame(&snap, &mut view_state, vec![line(-1.0, CTRL)]);
        assert_eq!(down.deferred, vec![KeyAction::ZoomOut]);
        let three = ctrl_frame(&snap, &mut view_state, vec![line(3.0, CTRL)]);
        assert_eq!(three.deferred, vec![KeyAction::ZoomIn; 3]);
        let page = ctrl_frame(
            &snap,
            &mut view_state,
            vec![wheel(egui::MouseWheelUnit::Page, -1.0, CTRL)],
        );
        assert_eq!(
            page.deferred,
            vec![KeyAction::ZoomOut],
            "one notch per page"
        );
    }

    #[test]
    fn one_huge_wheel_event_queues_at_most_the_step_cap() {
        let snap = snapshot(MouseTrack::NoTracking);
        let mut view_state = ViewState::new();

        let up = ctrl_frame(&snap, &mut view_state, vec![line(1.0e6, CTRL)]);
        assert_eq!(
            up.deferred,
            vec![KeyAction::ZoomIn; MAX_WHEEL_ZOOM_STEPS_PER_EVENT]
        );
        let down = ctrl_frame(
            &snap,
            &mut view_state,
            vec![wheel(egui::MouseWheelUnit::Page, -500.0, CTRL)],
        );
        assert_eq!(
            down.deferred,
            vec![KeyAction::ZoomOut; MAX_WHEEL_ZOOM_STEPS_PER_EVENT]
        );

        // The notches over the cap were dropped, not carried: the next
        // ordinary notch is exactly one step.
        let next = ctrl_frame(&snap, &mut view_state, vec![line(-1.0, CTRL)]);
        assert_eq!(next.deferred, vec![KeyAction::ZoomOut]);
    }

    #[test]
    fn ctrl_point_wheel_accumulates_below_a_notch_then_zooms_once() {
        let snap = snapshot(MouseTrack::NoTracking);
        let mut view_state = ViewState::new();

        for _ in 0..3 {
            let out = ctrl_frame(&snap, &mut view_state, vec![quarter_notch(1.0, CTRL)]);
            assert!(out.deferred.is_empty(), "under one notch zooms nothing");
        }
        let fourth = ctrl_frame(&snap, &mut view_state, vec![quarter_notch(1.0, CTRL)]);
        assert_eq!(fourth.deferred, vec![KeyAction::ZoomIn]);
        let fifth = ctrl_frame(&snap, &mut view_state, vec![quarter_notch(1.0, CTRL)]);
        assert!(
            fifth.deferred.is_empty(),
            "the remainder starts over at zero"
        );

        // Several small deltas in one frame add up the same way.
        let batch = ctrl_frame(&snap, &mut view_state, vec![quarter_notch(-1.0, CTRL); 4]);
        assert_eq!(batch.deferred, vec![KeyAction::ZoomOut]);
    }

    #[test]
    fn reversing_the_wheel_drops_the_remainder() {
        let snap = snapshot(MouseTrack::NoTracking);
        let mut view_state = ViewState::new();

        // +0.5 notch up, then -0.75 down: the half notch up must not eat
        // into the downward gesture, so nothing is due yet...
        let first = ctrl_frame(
            &snap,
            &mut view_state,
            vec![quarter_notch(1.0, CTRL), quarter_notch(1.0, CTRL)],
        );
        assert_eq!(first.deferred, Vec::new());
        let down = ctrl_frame(&snap, &mut view_state, vec![quarter_notch(-1.0, CTRL); 3]);
        assert_eq!(down.deferred, Vec::new());
        // ...and one more quarter notch down completes a full notch (it
        // would be only -0.5 had the upward remainder been kept).
        let done = ctrl_frame(&snap, &mut view_state, vec![quarter_notch(-1.0, CTRL)]);
        assert_eq!(done.deferred, vec![KeyAction::ZoomOut]);
    }

    #[test]
    fn releasing_ctrl_drops_the_remainder() {
        let snap = snapshot(MouseTrack::NoTracking);
        let mut view_state = ViewState::new();

        let held = ctrl_frame(&snap, &mut view_state, vec![quarter_notch(1.0, CTRL); 3]);
        assert_eq!(held.deferred, Vec::new());
        // A frame with Ctrl up and no events at all.
        let released = frame(
            &snap,
            &mut view_state,
            Modifiers::NONE,
            SideModifiers::default(),
            Vec::new(),
        );
        assert_eq!(released.deferred, Vec::new());
        // Three quarters were pending; without the reset this would zoom.
        let again = ctrl_frame(&snap, &mut view_state, vec![quarter_notch(1.0, CTRL)]);
        assert_eq!(again.deferred, Vec::new());
    }

    #[test]
    fn a_plain_wheel_event_between_ctrl_events_drops_the_remainder() {
        let snap = snapshot(MouseTrack::NoTracking);
        let mut view_state = ViewState::new();

        let out = ctrl_frame(
            &snap,
            &mut view_state,
            vec![
                quarter_notch(1.0, CTRL),
                quarter_notch(1.0, CTRL),
                quarter_notch(1.0, CTRL),
                line(0.0, Modifiers::NONE),
                quarter_notch(1.0, CTRL),
            ],
        );
        assert_eq!(out.deferred, Vec::new());
    }

    #[test]
    fn ctrl_wheel_is_never_reported_and_never_scrolls_under_mouse_tracking() {
        for tracking in [
            MouseTrack::XtMsex10,
            MouseTrack::XtMseX11,
            MouseTrack::XtMseBtn,
            MouseTrack::XtMseAny,
        ] {
            let snap = snapshot(tracking.clone());
            let mut view_state = ViewState::new();
            let out = ctrl_frame(&snap, &mut view_state, vec![line(1.0, CTRL)]);
            assert_eq!(out.deferred, vec![KeyAction::ZoomIn], "{tracking:?}");
            assert!(
                out.sent.is_empty(),
                "{tracking:?}: no wheel report may reach the PTY, got {:?}",
                out.sent
            );
            assert_eq!(view_state.scroll_offset, 0, "{tracking:?}");
            assert!(out.carry_scroll.abs() < f32::EPSILON, "{tracking:?}");
        }
    }

    #[test]
    fn ctrl_wheel_never_scrolls_the_alternate_screen_or_the_scrollback() {
        let mut snap = snapshot(MouseTrack::NoTracking);
        let mut view_state = ViewState::new();
        let primary = ctrl_frame(&snap, &mut view_state, vec![line(1.0, CTRL)]);
        assert_eq!(primary.deferred, vec![KeyAction::ZoomIn]);
        assert!(primary.sent.is_empty(), "no scroll offset sent");
        assert_eq!(view_state.scroll_offset, 0);

        snap.active_screen = BufferType::Alternate;
        let alternate = ctrl_frame(&snap, &mut view_state, vec![line(1.0, CTRL)]);
        assert_eq!(alternate.deferred, vec![KeyAction::ZoomIn]);
        assert!(alternate.sent.is_empty(), "no arrow keys sent");
    }

    #[test]
    fn plain_wheel_is_unchanged() {
        // Mouse tracking on: a wheel report, no zoom.
        let snap = snapshot(MouseTrack::XtMseAny);
        let mut view_state = ViewState::new();
        let reported = frame(
            &snap,
            &mut view_state,
            Modifiers::NONE,
            SideModifiers::default(),
            vec![line(1.0, Modifiers::NONE)],
        );
        assert_eq!(reported.deferred, Vec::new());
        assert_eq!(reported.sent.len(), 1, "one wheel report");
        assert!(
            matches!(&reported.sent[0], InputEvent::PointerInput(bytes) if bytes == b"\x1b[<64;5;3M"),
            "{:?}",
            reported.sent
        );

        // Mouse tracking off: scrolls the scrollback, no zoom.
        let snap = snapshot(MouseTrack::NoTracking);
        let mut view_state = ViewState::new();
        let scrolled = frame(
            &snap,
            &mut view_state,
            Modifiers::NONE,
            SideModifiers::default(),
            vec![line(1.0, Modifiers::NONE)],
        );
        assert_eq!(scrolled.deferred, Vec::new());
        assert_eq!(view_state.scroll_offset, 3, "three lines per notch");
    }

    #[test]
    fn other_modifier_combinations_keep_the_ordinary_wheel_behaviour() {
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::NONE
        };
        let ctrl_alt = Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::NONE
        };
        let ctrl_mac_cmd = Modifiers {
            ctrl: true,
            mac_cmd: true,
            ..Modifiers::NONE
        };
        let super_held = SideModifiers {
            super_key: ModifierSide::Left,
            ..SideModifiers::default()
        };

        for (name, modifiers, sides) in [
            ("Ctrl+Shift", ctrl_shift, SideModifiers::default()),
            ("Ctrl+Alt", ctrl_alt, SideModifiers::default()),
            ("Ctrl+Cmd", ctrl_mac_cmd, SideModifiers::default()),
            ("Ctrl+Super", CTRL, super_held),
        ] {
            // Tracking on: still reported, never zoomed.
            let snap = snapshot(MouseTrack::XtMseAny);
            let mut view_state = ViewState::new();
            let out = frame(
                &snap,
                &mut view_state,
                modifiers,
                sides,
                vec![line(1.0, modifiers)],
            );
            assert!(out.deferred.is_empty(), "{name}: no zoom");
            assert_eq!(out.sent.len(), 1, "{name}: still reported");

            // Tracking off: still scrolls.
            let snap = snapshot(MouseTrack::NoTracking);
            let mut view_state = ViewState::new();
            let out = frame(
                &snap,
                &mut view_state,
                modifiers,
                sides,
                vec![line(1.0, modifiers)],
            );
            assert!(out.deferred.is_empty(), "{name}: no zoom");
            assert_eq!(view_state.scroll_offset, 3, "{name}: still scrolls");
        }
    }

    #[test]
    fn deferred_wheel_zoom_zooms_the_active_tab_and_requests_a_frame() {
        use crate::gui::follow_up_frame::FollowUpFrame;
        use crate::gui::test_support::gui_with_windows;
        use freminal_common::config::Config;
        use freminal_windowing::WindowId;

        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        let window_id = WindowId::for_test(1);
        let mut win = gui.windows.remove(&window_id).expect("window 1 exists");
        let base = gui.config.font.size;
        let snap = snapshot(MouseTrack::XtMseAny);
        let mut input_view = ViewState::new();

        for (events, expected_size) in [
            (vec![line(1.0, CTRL)], base + 1.0),
            (vec![line(-1.0, CTRL)], base),
            (vec![line(2.0, CTRL)], base + 2.0),
        ] {
            let out = ctrl_frame(&snap, &mut input_view, events);
            assert_eq!(win.follow_up, FollowUpFrame::NotNeeded, "setup: idle");
            for action in out.deferred {
                gui.apply_deferred_action(action, &mut win, window_id);
            }
            assert_eq!(win.follow_up.take(), FollowUpFrame::Needed);
            let effective = win.tabs.active_tab().font_zoom.effective_size(base);
            assert_eq!(effective, expected_size);
        }
    }

    /// The search overlay suppresses typing, and with it the zoom keys, but
    /// the wheel is not typing: Ctrl + wheel still zooms there and still
    /// scrolls nothing, while the plain wheel keeps scrolling the scrollback.
    mod search_overlay_open {
        use super::*;

        fn passthrough(
            snap: &TerminalSnapshot,
            view_state: &mut ViewState,
            held: Modifiers,
            events: Vec<Event>,
        ) -> (ScrollPassthrough, Vec<InputEvent>) {
            let (input_tx, input_rx) = crossbeam_channel::unbounded();
            let mut input_state = InputState::default();
            input_state.modifiers = held;
            let table = KeyIdentityTable::resolve_pass(
                &events,
                &mut Vec::new(),
                &mut SideModifiers::default(),
            );
            input_state.raw.events.extend(events);
            let result = scroll_overlay_passthrough(
                &input_state,
                snap,
                &input_tx,
                view_state,
                16.0,
                0.0,
                &table,
            );
            (result, input_rx.try_iter().collect())
        }

        #[test]
        fn ctrl_wheel_zooms_and_writes_and_scrolls_nothing() {
            for tracking in [MouseTrack::NoTracking, MouseTrack::XtMseAny] {
                let snap = snapshot(tracking.clone());
                let mut view_state = ViewState::new();
                view_state.search_state.is_open = true;

                let (up, sent) = passthrough(&snap, &mut view_state, CTRL, vec![line(1.0, CTRL)]);
                assert_eq!(up.deferred_actions, vec![KeyAction::ZoomIn], "{tracking:?}");
                assert!(!up.scrolled, "{tracking:?}");
                assert!(sent.is_empty(), "{tracking:?}: nothing written to the PTY");
                assert_eq!(view_state.scroll_offset, 0, "{tracking:?}");
                assert!(up.carry.abs() < f32::EPSILON, "{tracking:?}");

                let (down, sent) =
                    passthrough(&snap, &mut view_state, CTRL, vec![line(-2.0, CTRL)]);
                assert_eq!(
                    down.deferred_actions,
                    vec![KeyAction::ZoomOut; 2],
                    "{tracking:?}"
                );
                assert!(sent.is_empty(), "{tracking:?}");
                assert_eq!(view_state.scroll_offset, 0, "{tracking:?}");
            }
        }

        #[test]
        fn ctrl_point_wheel_accumulates_notches_across_frames() {
            let snap = snapshot(MouseTrack::NoTracking);
            let mut view_state = ViewState::new();
            for _ in 0..3 {
                let (out, _) =
                    passthrough(&snap, &mut view_state, CTRL, vec![quarter_notch(1.0, CTRL)]);
                assert_eq!(out.deferred_actions, Vec::new());
            }
            let (out, _) =
                passthrough(&snap, &mut view_state, CTRL, vec![quarter_notch(1.0, CTRL)]);
            assert_eq!(out.deferred_actions, vec![KeyAction::ZoomIn]);

            // Ctrl released: the remainder is dropped.
            passthrough(&snap, &mut view_state, CTRL, vec![quarter_notch(1.0, CTRL)]);
            passthrough(&snap, &mut view_state, Modifiers::NONE, Vec::new());
            let (out, _) =
                passthrough(&snap, &mut view_state, CTRL, vec![quarter_notch(1.0, CTRL)]);
            assert_eq!(out.deferred_actions, Vec::new());
        }

        #[test]
        fn other_wheel_events_still_scroll_the_scrollback() {
            let snap = snapshot(MouseTrack::NoTracking);
            for modifiers in [
                Modifiers::NONE,
                Modifiers {
                    ctrl: true,
                    shift: true,
                    ..Modifiers::NONE
                },
            ] {
                let mut view_state = ViewState::new();
                let (out, sent) = passthrough(
                    &snap,
                    &mut view_state,
                    modifiers,
                    vec![line(1.0, modifiers)],
                );
                assert!(out.deferred_actions.is_empty(), "{modifiers:?}");
                assert!(out.scrolled, "{modifiers:?}");
                assert_eq!(view_state.scroll_offset, 3, "{modifiers:?}");
                assert_eq!(sent.len(), 1, "{modifiers:?}: the scroll offset update");
            }
        }
    }
}

/// A held pane (its child has ended) takes no input: a key or typed text
/// closes it and sends nothing; its mouse tracking counts as off, so nothing is
/// reported and selection works locally; the wheel never becomes arrow keys;
/// freminal's bound actions still run.
#[cfg(test)]
mod held_pane_input_tests {
    use super::raw_key_fixtures::{numlock_on_key, released, repeated, system_key};
    use super::*;
    use freminal_common::buffer_states::modes::mouse::{MouseEncoding, MouseTrack};
    use freminal_windowing::{EmittedEvents, EventIndex, KeyRecord, KeyRepeat, ModifierSide};
    use winit::keyboard::{Key as WinitKey, KeyCode, KeyLocation, NamedKey, PhysicalKey, SmolStr};

    fn snapshot(tracking: MouseTrack) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = tracking;
        snap.mouse_encoding = MouseEncoding::Sgr;
        snap.term_width = 80;
        snap.term_height = 24;
        snap.total_rows = 24;
        snap
    }

    /// What one `write_input_to_terminal` pass did.
    struct Driven {
        sent: Vec<InputEvent>,
        deferred: Vec<KeyAction>,
        reset_refused: ResetRefusal,
        view_state: ViewState,
    }

    /// Run `write_input_to_terminal` over `events` for a pane in `life`, with
    /// no key records: the events are described from egui alone.
    fn drive_on(snap: &TerminalSnapshot, events: Vec<Event>, life: &mut PaneLife) -> Driven {
        drive_records_on(snap, events, Vec::new(), life)
    }

    /// Run `write_input_to_terminal` over `events` and the window's key
    /// `records`, the way real input carries them, for a pane in `life`.
    fn drive_records_on(
        snap: &TerminalSnapshot,
        events: Vec<Event>,
        records: Vec<KeyRecord>,
        life: &mut PaneLife,
    ) -> Driven {
        let table = KeyIdentityTable::build(&events, SideModifiers::default(), records);
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut view_state = ViewState::new();
        let mut input_state = InputState::default();
        input_state.raw.events = events;
        let binding_map = BindingMap::default();

        let result = write_input_to_terminal(WriteInputParams {
            pane_life: life,
            input: &input_state,
            snap,
            input_tx: &input_tx,
            view_state: &mut view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: &table,
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: PrimarySelectionPolicy::DISABLED,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                scroll_amount: 0.0,
                held_keys: HeldKeys::default(),
            },
        });

        Driven {
            sent: input_rx.try_iter().collect(),
            deferred: result.deferred_actions,
            reset_refused: result.reset_refused,
            view_state,
        }
    }

    /// As [`drive_on`] with mouse tracking on, the usual case for these tests.
    fn drive(events: Vec<Event>, life: &mut PaneLife) -> (Vec<InputEvent>, Vec<KeyAction>) {
        let driven = drive_on(&snapshot(MouseTrack::XtMseBtn), events, life);
        (driven.sent, driven.deferred)
    }

    fn typed(text: &str) -> Event {
        Event::Text(text.to_owned())
    }

    const CTRL_SIDES: SideModifiers = SideModifiers {
        shift: ModifierSide::None,
        control: ModifierSide::Left,
        alt: ModifierSide::None,
        super_key: ModifierSide::None,
        hyper: ModifierSide::None,
        meta: ModifierSide::None,
    };

    const CTRL_SHIFT_SIDES: SideModifiers = SideModifiers {
        shift: ModifierSide::Left,
        ..CTRL_SIDES
    };

    /// The record the window builds for a press of `code` whose layout
    /// meaning is `logical`, with `sides` held. It produced no egui event and
    /// no text; callers set `emitted`, `text` or `transition` as the key does.
    fn key_record(code: KeyCode, logical: WinitKey, sides: SideModifiers) -> KeyRecord {
        KeyRecord {
            physical_key: PhysicalKey::Code(code),
            location: KeyLocation::Standard,
            key_without_modifiers: logical.clone(),
            logical_key: logical,
            text: None,
            text_with_all_modifiers: None,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin: KeyOrigin::Physical,
            sides,
            emitted: EmittedEvents::default(),
            queued_at: EventIndex::new(0),
        }
    }

    /// `record` as the release of its key, queued at `queued_at`.
    fn as_release(mut record: KeyRecord, queued_at: usize) -> KeyRecord {
        record.transition = KeyTransition::Release;
        record.text = None;
        record.text_with_all_modifiers = None;
        record.queued_at = EventIndex::new(queued_at);
        record
    }

    /// `record` as the producer of the egui event at `key_index`.
    fn emitting_key(mut record: KeyRecord, key_index: usize) -> KeyRecord {
        record.emitted.key = Some(EventIndex::new(key_index));
        record
    }

    /// A bare Control press: egui has no event for it, so it is a record only.
    fn control_press() -> KeyRecord {
        key_record(
            KeyCode::ControlLeft,
            WinitKey::Named(NamedKey::Control),
            CTRL_SIDES,
        )
    }

    /// A bare Shift press with Control already held.
    fn shift_press() -> KeyRecord {
        key_record(
            KeyCode::ShiftLeft,
            WinitKey::Named(NamedKey::Shift),
            CTRL_SHIFT_SIDES,
        )
    }

    /// One press of the letter `letter` that types `letter`: the key event at
    /// index 0 and the text event at index 1, both claimed by one record.
    fn typed_letter(letter: &str, code: KeyCode, key: Key) -> (Vec<Event>, Vec<KeyRecord>) {
        let mut record = emitting_key(
            key_record(
                code,
                WinitKey::Character(SmolStr::new(letter)),
                SideModifiers::default(),
            ),
            0,
        );
        record.text = Some(SmolStr::new(letter));
        record.text_with_all_modifiers = Some(SmolStr::new(letter));
        record.emitted.text = Some(EventIndex::new(1));
        (
            vec![press(key, Modifiers::NONE), typed(letter)],
            vec![record],
        )
    }

    fn press_at(x: f32) -> Event {
        Event::PointerButton {
            pos: egui::pos2(x, 40.0),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::default(),
        }
    }

    fn release_at(x: f32) -> Event {
        Event::PointerButton {
            pos: egui::pos2(x, 40.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::default(),
        }
    }

    fn click() -> Event {
        press_at(36.0)
    }

    /// A press, a drag to the right and the release: the gesture that selects
    /// text when no mouse tracking is in force.
    fn click_and_drag() -> Vec<Event> {
        vec![
            press_at(36.0),
            Event::PointerMoved(egui::pos2(100.0, 40.0)),
            release_at(100.0),
        ]
    }

    fn wheel_up() -> Event {
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 16.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::default(),
        }
    }

    #[test]
    fn typed_text_is_sent_to_a_running_pane() {
        let (events, records) = typed_letter("x", KeyCode::KeyX, Key::X);
        let mut life = PaneLife::Running;
        let driven = drive_records_on(&snapshot(MouseTrack::XtMseBtn), events, records, &mut life);
        assert!(matches!(driven.sent.as_slice(), [InputEvent::Key(b)] if b == b"x"));
        assert_eq!(life, PaneLife::Running);
    }

    #[test]
    fn typed_text_closes_a_held_pane_and_sends_nothing() {
        let (events, records) = typed_letter("x", KeyCode::KeyX, Key::X);
        let mut life = PaneLife::Held;
        let driven = drive_records_on(&snapshot(MouseTrack::XtMseBtn), events, records, &mut life);
        assert!(
            driven.sent.is_empty(),
            "nothing reaches the PTY: {:?}",
            driven.sent
        );
        assert_eq!(life, PaneLife::CloseRequested);
    }

    /// Text that arrives with no key record at all (a fixture or a source with
    /// none) is held to the same rule.
    #[test]
    fn text_with_no_record_closes_a_held_pane_and_sends_nothing() {
        let mut life = PaneLife::Held;
        let (sent, _) = drive(vec![typed("x")], &mut life);
        assert!(sent.is_empty(), "nothing reaches the PTY: {sent:?}");
        assert_eq!(life, PaneLife::CloseRequested);
    }

    #[test]
    fn a_key_press_closes_a_held_pane_and_sends_nothing() {
        let record = emitting_key(
            key_record(
                KeyCode::Enter,
                WinitKey::Named(NamedKey::Enter),
                SideModifiers::default(),
            ),
            0,
        );
        for (life, expected_sent, expected_life) in [
            (PaneLife::Running, 1, PaneLife::Running),
            (PaneLife::Held, 0, PaneLife::CloseRequested),
        ] {
            let mut life = life;
            let driven = drive_records_on(
                &snapshot(MouseTrack::XtMseBtn),
                vec![press(Key::Enter, Modifiers::NONE)],
                vec![record.clone()],
                &mut life,
            );
            assert_eq!(driven.sent.len(), expected_sent, "{:?}", driven.sent);
            assert_eq!(life, expected_life);
        }
    }

    #[test]
    fn a_mouse_click_is_reported_to_a_running_pane() {
        let mut life = PaneLife::Running;
        let (sent, _) = drive(vec![click()], &mut life);
        assert_eq!(sent.len(), 1, "the click is reported: {sent:?}");
    }

    #[test]
    fn a_running_pane_with_tracking_reports_a_drag_and_selects_nothing() {
        let mut life = PaneLife::Running;
        let driven = drive_on(&snapshot(MouseTrack::XtMseBtn), click_and_drag(), &mut life);
        assert!(!driven.sent.is_empty(), "the gesture is reported");
        assert!(!driven.view_state.selection.has_selection());
    }

    #[test]
    fn a_held_pane_selects_locally_whatever_tracking_it_left_on() {
        let mut life = PaneLife::Held;
        let driven = drive_on(&snapshot(MouseTrack::XtMseBtn), click_and_drag(), &mut life);
        assert!(
            driven.sent.is_empty(),
            "nothing is reported: {:?}",
            driven.sent
        );
        assert!(
            driven.view_state.selection.has_selection(),
            "the drag selects text as on a pane without tracking"
        );
        assert_eq!(life, PaneLife::Held, "selecting does not close the pane");
    }

    #[test]
    fn a_focus_event_is_dropped_for_a_held_pane_without_closing_it() {
        let mut life = PaneLife::Held;
        let (sent, _) = drive(vec![Event::WindowFocused(true)], &mut life);
        assert!(sent.is_empty(), "no focus event is sent: {sent:?}");
        assert_eq!(life, PaneLife::Held);

        let mut life = PaneLife::Running;
        let (sent, _) = drive(vec![Event::WindowFocused(true)], &mut life);
        assert!(matches!(sent.as_slice(), [InputEvent::FocusChange(true)]));
    }

    /// The alternate-screen wheel becomes arrow keys for a running program.
    #[test]
    fn the_alternate_screen_wheel_sends_arrow_keys_to_a_running_pane() {
        let mut snap = snapshot(MouseTrack::NoTracking);
        snap.active_screen = BufferType::Alternate;
        let mut life = PaneLife::Running;
        let driven = drive_on(&snap, vec![wheel_up()], &mut life);
        assert!(
            driven
                .sent
                .iter()
                .any(|e| matches!(e, InputEvent::PointerInput(_))),
            "arrow keys are sent: {:?}",
            driven.sent
        );
    }

    /// There is no program left to receive them: the wheel is dropped on a held
    /// pane's alternate screen, and does not close the pane.
    #[test]
    fn the_alternate_screen_wheel_is_dropped_for_a_held_pane() {
        let mut snap = snapshot(MouseTrack::XtMseBtn);
        snap.active_screen = BufferType::Alternate;
        let mut life = PaneLife::Held;
        let driven = drive_on(&snap, vec![wheel_up()], &mut life);
        assert!(driven.sent.is_empty(), "nothing is sent: {:?}", driven.sent);
        assert_eq!(life, PaneLife::Held);
    }

    /// Scrollback is the pane's own, so the wheel still scrolls it when held.
    #[test]
    fn the_primary_screen_wheel_still_scrolls_a_held_pane() {
        let mut snap = snapshot(MouseTrack::XtMseBtn);
        snap.max_scroll_offset = 100;
        let mut life = PaneLife::Held;
        let driven = drive_on(&snap, vec![wheel_up()], &mut life);
        assert!(
            driven.sent.iter().any(|e| matches!(
                e,
                InputEvent::ScrollView {
                    target: ScrollTarget::TopRow { .. },
                    ..
                }
            )),
            "the scroll window is moved up: {:?}",
            driven.sent
        );
        assert!(driven.view_state.scroll_offset > 0);
        assert_eq!(life, PaneLife::Held);
    }

    #[test]
    fn a_bound_action_still_dispatches_on_a_held_pane() {
        let record = emitting_key(chord_t(), 0);
        let mut life = PaneLife::Held;
        let driven = drive_records_on(
            &snapshot(MouseTrack::XtMseBtn),
            vec![press(Key::T, Modifiers::CTRL | Modifiers::SHIFT)],
            vec![record],
            &mut life,
        );
        assert!(
            driven.sent.is_empty(),
            "a bound action sends no key: {:?}",
            driven.sent
        );
        assert_eq!(
            driven.deferred,
            vec![KeyAction::NewTab],
            "the binding still dispatches"
        );
        assert_eq!(life, PaneLife::Held, "and does not close the pane");
    }

    /// The `Delete` of Ctrl+Shift+Delete, the key the default bindings give
    /// `ResetTerminal`.
    fn chord_delete() -> KeyRecord {
        key_record(
            KeyCode::Delete,
            WinitKey::Named(NamedKey::Delete),
            CTRL_SHIFT_SIDES,
        )
    }

    /// The reset key on a held pane has no child to reset: nothing is sent,
    /// the refusal is reported (not deferred, so no later frame step can act
    /// on whichever pane is active by then), and the pane stays held.
    #[test]
    fn the_reset_key_on_a_held_pane_sends_nothing_and_reports_the_refusal() {
        let mut life = PaneLife::Held;
        let driven = drive_records_on(
            &snapshot(MouseTrack::XtMseBtn),
            vec![press(Key::Delete, Modifiers::CTRL | Modifiers::SHIFT)],
            vec![emitting_key(chord_delete(), 0)],
            &mut life,
        );
        assert!(
            driven.sent.is_empty(),
            "no reset reaches the ended child: {:?}",
            driven.sent
        );
        assert_eq!(driven.deferred, Vec::<KeyAction>::new());
        assert_eq!(driven.reset_refused, ResetRefusal::PaneHeld);
        assert_eq!(life, PaneLife::Held, "and the pane is not closed");
    }

    /// The control for the test above: a running pane gets the reset and
    /// reports no refusal.
    #[test]
    fn the_reset_key_on_a_running_pane_is_sent_and_not_deferred() {
        let mut life = PaneLife::Running;
        let driven = drive_records_on(
            &snapshot(MouseTrack::XtMseBtn),
            vec![press(Key::Delete, Modifiers::CTRL | Modifiers::SHIFT)],
            vec![emitting_key(chord_delete(), 0)],
            &mut life,
        );
        assert!(
            matches!(driven.sent.as_slice(), [InputEvent::ResetTerminal]),
            "unexpected events {:?}",
            driven.sent
        );
        assert_eq!(driven.deferred, Vec::<KeyAction>::new());
        assert_eq!(driven.reset_refused, ResetRefusal::NotRefused);
    }

    /// `request_terminal_reset` sends one reset only while the pane's program
    /// runs, and says which it did.
    #[test]
    fn request_terminal_reset_sends_only_while_the_pane_runs() {
        for (life, expected_request, expected_events) in [
            (PaneLife::Running, TerminalResetRequest::Sent, 1),
            (PaneLife::CloseRequested, TerminalResetRequest::PaneHeld, 0),
            (PaneLife::Held, TerminalResetRequest::PaneHeld, 0),
        ] {
            let (tx, rx) = crossbeam_channel::unbounded();
            assert_eq!(request_terminal_reset(&tx, life), expected_request);
            let sent: Vec<InputEvent> = rx.try_iter().collect();
            assert_eq!(sent.len(), expected_events, "{life:?}: {sent:?}");
            assert!(
                sent.iter().all(|e| matches!(e, InputEvent::ResetTerminal)),
                "{life:?}: {sent:?}"
            );
        }
    }

    /// The `T` of Ctrl+Shift+T, the key the default bindings give `NewTab`.
    fn chord_t() -> KeyRecord {
        key_record(
            KeyCode::KeyT,
            WinitKey::Character(SmolStr::new("T")),
            CTRL_SHIFT_SIDES,
        )
    }

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn release(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers,
        }
    }

    fn with_kitty_flags(flags: u32) -> TerminalSnapshot {
        let mut snap = snapshot(MouseTrack::NoTracking);
        snap.kitty_keyboard_flags = flags;
        snap
    }

    /// The bytes of each message sent to the PTY.
    fn key_bytes(sent: &[InputEvent]) -> Vec<Vec<u8>> {
        sent.iter()
            .filter_map(|event| match event {
                InputEvent::Key(bytes) | InputEvent::KeyReport(bytes) => Some(bytes.clone()),
                _ => None,
            })
            .collect()
    }

    /// A running program that asked for key releases gets them; the control
    /// for the held-pane test below. The release arrives as a record, as real
    /// input delivers it.
    #[test]
    fn a_running_pane_with_release_reporting_is_sent_the_release() {
        let release_record = as_release(
            emitting_key(
                key_record(
                    KeyCode::KeyA,
                    WinitKey::Character(SmolStr::new("a")),
                    SideModifiers::default(),
                ),
                0,
            ),
            0,
        );
        let mut life = PaneLife::Running;
        let driven = drive_records_on(
            &with_kitty_flags(0b11),
            vec![release(Key::A, Modifiers::NONE)],
            vec![release_record],
            &mut life,
        );
        assert_eq!(key_bytes(&driven.sent), vec![b"\x1b[97;1:3u".to_vec()]);
    }

    /// The frame of Ctrl+Shift+T as real input carries it: Control and Shift
    /// are records with no egui event, then the `T` key event, then the
    /// releases in reverse order. `T` is bound to `NewTab`.
    fn chord_frame() -> (Vec<Event>, Vec<KeyRecord>) {
        let chord = Modifiers::CTRL | Modifiers::SHIFT;
        let events = vec![press(Key::T, chord), release(Key::T, chord)];
        let records = vec![
            control_press(),
            shift_press(),
            emitting_key(chord_t(), 0),
            as_release(emitting_key(chord_t(), 1), 2),
            as_release(shift_press(), 2),
            as_release(control_press(), 2),
        ];
        (events, records)
    }

    /// The program that asked for key releases and report-all-keys is gone:
    /// the keys of a shortcut that ran, pressed and then released, must not
    /// close the pane. A running pane is sent the modifier keys, so the frame
    /// does exercise the encoder.
    #[test]
    fn a_shortcut_chord_does_not_close_a_held_pane() {
        let (events, records) = chord_frame();
        let mut running = PaneLife::Running;
        let driven = drive_records_on(
            &with_kitty_flags(0b1011),
            events.clone(),
            records.clone(),
            &mut running,
        );
        assert_eq!(
            key_bytes(&driven.sent),
            vec![
                b"\x1b[57442;5u".to_vec(),
                b"\x1b[57441;6u".to_vec(),
                b"\x1b[57441;6:3u".to_vec(),
                b"\x1b[57442;5:3u".to_vec(),
            ],
            "a running pane is sent both modifiers' presses and releases, and the bound `T` in between is not sent"
        );
        assert_eq!(driven.deferred, vec![KeyAction::NewTab]);

        let mut held = PaneLife::Held;
        let driven = drive_records_on(&with_kitty_flags(0b1011), events, records, &mut held);
        assert!(driven.sent.is_empty(), "nothing is sent: {:?}", driven.sent);
        assert_eq!(driven.deferred, vec![KeyAction::NewTab]);
        assert_eq!(held, PaneLife::Held);
    }

    /// With report-all-keys a bare Ctrl or Shift press would encode as a key
    /// of its own; for a held pane they encode nothing, so the chord that
    /// follows still runs and the pane stays open.
    #[test]
    fn modifier_presses_before_a_chord_do_not_close_a_held_pane() {
        let events = vec![press(Key::T, Modifiers::CTRL | Modifiers::SHIFT)];
        let records = vec![control_press(), shift_press(), emitting_key(chord_t(), 0)];
        let mut life = PaneLife::Held;
        let driven = drive_records_on(&with_kitty_flags(8), events, records, &mut life);
        assert!(driven.sent.is_empty(), "nothing is sent: {:?}", driven.sent);
        assert_eq!(driven.deferred, vec![KeyAction::NewTab]);
        assert_eq!(life, PaneLife::Held);
    }

    /// A keypad key that reaches the terminal through egui is still not a
    /// binding, though egui names it like the main-row key that is one.
    #[test]
    fn a_keypad_key_through_egui_runs_no_binding() {
        let ctrl_zero = |code, location| {
            let mut record = key_record(code, WinitKey::Character(SmolStr::new("0")), CTRL_SIDES);
            record.location = location;
            drive_records_on(
                &with_kitty_flags(1),
                vec![press(Key::Num0, Modifiers::CTRL)],
                vec![emitting_key(record, 0)],
                &mut PaneLife::Running,
            )
        };
        let main_row = ctrl_zero(KeyCode::Digit0, KeyLocation::Standard);
        assert_eq!(main_row.deferred, vec![KeyAction::ZoomReset]);
        assert!(main_row.sent.is_empty());

        let keypad = ctrl_zero(KeyCode::Numpad0, KeyLocation::Numpad);
        assert_eq!(keypad.deferred, vec![]);
        assert_eq!(key_bytes(&keypad.sent).len(), 1, "the program gets it");
    }

    /// The same bare modifier press is a key for a running program that asked
    /// for it. egui has no event for a modifier key, so it arrives as a record.
    #[test]
    fn a_running_pane_with_report_all_keys_is_sent_a_bare_modifier() {
        let mut life = PaneLife::Running;
        let driven = drive_records_on(
            &with_kitty_flags(8),
            Vec::new(),
            vec![control_press()],
            &mut life,
        );
        assert_eq!(key_bytes(&driven.sent), vec![b"\x1b[57442;5u".to_vec()]);
    }

    /// A key that a plain terminal would type still closes the held pane, the
    /// kitty flags the dead program left notwithstanding.
    #[test]
    fn a_printable_key_still_closes_a_held_pane_whatever_flags_it_left() {
        for flags in [0b11, 8] {
            let (events, records) = typed_letter("x", KeyCode::KeyX, Key::X);
            let mut life = PaneLife::Held;
            let driven = drive_records_on(&with_kitty_flags(flags), events, records, &mut life);
            assert!(driven.sent.is_empty(), "flags {flags}: {:?}", driven.sent);
            assert_eq!(life, PaneLife::CloseRequested, "flags {flags}");
        }
    }

    /// Queue `events` on a pane in `life` and drain them the way the frame's
    /// raw-key drain does; return what was sent to the PTY.
    fn drain_raw_on(
        snap: &TerminalSnapshot,
        events: Vec<freminal_windowing::RawKeyEvent>,
        life: &mut PaneLife,
    ) -> Vec<InputEvent> {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut pending = events;
        drain_pending_raw_keys(&mut pending, &tx, snap, &[], MacosOptionAsAlt::None, life);
        rx.try_iter().collect()
    }

    /// The raw-key path (keys egui never sees) has the same rule: a release
    /// and a modifier press close nothing; a key press does.
    #[test]
    fn raw_key_releases_and_modifier_presses_do_not_close_a_held_pane() {
        let snap = with_kitty_flags(0b1011);
        let events = || {
            vec![
                released(numlock_on_key(KeyCode::Numpad1, "1")),
                system_key(KeyCode::ShiftLeft, NamedKey::Shift),
            ]
        };
        let mut running = PaneLife::Running;
        let sent = drain_raw_on(&snap, events(), &mut running);
        assert_eq!(
            key_bytes(&sent),
            vec![b"\x1b[57400;1:3u".to_vec(), b"\x1b[57441u".to_vec()],
            "a running pane is sent both, so the held case below tests the gate"
        );

        let mut life = PaneLife::Held;
        let sent = drain_raw_on(&snap, events(), &mut life);
        assert!(sent.is_empty(), "nothing is sent: {sent:?}");
        assert_eq!(life, PaneLife::Held);

        let sent = drain_raw_on(
            &snap,
            vec![numlock_on_key(KeyCode::Numpad1, "1")],
            &mut life,
        );
        assert!(sent.is_empty(), "nothing is sent: {sent:?}");
        assert_eq!(life, PaneLife::CloseRequested);
    }

    #[test]
    fn the_raw_key_drain_reports_only_keys_that_reached_the_pane() {
        let snap = snapshot(MouseTrack::XtMseBtn);
        let drain = |events, life: &mut PaneLife| {
            let (tx, _rx) = crossbeam_channel::unbounded();
            let mut pending = events;
            drain_pending_raw_keys(&mut pending, &tx, &snap, &[], MacosOptionAsAlt::None, life)
        };

        assert_eq!(
            drain(Vec::new(), &mut PaneLife::Running),
            RawKeyDrain::NothingSent
        );
        assert_eq!(
            drain(
                vec![numlock_on_key(KeyCode::Numpad1, "1")],
                &mut PaneLife::Running
            ),
            RawKeyDrain::Sent
        );
        // A key that closes a held pane is not typing into the program.
        assert_eq!(
            drain(
                vec![numlock_on_key(KeyCode::Numpad1, "1")],
                &mut PaneLife::Held
            ),
            RawKeyDrain::NothingSent
        );
        // A release that encodes to nothing under these modes sends nothing.
        assert_eq!(
            drain(
                vec![released(numlock_on_key(KeyCode::Numpad1, "1"))],
                &mut PaneLife::Running
            ),
            RawKeyDrain::NothingSent
        );
    }

    #[test]
    fn delivering_held_back_raw_keys_reports_nothing_sent() {
        let snap = snapshot(MouseTrack::XtMseBtn);
        let deliver = |suppression| {
            let (tx, rx) = crossbeam_channel::unbounded();
            let mut pending = vec![numlock_on_key(KeyCode::Numpad1, "1")];
            let drain = deliver_pending_raw_keys(
                RawKeyQueue::new(&mut pending, &mut HeldKeys::default()),
                suppression,
                &tx,
                &snap,
                &[],
                MacosOptionAsAlt::None,
                &mut PaneLife::Running,
            );
            assert!(pending.is_empty(), "the queue is emptied either way");
            (drain, rx.try_iter().count())
        };

        let (drain, sent) = deliver(super::super::widget::InputSuppression::Suppressed);
        assert_eq!(drain, RawKeyDrain::NothingSent);
        assert_eq!(sent, 0);

        let (drain, sent) = deliver(super::super::widget::InputSuppression::Accepting);
        assert_eq!(drain, RawKeyDrain::Sent);
        assert!(sent > 0);
    }

    /// Deliver one queued stroke of a key after another, each in a frame with
    /// its own suppression, with the window's held keys carried across. What
    /// the program was sent, frame by frame.
    fn delivered_over_frames(
        frames: Vec<(
            super::super::widget::InputSuppression,
            freminal_windowing::RawKeyEvent,
        )>,
    ) -> Vec<Vec<Vec<u8>>> {
        // Flag 2 reports releases, so one that leaks is seen.
        let snap = with_kitty_flags(0b1011);
        let mut held = HeldKeys::default();
        frames
            .into_iter()
            .map(|(suppression, event)| {
                let (tx, rx) = crossbeam_channel::unbounded();
                let mut pending = vec![event];
                let _ = deliver_pending_raw_keys(
                    RawKeyQueue::new(&mut pending, &mut held),
                    suppression,
                    &tx,
                    &snap,
                    &[],
                    MacosOptionAsAlt::None,
                    &mut PaneLife::Running,
                );
                key_bytes(&rx.try_iter().collect::<Vec<_>>())
            })
            .collect()
    }

    /// The program hears nothing of a key that went down while a surface had
    /// the keyboard, however long it is held after the surface has closed.
    #[test]
    fn a_raw_key_held_as_a_surface_closes_stays_quiet_until_pressed_again() {
        use super::super::widget::InputSuppression::{Accepting, Suppressed};
        let one = || numlock_on_key(KeyCode::Numpad1, "1");
        let sent = delivered_over_frames(vec![
            (Suppressed, one()),
            (Accepting, repeated(one())),
            (Accepting, released(one())),
            (Accepting, one()),
        ]);
        assert!(
            sent[..3].iter().all(Vec::is_empty),
            "the held key leaked: {sent:?}"
        );
        assert_eq!(sent[3].len(), 1, "the next press is the program's");
    }

    /// A key the program saw go down is not typed again by a surface that
    /// opened over it, and its release there is not the program's.
    #[test]
    fn a_raw_key_held_as_a_surface_opens_sends_nothing_while_it_is_open() {
        use super::super::widget::InputSuppression::{Accepting, Suppressed};
        let one = || numlock_on_key(KeyCode::Numpad1, "1");
        let sent = delivered_over_frames(vec![
            (Accepting, one()),
            (Suppressed, repeated(one())),
            (Suppressed, released(one())),
            (Accepting, one()),
        ]);
        assert_eq!(sent[0].len(), 1, "the press was the program's");
        assert!(
            sent[1..3].iter().all(Vec::is_empty),
            "the held key leaked: {sent:?}"
        );
        assert_eq!(sent[3].len(), 1, "the next press is the program's");
    }

    #[test]
    fn a_raw_key_closes_a_held_pane_and_sends_nothing() {
        let snap = snapshot(MouseTrack::XtMseBtn);
        let mut life = PaneLife::Held;
        let sent = drain_raw_on(
            &snap,
            vec![numlock_on_key(KeyCode::Numpad1, "1")],
            &mut life,
        );
        assert!(sent.is_empty(), "nothing reaches the PTY: {sent:?}");
        assert_eq!(life, PaneLife::CloseRequested);
    }
}

/// A copy request carries the generation its row numbers are in: the pane's
/// applied reflow, not whatever the snapshot has since published.
#[cfg(test)]
mod copy_reflow_tag_tests {
    use super::*;
    use crate::gui::view_state::{LogicalCell, SelectionState};
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_terminal_emulator::ReflowGeneration;

    fn selected_view_state(applied: ReflowGeneration) -> ViewState {
        let mut vs = ViewState::new();
        vs.applied_reflow = applied;
        vs.selection = SelectionState {
            anchor: Some(LogicalCell {
                col: 0,
                row: RowNumber::new(1),
            }),
            end: Some(LogicalCell {
                col: 4,
                row: RowNumber::new(2),
            }),
            ..SelectionState::default()
        };
        vs
    }

    /// The generation the one `ExtractSelection` on `rx` is tagged with.
    fn tag_of(rx: &crossbeam_channel::Receiver<InputEvent>) -> ReflowGeneration {
        let sent: Vec<InputEvent> = rx.try_iter().collect();
        match sent.as_slice() {
            [InputEvent::ExtractSelection { reflow, .. }] => *reflow,
            other => panic!("expected one ExtractSelection, got {other:?}"),
        }
    }

    #[test]
    fn the_copy_binding_tags_the_request_with_the_applied_generation() {
        // The pane has applied one reflow; its snapshot is still at zero.
        let applied = ReflowGeneration::ZERO.next();
        let mut vs = selected_view_state(applied);
        let (tx, rx) = crossbeam_channel::unbounded();

        dispatch_binding_action(
            KeyAction::Copy,
            &mut vs,
            &tx,
            &TerminalSnapshot::empty(),
            PaneLife::Running,
            &mut Vec::new(),
        );

        assert_eq!(tag_of(&rx), applied);
    }

    #[test]
    fn a_command_output_copy_tags_the_request_with_the_applied_generation() {
        let applied = ReflowGeneration::ZERO.next();
        let mut vs = selected_view_state(applied);
        let (tx, rx) = crossbeam_channel::unbounded();

        request_output_range_copy(&mut vs, &tx, &TerminalSnapshot::empty(), 0, 1);

        assert_eq!(tag_of(&rx), applied);
    }
}

/// While an application has mouse reporting on, Shift+left and Shift+middle are
/// the terminal's: the press, the drag after it and its release select text (or
/// do nothing, for the middle button) and are never reported.
#[cfg(test)]
mod shift_override_input_tests {
    use super::*;
    use crate::gui::terminal::primary_selection::PrimarySupport;
    use freminal_common::buffer_states::modes::mouse::{MouseEncoding, MouseTrack};
    use freminal_common::selection_policy::{MiddleClickPaste, PrimaryOnSelect};

    const MIDDLE_ON: MiddleClickPolicy = MiddleClickPolicy {
        paste: MiddleClickPaste::Enabled,
        support: PrimarySupport::Available,
    };

    const SHIFT: Modifiers = Modifiers {
        shift: true,
        ..Modifiers::NONE
    };

    const PRIMARY_ON: PrimarySelectionPolicy = PrimarySelectionPolicy {
        on_select: PrimaryOnSelect::Enabled,
        support: PrimarySupport::Available,
    };

    fn snapshot(tracking: MouseTrack) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = tracking;
        snap.mouse_encoding = MouseEncoding::Sgr;
        snap.term_width = 80;
        snap.term_height = 24;
        snap.total_rows = 24;
        snap
    }

    /// Cell `(col, row)` at 8x16 px cells, aimed at its centre.
    fn cell_centre(col: u16, row: u16) -> egui::Pos2 {
        egui::pos2(
            f32::from(col).mul_add(8.0, 4.0),
            f32::from(row).mul_add(16.0, 8.0),
        )
    }

    fn button(
        button: PointerButton,
        pressed: bool,
        modifiers: Modifiers,
        pos: egui::Pos2,
    ) -> Event {
        Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        }
    }

    /// Run `events` through the input path as the active pane, under SGR
    /// any-event reporting, and return what reached the PTY.
    fn drive(view_state: &mut ViewState, events: Vec<Event>) -> Vec<InputEvent> {
        drive_as(view_state, events, PaneFocus::Active).0
    }

    /// [`drive`] for a pane with `pane_focus`, also returning what the frame
    /// asked of its caller: whether it saw a left press (click to focus) and
    /// whether it asked for a middle-click paste.
    fn drive_as(
        view_state: &mut ViewState,
        events: Vec<Event>,
        pane_focus: PaneFocus,
    ) -> (Vec<InputEvent>, bool, MiddleClickPasteRequest) {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut input_state = InputState::default();
        input_state.raw.events.extend(events);
        let binding_map = BindingMap::default();
        let result = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap: &snapshot(MouseTrack::XtMseAny),
            input_tx: &input_tx,
            view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: PRIMARY_ON,
            middle_click: MIDDLE_ON,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                scroll_amount: 0.0,
                held_keys: HeldKeys::default(),
            },
        });
        (
            input_rx.try_iter().collect(),
            result.left_mouse_button_pressed,
            result.middle_click_paste,
        )
    }

    fn reports(sent: &[InputEvent]) -> usize {
        sent.iter()
            .filter(|e| matches!(e, InputEvent::PointerInput(_)))
            .count()
    }

    fn extractions(sent: &[InputEvent]) -> usize {
        sent.iter()
            .filter(|e| matches!(e, InputEvent::ExtractSelection { .. }))
            .count()
    }

    #[test]
    fn shift_left_drag_selects_and_reports_nothing() {
        let mut vs = ViewState::new();
        let sent = drive(
            &mut vs,
            vec![
                button(PointerButton::Primary, true, SHIFT, cell_centre(2, 4)),
                Event::PointerMoved(cell_centre(9, 8)),
            ],
        );

        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(vs.selection.is_selecting);
        assert_eq!(
            vs.selection.anchor,
            Some(LogicalCell {
                col: 2,
                row: RowNumber::new(4)
            })
        );
        assert_eq!(
            vs.selection.end,
            Some(LogicalCell {
                col: 9,
                row: RowNumber::new(8)
            }),
            "the drag extends the selection"
        );
        assert!(vs.override_presses.contains(PointerButton::Primary));
    }

    #[test]
    fn shift_left_press_drag_and_release_settles_the_selection_unreported() {
        let mut vs = ViewState::new();
        let sent = drive(
            &mut vs,
            vec![
                button(PointerButton::Primary, true, SHIFT, cell_centre(2, 4)),
                Event::PointerMoved(cell_centre(9, 8)),
                button(PointerButton::Primary, false, SHIFT, cell_centre(9, 8)),
            ],
        );

        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(!vs.selection.is_selecting);
        assert!(vs.selection.has_selection());
        assert!(!vs.override_presses.is_active());
        assert_eq!(
            extractions(&sent),
            1,
            "the selection settles through the same path, so PRIMARY is offered"
        );
    }

    #[test]
    fn without_shift_the_press_is_reported_as_before() {
        let mut vs = ViewState::new();
        let sent = drive(
            &mut vs,
            vec![
                button(
                    PointerButton::Primary,
                    true,
                    Modifiers::NONE,
                    cell_centre(2, 4),
                ),
                button(
                    PointerButton::Primary,
                    false,
                    Modifiers::NONE,
                    cell_centre(2, 4),
                ),
            ],
        );

        assert_eq!(reports(&sent), 2, "press and release are both reported");
        assert!(!vs.selection.is_selecting);
        assert!(!vs.selection.has_selection());
        assert!(!vs.override_presses.is_active());
    }

    #[test]
    fn a_release_without_shift_after_a_shift_press_ends_the_selection_unreported() {
        let mut vs = ViewState::new();
        let sent = drive(
            &mut vs,
            vec![
                button(PointerButton::Primary, true, SHIFT, cell_centre(2, 4)),
                Event::PointerMoved(cell_centre(9, 8)),
                button(
                    PointerButton::Primary,
                    false,
                    Modifiers::NONE,
                    cell_centre(9, 8),
                ),
            ],
        );

        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(!vs.selection.is_selecting, "the release ended the drag");
        assert!(vs.selection.has_selection());
        assert!(!vs.override_presses.is_active());
    }

    #[test]
    fn a_release_outside_the_pane_ends_the_override() {
        let mut vs = ViewState::new();
        let sent = drive(
            &mut vs,
            vec![
                button(PointerButton::Primary, true, SHIFT, cell_centre(2, 4)),
                Event::PointerMoved(cell_centre(9, 8)),
                button(
                    PointerButton::Primary,
                    false,
                    Modifiers::NONE,
                    egui::pos2(900.0, 100.0),
                ),
            ],
        );

        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(!vs.selection.is_selecting);
        assert!(vs.selection.has_selection());
        assert!(!vs.override_presses.is_active());
    }

    #[test]
    fn an_outside_release_with_no_selection_in_progress_still_clears_the_record() {
        // The press cleared an existing selection, so nothing is selecting when
        // the release lands outside the pane.
        let mut vs = ViewState::new();
        vs.selection.anchor = Some(LogicalCell {
            col: 0,
            row: RowNumber::new(0),
        });
        vs.selection.end = Some(LogicalCell {
            col: 3,
            row: RowNumber::new(0),
        });
        let sent = drive(
            &mut vs,
            vec![
                button(PointerButton::Primary, true, SHIFT, cell_centre(2, 4)),
                button(
                    PointerButton::Primary,
                    false,
                    Modifiers::NONE,
                    egui::pos2(900.0, 100.0),
                ),
            ],
        );

        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(!vs.override_presses.is_active());
    }

    #[test]
    fn a_shift_press_with_a_selection_clears_it_and_its_release_is_not_reported() {
        let mut vs = ViewState::new();
        vs.selection.anchor = Some(LogicalCell {
            col: 0,
            row: RowNumber::new(0),
        });
        vs.selection.end = Some(LogicalCell {
            col: 3,
            row: RowNumber::new(0),
        });
        let sent = drive(
            &mut vs,
            vec![
                button(PointerButton::Primary, true, SHIFT, cell_centre(2, 4)),
                button(
                    PointerButton::Primary,
                    false,
                    Modifiers::NONE,
                    cell_centre(2, 4),
                ),
            ],
        );

        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(!vs.selection.has_selection(), "the first click clears");
        assert!(!vs.override_presses.is_active());
    }

    #[test]
    fn shift_middle_press_and_release_are_not_reported() {
        let mut vs = ViewState::new();
        let sent = drive(
            &mut vs,
            vec![button(
                PointerButton::Middle,
                true,
                SHIFT,
                cell_centre(2, 4),
            )],
        );
        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(vs.override_presses.contains(PointerButton::Middle));
        assert!(!vs.selection.is_selecting, "a middle press never selects");

        let sent = drive(
            &mut vs,
            vec![button(
                PointerButton::Middle,
                false,
                Modifiers::NONE,
                cell_centre(2, 4),
            )],
        );
        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(!vs.override_presses.is_active());
    }

    #[test]
    fn a_middle_press_without_shift_is_reported() {
        let mut vs = ViewState::new();
        let sent = drive(
            &mut vs,
            vec![button(
                PointerButton::Middle,
                true,
                Modifiers::NONE,
                cell_centre(2, 4),
            )],
        );
        assert_eq!(reports(&sent), 1, "{sent:?}");
        assert!(!vs.override_presses.is_active());
    }

    #[test]
    fn shift_right_press_is_the_unchanged_context_menu_escape() {
        let mut vs = ViewState::new();
        let sent = drive(
            &mut vs,
            vec![button(
                PointerButton::Secondary,
                true,
                SHIFT,
                cell_centre(10, 7),
            )],
        );

        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(vs.context_menu_cell.is_some());
        assert!(
            !vs.override_presses.is_active(),
            "the right button is not recorded as an override press"
        );
    }

    #[test]
    fn overlapping_shift_presses_each_pair_with_their_own_release() {
        let mut vs = ViewState::new();
        let sent = drive(
            &mut vs,
            vec![
                button(PointerButton::Primary, true, SHIFT, cell_centre(2, 4)),
                button(PointerButton::Middle, true, SHIFT, cell_centre(2, 4)),
                button(
                    PointerButton::Middle,
                    false,
                    Modifiers::NONE,
                    cell_centre(2, 4),
                ),
                button(
                    PointerButton::Primary,
                    false,
                    Modifiers::NONE,
                    cell_centre(2, 4),
                ),
            ],
        );

        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(!vs.override_presses.is_active());
    }

    #[test]
    fn a_stale_record_does_not_swallow_the_next_plain_click() {
        // A Shift+left press whose release never arrived leaves a record. The
        // next plain left press drops it, so that click is reported whole.
        let mut vs = ViewState::new();
        vs.override_presses.record(PointerButton::Primary);
        let sent = drive(
            &mut vs,
            vec![
                button(
                    PointerButton::Primary,
                    true,
                    Modifiers::NONE,
                    cell_centre(2, 4),
                ),
                button(
                    PointerButton::Primary,
                    false,
                    Modifiers::NONE,
                    cell_centre(2, 4),
                ),
            ],
        );

        assert_eq!(reports(&sent), 2, "{sent:?}");
        assert!(!vs.override_presses.is_active());
    }

    #[test]
    fn an_inactive_shift_middle_press_and_release_in_one_frame_leave_nothing_recorded() {
        let mut vs = ViewState::new();
        let (sent, _, paste) = drive_as(
            &mut vs,
            vec![
                button(PointerButton::Middle, true, SHIFT, cell_centre(2, 4)),
                button(
                    PointerButton::Middle,
                    false,
                    Modifiers::NONE,
                    cell_centre(2, 4),
                ),
            ],
            PaneFocus::Inactive,
        );

        assert_eq!(paste, MiddleClickPasteRequest::Requested);
        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(!vs.override_presses.is_active());
    }

    #[test]
    fn an_inactive_release_in_a_later_frame_ends_the_recorded_press() {
        let mut vs = ViewState::new();
        let _ = drive_as(
            &mut vs,
            vec![button(
                PointerButton::Middle,
                true,
                SHIFT,
                cell_centre(2, 4),
            )],
            PaneFocus::Inactive,
        );
        assert!(vs.override_presses.contains(PointerButton::Middle));

        // The release lands outside the pane's rect, still inactive.
        let _ = drive_as(
            &mut vs,
            vec![button(
                PointerButton::Middle,
                false,
                Modifiers::NONE,
                egui::pos2(900.0, 100.0),
            )],
            PaneFocus::Inactive,
        );
        assert!(!vs.override_presses.is_active());
    }

    #[test]
    fn a_shift_left_focus_click_on_an_inactive_pane_does_not_report_its_release() {
        let mut vs = ViewState::new();
        let (sent, left_pressed, _) = drive_as(
            &mut vs,
            vec![button(
                PointerButton::Primary,
                true,
                SHIFT,
                cell_centre(2, 4),
            )],
            PaneFocus::Inactive,
        );
        assert!(left_pressed, "the click still focuses the pane");
        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(vs.override_presses.contains(PointerButton::Primary));

        // The pane is active by the time the release arrives.
        let (sent, _, _) = drive_as(
            &mut vs,
            vec![button(
                PointerButton::Primary,
                false,
                Modifiers::NONE,
                cell_centre(2, 4),
            )],
            PaneFocus::Active,
        );
        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(!vs.override_presses.is_active());
    }

    #[test]
    fn a_plain_left_focus_click_is_never_reported_nor_its_drag_and_release() {
        let mut vs = ViewState::new();
        let (sent, left_pressed, _) = drive_as(
            &mut vs,
            vec![button(
                PointerButton::Primary,
                true,
                Modifiers::NONE,
                cell_centre(2, 4),
            )],
            PaneFocus::Inactive,
        );
        assert!(left_pressed);
        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(
            vs.override_presses.contains(PointerButton::Primary),
            "the focus click is held for the terminal, so the drag stays unreported"
        );
        assert!(
            !vs.selection.is_selecting,
            "a focus click does not start a selection"
        );

        // The pane is active for the drag and the release.
        let (sent, _, _) = drive_as(
            &mut vs,
            vec![
                Event::PointerMoved(cell_centre(9, 8)),
                button(
                    PointerButton::Primary,
                    false,
                    Modifiers::NONE,
                    cell_centre(9, 8),
                ),
            ],
            PaneFocus::Active,
        );
        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert!(!vs.override_presses.is_active());

        // The next ordinary click is reported whole.
        let (sent, _, _) = drive_as(
            &mut vs,
            vec![
                button(
                    PointerButton::Primary,
                    true,
                    Modifiers::NONE,
                    cell_centre(2, 4),
                ),
                button(
                    PointerButton::Primary,
                    false,
                    Modifiers::NONE,
                    cell_centre(2, 4),
                ),
            ],
            PaneFocus::Active,
        );
        assert_eq!(reports(&sent), 2, "{sent:?}");
    }

    #[test]
    fn window_focus_loss_forgets_the_presses_the_override_holds() {
        let mut vs = ViewState::new();
        vs.override_presses.record(PointerButton::Primary);
        vs.override_presses.record(PointerButton::Middle);

        let _ = drive(&mut vs, vec![Event::WindowFocused(false)]);

        assert!(!vs.override_presses.is_active());
    }

    #[test]
    fn gaining_focus_keeps_the_presses_the_override_holds() {
        let mut vs = ViewState::new();
        vs.override_presses.record(PointerButton::Primary);

        let _ = drive(&mut vs, vec![Event::WindowFocused(true)]);

        assert!(vs.override_presses.contains(PointerButton::Primary));
    }

    #[test]
    fn another_buttons_override_press_does_not_stop_a_selection_drag_being_reported_on() {
        // Shift+middle is down; a selection drag that is not the override's is
        // in progress (reporting came on mid-drag). Its motion is the
        // application's to be told about, not the override's to extend.
        let mut vs = ViewState::new();
        let cell = LogicalCell {
            col: 2,
            row: RowNumber::new(4),
        };
        vs.selection.anchor = Some(cell);
        vs.selection.end = Some(cell);
        vs.selection.is_selecting = true;
        vs.override_presses.record(PointerButton::Middle);

        let _ = drive(&mut vs, vec![Event::PointerMoved(cell_centre(9, 8))]);

        assert_eq!(
            vs.selection.end,
            Some(cell),
            "the motion is left to the reporting path"
        );
    }

    #[test]
    fn a_shift_left_drag_still_extends_while_a_middle_override_press_is_down() {
        let mut vs = ViewState::new();
        let sent = drive(
            &mut vs,
            vec![
                button(PointerButton::Middle, true, SHIFT, cell_centre(1, 1)),
                button(PointerButton::Primary, true, SHIFT, cell_centre(2, 4)),
                Event::PointerMoved(cell_centre(9, 8)),
            ],
        );

        assert_eq!(reports(&sent), 0, "{sent:?}");
        assert_eq!(
            vs.selection.end,
            Some(LogicalCell {
                col: 9,
                row: RowNumber::new(8)
            })
        );
    }

    #[test]
    fn a_plain_left_drag_is_reported_while_a_middle_override_press_is_down() {
        let mut vs = ViewState::new();
        let sent = drive(
            &mut vs,
            vec![
                button(PointerButton::Middle, true, SHIFT, cell_centre(1, 1)),
                button(
                    PointerButton::Primary,
                    true,
                    Modifiers::NONE,
                    cell_centre(2, 4),
                ),
                Event::PointerMoved(cell_centre(9, 8)),
            ],
        );

        assert_eq!(reports(&sent), 1, "only the plain left press: {sent:?}");
        assert!(
            !vs.selection.is_selecting,
            "the left press is the application's"
        );
    }
}

/// A middle press the terminal keeps asks for the PRIMARY selection to be
/// pasted into its pane, active or not; one that is reported to the
/// application, or made with the feature off or PRIMARY unsupported, does not.
#[cfg(test)]
mod middle_click_paste_input_tests {
    use super::*;
    use crate::gui::terminal::primary_selection::PrimarySupport;
    use freminal_common::buffer_states::modes::mouse::MouseEncoding;
    use freminal_common::selection_policy::MiddleClickPaste;

    const SHIFT: Modifiers = Modifiers {
        shift: true,
        ..Modifiers::NONE
    };

    const ENABLED: MiddleClickPolicy = MiddleClickPolicy {
        paste: MiddleClickPaste::Enabled,
        support: PrimarySupport::Available,
    };

    const REPORTING: [MouseTrack; 4] = [
        MouseTrack::XtMsex10,
        MouseTrack::XtMseX11,
        MouseTrack::XtMseBtn,
        MouseTrack::XtMseAny,
    ];

    // ── through the input path ───────────────────────────────────────────

    fn snapshot(tracking: MouseTrack) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = tracking;
        snap.mouse_encoding = MouseEncoding::Sgr;
        snap.term_width = 80;
        snap.term_height = 24;
        snap.total_rows = 24;
        snap
    }

    /// Cell `(col, row)` at 8x16 px cells, aimed at its centre.
    fn cell_centre(col: u16, row: u16) -> egui::Pos2 {
        egui::pos2(
            f32::from(col).mul_add(8.0, 4.0),
            f32::from(row).mul_add(16.0, 8.0),
        )
    }

    fn button(
        button: PointerButton,
        pressed: bool,
        modifiers: Modifiers,
        pos: egui::Pos2,
    ) -> Event {
        Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        }
    }

    fn middle_press(modifiers: Modifiers) -> Event {
        button(PointerButton::Middle, true, modifiers, cell_centre(2, 4))
    }

    /// What one frame of input did.
    struct Frame {
        request: MiddleClickPasteRequest,
        left_pressed: bool,
        sent: Vec<InputEvent>,
    }

    impl Frame {
        fn reports(&self) -> usize {
            self.sent
                .iter()
                .filter(|e| matches!(e, InputEvent::PointerInput(_)))
                .count()
        }
    }

    /// Run `events` through the input path for a pane in `focus` and `life`
    /// under `tracking`, with `policy`, and return what it did.
    fn drive(
        view_state: &mut ViewState,
        focus: PaneFocus,
        life: &mut PaneLife,
        tracking: MouseTrack,
        policy: MiddleClickPolicy,
        events: Vec<Event>,
    ) -> Frame {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut input_state = InputState::default();
        input_state.raw.events.extend(events);
        let binding_map = BindingMap::default();
        let result = write_input_to_terminal(WriteInputParams {
            pane_life: life,
            input: &input_state,
            snap: &snapshot(tracking),
            input_tx: &input_tx,
            view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus: focus,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: PrimarySelectionPolicy::DISABLED,
            middle_click: policy,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                scroll_amount: 0.0,
                held_keys: HeldKeys::default(),
            },
        });
        Frame {
            request: result.middle_click_paste,
            left_pressed: result.left_mouse_button_pressed,
            sent: input_rx.try_iter().collect(),
        }
    }

    fn active(tracking: MouseTrack, policy: MiddleClickPolicy, events: Vec<Event>) -> Frame {
        drive(
            &mut ViewState::new(),
            PaneFocus::Active,
            &mut PaneLife::Running,
            tracking,
            policy,
            events,
        )
    }

    fn inactive(tracking: MouseTrack, policy: MiddleClickPolicy, events: Vec<Event>) -> Frame {
        drive(
            &mut ViewState::new(),
            PaneFocus::Inactive,
            &mut PaneLife::Running,
            tracking,
            policy,
            events,
        )
    }

    #[test]
    fn a_middle_press_with_reporting_off_asks_for_a_paste_and_sends_nothing() {
        let frame = active(
            MouseTrack::NoTracking,
            ENABLED,
            vec![middle_press(Modifiers::NONE)],
        );

        assert_eq!(frame.request, MiddleClickPasteRequest::Requested);
        assert!(frame.sent.is_empty(), "{:?}", frame.sent);
        assert!(!frame.left_pressed);
    }

    #[test]
    fn a_middle_press_with_reporting_on_goes_to_the_application_not_to_a_paste() {
        for tracking in REPORTING {
            let frame = active(
                tracking.clone(),
                ENABLED,
                vec![middle_press(Modifiers::NONE)],
            );

            assert_eq!(
                frame.request,
                MiddleClickPasteRequest::NotRequested,
                "{tracking:?}"
            );
            assert_eq!(frame.reports(), 1, "{tracking:?}: the press is reported");
        }
    }

    #[test]
    fn shift_takes_a_middle_press_from_the_application_and_pastes() {
        for tracking in REPORTING {
            let mut vs = ViewState::new();
            let frame = drive(
                &mut vs,
                PaneFocus::Active,
                &mut PaneLife::Running,
                tracking.clone(),
                ENABLED,
                vec![middle_press(SHIFT)],
            );

            assert_eq!(
                frame.request,
                MiddleClickPasteRequest::Requested,
                "{tracking:?}"
            );
            assert_eq!(frame.reports(), 0, "{tracking:?}: nothing is reported");
            assert!(vs.override_presses.contains(PointerButton::Middle));
        }
    }

    #[test]
    fn the_config_off_or_primary_unavailable_asks_for_nothing() {
        for policy in [
            MiddleClickPolicy {
                paste: MiddleClickPaste::Disabled,
                support: PrimarySupport::Available,
            },
            MiddleClickPolicy {
                paste: MiddleClickPaste::Enabled,
                support: PrimarySupport::Unavailable,
            },
        ] {
            let frame = active(
                MouseTrack::NoTracking,
                policy,
                vec![middle_press(Modifiers::NONE)],
            );
            assert_eq!(frame.request, MiddleClickPasteRequest::NotRequested);
        }
    }

    #[test]
    fn only_a_middle_press_inside_the_pane_asks_for_a_paste() {
        let outside = egui::pos2(900.0, 100.0);
        let events = [
            button(PointerButton::Middle, true, Modifiers::NONE, outside),
            button(
                PointerButton::Middle,
                false,
                Modifiers::NONE,
                cell_centre(2, 4),
            ),
            button(
                PointerButton::Primary,
                true,
                Modifiers::NONE,
                cell_centre(2, 4),
            ),
            button(
                PointerButton::Secondary,
                true,
                Modifiers::NONE,
                cell_centre(2, 4),
            ),
        ];
        for event in events {
            let frame = active(MouseTrack::NoTracking, ENABLED, vec![event.clone()]);
            assert_eq!(
                frame.request,
                MiddleClickPasteRequest::NotRequested,
                "{event:?}"
            );
        }
    }

    #[test]
    fn a_pane_scrolled_back_into_history_pastes_even_with_reporting_on() {
        // Reporting is suppressed while scrolled back, so the press is not the
        // application's.
        let mut vs = ViewState::new();
        vs.scroll_offset = 3;
        let frame = drive(
            &mut vs,
            PaneFocus::Active,
            &mut PaneLife::Running,
            MouseTrack::XtMseAny,
            ENABLED,
            vec![middle_press(Modifiers::NONE)],
        );

        assert_eq!(frame.request, MiddleClickPasteRequest::Requested);
        assert_eq!(frame.reports(), 0);
    }

    #[test]
    fn a_held_pane_pastes_even_with_reporting_left_on() {
        // The program has ended: nothing listens for reports, so the press is
        // the terminal's. The paste then meets the held-pane gate.
        let frame = drive(
            &mut ViewState::new(),
            PaneFocus::Active,
            &mut PaneLife::Held,
            MouseTrack::XtMseAny,
            ENABLED,
            vec![middle_press(Modifiers::NONE)],
        );

        assert_eq!(frame.request, MiddleClickPasteRequest::Requested);
        assert_eq!(frame.reports(), 0);
    }

    // ── an inactive pane ─────────────────────────────────────────────────

    #[test]
    fn a_middle_press_on_an_inactive_pane_with_reporting_off_asks_for_a_paste() {
        let frame = inactive(
            MouseTrack::NoTracking,
            ENABLED,
            vec![middle_press(Modifiers::NONE)],
        );

        assert_eq!(frame.request, MiddleClickPasteRequest::Requested);
        assert!(!frame.left_pressed, "a middle press is not a left click");
        assert!(frame.sent.is_empty(), "an inactive pane is sent nothing");
    }

    #[test]
    fn a_shift_middle_press_on_an_inactive_pane_with_reporting_on_asks_for_a_paste() {
        for tracking in REPORTING {
            let mut vs = ViewState::new();
            let frame = drive(
                &mut vs,
                PaneFocus::Inactive,
                &mut PaneLife::Running,
                tracking.clone(),
                ENABLED,
                vec![middle_press(SHIFT)],
            );

            assert_eq!(
                frame.request,
                MiddleClickPasteRequest::Requested,
                "{tracking:?}"
            );
            assert!(frame.sent.is_empty(), "{tracking:?}");
            assert!(
                vs.override_presses.contains(PointerButton::Middle),
                "{tracking:?}: the release that follows, once the pane is active, is not reported"
            );
        }
    }

    #[test]
    fn a_plain_middle_press_on_an_inactive_pane_with_reporting_on_does_nothing() {
        // The press is the application's, and an inactive pane never reports:
        // it is neither a paste nor a focus click.
        for tracking in REPORTING {
            let mut vs = ViewState::new();
            let frame = drive(
                &mut vs,
                PaneFocus::Inactive,
                &mut PaneLife::Running,
                tracking.clone(),
                ENABLED,
                vec![middle_press(Modifiers::NONE)],
            );

            assert_eq!(
                frame.request,
                MiddleClickPasteRequest::NotRequested,
                "{tracking:?}"
            );
            assert!(!frame.left_pressed, "{tracking:?}");
            assert!(frame.sent.is_empty(), "{tracking:?}");
            assert!(!vs.override_presses.is_active(), "{tracking:?}");
        }
    }

    #[test]
    fn an_inactive_pane_ignores_a_middle_press_with_the_feature_off() {
        let frame = inactive(
            MouseTrack::NoTracking,
            MiddleClickPolicy::DISABLED,
            vec![middle_press(Modifiers::NONE)],
        );

        assert_eq!(frame.request, MiddleClickPasteRequest::NotRequested);
    }

    #[test]
    fn an_inactive_pane_still_reports_a_left_press_for_click_to_focus() {
        let frame = inactive(
            MouseTrack::NoTracking,
            ENABLED,
            vec![button(
                PointerButton::Primary,
                true,
                Modifiers::NONE,
                cell_centre(2, 4),
            )],
        );

        assert!(frame.left_pressed);
        assert_eq!(frame.request, MiddleClickPasteRequest::NotRequested);
    }
}

/// Typing into a pane acknowledges the `done` and `error` program-status
/// records it holds; nothing else does.
#[cfg(test)]
mod program_status_ack_tests {
    use super::*;
    use crate::gui::program_status_badge::{ProgramStatusBadge, shown_badge};
    use crate::gui::test_support::status_entry;
    use freminal_common::buffer_states::program_status::ReportedState;
    use std::sync::Arc;

    fn snapshot_with_error() -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.term_width = 80;
        snap.term_height = 24;
        snap.total_rows = 24;
        snap.program_status = vec![status_entry(ReportedState::Error, 7)].into();
        snap
    }

    /// One frame of `events` into a pane in `focus`; returns what was sent to
    /// its PTY and the badge its tab would show afterwards.
    fn frame(
        snap: &TerminalSnapshot,
        focus: PaneFocus,
        events: Vec<Event>,
        targets: &[super::super::key_input::BroadcastTarget],
    ) -> (Vec<InputEvent>, Option<ProgramStatusBadge>) {
        let table = KeyIdentityTable::build(&events, SideModifiers::default(), Vec::new());
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut view_state = ViewState::new();
        let mut input_state = InputState::default();
        input_state.raw.events = events;
        let binding_map = BindingMap::default();
        let _ = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap,
            input_tx: &input_tx,
            view_state: &mut view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus: focus,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: targets,
            key_identities: &table,
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: PrimarySelectionPolicy::DISABLED,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                scroll_amount: 0.0,
                held_keys: HeldKeys::default(),
            },
        });
        (
            input_rx.try_iter().collect(),
            shown_badge(&snap.program_status, view_state.program_status_ack),
        )
    }

    #[test]
    fn typing_into_the_focused_pane_acknowledges_its_error() {
        let snap = snapshot_with_error();
        let (sent, badge) = frame(
            &snap,
            PaneFocus::Active,
            vec![Event::Text("a".to_owned())],
            &[],
        );
        assert!(matches!(sent.as_slice(), [InputEvent::Key(_)]), "{sent:?}");
        assert_eq!(badge, None);
    }

    #[test]
    fn a_frame_without_typing_leaves_the_error_showing() {
        let snap = snapshot_with_error();
        let (sent, badge) = frame(&snap, PaneFocus::Active, vec![Event::PointerGone], &[]);
        assert!(sent.is_empty());
        assert_eq!(badge, Some(ProgramStatusBadge::Error));
    }

    #[test]
    fn typing_is_not_seen_by_a_pane_that_is_not_focused() {
        let snap = snapshot_with_error();
        let (sent, badge) = frame(
            &snap,
            PaneFocus::Inactive,
            vec![Event::Text("a".to_owned())],
            &[],
        );
        assert!(sent.is_empty(), "an inactive pane is sent nothing");
        assert_eq!(badge, Some(ProgramStatusBadge::Error));
    }

    #[test]
    fn typing_with_broadcast_on_acknowledges_the_typed_into_pane_and_delivers_the_copy() {
        // The typed-into pane is acknowledged and the copy is delivered. The
        // recipient's view state is not an input of the typing path, so what
        // the recipient shows is decided by its own acknowledgement, which
        // nothing here advances.
        let typed_into = snapshot_with_error();
        let recipient_snapshot =
            Arc::new(arc_swap::ArcSwap::from_pointee(TerminalSnapshot::empty()));
        let (recipient_tx, recipient_rx) = crossbeam_channel::unbounded();
        let targets = [super::super::key_input::BroadcastTarget {
            input_tx: recipient_tx,
            snapshot: Arc::clone(&recipient_snapshot),
        }];

        let (_, badge) = frame(
            &typed_into,
            PaneFocus::Active,
            vec![Event::Text("a".to_owned())],
            &targets,
        );

        assert_eq!(badge, None, "the pane typed into is acknowledged");
        assert_eq!(recipient_rx.try_iter().count(), 1, "the copy was delivered");
    }

    #[test]
    fn a_report_after_typing_shows_again() {
        let mut view_state = ViewState::new();
        let snap = snapshot_with_error();
        acknowledge_typing(&mut view_state, &snap);
        assert_eq!(
            shown_badge(&snap.program_status, view_state.program_status_ack),
            None
        );
        let mut again = TerminalSnapshot::empty();
        again.program_status = vec![status_entry(ReportedState::Error, 8)].into();
        assert_eq!(
            shown_badge(&again.program_status, view_state.program_status_ack),
            Some(ProgramStatusBadge::Error)
        );
    }
}

/// What the per-event trace line may contain: the kind and length of typed,
/// pasted and IME text, never the text.
#[cfg(test)]
mod event_log_tests {
    use super::*;
    use freminal_terminal_emulator::log_capture::capture;

    const MARKER: &str = "SECRETSECRET";

    fn run_frame(events: Vec<Event>) -> Vec<freminal_terminal_emulator::log_capture::Captured> {
        let snap = TerminalSnapshot::empty();
        let table = KeyIdentityTable::build(&events, SideModifiers::default(), Vec::new());
        let (input_tx, _input_rx) = crossbeam_channel::unbounded();
        let mut view_state = ViewState::new();
        let mut input_state = InputState::default();
        input_state.raw.events = events;
        let binding_map = BindingMap::default();
        capture(|| {
            let _ = write_input_to_terminal(WriteInputParams {
                pane_life: &mut PaneLife::Running,
                input: &input_state,
                snap: &snap,
                input_tx: &input_tx,
                view_state: &mut view_state,
                character_size_x: 8.0,
                character_size_y: 16.0,
                pixels_per_point: 1.0,
                terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
                repeat_characters: Decarm::default(),
                binding_map: &binding_map,
                pane_focus: PaneFocus::Active,
                recording_ctx: None,
                placeholder_rects: &[],
                key_broadcast_targets: &[],
                key_identities: &table,
                macos_option_as_alt: MacosOptionAsAlt::None,
                host_platform: HostPlatform::CURRENT,
                primary_selection: PrimarySelectionPolicy::DISABLED,
                middle_click: MiddleClickPolicy::DISABLED,
                prompt_click: PromptClickPolicy::Disabled,
                now: Instant::now(),
                carry: InputCarryState {
                    last_reported_mouse_pos: None,
                    scroll_amount: 0.0,
                    held_keys: HeldKeys::default(),
                },
            });
        })
    }

    #[test]
    fn typed_pasted_and_composed_text_never_reaches_the_log() {
        let events = vec![
            Event::Paste(format!("{MARKER} pasted")),
            Event::Text(MARKER.to_owned()),
            Event::Ime(egui::ImeEvent::Commit(format!("{MARKER} committed"))),
            Event::Ime(egui::ImeEvent::Preedit {
                text: format!("{MARKER} composing"),
                active_range_chars: None,
            }),
        ];

        let logged = run_frame(events);

        for (level, text) in &logged {
            assert!(
                !text.contains(MARKER),
                "text leaked into a {level} log line: {text}"
            );
        }
        let lines: Vec<&str> = logged.iter().map(|(_, text)| text.as_str()).collect();
        for expected in [
            "event: Paste (19 bytes)",
            "event: Text (12 bytes)",
            "event: Ime Commit (22 bytes)",
            "event: Ime Preedit (22 bytes)",
        ] {
            assert!(
                lines.iter().any(|line| line.contains(expected)),
                "no log line says {expected:?}: {lines:?}"
            );
        }
    }

    #[test]
    fn events_without_text_keep_their_debug_form() {
        assert_eq!(describe_event_for_log(&Event::PointerGone), "PointerGone");
    }

    #[test]
    fn images_selections_and_accessibility_actions_do_not_reach_the_log() {
        let image = Event::PasteImage(std::sync::Arc::new(egui::ColorImage::filled(
            [3, 2],
            egui::Color32::RED,
        )));
        assert_eq!(describe_event_for_log(&image), "PasteImage (3x2 pixels)");

        let selection = Event::MiddleClickPaste {
            pos: egui::Pos2::ZERO,
            text: MARKER.to_owned(),
        };
        let described = describe_event_for_log(&selection);
        assert!(described.starts_with("MiddleClickPaste ("), "{described}");
        assert!(!described.contains(MARKER), "{described}");

        let action = Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::SetValue,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: egui::accesskit::NodeId(1),
            data: Some(egui::accesskit::ActionData::Value(MARKER.into())),
        });
        let described = describe_event_for_log(&action);
        assert_eq!(described, "AccessKitActionRequest");
        assert!(!described.contains(MARKER));
    }
}

#[cfg(test)]
mod prompt_click_input_tests {
    //! A click on a shell prompt through `write_input_to_terminal`: the
    //! gestures that send the shell its keys or the click report, and every
    //! one that must send nothing.

    use super::*;
    use crate::gui::terminal::key_input::BroadcastTarget;
    use crate::gui::view_state::DOUBLE_CLICK_TIMEOUT;
    use freminal_terminal_emulator::interface::TerminalEmulator;
    use freminal_terminal_emulator::recording;
    use std::time::Duration;

    const COLS: usize = 20;
    const ROWS: usize = 6;
    /// Three Left presses.
    const LEFT_THREE: &[u8] = b"\x1b[D\x1b[D\x1b[D";

    /// A terminal showing the prompt `$ hello` after an `A` carrying
    /// `options`, with the cursor at the end of the input (column 7).
    fn prompt_snapshot(options: &str) -> TerminalSnapshot {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        assert!(emu.set_win_size(COLS, ROWS, 8, 16).is_ok());
        emu.handle_incoming_data(format!("\x1b]133;A;{options}\x1b\\$ ").as_bytes());
        emu.handle_incoming_data(b"\x1b]133;B\x1b\\hello");
        emu.build_snapshot()
    }

    /// The pointer position over the middle of column `col` of screen row 0
    /// (cells are 8 by 16 points).
    fn over(col: usize) -> egui::Pos2 {
        egui::pos2(
            f32::from(u16::try_from(col).unwrap_or(0)).mul_add(8.0, 4.0),
            8.0,
        )
    }

    fn button(col: usize, pressed: bool, modifiers: Modifiers) -> Event {
        Event::PointerButton {
            pos: over(col),
            button: PointerButton::Primary,
            pressed,
            modifiers,
        }
    }

    /// A press and release on `col`, nothing held.
    fn click_on(col: usize) -> Vec<Event> {
        vec![
            button(col, true, Modifiers::NONE),
            button(col, false, Modifiers::NONE),
        ]
    }

    fn cell(snap: &TerminalSnapshot, col: usize) -> LogicalCell {
        LogicalCell {
            col,
            row: snap.row_number_at(visible_window_start(snap)),
        }
    }

    /// One frame of input for a pane, with every knob a click depends on.
    struct Gesture {
        snap: TerminalSnapshot,
        events: Vec<Event>,
        focus: PaneFocus,
        life: PaneLife,
        policy: PromptClickPolicy,
        view_state: ViewState,
        /// The instant the frame runs at. Every time a test sets on the view
        /// state is an offset from this, so no result depends on how long the
        /// test takes.
        now: Instant,
    }

    /// What the frame did.
    struct Outcome {
        sent: Vec<InputEvent>,
        broadcast: Vec<InputEvent>,
        life: PaneLife,
        view_state: ViewState,
    }

    impl Outcome {
        /// The payloads of the key messages the pane's child received.
        fn keys(&self) -> Vec<Vec<u8>> {
            self.sent
                .iter()
                .filter_map(|event| match event {
                    InputEvent::Key(bytes) => Some(bytes.clone()),
                    _ => None,
                })
                .collect()
        }

        /// The payloads of the pointer messages the pane's child received.
        fn pointer(&self) -> Vec<Vec<u8>> {
            self.sent
                .iter()
                .filter_map(|event| match event {
                    InputEvent::PointerInput(bytes) => Some(bytes.clone()),
                    _ => None,
                })
                .collect()
        }
    }

    impl Gesture {
        fn new(snap: TerminalSnapshot, events: Vec<Event>) -> Self {
            Self {
                snap,
                events,
                focus: PaneFocus::Active,
                life: PaneLife::Running,
                policy: PromptClickPolicy::Enabled,
                view_state: ViewState::new(),
                now: Instant::now(),
            }
        }

        fn run(self) -> Outcome {
            self.run_recorded(None)
        }

        fn run_recorded(mut self, recording_ctx: Option<&RecordingContext<'_>>) -> Outcome {
            let table = KeyIdentityTable::build(&self.events, SideModifiers::default(), Vec::new());
            let (input_tx, input_rx) = crossbeam_channel::unbounded();
            let (target, target_rx) = BroadcastTarget::with_snapshot(self.snap.clone());
            let mut input_state = InputState::default();
            input_state.raw.events = std::mem::take(&mut self.events);
            let binding_map = BindingMap::default();

            let _ = write_input_to_terminal(WriteInputParams {
                input: &input_state,
                snap: &self.snap,
                input_tx: &input_tx,
                view_state: &mut self.view_state,
                pane_life: &mut self.life,
                character_size_x: 8.0,
                character_size_y: 16.0,
                pixels_per_point: 1.0,
                terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
                repeat_characters: Decarm::default(),
                binding_map: &binding_map,
                pane_focus: self.focus,
                recording_ctx,
                placeholder_rects: &[],
                key_broadcast_targets: &[target],
                key_identities: &table,
                macos_option_as_alt: MacosOptionAsAlt::None,
                host_platform: HostPlatform::CURRENT,
                primary_selection: PrimarySelectionPolicy::DISABLED,
                middle_click: MiddleClickPolicy::DISABLED,
                prompt_click: self.policy,
                now: self.now,
                carry: InputCarryState {
                    last_reported_mouse_pos: None,
                    scroll_amount: 0.0,
                    held_keys: HeldKeys::default(),
                },
            });

            Outcome {
                sent: input_rx.try_iter().collect(),
                broadcast: target_rx.try_iter().collect(),
                life: self.life,
                view_state: self.view_state,
            }
        }
    }

    /// No messages of a kind.
    fn nothing() -> Vec<Vec<u8>> {
        Vec::new()
    }

    fn cursor_keys_prompt(events: Vec<Event>) -> Gesture {
        Gesture::new(prompt_snapshot("cl=line"), events)
    }

    #[test]
    fn a_click_sends_the_keys_that_move_the_cursor_to_it() {
        // `$ hello` with the cursor at column 7; column 4 is three cells back.
        let out = cursor_keys_prompt(click_on(4)).run();
        assert_eq!(out.keys(), vec![LEFT_THREE.to_vec()]);
        assert_eq!(out.pointer(), nothing());
    }

    #[test]
    fn a_click_is_never_broadcast_to_other_panes() {
        let out = cursor_keys_prompt(click_on(4)).run();
        assert!(!out.keys().is_empty(), "fixture: the click sent keys");
        assert_eq!(out.broadcast.len(), 0, "{:?}", out.broadcast);

        let out = Gesture::new(prompt_snapshot("click_events=1"), click_on(4)).run();
        assert!(
            !out.pointer().is_empty(),
            "fixture: the click sent a report"
        );
        assert_eq!(out.broadcast.len(), 0, "{:?}", out.broadcast);
    }

    #[test]
    fn a_click_events_prompt_gets_the_click_as_a_pointer_report() {
        let out = Gesture::new(prompt_snapshot("click_events=1"), click_on(4)).run();
        assert_eq!(out.pointer(), vec![b"\x1b[<0;5;1M".to_vec()]);
        assert_eq!(out.keys(), nothing());
    }

    #[test]
    fn a_click_is_recorded_as_the_bytes_it_sent() {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let path = dir.path().join("click.frec");
        let metadata = recording::RecordingMetadata {
            freminal_version: "test".to_string(),
            created_at: 0,
            term: "xterm-freminal".to_string(),
            initial_topology: recording::TopologySnapshot { windows: vec![] },
            scrollback_limit: 100,
        };
        let (handle, mut join) = recording::start_recording(&path, metadata, 64).expect("start");
        let echo_off = std::sync::atomic::AtomicBool::new(false);
        let ctx = RecordingContext {
            handle: &handle,
            window_id: 0,
            pane_id: 0,
            echo_off: &echo_off,
        };
        let out = cursor_keys_prompt(click_on(4)).run_recorded(Some(&ctx));
        assert_eq!(out.keys(), vec![LEFT_THREE.to_vec()]);
        drop(handle);
        join.join();
        let recorded: Vec<Vec<u8>> = recording::parse_recording(&path)
            .expect("parse")
            .events
            .into_iter()
            .filter_map(|event| match event.payload {
                EventPayload::KeyboardInput { encoded, .. } => Some(encoded),
                _ => None,
            })
            .collect();
        assert_eq!(recorded, vec![LEFT_THREE.to_vec()]);
    }

    #[test]
    fn a_click_that_does_not_move_the_cursor_sends_nothing() {
        // Column 7 is where the cursor already is.
        let out = cursor_keys_prompt(click_on(7)).run();
        assert_eq!(out.keys(), nothing());
    }

    #[test]
    fn a_drag_sends_nothing() {
        let events = vec![
            button(4, true, Modifiers::NONE),
            Event::PointerMoved(over(6)),
            button(6, false, Modifiers::NONE),
        ];
        let out = cursor_keys_prompt(events).run();
        assert_eq!(out.keys(), nothing());
        assert!(out.view_state.selection.has_selection(), "it selected");
    }

    #[test]
    fn a_double_click_sends_nothing() {
        let snap = prompt_snapshot("cl=line");
        let mut gesture = Gesture::new(snap.clone(), click_on(4));
        // The first click was half the double-click time before this frame.
        gesture.view_state.last_click_time = gesture.now.checked_sub(DOUBLE_CLICK_TIMEOUT / 2);
        assert!(gesture.view_state.last_click_time.is_some(), "fixture");
        gesture.view_state.last_click_pos = Some(cell(&snap, 4));
        gesture.view_state.click_count = 1;
        let out = gesture.run();
        assert_eq!(out.view_state.click_count, 2, "fixture: the second click");
        assert_eq!(out.keys(), nothing());
    }

    #[test]
    fn a_double_click_sends_only_what_its_first_click_asked_for() {
        let mut events = click_on(4);
        events.extend(click_on(4));
        let out = cursor_keys_prompt(events).run();
        assert_eq!(out.view_state.click_count, 2, "fixture: a double click");
        assert_eq!(out.keys(), vec![LEFT_THREE.to_vec()]);
    }

    #[test]
    fn a_click_with_a_modifier_at_the_press_or_the_release_sends_nothing() {
        let held = [
            Modifiers::CTRL,
            Modifiers::ALT,
            Modifiers::SHIFT,
            Modifiers::MAC_CMD,
        ];
        for modifiers in held {
            let at_press = vec![
                button(4, true, modifiers),
                button(4, false, Modifiers::NONE),
            ];
            let out = cursor_keys_prompt(at_press).run();
            assert_eq!(out.keys(), nothing(), "{modifiers:?} at the press");

            let at_release = vec![
                button(4, true, Modifiers::NONE),
                button(4, false, modifiers),
            ];
            let out = cursor_keys_prompt(at_release).run();
            assert_eq!(out.keys(), nothing(), "{modifiers:?} at the release");
        }
    }

    #[test]
    fn a_click_that_dismisses_a_selection_sends_nothing() {
        let snap = prompt_snapshot("cl=line");
        let mut gesture = Gesture::new(snap.clone(), click_on(4));
        gesture.view_state.selection.anchor = Some(cell(&snap, 0));
        gesture.view_state.selection.end = Some(cell(&snap, 2));
        let out = gesture.run();
        assert!(!out.view_state.selection.has_selection(), "it dismissed");
        assert_eq!(out.keys(), nothing());
    }

    #[test]
    fn a_click_while_the_application_has_mouse_reporting_on_sends_no_keys() {
        let mut snap = prompt_snapshot("cl=line");
        snap.mouse_tracking = MouseTrack::XtMseBtn;
        let out = Gesture::new(snap.clone(), click_on(4)).run();
        assert_eq!(out.keys(), nothing());
        assert_eq!(out.pointer().len(), 2, "the press and release reports");

        // Shift takes the press from the application; it is a modified click.
        let shifted = vec![
            button(4, true, Modifiers::SHIFT),
            button(4, false, Modifiers::SHIFT),
        ];
        let out = Gesture::new(snap, shifted).run();
        assert_eq!(out.keys(), nothing());
    }

    #[test]
    fn a_click_in_a_scrolled_back_view_sends_nothing() {
        let mut gesture = cursor_keys_prompt(click_on(4));
        gesture.view_state.scroll_offset = 3;
        assert_eq!(gesture.run().keys(), nothing());
    }

    #[test]
    fn a_click_in_an_inactive_pane_sends_nothing() {
        let mut gesture = cursor_keys_prompt(click_on(4));
        gesture.focus = PaneFocus::Inactive;
        let out = gesture.run();
        assert_eq!(out.keys(), nothing());
        assert_eq!(out.pointer(), nothing());
    }

    #[test]
    fn a_click_in_a_held_pane_sends_nothing_and_does_not_close_it() {
        for life in [PaneLife::Held, PaneLife::CloseRequested] {
            let mut gesture = cursor_keys_prompt(click_on(4));
            gesture.life = life;
            let out = gesture.run();
            assert_eq!(out.keys(), nothing(), "{life:?}");
            assert_eq!(out.pointer(), nothing(), "{life:?}");
            assert_eq!(out.life, life, "a click does not close a held pane");
        }
    }

    #[test]
    fn a_click_right_after_the_window_gains_focus_sends_nothing() {
        let mut events = vec![Event::WindowFocused(true)];
        events.extend(click_on(4));
        let out = cursor_keys_prompt(events).run();
        assert!(out.view_state.window_focused_at.is_some(), "fixture");
        assert_eq!(out.keys(), nothing());
    }

    #[test]
    fn a_focus_arriving_between_the_press_and_the_release_sends_nothing() {
        let mut events = vec![button(4, true, Modifiers::NONE)];
        events.push(Event::WindowFocused(true));
        events.push(button(4, false, Modifiers::NONE));
        let out = cursor_keys_prompt(events).run();
        assert!(out.view_state.window_focused_at.is_some(), "fixture");
        assert_eq!(out.keys(), nothing());
    }

    /// The pointer over the middle of column `col` of screen row `row`.
    fn over_row(row: usize, col: usize) -> egui::Pos2 {
        let y = f32::from(u16::try_from(row).unwrap_or(0)).mul_add(16.0, 8.0);
        egui::pos2(over(col).x, y)
    }

    /// A terminal with a finished command's output folded above the prompt
    /// `$ hello` (on the last row), and the view state that folds it.
    fn folded_prompt_gesture(options: &str) -> Gesture {
        use std::collections::HashSet;

        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        assert!(emu.set_win_size(COLS, ROWS, 8, 16).is_ok());
        emu.handle_incoming_data(b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\ls\x1b]133;C\x1b\\\r\n");
        emu.handle_incoming_data("out\r\n".repeat(10).as_bytes());
        emu.handle_incoming_data(b"\x1b]133;D;0\x1b\\");
        emu.handle_incoming_data(format!("\x1b]133;A;{options}\x1b\\$ ").as_bytes());
        emu.handle_incoming_data(b"\x1b]133;B\x1b\\hello");
        let snap = emu.build_snapshot();
        // The second prompt's block is still open: only the first is folded.
        let folded: HashSet<_> = snap
            .command_blocks
            .iter()
            .take(1)
            .map(|block| block.id)
            .collect();
        assert_eq!(folded.len(), 1, "fixture: one finished block");
        let InputEvent::ScrollView { extra_rows, .. } = scroll_event(&snap, &folded, 0) else {
            panic!("a scroll window is a ScrollView");
        };
        emu.set_requested_scroll_window(0, extra_rows);
        let snap = emu.build_snapshot();
        assert!(snap.window_extra_rows > 0, "fixture: a fold in view");
        let at = over_row(ROWS - 1, 4);
        let press = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let mut gesture = Gesture::new(snap, vec![press(true), press(false)]);
        gesture.view_state.folded_blocks = folded;
        gesture
    }

    #[test]
    fn a_click_below_a_fold_moves_the_cursor_by_the_clicked_glyphs() {
        let out = folded_prompt_gesture("cl=line").run();
        assert_eq!(out.keys(), vec![LEFT_THREE.to_vec()]);
    }

    #[test]
    fn a_click_below_a_fold_reports_the_shells_own_row() {
        let out = folded_prompt_gesture("click_events=1").run();
        assert_eq!(out.pointer(), vec![b"\x1b[<0;5;6M".to_vec()]);
    }

    #[test]
    fn a_click_long_after_the_window_gained_focus_sends_keys() {
        let mut gesture = cursor_keys_prompt(click_on(4));
        gesture.view_state.window_focused_at = gesture.now.checked_sub(Duration::from_secs(10));
        assert!(gesture.view_state.window_focused_at.is_some(), "fixture");
        assert_eq!(gesture.run().keys(), vec![LEFT_THREE.to_vec()]);
    }

    #[test]
    fn a_click_within_the_grace_of_the_focus_sends_nothing() {
        let mut gesture = cursor_keys_prompt(click_on(4));
        let just_inside = DOUBLE_CLICK_TIMEOUT;
        gesture.view_state.window_focused_at = gesture.now.checked_sub(just_inside);
        assert!(gesture.view_state.window_focused_at.is_some(), "fixture");
        assert_eq!(gesture.run().keys(), nothing());
    }

    #[test]
    fn an_inactive_pane_records_the_window_gaining_focus_and_reports_nothing() {
        let mut gesture = cursor_keys_prompt(vec![Event::WindowFocused(true)]);
        gesture.focus = PaneFocus::Inactive;
        let now = gesture.now;
        let out = gesture.run();
        assert_eq!(out.view_state.window_focused_at, Some(now));
        assert!(
            !out.sent
                .iter()
                .any(|event| matches!(event, InputEvent::FocusChange(_))),
            "an inactive pane is told nothing"
        );
    }

    #[test]
    fn a_click_within_the_grace_that_a_then_inactive_pane_recorded_sends_nothing() {
        // The window gained focus while this pane was inactive; the click
        // that focused it makes the pane active, and is still the focusing
        // click.
        let mut inactive = cursor_keys_prompt(vec![Event::WindowFocused(true)]);
        inactive.focus = PaneFocus::Inactive;
        let focused_at = inactive.now;
        let out = inactive.run();
        assert_eq!(
            out.view_state.window_focused_at,
            Some(focused_at),
            "fixture: the inactive pane recorded the focus"
        );
        let mut gesture = cursor_keys_prompt(click_on(4));
        gesture.view_state = out.view_state;
        // The click comes well inside the grace after the focus.
        gesture.now = focused_at + Duration::from_millis(50);
        assert_eq!(gesture.run().keys(), nothing());
    }

    #[test]
    fn the_setting_off_sends_nothing() {
        let mut gesture = cursor_keys_prompt(click_on(4));
        gesture.policy = PromptClickPolicy::Disabled;
        let out = gesture.run();
        assert_eq!(out.keys(), nothing());
        assert_eq!(out.pointer(), nothing());
    }

    #[test]
    fn a_prompt_that_asked_for_nothing_gets_nothing() {
        let out = Gesture::new(prompt_snapshot("aid=freminal-1"), click_on(4)).run();
        assert_eq!(out.keys(), nothing());
        assert_eq!(out.pointer(), nothing());
    }
}

/// A release reaches the child only for a press this pane reported to it.
#[cfg(test)]
mod reported_press_input_tests {
    use super::*;
    use freminal_common::buffer_states::modes::mouse::{MouseEncoding, MouseTrack};

    const SHIFT: Modifiers = Modifiers {
        shift: true,
        ..Modifiers::NONE
    };

    /// Cell (2, 4) at 8x16 px cells, aimed at its centre.
    const CELL: egui::Pos2 = egui::pos2(20.0, 72.0);

    fn snapshot(tracking: MouseTrack, encoding: MouseEncoding) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = tracking;
        snap.mouse_encoding = encoding;
        snap.term_width = 80;
        snap.term_height = 24;
        snap.total_rows = 24;
        snap
    }

    fn sgr() -> TerminalSnapshot {
        snapshot(MouseTrack::XtMseAny, MouseEncoding::Sgr)
    }

    fn x11() -> TerminalSnapshot {
        snapshot(MouseTrack::XtMseAny, MouseEncoding::X11)
    }

    fn button(button: PointerButton, pressed: bool, modifiers: Modifiers) -> Event {
        Event::PointerButton {
            pos: CELL,
            button,
            pressed,
            modifiers,
        }
    }

    fn press(b: PointerButton) -> Event {
        button(b, true, Modifiers::NONE)
    }

    fn release(b: PointerButton) -> Event {
        button(b, false, Modifiers::NONE)
    }

    /// Run `events` as one frame of a pane and return the reports sent.
    fn drive(
        snap: &TerminalSnapshot,
        view_state: &mut ViewState,
        pane_focus: PaneFocus,
        events: Vec<Event>,
    ) -> Vec<Vec<u8>> {
        drive_with_placeholders(snap, view_state, pane_focus, &[], events)
    }

    /// [`drive`] with fold placeholders on screen.
    fn drive_with_placeholders(
        snap: &TerminalSnapshot,
        view_state: &mut ViewState,
        pane_focus: PaneFocus,
        placeholder_rects: &[(Rect, CommandBlockId)],
        events: Vec<Event>,
    ) -> Vec<Vec<u8>> {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut input_state = InputState::default();
        input_state.raw.events.extend(events);
        let binding_map = BindingMap::default();
        let _ = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &input_state,
            snap,
            input_tx: &input_tx,
            view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &binding_map,
            pane_focus,
            recording_ctx: None,
            placeholder_rects,
            key_broadcast_targets: &[],
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            primary_selection: PrimarySelectionPolicy::DISABLED,
            middle_click: MiddleClickPolicy::DISABLED,
            prompt_click: PromptClickPolicy::Disabled,
            now: Instant::now(),
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                scroll_amount: 0.0,
                held_keys: HeldKeys::default(),
            },
        });
        input_rx
            .try_iter()
            .filter_map(|event| match event {
                InputEvent::PointerInput(bytes) => Some(bytes),
                _ => None,
            })
            .collect()
    }

    fn active(snap: &TerminalSnapshot, vs: &mut ViewState, events: Vec<Event>) -> Vec<Vec<u8>> {
        drive(snap, vs, PaneFocus::Active, events)
    }

    #[test]
    fn a_release_with_no_press_in_this_pane_sends_nothing() {
        for snap in [sgr(), x11()] {
            let mut vs = ViewState::new();
            assert_eq!(
                active(&snap, &mut vs, vec![release(PointerButton::Primary)]),
                Vec::<Vec<u8>>::new(),
                "{:?}",
                snap.mouse_encoding
            );
        }
    }

    #[test]
    fn a_press_then_release_sends_both() {
        let mut vs = ViewState::new();
        assert_eq!(
            active(
                &sgr(),
                &mut vs,
                vec![
                    press(PointerButton::Primary),
                    release(PointerButton::Primary)
                ]
            ),
            vec![b"\x1b[<0;3;5M".to_vec(), b"\x1b[<0;3;5m".to_vec()]
        );
        let mut vs = ViewState::new();
        assert_eq!(
            active(
                &x11(),
                &mut vs,
                vec![
                    press(PointerButton::Primary),
                    release(PointerButton::Primary)
                ]
            ),
            vec![b"\x1b[M #%".to_vec(), b"\x1b[M##%".to_vec()]
        );
    }

    #[test]
    fn each_button_pairs_with_its_own_press() {
        let mut vs = ViewState::new();
        let sent = active(
            &sgr(),
            &mut vs,
            vec![
                press(PointerButton::Primary),
                press(PointerButton::Middle),
                release(PointerButton::Secondary),
                release(PointerButton::Middle),
                release(PointerButton::Primary),
            ],
        );
        assert_eq!(
            sent,
            vec![
                b"\x1b[<0;3;5M".to_vec(),
                b"\x1b[<1;3;5M".to_vec(),
                b"\x1b[<1;3;5m".to_vec(),
                b"\x1b[<0;3;5m".to_vec(),
            ]
        );
    }

    #[test]
    fn a_release_in_another_pane_is_not_reported_and_the_origin_pane_releases_its_press() {
        let snap = sgr();
        let mut pane_a = ViewState::new();
        let mut pane_b = ViewState::new();
        assert_eq!(
            active(&snap, &mut pane_a, vec![press(PointerButton::Primary)]),
            vec![b"\x1b[<0;3;5M".to_vec()]
        );

        // The pane changed mid-press: the release lands in B, which never saw
        // the press.
        assert_eq!(
            active(&snap, &mut pane_b, vec![release(PointerButton::Primary)]),
            Vec::<Vec<u8>>::new()
        );

        // A sees the same release while inactive: the real release is not
        // reported, but A sends the program the release it is owed, at the
        // position it last reported, and stops owing it, so a later lone
        // release in A is not reported either.
        assert_eq!(
            drive(
                &snap,
                &mut pane_a,
                PaneFocus::Inactive,
                vec![release(PointerButton::Primary)]
            ),
            vec![b"\x1b[<0;3;5m".to_vec()]
        );
        assert_eq!(
            active(&snap, &mut pane_a, vec![release(PointerButton::Primary)]),
            Vec::<Vec<u8>>::new()
        );
    }

    #[test]
    fn an_inactive_pane_releases_at_the_last_reported_position_not_where_the_release_landed() {
        let snap = x11();
        let mut vs = ViewState::new();
        let _ = active(&snap, &mut vs, vec![press(PointerButton::Primary)]);
        let elsewhere = Event::PointerButton {
            pos: egui::pos2(60.0, 120.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(
            drive(&snap, &mut vs, PaneFocus::Inactive, vec![elsewhere]),
            vec![b"\x1b[M##%".to_vec()],
            "the legacy release of the press, at cell (2, 4)"
        );
    }

    #[test]
    fn a_release_outside_the_pane_sends_the_owed_release_at_the_last_reported_position() {
        let snap = sgr();
        let mut vs = ViewState::new();
        let _ = active(&snap, &mut vs, vec![press(PointerButton::Primary)]);
        let outside = Event::PointerButton {
            pos: egui::pos2(900.0, 72.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(
            active(&snap, &mut vs, vec![outside]),
            vec![b"\x1b[<0;3;5m".to_vec()],
            "the press position, not the position outside the pane"
        );
        assert_eq!(
            active(&snap, &mut vs, vec![release(PointerButton::Primary)]),
            Vec::<Vec<u8>>::new(),
            "the real release arriving later is unpaired"
        );
    }

    #[test]
    fn a_release_outside_the_pane_in_the_legacy_encoding_sends_the_owed_release() {
        let snap = x11();
        let mut vs = ViewState::new();
        let _ = active(&snap, &mut vs, vec![press(PointerButton::Primary)]);
        let outside = Event::PointerButton {
            pos: egui::pos2(900.0, 72.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(
            active(&snap, &mut vs, vec![outside]),
            vec![b"\x1b[M##%".to_vec()]
        );
    }

    #[test]
    fn a_release_outside_the_pane_after_tracking_ended_or_in_x10_sends_nothing() {
        for later in [
            snapshot(MouseTrack::NoTracking, MouseEncoding::Sgr),
            snapshot(MouseTrack::XtMsex10, MouseEncoding::X11),
        ] {
            let mut vs = ViewState::new();
            let _ = active(&sgr(), &mut vs, vec![press(PointerButton::Primary)]);
            let outside = Event::PointerButton {
                pos: egui::pos2(900.0, 72.0),
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            };
            assert_eq!(
                active(&later, &mut vs, vec![outside]),
                Vec::<Vec<u8>>::new(),
                "{:?}",
                later.mouse_tracking
            );
            assert!(vs.reported_presses.is_empty());
        }
    }

    #[test]
    fn a_release_outside_the_pane_for_an_unreported_press_sends_nothing() {
        let mut vs = ViewState::new();
        let outside = Event::PointerButton {
            pos: egui::pos2(900.0, 72.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(
            active(&sgr(), &mut vs, vec![outside]),
            Vec::<Vec<u8>>::new()
        );
    }

    #[test]
    fn shift_right_click_reports_neither_press_nor_release() {
        let mut vs = ViewState::new();
        assert_eq!(
            active(
                &sgr(),
                &mut vs,
                vec![
                    button(PointerButton::Secondary, true, SHIFT),
                    release(PointerButton::Secondary),
                ]
            ),
            Vec::<Vec<u8>>::new()
        );
        assert!(
            vs.context_menu_cell.is_some(),
            "the press still opens the context menu"
        );
    }

    #[test]
    fn a_press_while_scrolled_back_owes_no_release() {
        let snap = sgr();
        let mut vs = ViewState::new();
        vs.scroll_offset = 5;
        assert_eq!(
            active(&snap, &mut vs, vec![press(PointerButton::Primary)]),
            Vec::<Vec<u8>>::new()
        );
        vs.scroll_offset = 0;
        assert_eq!(
            active(&snap, &mut vs, vec![release(PointerButton::Primary)]),
            Vec::<Vec<u8>>::new()
        );
    }

    #[test]
    fn a_press_before_tracking_was_enabled_owes_no_report_but_the_terminal_finishes_it() {
        let mut vs = ViewState::new();
        let off = snapshot(MouseTrack::NoTracking, MouseEncoding::Sgr);
        assert_eq!(
            active(
                &off,
                &mut vs,
                vec![
                    press(PointerButton::Primary),
                    Event::PointerMoved(egui::pos2(76.0, 136.0)),
                ]
            ),
            Vec::<Vec<u8>>::new()
        );
        assert!(vs.selection.is_selecting);
        let anchor = vs.selection.anchor;
        assert_eq!(
            active(&sgr(), &mut vs, vec![release(PointerButton::Primary)]),
            Vec::<Vec<u8>>::new()
        );
        assert!(!vs.selection.is_selecting, "the terminal's gesture ends");
        assert!(vs.selection.has_selection(), "the selection is kept");
        assert_eq!(vs.selection.anchor, anchor);
    }

    #[test]
    fn a_lone_release_changes_no_terminal_state() {
        let mut vs = ViewState::new();
        assert_eq!(
            active(&sgr(), &mut vs, vec![release(PointerButton::Primary)]),
            Vec::<Vec<u8>>::new()
        );
        assert!(!vs.selection.is_selecting);
        assert!(!vs.selection.has_selection());
        assert!(vs.context_menu_cell.is_none());
    }

    #[test]
    fn tracking_off_still_finishes_the_terminals_own_selection_on_release() {
        let off = snapshot(MouseTrack::NoTracking, MouseEncoding::Sgr);
        let mut vs = ViewState::new();
        let _ = active(&off, &mut vs, vec![press(PointerButton::Primary)]);
        assert!(vs.selection.is_selecting);
        let _ = active(&off, &mut vs, vec![release(PointerButton::Primary)]);
        assert!(!vs.selection.is_selecting);
    }

    #[test]
    fn losing_window_focus_between_press_and_release_sends_the_release_then() {
        let snap = sgr();
        let mut vs = ViewState::new();
        assert_eq!(
            active(&snap, &mut vs, vec![press(PointerButton::Primary)]),
            vec![b"\x1b[<0;3;5M".to_vec()]
        );
        assert_eq!(
            active(&snap, &mut vs, vec![Event::WindowFocused(false)]),
            vec![b"\x1b[<0;3;5m".to_vec()],
            "the release the child is owed, at the last reported position"
        );
        assert_eq!(
            active(&snap, &mut vs, vec![release(PointerButton::Primary)]),
            Vec::<Vec<u8>>::new()
        );
    }

    #[test]
    fn focus_loss_after_a_drag_and_presence_loss_releases_at_the_drag_cell() {
        use crate::gui::published_frame_state::PanePointerReportInputs;
        use crate::gui::terminal::pty_mouse_report::maybe_send_immediate_motion_report;
        use crate::gui::terminal::shift_override::{HeldPress, PressOrigin};

        let snap = snapshot(MouseTrack::XtMseBtn, MouseEncoding::Sgr);
        let mut vs = ViewState::new();
        assert_eq!(
            active(&snap, &mut vs, vec![press(PointerButton::Primary)]),
            vec![b"\x1b[<0;3;5M".to_vec()]
        );
        // Drag to a second cell through the out-of-frame hook.
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        maybe_send_immediate_motion_report(
            &mut vs,
            &snap,
            &input_tx,
            Some(PanePointerReportInputs {
                terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
                cell_size: egui::vec2(8.0, 16.0),
                pixels_per_point: 1.0,
                modal_or_drag: false,
                context_menu: false,
                search_overlay: false,
                command_history: false,
                scrollbar_drag: false,
                scrollbar_hit_rect: None,
            }),
            Some(HeldPress::at_press(
                PointerButton::Primary,
                Modifiers::NONE,
                PressOrigin::Terminal,
            )),
            freminal_windowing::PointerMotionEvent {
                pos: egui::pos2(100.0, 136.0),
                modifiers: Modifiers::NONE,
            },
        );
        assert_eq!(input_rx.try_iter().count(), 1, "the drag is reported");
        // The pointer leaves the pane: the hover baseline goes.
        vs.immediate_mouse_report.reset();
        assert_eq!(
            active(&snap, &mut vs, vec![Event::WindowFocused(false)]),
            vec![b"\x1b[<0;13;9m".to_vec()],
            "released where the program last saw the pointer, the drag cell"
        );
        assert!(vs.reported_presses.is_empty());
    }

    #[test]
    fn the_pointer_leaving_and_returning_keeps_the_release() {
        let snap = sgr();
        let mut vs = ViewState::new();
        let _ = active(&snap, &mut vs, vec![press(PointerButton::Primary)]);
        let _ = active(&snap, &mut vs, vec![Event::PointerGone]);
        assert_eq!(
            active(&snap, &mut vs, vec![release(PointerButton::Primary)]),
            vec![b"\x1b[<0;3;5m".to_vec()]
        );
    }

    #[test]
    fn x10_focus_loss_sends_no_release_for_its_press() {
        let snap = snapshot(MouseTrack::XtMsex10, MouseEncoding::X11);
        let mut vs = ViewState::new();
        let _ = active(&snap, &mut vs, vec![press(PointerButton::Primary)]);
        assert_eq!(
            active(&snap, &mut vs, vec![Event::WindowFocused(false)]),
            Vec::<Vec<u8>>::new()
        );
        assert!(vs.reported_presses.is_empty());
    }

    #[test]
    fn a_press_that_was_not_reported_sends_nothing_at_focus_loss() {
        let off = snapshot(MouseTrack::NoTracking, MouseEncoding::Sgr);
        let mut vs = ViewState::new();
        let _ = active(&off, &mut vs, vec![press(PointerButton::Primary)]);
        assert_eq!(
            active(&sgr(), &mut vs, vec![Event::WindowFocused(false)]),
            Vec::<Vec<u8>>::new()
        );
    }

    #[test]
    fn x10_reports_the_press_only_and_the_release_clears_the_record() {
        let snap = snapshot(MouseTrack::XtMsex10, MouseEncoding::X11);
        let mut vs = ViewState::new();
        assert_eq!(
            active(
                &snap,
                &mut vs,
                vec![
                    press(PointerButton::Primary),
                    release(PointerButton::Primary)
                ]
            ),
            vec![b"\x1b[M #%".to_vec()]
        );
        assert_eq!(
            vs.reported_presses,
            crate::gui::terminal::reported_presses::ReportedPresses::default()
        );
    }

    #[test]
    fn an_inactive_pane_forgets_its_presses_when_the_window_loses_focus() {
        let snap = sgr();
        let mut vs = ViewState::new();
        assert_eq!(
            active(&snap, &mut vs, vec![press(PointerButton::Primary)]),
            vec![b"\x1b[<0;3;5M".to_vec()]
        );
        vs.override_presses.record(PointerButton::Middle);
        // A pane-focus key made another pane active; the window then loses
        // focus while this pane is inactive.
        assert_eq!(
            drive(
                &snap,
                &mut vs,
                PaneFocus::Inactive,
                vec![Event::WindowFocused(false)],
            ),
            vec![b"\x1b[<0;3;5m".to_vec()],
            "the inactive pane releases the press it reported"
        );
        assert!(vs.reported_presses.is_empty());
        assert!(!vs.override_presses.is_active());
        assert_eq!(
            active(&snap, &mut vs, vec![release(PointerButton::Primary)]),
            Vec::<Vec<u8>>::new(),
            "the release of a forgotten press is not owed"
        );
    }

    #[test]
    fn an_inactive_pane_keeps_its_presses_across_other_events() {
        let snap = sgr();
        let mut vs = ViewState::new();
        let _ = active(&snap, &mut vs, vec![press(PointerButton::Primary)]);
        let _ = drive(
            &snap,
            &mut vs,
            PaneFocus::Inactive,
            vec![Event::WindowFocused(true)],
        );
        assert_eq!(
            active(&snap, &mut vs, vec![release(PointerButton::Primary)]),
            vec![b"\x1b[<0;3;5m".to_vec()]
        );
    }

    // ── A drag follows the press record ───────────────────────────────

    /// Whether the out-of-frame hook would now report a drag of the primary
    /// button to a pane in this state, the press having begun over the
    /// terminal. Sent bytes are discarded.
    fn drag_is_reported(snap: &TerminalSnapshot, vs: &mut ViewState) -> bool {
        use crate::gui::published_frame_state::PanePointerReportInputs;
        use crate::gui::terminal::pty_mouse_report::maybe_send_immediate_motion_report;
        use crate::gui::terminal::shift_override::{HeldPress, PressOrigin};

        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let inputs = PanePointerReportInputs {
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            cell_size: egui::vec2(8.0, 16.0),
            pixels_per_point: 1.0,
            modal_or_drag: false,
            context_menu: false,
            search_overlay: false,
            command_history: false,
            scrollbar_drag: false,
            scrollbar_hit_rect: None,
        };
        // Each probe is a fresh gesture position, so the hook's own
        // unchanged-position check never hides a report.
        vs.immediate_mouse_report.reset();
        maybe_send_immediate_motion_report(
            vs,
            snap,
            &input_tx,
            Some(inputs),
            Some(HeldPress::at_press(
                PointerButton::Primary,
                Modifiers::NONE,
                PressOrigin::Terminal,
            )),
            freminal_windowing::PointerMotionEvent {
                pos: CELL,
                modifiers: Modifiers::NONE,
            },
        );
        input_rx.try_iter().next().is_some()
    }

    #[test]
    fn a_drag_of_a_reported_press_is_reported() {
        let snap = sgr();
        let mut vs = ViewState::new();
        let _ = active(&snap, &mut vs, vec![press(PointerButton::Primary)]);
        assert!(drag_is_reported(&snap, &mut vs));
    }

    #[test]
    fn a_reported_press_is_the_baseline_for_the_first_drag_motion() {
        use crate::gui::published_frame_state::PanePointerReportInputs;
        use crate::gui::terminal::pty_mouse_report::maybe_send_immediate_motion_report;
        use crate::gui::terminal::shift_override::{HeldPress, PressOrigin};

        let snap = sgr();
        let mut vs = ViewState::new();
        let _ = active(&snap, &mut vs, vec![press(PointerButton::Primary)]);
        assert!(vs.immediate_mouse_report.position.is_some());

        // A motion that has not left the press cell is not a drag the program
        // has not already seen: it is judged against the press position.
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let inputs = PanePointerReportInputs {
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            cell_size: egui::vec2(8.0, 16.0),
            pixels_per_point: 1.0,
            modal_or_drag: false,
            context_menu: false,
            search_overlay: false,
            command_history: false,
            scrollbar_drag: false,
            scrollbar_hit_rect: None,
        };
        maybe_send_immediate_motion_report(
            &mut vs,
            &snap,
            &input_tx,
            Some(inputs),
            Some(HeldPress::at_press(
                PointerButton::Primary,
                Modifiers::NONE,
                PressOrigin::Terminal,
            )),
            freminal_windowing::PointerMotionEvent {
                pos: CELL,
                modifiers: Modifiers::NONE,
            },
        );
        assert!(
            input_rx.try_iter().next().is_none(),
            "no zero-movement drag report"
        );
    }

    #[test]
    fn an_unreported_press_leaves_the_report_baseline_alone() {
        let mut vs = ViewState::new();
        let off = snapshot(MouseTrack::NoTracking, MouseEncoding::Sgr);
        let _ = active(&off, &mut vs, vec![press(PointerButton::Primary)]);
        assert_eq!(vs.immediate_mouse_report.position, None);
    }

    #[test]
    fn a_drag_of_a_fold_placeholder_press_is_not_reported() {
        let snap = sgr();
        let mut vs = ViewState::new();
        let placeholder = [(
            Rect::from_min_size(egui::pos2(0.0, 64.0), egui::vec2(800.0, 16.0)),
            CommandBlockId(1),
        )];
        let _ = drive_with_placeholders(
            &snap,
            &mut vs,
            PaneFocus::Active,
            &placeholder,
            vec![press(PointerButton::Primary)],
        );
        assert!(!drag_is_reported(&snap, &mut vs));
    }

    #[test]
    fn a_drag_of_a_press_made_while_scrolled_back_is_not_reported_after_returning_to_live() {
        let snap = sgr();
        let mut vs = ViewState::new();
        vs.scroll_offset = 5;
        let _ = active(&snap, &mut vs, vec![press(PointerButton::Primary)]);
        vs.scroll_offset = 0;
        assert!(!drag_is_reported(&snap, &mut vs));
    }

    #[test]
    fn a_drag_of_a_press_made_before_tracking_was_enabled_is_not_reported() {
        let mut vs = ViewState::new();
        let off = snapshot(MouseTrack::NoTracking, MouseEncoding::Sgr);
        let _ = active(&off, &mut vs, vec![press(PointerButton::Primary)]);
        let any = snapshot(MouseTrack::XtMseBtn, MouseEncoding::Sgr);
        assert!(!drag_is_reported(&any, &mut vs));
    }

    #[test]
    fn a_press_over_chrome_then_a_release_over_the_terminal_sends_nothing() {
        // The press lands above the terminal rect (the tab bar), where the
        // frame ignores it; the release lands over the terminal.
        let snap = sgr();
        let mut vs = ViewState::new();
        let over_chrome = egui::pos2(20.0, -12.0);
        assert_eq!(
            active(
                &snap,
                &mut vs,
                vec![
                    Event::PointerButton {
                        pos: over_chrome,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                    release(PointerButton::Primary),
                ]
            ),
            Vec::<Vec<u8>>::new()
        );
        assert!(vs.reported_presses.is_empty());
    }

    // ── The report baseline follows every report sent ─────────────────

    /// Cell (7, 4): to the right of [`CELL`] on the same row.
    const CELL_B: egui::Pos2 = egui::pos2(60.0, 72.0);
    /// Cell (12, 7): another cell, neither [`CELL`] nor [`CELL_B`].
    const CELL_C: egui::Pos2 = egui::pos2(100.0, 120.0);

    /// Feed one motion to the out-of-frame hook of a pane in this state and
    /// say whether it sent a report. `held` is the window's held button.
    fn hook_motion_sends(
        snap: &TerminalSnapshot,
        vs: &mut ViewState,
        held: Option<crate::gui::terminal::shift_override::HeldPress>,
        pos: egui::Pos2,
    ) -> bool {
        use crate::gui::published_frame_state::PanePointerReportInputs;
        use crate::gui::terminal::pty_mouse_report::maybe_send_immediate_motion_report;

        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let inputs = PanePointerReportInputs {
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            cell_size: egui::vec2(8.0, 16.0),
            pixels_per_point: 1.0,
            modal_or_drag: false,
            context_menu: false,
            search_overlay: false,
            command_history: false,
            scrollbar_drag: false,
            scrollbar_hit_rect: None,
        };
        maybe_send_immediate_motion_report(
            vs,
            snap,
            &input_tx,
            Some(inputs),
            held,
            freminal_windowing::PointerMotionEvent {
                pos,
                modifiers: Modifiers::NONE,
            },
        );
        input_rx.try_iter().next().is_some()
    }

    fn held_primary() -> crate::gui::terminal::shift_override::HeldPress {
        use crate::gui::terminal::shift_override::{HeldPress, PressOrigin};
        HeldPress::at_press(
            PointerButton::Primary,
            Modifiers::NONE,
            PressOrigin::Terminal,
        )
    }

    fn primary_at(pos: egui::Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn a_reported_release_is_the_baseline_for_the_next_hover() {
        let snap = sgr();
        let mut vs = ViewState::new();
        // Press at CELL, drag to B (the program has now seen B), release at C.
        assert_eq!(
            active(&snap, &mut vs, vec![primary_at(CELL, true)]).len(),
            1
        );
        assert!(hook_motion_sends(
            &snap,
            &mut vs,
            Some(held_primary()),
            CELL_B
        ));
        assert_eq!(
            active(&snap, &mut vs, vec![primary_at(CELL_C, false)]).len(),
            1,
            "the release is reported"
        );

        assert!(
            !hook_motion_sends(&snap, &mut vs, None, CELL_C),
            "the program saw the pointer at C in the release: a hover there is not news"
        );
        assert!(
            hook_motion_sends(&snap, &mut vs, None, CELL_B),
            "B is no longer where the program last saw the pointer"
        );
    }

    #[test]
    fn an_unpaired_release_leaves_the_report_baseline_alone() {
        let snap = sgr();
        let mut vs = ViewState::new();
        assert!(hook_motion_sends(&snap, &mut vs, None, CELL_B));
        let baseline = vs.immediate_mouse_report.position;
        assert!(baseline.is_some());

        assert_eq!(
            active(&snap, &mut vs, vec![primary_at(CELL_C, false)]),
            Vec::<Vec<u8>>::new(),
            "no press of this pane's was reported, so no release is"
        );
        assert_eq!(vs.immediate_mouse_report.position, baseline);
    }

    #[test]
    fn a_fold_placeholder_press_leaves_the_report_baseline_alone() {
        let snap = sgr();
        let mut vs = ViewState::new();
        assert!(hook_motion_sends(&snap, &mut vs, None, CELL_B));
        let baseline = vs.immediate_mouse_report.position;

        let placeholder = [(
            Rect::from_min_size(egui::pos2(0.0, 64.0), egui::vec2(800.0, 16.0)),
            CommandBlockId(1),
        )];
        let _ = drive_with_placeholders(
            &snap,
            &mut vs,
            PaneFocus::Active,
            &placeholder,
            vec![primary_at(CELL, true)],
        );
        assert_eq!(vs.immediate_mouse_report.position, baseline);
    }

    #[test]
    fn a_wheel_report_is_the_baseline_for_the_next_hover() {
        let snap = sgr();
        let mut vs = ViewState::new();
        let sent = active(
            &snap,
            &mut vs,
            vec![
                Event::PointerMoved(CELL_C),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, 1.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        assert_eq!(sent.len(), 1, "one wheel report: {sent:?}");

        assert!(
            !hook_motion_sends(&snap, &mut vs, None, CELL_C),
            "the wheel report carried C"
        );
    }
}
