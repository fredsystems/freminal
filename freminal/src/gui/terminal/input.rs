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
    view_state::{LogicalCell, PendingPaste, ViewState},
};

use conv2::ConvUtil;
use crossbeam_channel::Sender;
use egui::{Event, InputState, Key, Modifiers, PointerButton, Rect};
use freminal_common::buffer_states::command_block::{CommandBlock, CommandBlockId};
use freminal_common::buffer_states::modes::{
    application_escape_key::ApplicationEscapeKey, decarm::Decarm, decbkm::Decbkm, decckm::Decckm,
    keypad::KeypadMode, lnm::Lnm, mouse::MouseTrack, s8c1t::S8c1t,
};
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_common::config::MacosOptionAsAlt;
use freminal_common::keybindings::{BindingKey, BindingMap, BindingModifiers, KeyAction, KeyCombo};
use freminal_common::send_or_log;
use freminal_terminal_emulator::{
    input::{
        Introducer, KKP_KP_0_CODEPOINT, KKP_KP_1_CODEPOINT, KKP_KP_2_CODEPOINT, KKP_KP_3_CODEPOINT,
        KKP_KP_4_CODEPOINT, KKP_KP_5_CODEPOINT, KKP_KP_6_CODEPOINT, KKP_KP_7_CODEPOINT,
        KKP_KP_8_CODEPOINT, KKP_KP_9_CODEPOINT, KKP_KP_ADD_CODEPOINT, KKP_KP_DECIMAL_CODEPOINT,
        KKP_KP_DIVIDE_CODEPOINT, KKP_KP_ENTER_CODEPOINT, KKP_KP_EQUAL_CODEPOINT,
        KKP_KP_MULTIPLY_CODEPOINT, KKP_KP_SEPARATOR_CODEPOINT, KKP_KP_SUBTRACT_CODEPOINT,
        KKP_LOWER_VOLUME_CODEPOINT, KKP_MEDIA_PLAY_PAUSE_CODEPOINT, KKP_MEDIA_STOP_CODEPOINT,
        KKP_MEDIA_TRACK_NEXT_CODEPOINT, KKP_MEDIA_TRACK_PREVIOUS_CODEPOINT, KKP_MENU_CODEPOINT,
        KKP_MUTE_VOLUME_CODEPOINT, KKP_PAUSE_CODEPOINT, KKP_PRINT_SCREEN_CODEPOINT,
        KKP_RAISE_VOLUME_CODEPOINT, KeyEventMeta, KeyEventType, KeyModifiers, TerminalInput,
        TerminalInputPayload,
    },
    io::InputEvent,
    recording::{EventPayload, RecordingContext},
    snapshot::TerminalSnapshot,
};
use freminal_windowing::SideModifiers;
use std::borrow::Cow;
use std::time::Instant;

use super::alt_text::{HostPlatform, text_inputs};
use super::coords::{
    cursor_buffer_row, encode_egui_mouse_pos, visible_window_start, visible_window_start_for,
};
use super::key_identity::KeyIdentityTable;
use super::widget::hit_test_placeholder;
use crate::gui::command_blocks::BlockRows;
use crate::gui::folding::{compute_extra_rows, compute_fold_ranges};
use crate::gui::panes::copy_request::SelectionAfterCopy;
use crate::gui::panes::{PaneInputGate, PaneLife};

/// Build an [`InputEvent::ScrollOffset`] for a target raw scroll offset,
/// computing the fold-aware `extra_rows` the renderer needs at that offset.
///
/// `extra_rows` is the number of rows that must be flattened above the normal
/// visible window so the screen stays full after collapsing every fold that
/// overlaps the window (see [`compute_extra_rows`]). When no fold is in view
/// it is `0` and this is equivalent to the old `ScrollOffset(offset)`.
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
    InputEvent::ScrollOffset { offset, extra_rows }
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

/// Convert egui [`Modifiers`] to the terminal-emulator's [`KeyModifiers`].
///
/// This is used for special keys (arrows, function keys, Home/End, etc.)
/// where the xterm modifier encoding (`ESC[1;Nm…`) applies. It must NOT
/// be used for regular ASCII keys where Ctrl already produces a C0 control
/// code — that path is handled by `control_key()` / `TerminalInput::Ctrl`.
///
/// `super_held` is the caller-tracked physical Super/Windows key hold-state
/// (egui exposes no `Modifiers` bit for it on Linux/Windows — see
/// [`write_input_to_terminal`]'s `SuperLeft`/`SuperRight` tracking). On
/// macOS, `m.mac_cmd` is true whenever the physical ⌘ key is held, so it is
/// `OR`ed in directly. `m.command` is deliberately NOT folded into `ctrl`
/// here: on Linux/Windows `m.command == m.ctrl` (so dropping the OR is a
/// no-op), and on macOS `m.command == m.mac_cmd`, which must map to
/// `super_key`, not `ctrl`.
///
/// `hyper` and `meta` remain `false`: egui has no producer for them at all,
/// so they stay an unsourced permanent gap.
/// `caps_lock`/`num_lock` are likewise hardcoded `false` — ambient OS
/// lock-key state was reverted (see winit#1426, egui#3653);
/// it cannot be sourced correctly and uniformly across platforms.
pub(super) const fn egui_mods_to_key_modifiers(m: Modifiers, super_held: bool) -> KeyModifiers {
    KeyModifiers {
        shift: m.shift,
        ctrl: m.ctrl,
        alt: m.alt,
        super_key: super_held || m.mac_cmd,
        // hyper, meta: egui has no producer for these at all — remain a
        // permanent gap.
        hyper: false,
        meta: false,
        // caps_lock/num_lock: not sourced (ambient lock-key state cannot be read
        // correctly across platforms; see winit#1426, egui#3653).
        caps_lock: false,
        num_lock: false,
    }
}

/// Map a blocked physical `winit` [`KeyCode`](winit::keyboard::KeyCode) (the
/// intercepted set) to its Kitty Keyboard Protocol codepoint.
///
/// Returns `None` for any key outside the blocked set (defensive — the
/// `on_raw_key_event` intercept in `freminal-windowing` already filters to
/// exactly this set, but this function stays total rather than assuming
/// that invariant holds forever).
///
/// `NumpadStar` maps to the same `KKP_KP_MULTIPLY_CODEPOINT` as
/// `NumpadMultiply` — the kitty spec has one "keypad multiply" codepoint and
/// winit's `NumpadStar`/`NumpadMultiply` distinction (layout-dependent
/// physical labeling) collapses to it.
///
/// `ISO_Level3_Shift`/`ISO_Level5_Shift` have no `winit::keyboard::KeyCode`
/// variant at all and are therefore not representable here —
/// they remain a documented permanent gap, same tier as
/// hyper/meta.
#[must_use]
pub const fn kitty_keycode_to_codepoint(key: winit::keyboard::KeyCode) -> Option<u32> {
    use winit::keyboard::KeyCode;
    match key {
        // System keys.
        KeyCode::PrintScreen => Some(KKP_PRINT_SCREEN_CODEPOINT),
        KeyCode::Pause => Some(KKP_PAUSE_CODEPOINT),
        KeyCode::ContextMenu => Some(KKP_MENU_CODEPOINT),
        // Keypad operators.
        KeyCode::NumpadDivide => Some(KKP_KP_DIVIDE_CODEPOINT),
        KeyCode::NumpadMultiply | KeyCode::NumpadStar => Some(KKP_KP_MULTIPLY_CODEPOINT),
        KeyCode::NumpadSubtract => Some(KKP_KP_SUBTRACT_CODEPOINT),
        KeyCode::NumpadAdd => Some(KKP_KP_ADD_CODEPOINT),
        KeyCode::NumpadEnter => Some(KKP_KP_ENTER_CODEPOINT),
        KeyCode::NumpadEqual => Some(KKP_KP_EQUAL_CODEPOINT),
        KeyCode::NumpadComma => Some(KKP_KP_SEPARATOR_CODEPOINT),
        KeyCode::NumpadDecimal => Some(KKP_KP_DECIMAL_CODEPOINT),
        // Keypad digits.
        KeyCode::Numpad0 => Some(KKP_KP_0_CODEPOINT),
        KeyCode::Numpad1 => Some(KKP_KP_1_CODEPOINT),
        KeyCode::Numpad2 => Some(KKP_KP_2_CODEPOINT),
        KeyCode::Numpad3 => Some(KKP_KP_3_CODEPOINT),
        KeyCode::Numpad4 => Some(KKP_KP_4_CODEPOINT),
        KeyCode::Numpad5 => Some(KKP_KP_5_CODEPOINT),
        KeyCode::Numpad6 => Some(KKP_KP_6_CODEPOINT),
        KeyCode::Numpad7 => Some(KKP_KP_7_CODEPOINT),
        KeyCode::Numpad8 => Some(KKP_KP_8_CODEPOINT),
        KeyCode::Numpad9 => Some(KKP_KP_9_CODEPOINT),
        // Media keys.
        KeyCode::MediaPlayPause => Some(KKP_MEDIA_PLAY_PAUSE_CODEPOINT),
        KeyCode::MediaStop => Some(KKP_MEDIA_STOP_CODEPOINT),
        KeyCode::MediaTrackNext => Some(KKP_MEDIA_TRACK_NEXT_CODEPOINT),
        KeyCode::MediaTrackPrevious => Some(KKP_MEDIA_TRACK_PREVIOUS_CODEPOINT),
        KeyCode::AudioVolumeUp => Some(KKP_RAISE_VOLUME_CODEPOINT),
        KeyCode::AudioVolumeDown => Some(KKP_LOWER_VOLUME_CODEPOINT),
        KeyCode::AudioVolumeMute => Some(KKP_MUTE_VOLUME_CODEPOINT),
        _ => None,
    }
}

/// Legacy (non-KKP) byte encoding for an egui-blocked keypad key in numeric
/// keypad mode (DECKPNM).
///
/// The `is_blocked_key` intercept in `freminal-windowing` removes keypad
/// digits/operators/Enter from egui unconditionally and routes them through
/// the raw-key path, which normally emits `KittyFunctional` bytes. When the
/// active screen has **no** relevant `kitty_keyboard_flags` bit set, that
/// KKP encoding is empty and these keys would silently become no-ops. This
/// provides the plain-terminal fallback so keypad input still reaches the
/// PTY, matching xterm/kitty behaviour when the progressive keyboard
/// protocol is disabled. Application keypad mode is handled by
/// [`legacy_keypad_bytes`].
///
/// Returns `None` for keys that have no legacy encoding (media,
/// print/pause/menu) — those correctly stay no-ops without KKP.
const fn legacy_keypad_byte(key: winit::keyboard::KeyCode) -> Option<u8> {
    use winit::keyboard::KeyCode;
    match key {
        KeyCode::Numpad0 => Some(b'0'),
        KeyCode::Numpad1 => Some(b'1'),
        KeyCode::Numpad2 => Some(b'2'),
        KeyCode::Numpad3 => Some(b'3'),
        KeyCode::Numpad4 => Some(b'4'),
        KeyCode::Numpad5 => Some(b'5'),
        KeyCode::Numpad6 => Some(b'6'),
        KeyCode::Numpad7 => Some(b'7'),
        KeyCode::Numpad8 => Some(b'8'),
        KeyCode::Numpad9 => Some(b'9'),
        KeyCode::NumpadDivide => Some(b'/'),
        KeyCode::NumpadMultiply | KeyCode::NumpadStar => Some(b'*'),
        KeyCode::NumpadSubtract => Some(b'-'),
        KeyCode::NumpadAdd => Some(b'+'),
        KeyCode::NumpadDecimal => Some(b'.'),
        KeyCode::NumpadComma => Some(b','),
        KeyCode::NumpadEqual => Some(b'='),
        KeyCode::NumpadEnter => Some(b'\r'),
        _ => None,
    }
}

/// Final byte of the VT220 application-keypad `SS3` sequence for a keypad key
/// (xterm `ctlseqs`, "VT220-style function keys" keypad table).
///
/// `None` for keys that are not on the keypad table (media, print/pause/menu).
const fn application_keypad_final(key: winit::keyboard::KeyCode) -> Option<u8> {
    use winit::keyboard::KeyCode;
    match key {
        KeyCode::Numpad0 => Some(b'p'),
        KeyCode::Numpad1 => Some(b'q'),
        KeyCode::Numpad2 => Some(b'r'),
        KeyCode::Numpad3 => Some(b's'),
        KeyCode::Numpad4 => Some(b't'),
        KeyCode::Numpad5 => Some(b'u'),
        KeyCode::Numpad6 => Some(b'v'),
        KeyCode::Numpad7 => Some(b'w'),
        KeyCode::Numpad8 => Some(b'x'),
        KeyCode::Numpad9 => Some(b'y'),
        KeyCode::NumpadDivide => Some(b'o'),
        KeyCode::NumpadMultiply | KeyCode::NumpadStar => Some(b'j'),
        KeyCode::NumpadSubtract => Some(b'm'),
        KeyCode::NumpadAdd => Some(b'k'),
        KeyCode::NumpadDecimal => Some(b'n'),
        KeyCode::NumpadComma => Some(b'l'),
        KeyCode::NumpadEqual => Some(b'X'),
        KeyCode::NumpadEnter => Some(b'M'),
        _ => None,
    }
}

/// Legacy (non-KKP) bytes for an egui-blocked keypad key, honouring DECKPAM.
///
/// Numeric keypad mode sends the plain byte ([`legacy_keypad_byte`]).
/// Application keypad mode sends the VT220 `SS3 <final>` form
/// ([`application_keypad_final`]), with the `SS3` introducer chosen by S8C1T.
fn legacy_keypad_bytes(
    key: winit::keyboard::KeyCode,
    keypad_mode: KeypadMode,
    s8c1t: S8c1t,
) -> Option<Vec<u8>> {
    match keypad_mode {
        KeypadMode::Numeric => legacy_keypad_byte(key).map(|b| vec![b]),
        KeypadMode::Application => {
            application_keypad_final(key).map(|f| Introducer::Ss3.frame(s8c1t, &[f]))
        }
    }
}

/// Convert a queued [`RawKeyMods`](freminal_windowing::RawKeyMods) into
/// [`KeyModifiers`] for encoding a raw (egui-blocked) key event.
///
/// Mirrors [`egui_mods_to_key_modifiers`], but for the raw-key path: `shift`,
/// `ctrl`, and `alt` come from the queued `RawKeyMods` (reliable — sourced
/// from `state.egui.modifiers()` at intercept time). `super_key` deliberately
/// does NOT come from `RawKeyMods.super_key` — that field is
/// `egui::Modifiers::command`, which equals `ctrl` on Linux/Windows and so
/// over-reports super. Instead it comes from the
/// caller-supplied `super_pressed`, the window's real physical
/// Super/Command hold-state (see [`SideModifiers`]), read fresh on the render
/// path where this is called. `hyper`/`meta` remain `false` (permanent gap,
/// same as `egui_mods_to_key_modifiers`); `caps_lock`/`num_lock` are
/// likewise hardcoded `false` — not sourced (ambient lock-key state cannot
/// be read correctly across platforms; see winit#1426, egui#3653).
#[must_use]
pub const fn raw_mods_to_key_modifiers(
    mods: freminal_windowing::RawKeyMods,
    super_pressed: bool,
) -> KeyModifiers {
    KeyModifiers {
        shift: mods.shift,
        ctrl: mods.ctrl,
        alt: mods.alt,
        super_key: super_pressed,
        hyper: false,
        meta: false,
        caps_lock: false,
        num_lock: false,
    }
}

/// Drain queued raw key events for the active pane, encoding
/// each into a [`TerminalInput::KittyFunctional`] and sending it through the
/// existing [`send_terminal_inputs`] funnel.
///
/// ## Why this runs on the render path, not inside `on_raw_key_event`
///
/// `App::on_raw_key_event` fires at winit-event time, before the window's
/// per-side modifier state has been refreshed for the current frame (that
/// happens at the top of `update`, from the key records). Encoding
/// immediately would risk reading a stale `super_pressed` for a
/// Super+blocked-key chord. Instead, the raw events are queued on
/// `PerWindowState::pending_raw_keys` and this function is called once per
/// frame. `super_pressed` is already final for the frame when `update` begins,
/// so the call does not need to wait for `show()` on its account; it runs
/// after the active pane's `show()` because it needs that pane's snapshot and
/// the overlay and border-drag suppression state `show()` was handed.
///
/// ## KKP gating and legacy fallback
///
/// When a relevant `kitty_keyboard_flags` bit is set,
/// `TerminalInput::KittyFunctional`'s `to_payload` produces the KKP `CSI u`
/// encoding. When KKP is off, that encoding is empty; for keypad
/// digits/operators/Enter this function then falls back to their plain
/// legacy encoding (see [`legacy_keypad_bytes`], which honours DECKPAM) so
/// keypad input still reaches the PTY (the windowing intercept already
/// removed them from egui, so without this they would be dropped entirely).
/// Media/print/pause/menu keys have no legacy encoding and correctly stay
/// no-ops without KKP.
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
/// Unlike the pointer-input suppression in `widget.rs`, the border-drag
/// gate here needs no one-frame release tail: a raw key is only ever queued
/// because it was physically pressed, and ending a drag does not synthesize
/// a key event (whereas a drag-release *does* synthesize a spurious pointer
/// click, which is why that path carries a tail). Gating on the
/// current-frame `border_drag_active` is therefore sufficient.
///
/// ## Broadcast
///
/// Mirrors the encoded bytes to `key_broadcast_targets` when broadcast input
/// is active, matching how other genuine keyboard input is fanned out
/// elsewhere in this module.
pub fn drain_pending_raw_keys(
    pending: &mut Vec<(
        freminal_windowing::RawKeyEvent,
        freminal_windowing::RawKeyMods,
    )>,
    input_tx: &Sender<InputEvent>,
    snap: &TerminalSnapshot,
    super_pressed: bool,
    key_broadcast_targets: &[Sender<InputEvent>],
    pane_life: &mut PaneLife,
) {
    if pending.is_empty() {
        return;
    }
    let modes = InputModes::for_pane(snap, *pane_life);
    // Kitty keyboard protocol: key *releases* are reported only when
    // `REPORT_EVENT_TYPES` (bit 1) is set. Without it the encoder falls back
    // to the legacy press encoding for a release, so forwarding one emits a
    // second, byte-identical copy of the key and the application sees two
    // presses. The egui key path already gates on exactly this
    // (`kkp & 2 != 0`, see the release block in `write_input_to_terminal`);
    // the raw-key path was missing the same guard.
    let report_event_types = modes.kitty_keyboard_flags & 2 != 0;
    for (event, mods) in pending.drain(..) {
        let Some(codepoint) = kitty_keycode_to_codepoint(event.key_code) else {
            continue;
        };

        // A release with no way to mark it as such would be indistinguishable
        // from a press. Drop it rather than duplicate the key.
        if !event.pressed && !report_event_types {
            continue;
        }

        let key_mods = raw_mods_to_key_modifiers(mods, super_pressed);
        let meta = if !event.pressed {
            KeyEventMeta {
                event_type: KeyEventType::Release,
                associated_text: None,
            }
        } else if event.repeat {
            KeyEventMeta {
                event_type: KeyEventType::Repeat,
                associated_text: None,
            }
        } else {
            KeyEventMeta::PRESS
        };

        let input = TerminalInput::KittyFunctional {
            codepoint,
            mods: key_mods,
        };
        let bytes = encode_terminal_inputs(std::slice::from_ref(&input), &modes, &meta);

        // Legacy fallback: when KKP produced nothing (no relevant
        // `kitty_keyboard_flags` bit is set on this screen), these
        // egui-blocked keypad keys would otherwise be dropped entirely,
        // since the windowing intercept already removed them from egui.
        // Emit their plain-terminal encoding on press/repeat so keypad
        // input still reaches the PTY. Releases have no legacy encoding.
        let bytes = if bytes.is_empty() {
            if event.pressed {
                legacy_keypad_bytes(event.key_code, modes.keypad_app_mode, modes.s8c1t)
                    .unwrap_or_default()
            } else {
                Vec::new()
            }
        } else {
            bytes
        };

        if bytes.is_empty() {
            continue;
        }

        // A held pane's child has ended: a key press closes the pane instead
        // of being sent. A release never reaches this point for a held pane
        // (its keyboard flags are 0, so no release is reported), and must not
        // close it.
        if event.pressed && pane_life.gate_input() == PaneInputGate::CloseHeldPane {
            continue;
        }

        send_or_log!(
            input_tx,
            InputEvent::Key(bytes.clone()),
            "Failed to send key input to PTY consumer"
        );

        if !key_broadcast_targets.is_empty() {
            broadcast_key_bytes(key_broadcast_targets, &bytes);
        }
    }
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

/// Encode egui [`Modifiers`] as a packed `u8` for FREC v2 recording.
///
/// Bit layout: 0=shift, 1=ctrl, 2=alt, 3=super/command.
const fn modifiers_to_recording_u8(m: Modifiers) -> u8 {
    let mut bits = 0u8;
    if m.shift {
        bits |= 1;
    }
    if m.ctrl {
        bits |= 2;
    }
    if m.alt {
        bits |= 4;
    }
    if m.command {
        bits |= 8;
    }
    bits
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
/// Running blocks (`end_row.is_none()`) and blocks that never saw an OSC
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
/// still-running blocks (`end_row == None`) cannot have their output
/// copied and return `None`.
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
/// Running blocks (no `end_row`) and blocks missing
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
/// `end_col` is set to `term_width.saturating_sub(1)` so each row is
/// captured edge-to-edge; the buffer's `extract_text` impl already
/// clamps per-row to actual cell length, so trailing empty columns
/// don't produce spurious whitespace.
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
    let end_col = snap.term_width.saturating_sub(1);
    // `start_row` / `end_row` are retained indices of `snap`; the event
    // carries stable row numbers so the PTY thread extracts the same rows even
    // if it has evicted some since this snapshot.
    match input_tx.send(InputEvent::ExtractSelection {
        start_row: snap.row_number_at(start_row),
        start_col: 0,
        end_row: snap.row_number_at(end_row),
        end_col,
        is_block: false,
    }) {
        Ok(()) => view_state.copy_request.begin(
            SelectionAfterCopy::ClearIfUnchanged(view_state.selection.clone()),
            Instant::now(),
        ),
        Err(e) => error!("Failed to send ExtractSelection (command output): {e}"),
    }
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
/// **All bound keys are consumed** — they are never forwarded to the PTY,
/// regardless of whether the action is handled here or deferred.
// Clippy `too_many_lines` fires at 106 lines because the
// in-body `if let Err` blocks are `send_or_log!` macro calls (which rustfmt
// formats on multiple lines). The function is a flat `match` over
// `KeyAction` variants — splitting it would just move the match into helper
// functions that each forward one variant, which adds indirection without
// clarity. Suppressing for this specific function.
#[allow(clippy::too_many_lines)]
pub(super) fn dispatch_binding_action(
    action: KeyAction,
    view_state: &mut ViewState,
    input_tx: &Sender<InputEvent>,
    snap: &TerminalSnapshot,
    deferred_actions: &mut Vec<KeyAction>,
) {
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
                is_block: view_state.selection.is_block,
            }) {
                error!("Failed to send ExtractSelection to PTY consumer: {e}");
            } else {
                view_state.copy_request.begin(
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
        KeyAction::ScrollToBottom if view_state.scroll_offset != 0 => {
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
}

pub(super) fn control_key(key: Key) -> Option<Cow<'static, [TerminalInput]>> {
    if key >= Key::A && key <= Key::Z {
        // This used to be `assert_eq!(name.len(), 1)` -- a panic in
        // production code, which `agents.md` forbids and which the
        // `unwrap_used` / `expect_used` lints do not catch. The invariant
        // holds for every `egui::Key` in `A..=Z` today, but it rests on a
        // third-party enum's `name()` and sits in a hot input path, so it is
        // now a graceful `None` (key not translatable) rather than a crash.
        let name = key.name();
        let [name_c] = name.as_bytes() else {
            return None;
        };
        return Some(vec![TerminalInput::Ctrl(*name_c)].into());
    }

    // https://catern.com/posts/terminal_quirks.html
    // https://en.wikipedia.org/wiki/C0_and_C1_control_codes
    //
    // Ctrl + special/punctuation keys follow the rule: code = ascii & 0x1F
    // For uppercase letters 0x40–0x5F, this maps cleanly to 0x00–0x1F.
    // For other characters we apply the same mask, but note that punctuation
    // codes only make sense for characters whose ASCII value has bit 5 or 6
    // set.  The well-known mappings used by terminals (and nano) are listed
    // below with their resulting control byte.
    match key {
        // These three follow the same 0x40-range rule as letters
        Key::OpenBracket => Some([TerminalInput::Ctrl(b'[')].as_ref().into()), // 0x1B ESC
        Key::CloseBracket => Some([TerminalInput::Ctrl(b']')].as_ref().into()), // 0x1D GS
        Key::Backslash => Some([TerminalInput::Ctrl(b'\\')].as_ref().into()),  // 0x1C FS

        // Ctrl+Space => 0x00 NUL  (0x20 & 0x1F = 0x00)
        Key::Space => Some([TerminalInput::Ctrl(b' ')].as_ref().into()),

        // Ctrl+- => 0x1F US  (nano "Undo")
        // Ctrl+/ => 0x1F US  (nano "Go to Line" / same byte as Ctrl+_)
        // Ctrl+7 => 0x1F US  (same as Ctrl+_ / Ctrl+- / Ctrl+/)
        Key::Minus | Key::Slash | Key::Num7 => Some([TerminalInput::Ascii(0x1F)].as_ref().into()),

        // Digit row: Ctrl+2..8 produce the C0 bytes that letters cannot reach
        // Ctrl+2 => 0x00 NUL  (same as Ctrl+Space / Ctrl+@)
        Key::Num2 => Some([TerminalInput::Ascii(0x00)].as_ref().into()),
        // Ctrl+3 => 0x1B ESC  (same as Ctrl+[)
        Key::Num3 => Some([TerminalInput::Ascii(0x1B)].as_ref().into()),
        // Ctrl+4 => 0x1C FS   (same as Ctrl+\)
        Key::Num4 => Some([TerminalInput::Ascii(0x1C)].as_ref().into()),
        // Ctrl+5 => 0x1D GS   (same as Ctrl+])
        Key::Num5 => Some([TerminalInput::Ascii(0x1D)].as_ref().into()),
        // Ctrl+6 => 0x1E RS   (same as Ctrl+^)
        Key::Num6 => Some([TerminalInput::Ascii(0x1E)].as_ref().into()),

        // Ctrl+8 => 0x7F DEL
        Key::Num8 => Some([TerminalInput::Ascii(0x7F)].as_ref().into()),

        _ => None,
    }
}

/// Convert an egui [`Key`] + [`Modifiers`] to a [`TerminalInput`] variant.
///
/// Used for KKP flag 2 release-event forwarding: when a key is released we
/// need to reconstruct the same `TerminalInput` that the press would have
/// generated so the release can be encoded with the matching codepoint.
///
/// `super_held` is threaded through to [`egui_mods_to_key_modifiers`] — see
/// its doc comment for why it cannot be derived from `mods` alone on
/// Linux/Windows.
fn egui_key_to_terminal_input(
    key: Key,
    mods: Modifiers,
    super_held: bool,
) -> Option<TerminalInput> {
    let km = egui_mods_to_key_modifiers(mods, super_held);
    match key {
        Key::Enter => Some(TerminalInput::Enter),
        Key::Backspace => Some(TerminalInput::Backspace),
        Key::Tab => Some(TerminalInput::Tab),
        Key::Escape => Some(TerminalInput::Escape),
        Key::ArrowUp => Some(TerminalInput::ArrowUp(km)),
        Key::ArrowDown => Some(TerminalInput::ArrowDown(km)),
        Key::ArrowLeft => Some(TerminalInput::ArrowLeft(km)),
        Key::ArrowRight => Some(TerminalInput::ArrowRight(km)),
        Key::Home => Some(TerminalInput::Home(km)),
        Key::End => Some(TerminalInput::End(km)),
        Key::Delete => Some(TerminalInput::Delete(km)),
        Key::Insert => Some(TerminalInput::Insert(km)),
        Key::PageUp => Some(TerminalInput::PageUp(km)),
        Key::PageDown => Some(TerminalInput::PageDown(km)),
        Key::F1 => Some(TerminalInput::FunctionKey(1, km)),
        Key::F2 => Some(TerminalInput::FunctionKey(2, km)),
        Key::F3 => Some(TerminalInput::FunctionKey(3, km)),
        Key::F4 => Some(TerminalInput::FunctionKey(4, km)),
        Key::F5 => Some(TerminalInput::FunctionKey(5, km)),
        Key::F6 => Some(TerminalInput::FunctionKey(6, km)),
        Key::F7 => Some(TerminalInput::FunctionKey(7, km)),
        Key::F8 => Some(TerminalInput::FunctionKey(8, km)),
        Key::F9 => Some(TerminalInput::FunctionKey(9, km)),
        Key::F10 => Some(TerminalInput::FunctionKey(10, km)),
        Key::F11 => Some(TerminalInput::FunctionKey(11, km)),
        Key::F12 => Some(TerminalInput::FunctionKey(12, km)),
        // Modifier keys as keys (KKP flag 8) — used so a release of a bare
        // modifier-key press can be reconstructed and forwarded (see the
        // KKP flag 2 release-forwarding call site above).
        Key::ShiftLeft => Some(TerminalInput::ShiftLeft(km)),
        Key::ShiftRight => Some(TerminalInput::ShiftRight(km)),
        Key::ControlLeft => Some(TerminalInput::ControlLeft(km)),
        Key::ControlRight => Some(TerminalInput::ControlRight(km)),
        Key::AltLeft => Some(TerminalInput::AltLeft(km)),
        Key::AltRight => Some(TerminalInput::AltRight(km)),
        Key::SuperLeft => Some(TerminalInput::SuperLeft(km)),
        Key::SuperRight => Some(TerminalInput::SuperRight(km)),
        Key::Space => Some(TerminalInput::Ascii(b' ')),
        k if k >= Key::A && k <= Key::Z => {
            let name = k.name();
            let byte = name.as_bytes()[0];
            if mods.ctrl || mods.command {
                Some(TerminalInput::Ctrl(byte))
            } else if mods.shift {
                Some(TerminalInput::Ascii(byte))
            } else {
                Some(TerminalInput::Ascii(byte.to_ascii_lowercase()))
            }
        }
        _ => {
            let name = key.name();
            let bytes = name.as_bytes();
            if bytes.len() == 1 && bytes[0].is_ascii() {
                Some(TerminalInput::Ascii(bytes[0]))
            } else {
                None
            }
        }
    }
}

/// Bundle of terminal mode flags that affect how keyboard input is encoded.
///
/// Extracted from `TerminalSnapshot` once per frame and passed to
/// [`send_terminal_inputs`] to keep the argument count manageable.
pub(super) struct InputModes {
    cursor_key_app_mode: Decckm,
    keypad_app_mode: KeypadMode,
    modify_other_keys: u8,
    application_escape_key: ApplicationEscapeKey,
    backarrow_sends_bs: Decbkm,
    line_feed_mode: Lnm,
    s8c1t: S8c1t,
    kitty_keyboard_flags: u32,
}

impl InputModes {
    /// Extract all input-encoding mode fields from a snapshot.
    pub(super) const fn from_snapshot(snap: &TerminalSnapshot) -> Self {
        Self {
            cursor_key_app_mode: snap.cursor_key_app_mode,
            keypad_app_mode: snap.keypad_app_mode,
            modify_other_keys: snap.modify_other_keys,
            application_escape_key: snap.application_escape_key,
            backarrow_sends_bs: snap.backarrow_sends_bs,
            line_feed_mode: snap.line_feed_mode,
            s8c1t: snap.s8c1t,
            kitty_keyboard_flags: snap.kitty_keyboard_flags,
        }
    }

    /// The input-encoding modes in force for a pane in `life`.
    ///
    /// A held pane's program has ended, so the kitty keyboard flags it left
    /// set have no listener: its keyboard protocol counts as legacy (flags 0),
    /// as its mouse tracking counts as off. Key releases and modifier-only
    /// presses then produce no bytes, so they cannot close the pane before a
    /// shortcut such as Ctrl+Shift+C completes; only a key that would be typed
    /// in a plain terminal does.
    pub(super) const fn for_pane(snap: &TerminalSnapshot, life: PaneLife) -> Self {
        let mut modes = Self::from_snapshot(snap);
        if !life.accepts_reports() {
            modes.kitty_keyboard_flags = 0;
        }
        modes
    }
}

/// Collect all bytes from a slice of `TerminalInput` values into a single
/// `Vec<u8>` and send them as one atomic `InputEvent::Key` to the PTY
/// consumer thread.
///
/// Sending all bytes in a single message is critical for multi-byte
/// sequences — if each byte were sent as a separate `InputEvent` the PTY
/// application would receive them as individual characters.
///
/// Key events only: mouse reports are not keys and are sent raw with
/// [`send_mouse_report`].
///
/// Encode terminal inputs into raw bytes using the given mode flags.
///
/// This is the single source of truth for converting [`TerminalInput`] slices
/// into the byte sequence that gets sent to the PTY.
fn encode_terminal_inputs(
    inputs: &[TerminalInput],
    modes: &InputModes,
    meta: &KeyEventMeta,
) -> Vec<u8> {
    inputs
        .iter()
        .flat_map(|input| {
            match input.to_payload(
                modes.cursor_key_app_mode,
                modes.modify_other_keys,
                modes.application_escape_key,
                modes.backarrow_sends_bs,
                modes.line_feed_mode,
                modes.kitty_keyboard_flags,
                modes.s8c1t,
                meta,
            ) {
                TerminalInputPayload::Single(b) => vec![b],
                TerminalInputPayload::Many(bs) => bs.to_vec(),
                TerminalInputPayload::Owned(bs) => bs,
            }
        })
        .collect()
}

/// Encode and send terminal inputs to the PTY consumer thread.
///
/// ## Mode parameters
///
/// The `modes` parameter bundles all terminal mode flags that affect input
/// encoding. See [`InputModes`] for the individual fields.
pub(super) fn send_terminal_inputs(
    inputs: &[TerminalInput],
    input_tx: &Sender<InputEvent>,
    modes: &InputModes,
    meta: &KeyEventMeta,
) {
    let bytes = encode_terminal_inputs(inputs, modes, meta);
    if bytes.is_empty() {
        return;
    }
    send_or_log!(
        input_tx,
        InputEvent::Key(bytes),
        "Failed to send key input to PTY consumer"
    );
}

/// Send an already-framed mouse report to the PTY consumer thread, raw.
///
/// A mouse report is not a key event, so it must not go through the key
/// encoder: with kitty keyboard flag 8 (report all keys as escape codes)
/// that would turn every byte of the report into its own `CSI u`.
pub(super) fn send_mouse_report(bytes: Vec<u8>, input_tx: &Sender<InputEvent>) {
    if bytes.is_empty() {
        return;
    }
    send_or_log!(
        input_tx,
        InputEvent::Key(bytes),
        "Failed to send mouse report to PTY consumer"
    );
}

/// Mirror an already-encoded keyboard byte sequence to every broadcast target.
///
/// Used by broadcast-input mode: the active pane's encoded
/// `InputEvent::Key` payload is replayed to every other leaf pane in the tab.
/// Each pane independently applies its own bracketed-paste / cursor-key mode,
/// so we replay the raw encoded bytes rather than re-encoding per pane.
///
/// A failed send to one target is logged and skipped — it never aborts the
/// fan-out to the remaining targets.
fn broadcast_key_bytes(targets: &[Sender<InputEvent>], bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    for target in targets {
        if let Err(e) = target.send(InputEvent::Key(bytes.to_vec())) {
            error!("Failed to broadcast key input to a pane: {e}");
        }
    }
}

/// Handle mouse scroll when mouse tracking is off.
///
/// On the **alternate screen** (less, vim, htop, ...) scroll events are
/// converted to `ArrowUp`/`ArrowDown` key presses sent to the PTY — this
/// matches the behaviour of every major terminal emulator (kitty, Alacritty,
/// `WezTerm`, GNOME Terminal, etc.).
///
/// The conversion happens unconditionally on the alternate screen, regardless
/// of the `?1007` (Alternate Scroll) DEC private mode.  Most terminal
/// emulators translate scroll to arrow keys on the alternate screen by
/// default, and most applications (less, vim, htop) do not explicitly set
/// `?1007`.  Gating on `AlternateScroll::Enabled` would break scroll in
/// nearly all alternate-screen applications.
///
/// On the **primary screen** scroll events adjust the scroll offset and send
/// it to the PTY thread via `InputEvent::ScrollOffset`.  The PTY thread
/// clamps the value to `max_scroll_offset()` when building the next snapshot.
pub(super) fn handle_scroll_fallback(
    scroll_amount_to_do: f32,
    character_size_y: f32,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
    view_state: &mut ViewState,
) {
    let lines = (scroll_amount_to_do / character_size_y).round();
    let abs_lines = lines.abs();

    if snap.is_alternate_screen {
        // Convert scroll delta to arrow key presses unconditionally.
        // This matches kitty, Alacritty, WezTerm, and GNOME Terminal
        // behaviour: scroll on the alternate screen always sends arrow
        // keys to the PTY, regardless of the ?1007 mode flag.
        let count = abs_lines.approx_as::<usize>().unwrap_or(0).max(1);
        let key = if lines > 0.0 {
            TerminalInput::ArrowUp(KeyModifiers::NONE)
        } else {
            TerminalInput::ArrowDown(KeyModifiers::NONE)
        };
        for _ in 0..count {
            send_terminal_inputs(
                std::slice::from_ref(&key),
                input_tx,
                &InputModes::from_snapshot(snap),
                &KeyEventMeta::PRESS,
            );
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
                dispatch_wheel_zoom(
                    view_state,
                    input_tx,
                    snap,
                    *unit,
                    delta.y,
                    &mut deferred_actions,
                );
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

    if snap.is_alternate_screen {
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
/// off `PaneRenderCache` before the call and writes the (possibly updated)
/// value in the result back onto the *same* `PaneRenderCache` field
/// afterwards, ready for the next frame:
///
/// | Field                   | `PaneRenderCache` field           |
/// |--------------------------|-----------------------------------|
/// | `last_reported_mouse_pos` | `previous_mouse_state`           |
/// | `previous_key`            | `previous_key`                   |
/// | `scroll_amount`           | `previous_scroll_amount`          |
/// | `text_modifiers`          | `text_modifiers`                 |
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
    /// Last key processed, used for key-repeat deduplication of
    /// `Event::Text`.
    pub(super) previous_key: Option<Key>,
    /// Accumulated fractional scroll pixels not yet converted to full line
    /// units.
    pub(super) scroll_amount: f32,
    /// The modifiers in effect for typed text that arrives with no key event
    /// before it in the batch: the frame's final modifiers, as of the last
    /// call. Within a batch the modifiers of the preceding `Event::Key` win.
    pub(super) text_modifiers: Modifiers,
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
    pub(super) key_broadcast_targets: &'a [Sender<InputEvent>],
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
    pub(super) deferred_actions: Vec<KeyAction>,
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
fn finalize_selection_drag(
    view_state: &mut ViewState,
    snap: &TerminalSnapshot,
    recording_ctx: Option<&RecordingContext<'_>>,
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
        && anchor != end_coord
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
            is_block: view_state.selection.is_block,
        });
    }

    // If anchor == end the user clicked without
    // dragging — there is no real selection.
    // Clear it so the next click starts fresh
    // rather than hitting the "clear existing
    // selection" path.
    if view_state.selection.anchor == Some(end_coord) {
        view_state.selection.clear();
    } else {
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
/// send one `ZoomIn` (wheel up) or `ZoomOut` (wheel down) per whole notch
/// through [`dispatch_binding_action`], the path the zoom keys take, so they
/// land in `deferred_actions` and reach `apply_deferred_action`.
///
/// Shared by the normal input path and the search-overlay wheel passthrough,
/// so Ctrl + wheel behaves identically whether or not the overlay is open.
/// Returns the number of zoom actions dispatched, at most
/// [`MAX_WHEEL_ZOOM_STEPS_PER_EVENT`]; whole notches beyond the cap are
/// discarded, not carried over to the next event.
fn dispatch_wheel_zoom(
    view_state: &mut ViewState,
    input_tx: &Sender<InputEvent>,
    snap: &TerminalSnapshot,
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
    for _ in 0..count {
        dispatch_binding_action(action, view_state, input_tx, snap, deferred_actions);
    }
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

#[allow(clippy::cognitive_complexity, clippy::too_many_lines)]
/// Translate egui input events into terminal input and send them to the PTY.
///
/// ## Input routing
///
/// Each egui `Event` is classified and converted into one or more
/// [`TerminalInput`] values which are then serialised to bytes and sent as a
/// single `InputEvent::Key(Vec<u8>)` via `input_tx`.  Sending all bytes in a
/// single message is critical for multi-byte sequences (mouse reports,
/// modifier-encoded arrows) — splitting across multiple sends would let the
/// PTY application see them as individual typed characters.
///
/// | egui event           | Routing                                               |
/// |----------------------|-------------------------------------------------------|
/// | `Text(s)`            | UTF-8 bytes, possibly wrapped in bracketed-paste markers. |
/// | `Key` (printable)    | `Ctrl+letter` → C0 control byte; `Ctrl+punctuation` → low-ASCII byte via `control_key()`. |
/// | `Key` (special)      | Arrows, Home/End, Delete, Insert, PgUp/Dn, F1–F12 → xterm escape sequences via `to_payload()`. |
/// | `PointerButton`      | Translated to X10/X11/SGR mouse report bytes when mouse tracking is active. |
/// | `PointerMoved`       | Mouse-move report when button-motion or any-event tracking is active; updates text selection when tracking is off. |
/// | `MouseWheel` (Ctrl alone) | Zoom: wheel up defers `ZoomIn`, down `ZoomOut`, one per notch. Consumed: never reported to the application, never scrolls. |
/// | `Scroll`             | Alternate screen: unconditionally converted to arrow-key bytes (matching kitty/Alacritty/WezTerm). Primary screen: updates `ViewState::scroll_offset` and sends `InputEvent::ScrollOffset`. |
/// | `WindowFocused`      | Sends `InputEvent::FocusChange`; clears mouse position on unfocus. |
/// | `Paste`              | Bracketed-paste wrapped if `RlBracket::Bracketed` is set. |
/// | `Copy`               | Selection text placed on system clipboard. |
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
/// - `carry.previous_key` — last pressed key (used for key-repeat deduplication).
/// - `carry.scroll_amount` — accumulated fractional scroll pixels not yet converted to full line units.
/// - `carry.text_modifiers` — this frame's final modifiers, for text with no key event before it in the next call's batch.
/// - `left_mouse_button_pressed` — true if a primary left-click was pressed inside this pane's rect this frame (used for click-to-focus by the caller).
/// - `deferred_actions` — [`KeyAction`]s dispatched by the binding map this frame that the caller must still apply (e.g. actions that need state outside this function's scope).
///
/// ## Active-pane gating
///
/// When `pane_focus` is [`PaneFocus::Inactive`], only primary left-click presses are detected (to support
/// click-to-focus in the caller). All keyboard, text, paste, copy, scroll, and mouse-tracking
/// events are suppressed — they are never forwarded to the inactive pane's PTY.
///
/// ## Broadcast input
///
/// `key_broadcast_targets` lists the input senders of the *other* panes in
/// the tab when broadcast mode is active on the active pane. Genuine keyboard
/// input (text, control keys, KKP press/release, synthesized control
/// sequences, and paste payloads) is mirrored to every target. Mouse,
/// scroll-derived, resize, focus, and selection events are never mirrored.
/// The slice is empty when broadcast is off or this is not the active pane.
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
        carry:
            InputCarryState {
                last_reported_mouse_pos,
                previous_key,
                scroll_amount,
                text_modifiers,
            },
    } = params;

    // Releasing Ctrl ends a zoom gesture even on a frame with no wheel event.
    if !input.modifiers.ctrl {
        view_state.zoom_wheel.reset();
    }

    if input.raw.events.is_empty() {
        return WriteInputResult {
            carry: InputCarryState {
                last_reported_mouse_pos,
                previous_key,
                scroll_amount,
                text_modifiers: input.modifiers,
            },
            left_mouse_button_pressed: false,
            deferred_actions: Vec::new(),
        };
    }

    let mut previous_key = previous_key;
    let mut state_changed = false;
    let mut last_reported_mouse_pos = last_reported_mouse_pos;
    let mut left_mouse_button_pressed = false;
    let mut scroll_amount = scroll_amount;
    let mut deferred_actions: Vec<KeyAction> = Vec::new();
    // The modifiers `Event::Text` is typed with. The text carries none of its
    // own, and the frame's final modifiers can differ from the ones held when
    // the key went down (Alt released, or pressed, later in the same frame),
    // so they follow the `Event::Key` events as they are read.
    let mut text_modifiers = text_modifiers;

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
    // has no listener: the pane is treated as having none, which leaves clicks,
    // drags and selection to the terminal and reports nothing.
    let effective_mouse_tracking = if view_state.scroll_offset > 0 || !pane_life.accepts_reports() {
        &MouseTrack::NoTracking
    } else {
        &snap.mouse_tracking
    };

    let mouse_encoding = &snap.mouse_encoding;

    // Set when the binding pre-check consumes a key press made with Alt held.
    // egui-winit delivers such a press as `Event::Key` *and* an `Event::Text`
    // for the same keystroke, so the text of a bound Alt+<letter> must not
    // fall through to the PTY (as `ESC <letter>`). Cleared by the next key
    // press, which starts a new keystroke.
    let mut bound_alt_key_text_pending = false;

    for (event_index, event) in input.raw.events.iter().enumerate() {
        // `trace`, not `info`: `Event::Text` / `Event::Paste` carry typed
        // text and clipboard contents, and this runs before active-pane
        // filtering. Keep raw input off the default log path.
        trace!("event: {event:?}");

        // Physical Super/Command key hold-state as of this event. On macOS
        // this is redundant with `Modifiers::mac_cmd` (handled directly in
        // `egui_mods_to_key_modifiers`); on Linux/Windows, egui exposes no
        // `Modifiers` bit for the physical Super/Windows key, so it comes from
        // the window's per-side key records. The window computes it once per
        // pass for every event (including those of inactive panes and
        // suppressed frames), so a Super press sees its own bit and releasing
        // one side keeps Super held while the other is down.
        let super_pressed = key_identities.sides_at(event_index).super_key.is_held();

        // Non-active panes: only detect primary left-click press so the caller
        // can implement click-to-focus.  All other events (keyboard, scroll,
        // paste, mouse tracking) are suppressed — they belong to the active pane.
        if matches!(pane_focus, PaneFocus::Inactive) {
            if let Event::PointerButton {
                button: PointerButton::Primary,
                pressed: true,
                pos,
                ..
            } = event
                && terminal_rect.contains(*pos)
            {
                left_mouse_button_pressed = true;
            }
            continue;
        }

        if let Event::Key { modifiers, .. } = event {
            text_modifiers = *modifiers;
        }

        if let Event::Key { pressed: false, .. } = event {
            previous_key = None;
        }
        if let Event::Key { pressed: true, .. } = event {
            bound_alt_key_text_pending = false;
        }

        // ── KKP flag 2: forward key release events ───────────────────────
        // When KKP report-event-types (flag 2) is active together with
        // DISAMBIGUATE (1) or REPORT_ALL (8), key releases must be
        // forwarded to the PTY so applications can track key-up.
        if let Event::Key {
            key,
            pressed: false,
            modifiers,
            ..
        } = event
        {
            // A held pane's flags are forced to 0 (see `InputModes::for_pane`),
            // so a release is never reported for it and never closes it.
            let release_modes = InputModes::for_pane(snap, *pane_life);
            let kkp = release_modes.kitty_keyboard_flags;
            if kkp & 2 != 0
                && kkp & (1 | 8) != 0
                && let Some(ti) = egui_key_to_terminal_input(*key, *modifiers, super_pressed)
            {
                let release_meta = KeyEventMeta {
                    event_type: KeyEventType::Release,
                    associated_text: None,
                };
                let modes = release_modes;
                send_terminal_inputs(std::slice::from_ref(&ti), input_tx, &modes, &release_meta);
                // Broadcast: mirror the KKP release sequence to the
                // other panes. Each pane shares the same KKP mode here, so
                // re-encoding with the active pane's modes is correct.
                if !key_broadcast_targets.is_empty() {
                    let bytes =
                        encode_terminal_inputs(std::slice::from_ref(&ti), &modes, &release_meta);
                    broadcast_key_bytes(key_broadcast_targets, &bytes);
                }
                state_changed = true;
                continue;
            }
        }

        // ── Binding map pre-check ─────────────────────────────────────────
        // Before routing the event to the PTY, check whether the key combo
        // is bound to a terminal action in the user's BindingMap.  Bound
        // combos are consumed here and never forwarded to the PTY.
        //
        // Event::Key carries the key and modifiers directly, so we can
        // build a KeyCombo and look it up.  Event::Copy is a synthetic
        // egui-winit event (Ctrl+C / Ctrl+Shift+C never arrive as
        // Event::Key), so it is checked separately below.
        if let Event::Key {
            key,
            modifiers,
            pressed: true,
            ..
        } = event
            && let Some(binding_key) = egui_key_to_binding_key(*key)
        {
            let combo = KeyCombo::new(binding_key, egui_mods_to_binding_mods(*modifiers));
            if let Some(action) = binding_map.lookup(&combo) {
                tracing::debug!("binding map: {combo:?} -> {action:?}");
                dispatch_binding_action(action, view_state, input_tx, snap, &mut deferred_actions);
                state_changed = true;
                bound_alt_key_text_pending = modifiers.alt;
                continue;
            }
        }
        if bound_alt_key_text_pending && matches!(event, Event::Text(_)) {
            bound_alt_key_text_pending = false;
            continue;
        }
        // Event::Copy is the synthetic event fired by egui-winit for
        // Ctrl+C (and Ctrl+Shift+C).  Reconstruct the key combo so the
        // binding map can intercept Ctrl+Shift+C → Copy before it falls
        // through to the Ctrl+C → \x03 arm below.
        if matches!(event, Event::Copy) {
            let combo = KeyCombo::new(
                BindingKey::C,
                BindingModifiers {
                    ctrl: true,
                    shift: input.modifiers.shift,
                    alt: false,
                },
            );
            if let Some(action) = binding_map.lookup(&combo) {
                dispatch_binding_action(action, view_state, input_tx, snap, &mut deferred_actions);
                state_changed = true;
                continue;
            }
        }

        // ── Construct KKP event metadata ─────────────────────────────────
        // Extract event type (press/repeat/release) from egui Key events.
        // Non-key events default to Press.  For Event::Text the associated
        // text is the text string itself (used by KKP flag 16).
        let event_meta = match event {
            Event::Key {
                pressed: true,
                repeat: true,
                ..
            } => KeyEventMeta {
                event_type: KeyEventType::Repeat,
                associated_text: None,
            },
            Event::Key { pressed: false, .. } => KeyEventMeta {
                event_type: KeyEventType::Release,
                associated_text: None,
            },
            Event::Text(text) => KeyEventMeta {
                event_type: KeyEventType::Press,
                associated_text: if text.is_empty() {
                    None
                } else {
                    Some(text.clone())
                },
            },
            _ => KeyEventMeta::PRESS,
        };

        // A finished mouse report (`Event::PointerButton`), sent as-is rather
        // than encoded as keys.
        let mut raw_report: Option<Vec<u8>> = None;

        let inputs: Cow<'static, [TerminalInput]> = match event {
            // LIMITATION (egui#3653): egui unifies numpad and main-row keys.
            // Application keypad mode cannot distinguish them until egui exposes
            // separate key variants.
            Event::Text(text)
                if repeat_characters == Decarm::RepeatKey || previous_key.is_none() =>
            {
                // Alt is read from the key event this text belongs to:
                // `Event::Text` carries no modifiers of its own, so off macOS
                // they are the ones carried from the last key event
                // (`text_modifiers`) and on macOS the per-side state recorded
                // for this event. The prefix is built here, from `?1036` as
                // it is now, never added to encoded bytes.
                text_inputs(
                    text,
                    text_modifiers,
                    host_platform,
                    macos_option_as_alt,
                    key_identities.sides_at(event_index),
                    snap.meta_sends_escape,
                )
            }
            Event::Text(_) => continue,
            Event::Key {
                key: Key::Enter,
                pressed: true,
                modifiers,
                ..
            } if modifiers.is_none() => [TerminalInput::Enter].as_ref().into(),
            #[allow(clippy::match_same_arms)] // Semantically distinct from Event::Text(_) above
            Event::Key {
                key: Key::Enter,
                pressed: true,
                ..
            } => continue,
            // https://github.com/emilk/egui/issues/3653
            // egui-winit intercepts Ctrl+C and Ctrl+X at the platform layer and converts them
            // to Event::Copy and Event::Cut respectively, before they can reach us as
            // Event::Key { key: Key::C/X, ctrl: true }.  We must handle both synthetic events
            // here so that terminal apps (e.g. nano ^C interrupt, ^X exit) receive the correct
            // C0 control bytes.
            //
            // Ctrl+Shift+C → Copy is now intercepted by the binding-map pre-check above
            // (which calls dispatch_binding_action and continues).  Any Event::Copy that
            // reaches this arm is therefore an unbound Ctrl+C: send \x03 (SIGINT).
            // Same logic for Cut: Ctrl+X → \x18, Ctrl+Shift+X → no-op (can't cut from terminal).
            Event::Copy => [TerminalInput::Ctrl(b'c')].as_ref().into(),
            Event::Cut => {
                if input.modifiers.shift {
                    continue;
                }
                [TerminalInput::Ctrl(b'x')].as_ref().into()
            }
            Event::Key {
                key: Key::J,
                pressed: true,
                modifiers: Modifiers { ctrl: true, .. },
                ..
            } => [TerminalInput::LineFeed].as_ref().into(),
            Event::Key {
                key: Key::Backspace,
                pressed: true,
                ..
            } => [TerminalInput::Backspace].as_ref().into(),
            Event::Key {
                key: Key::ArrowUp,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::ArrowUp(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::ArrowDown,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::ArrowDown(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::ArrowLeft,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::ArrowLeft(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::ArrowRight,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::ArrowRight(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::Home,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::Home(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::End,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::End(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::Delete,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::Delete(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::Insert,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::Insert(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::PageUp,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::PageUp(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::PageDown,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::PageDown(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::Tab,
                pressed: true,
                ..
            } => [TerminalInput::Tab].as_ref().into(),

            Event::Key {
                key: Key::F1,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::FunctionKey(
                1,
                egui_mods_to_key_modifiers(*modifiers, super_pressed),
            )]
            .into(),
            Event::Key {
                key: Key::F2,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::FunctionKey(
                2,
                egui_mods_to_key_modifiers(*modifiers, super_pressed),
            )]
            .into(),
            Event::Key {
                key: Key::F3,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::FunctionKey(
                3,
                egui_mods_to_key_modifiers(*modifiers, super_pressed),
            )]
            .into(),
            Event::Key {
                key: Key::F4,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::FunctionKey(
                4,
                egui_mods_to_key_modifiers(*modifiers, super_pressed),
            )]
            .into(),
            Event::Key {
                key: Key::F5,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::FunctionKey(
                5,
                egui_mods_to_key_modifiers(*modifiers, super_pressed),
            )]
            .into(),
            Event::Key {
                key: Key::F6,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::FunctionKey(
                6,
                egui_mods_to_key_modifiers(*modifiers, super_pressed),
            )]
            .into(),
            Event::Key {
                key: Key::F7,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::FunctionKey(
                7,
                egui_mods_to_key_modifiers(*modifiers, super_pressed),
            )]
            .into(),
            Event::Key {
                key: Key::F8,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::FunctionKey(
                8,
                egui_mods_to_key_modifiers(*modifiers, super_pressed),
            )]
            .into(),
            Event::Key {
                key: Key::F9,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::FunctionKey(
                9,
                egui_mods_to_key_modifiers(*modifiers, super_pressed),
            )]
            .into(),
            Event::Key {
                key: Key::F10,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::FunctionKey(
                10,
                egui_mods_to_key_modifiers(*modifiers, super_pressed),
            )]
            .into(),
            Event::Key {
                key: Key::F11,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::FunctionKey(
                11,
                egui_mods_to_key_modifiers(*modifiers, super_pressed),
            )]
            .into(),
            Event::Key {
                key: Key::F12,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::FunctionKey(
                12,
                egui_mods_to_key_modifiers(*modifiers, super_pressed),
            )]
            .into(),

            // ── KKP "modifier keys as keys" (flag 8 only) ─────────────────
            //
            // A bare press of a modifier key (no other key held) is reported
            // as its own CSI u event when REPORT_ALL is active; encoding
            // (via `TerminalInput::to_payload`) suppresses these entirely
            // outside flag 8. Must be BEFORE the wildcard Ctrl+<letter> arm
            // below, since egui reports these presses with the
            // corresponding `Modifiers::ctrl`/`alt`/`shift` bit already set,
            // which would otherwise be swallowed by that wildcard.
            //
            // `super_pressed` is read from the event's own key record, so a
            // Super press sees its own `super_key` bit set in the resulting
            // modifier report.
            Event::Key {
                key: Key::ShiftLeft,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::ShiftLeft(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::ShiftRight,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::ShiftRight(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::ControlLeft,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::ControlLeft(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::ControlRight,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::ControlRight(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::AltLeft,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::AltLeft(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::AltRight,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::AltRight(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::SuperLeft,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::SuperLeft(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),
            Event::Key {
                key: Key::SuperRight,
                pressed: true,
                modifiers,
                ..
            } => vec![TerminalInput::SuperRight(egui_mods_to_key_modifiers(
                *modifiers,
                super_pressed,
            ))]
            .into(),

            // Wildcard Ctrl+<letter> arm — must be AFTER all specific key arms
            // (arrows, navigation, F-keys, etc.) so those aren't swallowed.
            Event::Key {
                key,
                pressed: true,
                modifiers: Modifiers { ctrl: true, .. },
                ..
            } => {
                if let Some(inputs) = control_key(*key) {
                    inputs
                } else {
                    debug!("Ignoring ctrl key with no C0 mapping: {}", key.name());
                    continue;
                }
            }
            // log any Event::Key that we don't handle
            // Event::Key { key, pressed: true, .. } => {
            //     warn!("Unhandled key event: {:?}", key);
            //     continue;
            // }
            Event::Key {
                key: Key::Escape,
                pressed: true,
                ..
            } => [TerminalInput::Escape].as_ref().into(),
            Event::Key {
                key,
                pressed: true,
                repeat: true,
                ..
            } => {
                previous_key = Some(*key);
                continue;
            }
            Event::Paste(text) => {
                // The windowing layer already read the clipboard (via the
                // reliable egui-winit path) and injected this event. Stash the
                // text for handling in `update()` with access to the config and
                // confirm dialog. Do NOT re-read the clipboard via arboard here
                // — that path is unreliable on Wayland and would discard this
                // known-good text.
                //
                // The windowing paste interceptor fires for any `command + v`,
                // including the `PasteUnsafe` combo (Ctrl+Shift+Alt+V), so the
                // BindingMap entry never sees it on that path. Detect the
                // bypass intent here by the Alt modifier: Alt held ==
                // PasteUnsafe (skip the guard).
                view_state.pending_paste = Some(PendingPaste {
                    text: text.clone(),
                    bypass_guard: input.modifiers.alt,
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
                if pane_life.accepts_reports() {
                    send_or_log!(
                        input_tx,
                        InputEvent::FocusChange(*focused),
                        "Failed to send focus change event"
                    );
                }

                if !*focused {
                    view_state.mouse_position = None;
                    last_reported_mouse_pos = None;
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
                let report_wanted = motion_track_wants_report(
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
                    let end_col = if view_state.click_count >= 3 {
                        // Triple-click drag — snap end to line boundaries.
                        let anchor_row = view_state.selection.anchor.map_or(end_row, |a| a.row);
                        let snap_y = abs_row.saturating_sub(
                            visible_window_start(snap).saturating_sub(snap.window_extra_rows),
                        );
                        let (line_start, line_end) = crate::gui::view_state::line_boundaries(
                            &snap.visible_chars,
                            &snap.visible_widths,
                            snap_y,
                        );
                        if end_row >= anchor_row {
                            line_end
                        } else {
                            line_start
                        }
                    } else if view_state.click_count == 2 {
                        // Double-click drag — snap end to word boundaries.
                        let anchor_row = view_state.selection.anchor.map_or(end_row, |a| a.row);
                        let anchor_col = view_state.selection.anchor.map_or(x, |a| a.col);
                        let (word_start, word_end) = crate::gui::view_state::word_boundaries(
                            &snap.visible_chars,
                            &snap.visible_widths,
                            y,
                            x,
                        );
                        if end_row > anchor_row || (end_row == anchor_row && word_end >= anchor_col)
                        {
                            word_end
                        } else {
                            word_start
                        }
                    } else {
                        // Single-click drag — track exact cell.
                        x
                    };
                    view_state.selection.end = Some(LogicalCell {
                        col: end_col,
                        row: end_row,
                    });
                    // Keep block mode in sync with the current Alt state so
                    // releasing or pressing Alt mid-drag switches mode live.
                    if view_state.click_count <= 1 {
                        view_state.selection.is_block = input.modifiers.alt;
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
                    if *button == PointerButton::Primary
                        && !*pressed
                        && view_state.selection.is_selecting
                    {
                        finalize_selection_drag(view_state, snap, recording_ctx);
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

                let response = if shift_right_click {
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
                    continue;
                }

                if let Some(report) = response {
                    // Not a key event: carried to the send below as raw
                    // bytes so the key encoder never sees it.
                    raw_report = Some(report);
                    Cow::Borrowed(&[])
                } else {
                    // Mouse tracking is off (or overridden by Shift) — handle
                    // text selection and right-click context menu.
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
                            // If there is an active selection, this click
                            // should ONLY clear it — not start a new one.
                            // The user must click a second time to begin
                            // selecting again. This matches the behaviour
                            // of most terminal emulators (iTerm2, kitty,
                            // Alacritty, GNOME Terminal).
                            if view_state.selection.has_selection() {
                                view_state.selection.clear();
                                view_state.click_count = 0;
                                continue;
                            }

                            // Start a new selection at this cell.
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
                            let click_count =
                                view_state.register_click(coord, std::time::Instant::now());

                            if click_count >= 3 {
                                // Triple-click — select the entire visual line.
                                let (start_col, end_col) = crate::gui::view_state::line_boundaries(
                                    &snap.visible_chars,
                                    &snap.visible_widths,
                                    snap_y,
                                );
                                view_state.selection.anchor = Some(LogicalCell {
                                    col: start_col,
                                    row,
                                });
                                view_state.selection.end = Some(LogicalCell { col: end_col, row });
                            } else if click_count == 2 {
                                // Double-click — select the word under the cursor.
                                let (start_col, end_col) = crate::gui::view_state::word_boundaries(
                                    &snap.visible_chars,
                                    &snap.visible_widths,
                                    snap_y,
                                    x,
                                );
                                view_state.selection.anchor = Some(LogicalCell {
                                    col: start_col,
                                    row,
                                });
                                view_state.selection.end = Some(LogicalCell { col: end_col, row });
                            } else {
                                // Single click — start point selection.
                                // Alt+drag activates rectangular block selection.
                                view_state.selection.anchor = Some(coord);
                                view_state.selection.end = Some(coord);
                                view_state.selection.is_block = modifiers.alt;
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
                            finalize_selection_drag(view_state, snap, recording_ctx);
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
                if is_zoom_wheel(*modifiers, super_pressed) {
                    let steps = dispatch_wheel_zoom(
                        view_state,
                        input_tx,
                        snap,
                        *unit,
                        delta.y,
                        &mut deferred_actions,
                    );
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
                if snap.is_alternate_screen && !pane_life.accepts_reports() {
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

        if raw_report.is_some() || !inputs.is_empty() {
            state_changed = true;

            // Capture encoded bytes for recording before sending.
            let encoded = raw_report.unwrap_or_else(|| {
                let modes = InputModes::for_pane(snap, *pane_life);
                encode_terminal_inputs(&inputs, &modes, &event_meta)
            });

            // A key or typed text closes a held pane instead of being sent,
            // and is not broadcast either. A mouse report (`raw_report`) never
            // arises for a held pane: its effective mouse tracking is off.
            let may_send = encoded.is_empty() || pane_life.gate_input() == PaneInputGate::Send;

            if may_send {
                if !encoded.is_empty()
                    && let Err(e) = input_tx.send(InputEvent::Key(encoded.clone()))
                {
                    error!("Failed to send key input to PTY consumer: {e}");
                }

                // Broadcast: mirror this keyboard/paste payload to every
                // other pane in the tab. The encoded bytes already carry the
                // active pane's bracketed-paste / cursor-key wrapping.
                broadcast_key_bytes(key_broadcast_targets, &encoded);
            }

            // Emit recording event for keyboard input. This is emitted even
            // when the input was gated above and not sent: the recording logs
            // the user's gesture (which, for a held pane, closed it), not what
            // reached the program.
            if let Some(ctx) = recording_ctx {
                // For paste events, emit ClipboardPaste instead of KeyboardInput.
                if let Event::Paste(text) = event {
                    // `emit_input` redacts the paste while the pane's echo is
                    // off (a pasted password); see `redact_input_for_echo`.
                    ctx.emit_input(EventPayload::ClipboardPaste {
                        pane_id: ctx.pane_id,
                        data: text.as_bytes().to_vec(),
                    });
                } else {
                    let (key_name, modifier_bits) = match event {
                        Event::Text(text) => (text.clone(), 0u8),
                        Event::Key { key, modifiers, .. } => (
                            key.name().to_string(),
                            modifiers_to_recording_u8(*modifiers),
                        ),
                        Event::Copy => ("Ctrl+C".to_string(), 2u8),
                        Event::Cut => ("Ctrl+X".to_string(), 2u8),
                        _ => (String::new(), 0u8),
                    };
                    ctx.emit_input(EventPayload::KeyboardInput {
                        window_id: ctx.window_id,
                        pane_id: ctx.pane_id,
                        key_name,
                        modifiers: modifier_bits,
                        encoded,
                    });
                }
            }
        }
    }

    if state_changed {
        debug!("Inputs detected, forwarding to PTY consumer thread");
    }

    WriteInputResult {
        carry: InputCarryState {
            last_reported_mouse_pos,
            previous_key,
            scroll_amount,
            text_modifiers: input.modifiers,
        },
        left_mouse_button_pressed,
        deferred_actions,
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
            fid: format!("test-{id}"),
            prompt_start_row: rn(prompt),
            command_start_row: Some(rn(prompt)),
            output_start_row: Some(rn(prompt + 1)),
            end_row: Some(rn(end)),
            exit_code: Some(0),
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: Some(SystemTime::UNIX_EPOCH),
            finished_at: Some(SystemTime::UNIX_EPOCH),
        }
    }

    /// Build a running (still-open) block — no `end_row`.
    fn running(id: u64, prompt: usize) -> CommandBlock {
        CommandBlock {
            id: CommandBlockId(id),
            fid: format!("test-{id}"),
            prompt_start_row: rn(prompt),
            command_start_row: Some(rn(prompt)),
            output_start_row: Some(rn(prompt + 1)),
            end_row: None,
            exit_code: None,
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: None,
            finished_at: None,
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
            fid: format!("test-{id}"),
            prompt_start_row: rn(prompt),
            command_start_row: Some(rn(prompt)),
            output_start_row: Some(rn(prompt + 1)),
            end_row: Some(rn(end)),
            exit_code: Some(0),
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: Some(SystemTime::UNIX_EPOCH),
            finished_at: Some(SystemTime::UNIX_EPOCH),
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
            InputEvent::ScrollOffset { offset, extra_rows } => {
                assert_eq!(offset, 0);
                assert_eq!(extra_rows, 0);
            }
            other => panic!("expected ScrollOffset, got {other:?}"),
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
            InputEvent::ScrollOffset { offset, extra_rows } => {
                assert_eq!(offset, 0);
                assert_eq!(extra_rows, 8, "9 folded output rows free 8 rows of screen");
            }
            other => panic!("expected ScrollOffset, got {other:?}"),
        }
    }

    #[test]
    fn scroll_event_unfolded_block_no_extra() {
        // The block exists but is not in the folded set → no extra rows.
        let snap = snap_geo(100, 24, 0, vec![completed(1, 80, 89)]);
        match scroll_event(&snap, &HashSet::new(), 0) {
            InputEvent::ScrollOffset { extra_rows, .. } => assert_eq!(extra_rows, 0),
            other => panic!("expected ScrollOffset, got {other:?}"),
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
            InputEvent::ScrollOffset { offset, extra_rows } => {
                assert_eq!(offset, 20);
                assert_eq!(extra_rows, 8);
            }
            other => panic!("expected ScrollOffset, got {other:?}"),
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
mod broadcast_tests {
    //! Tests for [`broadcast_key_bytes`] — the keyboard-input
    //! fan-out helper. These verify the bytes are mirrored verbatim to
    //! every target channel and that a closed/disconnected target does
    //! not abort the fan-out to the remaining targets.

    use super::*;

    #[test]
    fn broadcasts_bytes_to_every_target() {
        let (tx1, rx1) = crossbeam_channel::unbounded();
        let (tx2, rx2) = crossbeam_channel::unbounded();
        let (tx3, rx3) = crossbeam_channel::unbounded();

        broadcast_key_bytes(&[tx1, tx2, tx3], b"hello");

        for rx in [&rx1, &rx2, &rx3] {
            match rx.try_recv() {
                Ok(InputEvent::Key(bytes)) => assert_eq!(bytes, b"hello"),
                other => panic!("expected InputEvent::Key(b\"hello\"), got {other:?}"),
            }
        }
    }

    #[test]
    fn empty_bytes_sends_nothing() {
        let (tx, rx) = crossbeam_channel::unbounded();
        broadcast_key_bytes(std::slice::from_ref(&tx), b"");
        assert!(rx.try_recv().is_err(), "empty payload must not be sent");
    }

    #[test]
    fn empty_targets_is_a_noop() {
        // Must not panic with no targets (the common broadcast-off case).
        broadcast_key_bytes(&[], b"data");
    }

    #[test]
    fn disconnected_target_does_not_abort_remaining_fanout() {
        let (tx_dead, rx_dead) = crossbeam_channel::unbounded::<InputEvent>();
        drop(rx_dead); // Make tx_dead's send fail.
        let (tx_live, rx_live) = crossbeam_channel::unbounded();

        // Dead target first, live target second: the live target must still
        // receive the bytes even though the first send errored.
        broadcast_key_bytes(&[tx_dead, tx_live], b"x");

        match rx_live.try_recv() {
            Ok(InputEvent::Key(bytes)) => assert_eq!(bytes, b"x"),
            other => panic!("expected InputEvent::Key(b\"x\"), got {other:?}"),
        }
    }
}

#[cfg(test)]
mod key_modifiers_tests {
    //! Tests for [`egui_mods_to_key_modifiers`] — the `super_key`
    //! wiring. Covers the Linux/Windows path (tracked `super_held` hold-state)
    //! and the macOS path (`Modifiers::mac_cmd`), and confirms `Modifiers::command`
    //! is no longer folded into `ctrl`.

    use super::*;
    use freminal_windowing::ModifierSide;

    fn held_super() -> SideModifiers {
        SideModifiers {
            super_key: ModifierSide::Left,
            ..SideModifiers::default()
        }
    }

    #[test]
    fn super_held_true_sets_super_key() {
        // Linux/Windows path: no egui `Modifiers` bit for the physical Super
        // key, so the caller-tracked `super_held` flag alone must set it.
        let km = egui_mods_to_key_modifiers(Modifiers::default(), true);
        assert!(km.super_key);
        assert!(!km.ctrl);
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

    #[test]
    fn mac_cmd_sets_super_key_not_ctrl() {
        // macOS path: physical ⌘ sets `mac_cmd` (and mirrors into `command`),
        // which must route to `super_key`, not `ctrl`.
        let mods = Modifiers {
            mac_cmd: true,
            command: true,
            ..Modifiers::default()
        };
        let km = egui_mods_to_key_modifiers(mods, false);
        assert!(km.super_key);
        assert!(!km.ctrl);
    }

    #[test]
    fn plain_ctrl_sets_ctrl_not_super_key() {
        let mods = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let km = egui_mods_to_key_modifiers(mods, false);
        assert!(km.ctrl);
        assert!(!km.super_key);
    }

    #[test]
    fn no_modifiers_no_super_held_is_empty() {
        let km = egui_mods_to_key_modifiers(Modifiers::default(), false);
        assert!(km.is_empty());
    }
}

#[cfg(test)]
mod input_modes_s8c1t_tests {
    //! S8C1T reaches `InputModes` through the snapshot.

    use super::*;
    use freminal_common::buffer_states::modes::mouse::MouseEncoding;
    use freminal_terminal_emulator::interface::TerminalEmulator;
    use freminal_windowing::{RawKeyEvent, RawKeyMods};
    use winit::keyboard::KeyCode;

    #[test]
    fn from_snapshot_carries_s8c1t_set_by_the_emulator() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        assert_eq!(
            InputModes::from_snapshot(&emu.build_snapshot()).s8c1t,
            S8c1t::SevenBit
        );

        emu.handle_incoming_data(b"\x1b G");
        assert_eq!(
            InputModes::from_snapshot(&emu.build_snapshot()).s8c1t,
            S8c1t::EightBit
        );

        emu.handle_incoming_data(b"\x1b F");
        assert_eq!(
            InputModes::from_snapshot(&emu.build_snapshot()).s8c1t,
            S8c1t::SevenBit
        );
    }

    // The encoders honour it, end to end from the snapshot.

    fn snapshot_after(select_mode: &[u8]) -> TerminalSnapshot {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(select_mode);
        emu.build_snapshot()
    }

    fn encode_for(snap: &TerminalSnapshot, inputs: &[TerminalInput]) -> Vec<u8> {
        encode_terminal_inputs(
            inputs,
            &InputModes::from_snapshot(snap),
            &KeyEventMeta::PRESS,
        )
    }

    #[test]
    fn keys_use_the_eight_bit_introducer_after_s8c1t() {
        let seven = snapshot_after(b"\x1b F");
        let eight = snapshot_after(b"\x1b G");
        let up = [TerminalInput::ArrowUp(KeyModifiers::NONE)];
        assert_eq!(encode_for(&seven, &up), b"\x1b[A");
        assert_eq!(encode_for(&eight, &up), b"\x9bA");
        let f1 = [TerminalInput::FunctionKey(1, KeyModifiers::NONE)];
        assert_eq!(encode_for(&seven, &f1), b"\x1bOP");
        assert_eq!(encode_for(&eight, &f1), b"\x8fP");
    }

    #[test]
    fn alt_prefixed_bracket_is_not_an_introducer_in_either_mode() {
        for select_mode in [&b"\x1b F"[..], b"\x1b G"] {
            let snap = snapshot_after(select_mode);
            for text in *b"[O" {
                let alt_text = [TerminalInput::Ascii(0x1b), TerminalInput::Ascii(text)];
                assert_eq!(
                    encode_for(&snap, &alt_text),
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
        snap.kitty_keyboard_flags = 1;
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut pending = vec![(
            RawKeyEvent {
                key_code: KeyCode::Numpad1,
                pressed: true,
                repeat: false,
            },
            RawKeyMods::default(),
        )];

        drain_pending_raw_keys(&mut pending, &tx, &snap, false, &[], &mut PaneLife::Running);

        let Ok(InputEvent::Key(bytes)) = rx.try_recv() else {
            panic!("expected one key report");
        };
        assert_eq!(bytes, b"\x9b57400u");
    }
}

#[cfg(test)]
mod modifier_keys_as_keys_tests {
    //! Tests for the KKP "modifier keys as keys" GUI-side wiring:
    //! [`egui_key_to_terminal_input`] must map the 8 physical modifier-key
    //! `egui::Key` variants to their corresponding `TerminalInput` variants
    //! so KKP flag 2 release-forwarding (see `write_input_to_terminal`) can
    //! reconstruct the same event a press would have generated.

    use super::*;

    #[test]
    fn shift_left_maps_to_terminal_input_variant() {
        let ti = egui_key_to_terminal_input(Key::ShiftLeft, Modifiers::default(), false);
        assert!(matches!(ti, Some(TerminalInput::ShiftLeft(_))));
    }

    #[test]
    fn control_right_maps_to_terminal_input_variant() {
        let ti = egui_key_to_terminal_input(Key::ControlRight, Modifiers::default(), false);
        assert!(matches!(ti, Some(TerminalInput::ControlRight(_))));
    }

    #[test]
    fn super_left_maps_to_terminal_input_variant_with_super_key_set() {
        // super_held = true (as observed via the SuperLeft press itself)
        // must set `super_key` in the resulting modifier report.
        let ti = egui_key_to_terminal_input(Key::SuperLeft, Modifiers::default(), true);
        match ti {
            Some(TerminalInput::SuperLeft(km)) => assert!(km.super_key),
            other => panic!("expected Some(TerminalInput::SuperLeft(_)), got {other:?}"),
        }
    }

    #[test]
    fn alt_right_maps_to_terminal_input_variant() {
        let ti = egui_key_to_terminal_input(Key::AltRight, Modifiers::default(), false);
        assert!(matches!(ti, Some(TerminalInput::AltRight(_))));
    }
}

#[cfg(test)]
mod raw_key_tests {
    //! Tests for the egui-blocked raw-key delivery path:
    //! [`kitty_keycode_to_codepoint`]'s codepoint table and
    //! [`drain_pending_raw_keys`]'s end-to-end encoding through
    //! `send_terminal_inputs`.

    use super::*;
    use freminal_windowing::{RawKeyEvent, RawKeyMods};
    use winit::keyboard::KeyCode;

    #[test]
    fn maps_numpad_enter_to_its_codepoint() {
        assert_eq!(
            kitty_keycode_to_codepoint(KeyCode::NumpadEnter),
            Some(KKP_KP_ENTER_CODEPOINT)
        );
    }

    #[test]
    fn maps_numpad_5_to_its_codepoint() {
        assert_eq!(
            kitty_keycode_to_codepoint(KeyCode::Numpad5),
            Some(KKP_KP_5_CODEPOINT)
        );
    }

    #[test]
    fn maps_audio_volume_mute_to_its_codepoint() {
        assert_eq!(
            kitty_keycode_to_codepoint(KeyCode::AudioVolumeMute),
            Some(KKP_MUTE_VOLUME_CODEPOINT)
        );
    }

    #[test]
    fn unblocked_key_maps_to_none() {
        assert_eq!(kitty_keycode_to_codepoint(KeyCode::KeyA), None);
    }

    fn snap_with_kkp_flags(flags: u32) -> TerminalSnapshot {
        let mut s = TerminalSnapshot::empty();
        s.kitty_keyboard_flags = flags;
        s
    }

    #[test]
    fn drain_produces_no_bytes_when_kkp_is_off() {
        // Flags 0: `KittyFunctional` has no legacy encoding, so nothing is
        // sent to the PTY -- matches how all other KKP-only keys behave.
        let snap = snap_with_kkp_flags(0);
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut pending = vec![(
            RawKeyEvent {
                key_code: KeyCode::MediaPlayPause,
                pressed: true,
                repeat: false,
            },
            RawKeyMods::default(),
        )];

        drain_pending_raw_keys(&mut pending, &tx, &snap, false, &[], &mut PaneLife::Running);

        assert!(
            rx.try_recv().is_err(),
            "no bytes should be sent when KKP is off"
        );
    }

    /// Kitty keyboard protocol: a release is reported only when
    /// `REPORT_EVENT_TYPES` (bit 1) is set. Without it the encoder falls back
    /// to the legacy press encoding, so forwarding the release emits a second
    /// byte-identical copy and the application sees the key twice.
    #[test]
    fn drain_does_not_duplicate_a_key_when_event_types_are_not_reported() {
        // Flag sets that enable KKP but leave bit 1 clear. Flag 1
        // (disambiguate) on its own is the single most commonly requested
        // configuration.
        for flags in [1u32, 8, 9] {
            let snap = snap_with_kkp_flags(flags);
            let (tx, rx) = crossbeam_channel::unbounded();
            let mut pending = vec![
                (
                    RawKeyEvent {
                        key_code: KeyCode::Numpad1,
                        pressed: true,
                        repeat: false,
                    },
                    RawKeyMods::default(),
                ),
                (
                    RawKeyEvent {
                        key_code: KeyCode::Numpad1,
                        pressed: false,
                        repeat: false,
                    },
                    RawKeyMods::default(),
                ),
            ];

            drain_pending_raw_keys(&mut pending, &tx, &snap, false, &[], &mut PaneLife::Running);

            let mut sent = Vec::new();
            while let Ok(InputEvent::Key(bytes)) = rx.try_recv() {
                sent.push(bytes);
            }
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
        let snap = snap_with_kkp_flags(3);
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut pending = vec![
            (
                RawKeyEvent {
                    key_code: KeyCode::Numpad1,
                    pressed: true,
                    repeat: false,
                },
                RawKeyMods::default(),
            ),
            (
                RawKeyEvent {
                    key_code: KeyCode::Numpad1,
                    pressed: false,
                    repeat: false,
                },
                RawKeyMods::default(),
            ),
        ];

        drain_pending_raw_keys(&mut pending, &tx, &snap, false, &[], &mut PaneLife::Running);

        let mut sent = Vec::new();
        while let Ok(InputEvent::Key(bytes)) = rx.try_recv() {
            sent.push(bytes);
        }
        assert_eq!(sent.len(), 2, "press and release are both reported");
        assert_ne!(
            sent[0], sent[1],
            "the release must not be byte-identical to the press"
        );
        assert_eq!(sent[0], b"\x1b[57400u");
        assert_eq!(sent[1], b"\x1b[57400;1:3u");
    }

    /// With KKP off entirely the legacy keypad byte is emitted once, on press
    /// only -- the release has no legacy encoding.
    #[test]
    fn drain_emits_one_legacy_byte_per_keypad_press() {
        let snap = snap_with_kkp_flags(0);
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut pending = vec![
            (
                RawKeyEvent {
                    key_code: KeyCode::Numpad1,
                    pressed: true,
                    repeat: false,
                },
                RawKeyMods::default(),
            ),
            (
                RawKeyEvent {
                    key_code: KeyCode::Numpad1,
                    pressed: false,
                    repeat: false,
                },
                RawKeyMods::default(),
            ),
        ];

        drain_pending_raw_keys(&mut pending, &tx, &snap, false, &[], &mut PaneLife::Running);

        let mut sent = Vec::new();
        while let Ok(InputEvent::Key(bytes)) = rx.try_recv() {
            sent.push(bytes);
        }
        assert_eq!(sent, vec![b"1".to_vec()]);
    }

    #[test]
    fn drain_ignores_unmapped_key() {
        // A blocked-set-adjacent key with no codepoint mapping (defensive
        // path) must be skipped without panicking or sending bytes.
        let snap = snap_with_kkp_flags(8);
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut pending = vec![(
            RawKeyEvent {
                key_code: KeyCode::KeyA,
                pressed: true,
                repeat: false,
            },
            RawKeyMods::default(),
        )];

        drain_pending_raw_keys(&mut pending, &tx, &snap, false, &[], &mut PaneLife::Running);

        assert_eq!(pending, []);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn empty_queue_is_a_noop() {
        let snap = snap_with_kkp_flags(8);
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut pending: Vec<(RawKeyEvent, RawKeyMods)> = Vec::new();

        drain_pending_raw_keys(&mut pending, &tx, &snap, false, &[], &mut PaneLife::Running);

        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn drain_emits_legacy_keypad_byte_when_kkp_off() {
        // With KKP off, a keypad key that the windowing intercept removed
        // from egui must still reach the PTY via its legacy encoding, not
        // become a no-op.
        let snap = snap_with_kkp_flags(0);
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut pending = vec![(
            RawKeyEvent {
                key_code: KeyCode::Numpad7,
                pressed: true,
                repeat: false,
            },
            RawKeyMods::default(),
        )];

        drain_pending_raw_keys(&mut pending, &tx, &snap, false, &[], &mut PaneLife::Running);

        match rx.try_recv() {
            Ok(InputEvent::Key(bytes)) => assert_eq!(bytes, b"7"),
            other => panic!("expected legacy '7' byte, got {other:?}"),
        }
    }

    #[test]
    fn drain_legacy_fallback_ignores_key_release() {
        // Releases have no legacy encoding; only presses fall back.
        let snap = snap_with_kkp_flags(0);
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut pending = vec![(
            RawKeyEvent {
                key_code: KeyCode::NumpadEnter,
                pressed: false,
                repeat: false,
            },
            RawKeyMods::default(),
        )];

        drain_pending_raw_keys(&mut pending, &tx, &snap, false, &[], &mut PaneLife::Running);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn legacy_keypad_byte_maps_operators_and_enter() {
        assert_eq!(legacy_keypad_byte(KeyCode::NumpadAdd), Some(b'+'));
        assert_eq!(legacy_keypad_byte(KeyCode::NumpadEnter), Some(b'\r'));
        assert_eq!(legacy_keypad_byte(KeyCode::NumpadStar), Some(b'*'));
        assert_eq!(legacy_keypad_byte(KeyCode::Numpad0), Some(b'0'));
        // Media/system keys have no legacy encoding.
        assert_eq!(legacy_keypad_byte(KeyCode::MediaPlayPause), None);
        assert_eq!(legacy_keypad_byte(KeyCode::PrintScreen), None);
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
    //! Application keypad mode (DECKPAM) sends the VT220 `SS3`
    //! form on the live raw-key path, honouring S8C1T.

    use super::*;
    use freminal_common::terminfo_source::{FREMINAL_TI, parse_terminfo_entry};
    use freminal_terminal_emulator::interface::TerminalEmulator;
    use freminal_windowing::{RawKeyEvent, RawKeyMods};
    use winit::keyboard::KeyCode;

    /// One press of `key` drained against `snap`; the bytes sent to the PTY.
    fn press(snap: &TerminalSnapshot, key: KeyCode) -> Vec<u8> {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut pending = vec![(
            RawKeyEvent {
                key_code: key,
                pressed: true,
                repeat: false,
            },
            RawKeyMods::default(),
        )];
        drain_pending_raw_keys(&mut pending, &tx, snap, false, &[], &mut PaneLife::Running);
        let mut sent = Vec::new();
        while let Ok(InputEvent::Key(bytes)) = rx.try_recv() {
            sent.extend(bytes);
        }
        sent
    }

    fn snapshot_after(input: &[u8]) -> TerminalSnapshot {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(input);
        emu.build_snapshot()
    }

    /// Every keypad key with its numeric byte and its application `SS3` final.
    const KEYS: [(KeyCode, u8, u8); 18] = [
        (KeyCode::Numpad0, b'0', b'p'),
        (KeyCode::Numpad1, b'1', b'q'),
        (KeyCode::Numpad2, b'2', b'r'),
        (KeyCode::Numpad3, b'3', b's'),
        (KeyCode::Numpad4, b'4', b't'),
        (KeyCode::Numpad5, b'5', b'u'),
        (KeyCode::Numpad6, b'6', b'v'),
        (KeyCode::Numpad7, b'7', b'w'),
        (KeyCode::Numpad8, b'8', b'x'),
        (KeyCode::Numpad9, b'9', b'y'),
        (KeyCode::NumpadDecimal, b'.', b'n'),
        (KeyCode::NumpadSubtract, b'-', b'm'),
        (KeyCode::NumpadComma, b',', b'l'),
        (KeyCode::NumpadAdd, b'+', b'k'),
        (KeyCode::NumpadMultiply, b'*', b'j'),
        (KeyCode::NumpadDivide, b'/', b'o'),
        (KeyCode::NumpadEqual, b'=', b'X'),
        (KeyCode::NumpadEnter, b'\r', b'M'),
    ];

    #[test]
    fn application_mode_sends_ss3_for_every_keypad_key() {
        let snap = snapshot_after(b"\x1b=");
        for (key, _, fin) in KEYS {
            assert_eq!(press(&snap, key), [0x1b, b'O', fin], "{key:?}");
        }
        // The other physical spelling of `*`.
        assert_eq!(press(&snap, KeyCode::NumpadStar), b"\x1bOj");
    }

    #[test]
    fn application_mode_uses_the_eight_bit_ss3_after_s8c1t() {
        let snap = snapshot_after(b"\x1b G\x1b=");
        for (key, _, fin) in KEYS {
            assert_eq!(press(&snap, key), [0x8f, fin], "{key:?}");
        }
    }

    #[test]
    fn numeric_mode_is_unchanged() {
        for snap in [snapshot_after(b""), snapshot_after(b"\x1b G")] {
            for (key, byte, _) in KEYS {
                assert_eq!(press(&snap, key), [byte], "{key:?}");
            }
        }
    }

    #[test]
    fn kitty_mode_is_unchanged_in_application_mode() {
        let mut snap = snapshot_after(b"\x1b=");
        snap.kitty_keyboard_flags = 1;
        assert_eq!(press(&snap, KeyCode::Numpad1), b"\x1b[57400u");
        assert_eq!(press(&snap, KeyCode::NumpadEnter), b"\x1b[57414u");
    }

    #[test]
    fn deckpam_then_deckpnm_switches_the_encoding() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        assert_eq!(press(&emu.build_snapshot(), KeyCode::Numpad5), b"5");

        emu.handle_incoming_data(b"\x1b=");
        assert_eq!(press(&emu.build_snapshot(), KeyCode::Numpad5), b"\x1bOu");

        emu.handle_incoming_data(b"\x1b>");
        assert_eq!(press(&emu.build_snapshot(), KeyCode::Numpad5), b"5");
    }

    /// The table-of-truth check for terminfo's `kent`: keypad Enter in
    /// application keypad mode (non-kitty, 7-bit) must send exactly the value
    /// `res/freminal.ti` declares. Compared against the parsed terminfo
    /// source, not a literal, so a change to either side fails here. The
    /// emulator crate's `terminfo_truth_tests` names this test in
    /// `CHECKED_IN_GUI`.
    #[test]
    fn keypad_enter_matches_terminfo_kent() {
        let (_, entry) = parse_terminfo_entry(FREMINAL_TI, "xterm-freminal");
        let kent = entry
            .get("kent")
            .expect("res/freminal.ti declares kent for xterm-freminal");

        let snap = snapshot_after(b"\x1b=");
        assert_eq!(snap.kitty_keyboard_flags, 0, "legacy (non-kitty) encoding");
        assert_eq!(press(&snap, KeyCode::NumpadEnter), kent.as_bytes());
    }

    #[test]
    fn unmapped_key_sends_nothing_in_application_mode() {
        let snap = snapshot_after(b"\x1b=");
        assert_eq!(press(&snap, KeyCode::MediaPlayPause), Vec::<u8>::new());
        assert_eq!(press(&snap, KeyCode::PrintScreen), Vec::<u8>::new());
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

        finalize_selection_drag(&mut vs, &TerminalSnapshot::empty(), None);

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

        finalize_selection_drag(&mut vs, &TerminalSnapshot::empty(), None);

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
        vs.selection.anchor = Some(LogicalCell {
            col: 1,
            row: RowNumber::new(1),
        });
        vs.selection.end = None;
        vs.selection.is_selecting = true;
        vs.selection_committed_this_frame = false;

        finalize_selection_drag(&mut vs, &TerminalSnapshot::empty(), None);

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
        vs.selection.anchor = Some(LogicalCell {
            col: 2,
            row: RowNumber::new(0),
        });
        vs.selection.end = Some(LogicalCell {
            col: 9,
            row: RowNumber::new(0),
        });
        vs.selection.is_selecting = true;

        finalize_selection_drag(&mut vs, &TerminalSnapshot::empty(), None);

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
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                previous_key: None,
                scroll_amount: 0.0,
                text_modifiers: Modifiers::NONE,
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
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                previous_key: None,
                scroll_amount: 0.0,
                text_modifiers: Modifiers::NONE,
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
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                previous_key: None,
                scroll_amount: 0.0,
                text_modifiers: Modifiers::NONE,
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
            carry: result.carry,
        });

        assert_eq!(
            view_state.selection.end, None,
            "a pixel-granular position change under SgrPixels must be treated as \
             \"reportable\", so this arm must not fall through to extend the selection"
        );
    }
}

/// Alt+text reaches the PTY with its `ESC` prefix, through the
/// real `Event::Text` path, from the `?1036` state the snapshot carries.
#[cfg(test)]
mod alt_text_tests {
    use super::*;
    use freminal_terminal_emulator::interface::TerminalEmulator;
    use freminal_windowing::{
        EmittedEvents, EventIndex, KeyOrigin, KeyRecord, KeyRepeat, KeyTransition, ModifierSide,
    };
    use winit::keyboard::{Key as WinitKey, KeyCode, KeyLocation, PhysicalKey, SmolStr};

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
            HostPlatform::Other => b"\x1b",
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

    /// Feed `events` with `mods` held for the whole frame and return each
    /// message sent to the PTY.
    fn drive(snap: &TerminalSnapshot, mods: Modifiers, events: Vec<Event>) -> Vec<Vec<u8>> {
        drive_with(&BindingMap::default(), snap, mods, events)
    }

    fn drive_with(
        binding_map: &BindingMap,
        snap: &TerminalSnapshot,
        mods: Modifiers,
        events: Vec<Event>,
    ) -> Vec<Vec<u8>> {
        drive_carrying(binding_map, snap, mods, mods, events)
    }

    /// [`drive_with`] with `carried` as the modifiers left over from the
    /// previous frame and `final_mods` as this frame's final modifiers.
    fn drive_carrying(
        binding_map: &BindingMap,
        snap: &TerminalSnapshot,
        carried: Modifiers,
        final_mods: Modifiers,
        events: Vec<Event>,
    ) -> Vec<Vec<u8>> {
        drive_configured(
            binding_map,
            snap,
            OptionRules {
                host_platform: HostPlatform::CURRENT,
                policy: MacosOptionAsAlt::None,
            },
            &KeyIdentityTable::default(),
            carried,
            final_mods,
            events,
        )
    }

    /// [`drive_carrying`] with the platform and Option-as-Alt policy (`rules`)
    /// and the window's key identities (which carry the held sides) chosen by
    /// the caller.
    fn drive_configured(
        binding_map: &BindingMap,
        snap: &TerminalSnapshot,
        rules: OptionRules,
        key_identities: &KeyIdentityTable,
        carried: Modifiers,
        final_mods: Modifiers,
        events: Vec<Event>,
    ) -> Vec<Vec<u8>> {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut view_state = ViewState::new();
        let mut input_state = InputState::default();
        input_state.raw.events.extend(events);
        input_state.modifiers = final_mods;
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
            binding_map,
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities,
            macos_option_as_alt: rules.policy,
            host_platform: rules.host_platform,
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                previous_key: None,
                scroll_amount: 0.0,
                text_modifiers: carried,
            },
        });
        input_rx
            .try_iter()
            .map(|event| match event {
                InputEvent::Key(bytes) => bytes,
                other => panic!("unexpected input event: {other:?}"),
            })
            .collect()
    }

    fn text(s: &str) -> Event {
        Event::Text(s.to_owned())
    }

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
        assert_eq!(
            drive(&snapshot_after(b""), ALT, vec![text("b")]),
            vec![alt_typed(b"b")]
        );
        assert_eq!(
            drive(&snapshot_after(b"\x1b[?1036l"), ALT, vec![text("b")]),
            vec![b"b".to_vec()]
        );
    }

    /// A record for the `b` key whose text is `events[0]`, delivered with
    /// `sides` held.
    fn text_record(sides: SideModifiers) -> KeyRecord {
        KeyRecord {
            physical_key: PhysicalKey::Code(KeyCode::KeyB),
            location: KeyLocation::Standard,
            logical_key: WinitKey::Character(SmolStr::new("b")),
            key_without_modifiers: WinitKey::Character(SmolStr::new("b")),
            text: Some(SmolStr::new("b")),
            text_with_all_modifiers: Some(SmolStr::new("b")),
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin: KeyOrigin::Physical,
            sides,
            emitted: EmittedEvents {
                text: Some(EventIndex::new(0)),
                ..EmittedEvents::default()
            },
            queued_at: EventIndex::new(0),
        }
    }

    /// Per-side state with only Alt held, on `alt`.
    fn alt_on(alt: ModifierSide) -> SideModifiers {
        SideModifiers {
            alt,
            ..SideModifiers::default()
        }
    }

    /// The bytes sent for one `Event::Text("b")` that the window recorded
    /// under `recorded` sides, with the window holding `window_sides` before
    /// the frame and `egui_carried` as the modifiers carried from the last
    /// key event.
    fn drive_recorded_text(
        rules: OptionRules,
        recorded: SideModifiers,
        window_sides: SideModifiers,
        egui_carried: Modifiers,
    ) -> Vec<Vec<u8>> {
        let events = vec![text("b")];
        let table = KeyIdentityTable::build(&events, window_sides, vec![text_record(recorded)]);
        drive_configured(
            &BindingMap::default(),
            &snapshot_after(b""),
            rules,
            &table,
            egui_carried,
            egui_carried,
            events,
        )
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
    fn other_platforms_ignore_the_policy_and_the_recorded_sides() {
        // Off macOS the rule reads the carried egui modifiers only: Alt held
        // is the prefix whatever the policy or the recorded side says, and no
        // Alt in egui's modifiers is plain even when a side says Alt is held.
        for (policy, side, _) in MACOS_ALT_B {
            let rules = OptionRules {
                host_platform: HostPlatform::Other,
                policy,
            };
            assert_eq!(
                drive_recorded_text(rules, alt_on(side), SideModifiers::default(), ALT),
                vec![b"\x1bb".to_vec()],
                "policy {policy:?}, recorded Alt side {side:?}, egui Alt"
            );
            assert_eq!(
                drive_recorded_text(
                    rules,
                    alt_on(side),
                    SideModifiers::default(),
                    Modifiers::NONE
                ),
                vec![b"b".to_vec()],
                "policy {policy:?}, recorded Alt side {side:?}, no egui Alt"
            );
        }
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
    fn macos_text_is_plain_when_the_record_says_option_is_not_held_whatever_egui_carries() {
        // The last key event left Alt in the carried egui modifiers, but the
        // text's own record has no Option held: the text is plain.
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
    fn macos_text_is_prefixed_from_the_record_even_when_egui_carries_no_alt() {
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
    fn macos_command_or_control_in_the_record_blocks_the_prefix() {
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
        for recorded in [with_command, with_control] {
            assert_eq!(
                drive_recorded_text(rules, recorded, SideModifiers::default(), ALT),
                vec![b"b".to_vec()],
                "{recorded:?}"
            );
        }
    }

    #[test]
    fn the_stray_alt_key_event_sends_nothing_so_the_text_is_sent_once() {
        let events = vec![key_press(Key::B, ALT), text("b")];
        assert_eq!(
            drive(&snapshot_after(b""), ALT, events),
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
        let map = alt_b_bound_to_next_tab();
        let events = vec![key_press(Key::B, ALT), text("b")];
        assert_eq!(
            drive_with(&map, &snapshot_after(b""), ALT, events),
            Vec::<Vec<u8>>::new()
        );
    }

    #[test]
    fn a_bound_alt_letter_suppresses_only_its_own_text() {
        let map = alt_b_bound_to_next_tab();
        // The bound press's text is dropped; the next keystroke is typed as usual.
        let events = vec![
            key_press(Key::B, ALT),
            text("b"),
            key_press(Key::C, ALT),
            text("c"),
        ];
        assert_eq!(
            drive_with(&map, &snapshot_after(b""), ALT, events),
            vec![alt_typed(b"c")]
        );
    }

    #[test]
    fn an_unbound_alt_letter_still_sends_esc_letter() {
        let map = alt_b_bound_to_next_tab();
        let events = vec![key_press(Key::C, ALT), text("c")];
        assert_eq!(
            drive_with(&map, &snapshot_after(b""), ALT, events),
            vec![alt_typed(b"c")]
        );
    }

    #[test]
    fn text_without_alt_is_plain() {
        assert_eq!(
            drive(&snapshot_after(b""), Modifiers::NONE, vec![text("b")]),
            vec![b"b".to_vec()]
        );
    }

    #[test]
    fn multi_byte_alt_text_gets_a_single_prefix() {
        assert_eq!(
            drive(&snapshot_after(b""), ALT, vec![text("\u{e9}")]),
            vec![alt_typed("\u{e9}".as_bytes())]
        );
    }

    #[test]
    fn kitty_flags_leave_alt_text_as_it_was() {
        for flags in [1_u32, 2, 8, 1 | 2 | 8] {
            let mut snap = snapshot_after(b"");
            snap.kitty_keyboard_flags = flags;
            assert_eq!(
                drive(&snap, ALT, vec![text("b")]),
                drive(&snap, Modifiers::NONE, vec![text("b")]),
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
        assert_eq!(
            drive(&snapshot_after(b""), ctrl_alt, vec![text("@")]),
            vec![b"@".to_vec()]
        );
    }

    #[test]
    fn alt_prefixed_bracket_is_not_an_introducer_in_either_c1_mode() {
        for select_mode in [&b"\x1b F"[..], b"\x1b G"] {
            let snap = snapshot_after(select_mode);
            for ch in ["[", "O"] {
                assert_eq!(
                    drive(&snap, ALT, vec![text(ch)]),
                    vec![alt_typed(ch.as_bytes())],
                    "{select_mode:?} Alt+{ch}"
                );
            }
        }
    }

    #[test]
    fn the_alt_prefix_follows_the_modifiers_of_the_key_not_the_end_of_the_frame() {
        // Alt+B, its text, then Alt released within the same frame: the text
        // was typed with Alt held.
        let events = vec![key_press(Key::B, ALT), text("b")];
        assert_eq!(
            drive_carrying(
                &BindingMap::default(),
                &snapshot_after(b""),
                Modifiers::NONE,
                Modifiers::NONE,
                events,
            ),
            vec![alt_typed(b"b")]
        );
    }

    #[test]
    fn alt_pressed_after_a_plain_key_does_not_prefix_its_text() {
        // A plain `b` and its text, then Alt pressed later in the frame: the
        // text was typed without Alt.
        let events = vec![key_press(Key::B, Modifiers::NONE), text("b")];
        assert_eq!(
            drive_carrying(
                &BindingMap::default(),
                &snapshot_after(b""),
                Modifiers::NONE,
                ALT,
                events,
            ),
            vec![b"b".to_vec()]
        );
    }

    #[test]
    fn an_alt_released_while_input_is_suppressed_does_not_prefix_later_text() {
        use super::super::widget::PaneRenderCache;
        let snap = snapshot_after(b"");
        let map = BindingMap::default();
        let mut cache = PaneRenderCache::new();
        cache.text_modifiers = ALT;
        // A modal is open while Alt is released.
        cache.observe_suppressed_frame(Modifiers::NONE);
        assert_eq!(
            drive_carrying(
                &map,
                &snap,
                cache.text_modifiers,
                Modifiers::NONE,
                vec![text("b")]
            ),
            vec![b"b".to_vec()]
        );
        // Alt still held when the modal closes keeps its prefix.
        cache.observe_suppressed_frame(ALT);
        assert_eq!(
            drive_carrying(&map, &snap, cache.text_modifiers, ALT, vec![text("b")]),
            vec![alt_typed(b"b")]
        );
    }

    #[test]
    fn text_without_a_key_event_uses_the_modifiers_carried_from_the_last_frame() {
        let snap = snapshot_after(b"");
        let map = BindingMap::default();
        assert_eq!(
            drive_carrying(&map, &snap, ALT, Modifiers::NONE, vec![text("b")]),
            vec![alt_typed(b"b")]
        );
        assert_eq!(
            drive_carrying(&map, &snap, Modifiers::NONE, ALT, vec![text("b")]),
            vec![b"b".to_vec()]
        );
    }

    #[test]
    fn the_frames_final_modifiers_are_carried_to_the_next_call() {
        let (input_tx, _input_rx) = crossbeam_channel::unbounded();
        let mut view_state = ViewState::new();
        let mut input_state = InputState::default();
        input_state.raw.events.push(text("b"));
        input_state.modifiers = ALT;
        let snap = snapshot_after(b"");
        let result = write_input_to_terminal(WriteInputParams {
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
            binding_map: &BindingMap::default(),
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                previous_key: None,
                scroll_amount: 0.0,
                text_modifiers: Modifiers::NONE,
            },
        });
        assert_eq!(result.carry.text_modifiers, ALT);

        // A frame with no events still records the modifiers (Alt released).
        let idle = InputState::default();
        let result = write_input_to_terminal(WriteInputParams {
            pane_life: &mut PaneLife::Running,
            input: &idle,
            snap: &snap,
            input_tx: &input_tx,
            view_state: &mut view_state,
            character_size_x: 8.0,
            character_size_y: 16.0,
            pixels_per_point: 1.0,
            terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
            repeat_characters: Decarm::default(),
            binding_map: &BindingMap::default(),
            pane_focus: PaneFocus::Active,
            recording_ctx: None,
            placeholder_rects: &[],
            key_broadcast_targets: &[],
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            carry: result.carry,
        });
        assert_eq!(result.carry.text_modifiers, Modifiers::NONE);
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
    use freminal_common::buffer_states::modes::mouse::MouseEncoding;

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
            carry,
        });
        input_rx
            .try_iter()
            .map(|event| match event {
                InputEvent::Key(bytes) => bytes,
                other => panic!("unexpected input event: {other:?}"),
            })
            .collect()
    }

    fn fresh_carry() -> InputCarryState {
        InputCarryState {
            last_reported_mouse_pos: None,
            previous_key: None,
            scroll_amount: 0.0,
            text_modifiers: Modifiers::NONE,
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
                assert_eq!(
                    drive(&snap, vec![button(false)], fresh_carry()),
                    vec![release.to_vec()],
                    "release, kitty flags {flags}, {encoding:?}"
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
    /// it stays on the key encoder: it honours application cursor-key mode.
    #[test]
    fn alternate_scroll_arrows_still_go_through_the_key_encoder() {
        let mut snap = snapshot(MouseEncoding::Sgr, 0);
        snap.mouse_tracking = MouseTrack::NoTracking;
        snap.is_alternate_screen = true;
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut view_state = ViewState::new();

        handle_scroll_fallback(16.0, 16.0, &snap, &input_tx, &mut view_state);
        snap.cursor_key_app_mode = Decckm::Application;
        handle_scroll_fallback(16.0, 16.0, &snap, &input_tx, &mut view_state);

        let sent: Vec<Vec<u8>> = input_rx
            .try_iter()
            .map(|event| match event {
                InputEvent::Key(bytes) => bytes,
                other => panic!("unexpected input event: {other:?}"),
            })
            .collect();
        assert_eq!(sent, vec![b"\x1b[A".to_vec(), b"\x1bOA".to_vec()]);
    }
}

/// Selection endpoints, the last click, the context-menu cell and
/// the copy requests built from them are stable logical rows, converted from
/// screen coordinates at the `snap.row_base` seam.
#[cfg(test)]
mod logical_row_seam_tests {
    use super::*;
    use freminal_common::buffer_states::command_block::CommandBlock;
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
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                previous_key: None,
                scroll_amount: 0.0,
                text_modifiers: Modifiers::NONE,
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
                        is_block: false,
                    }] if *start_row == RowNumber::new(105) && *end_row == RowNumber::new(107)
                ),
                "base {base}: unexpected request {sent:?}"
            );
        }
        // The request is registered as in flight; nothing waited for a reply.
        assert!(vs.copy_request.is_in_flight());
    }

    /// `CopyLastCommandOutput` resolves the block's boundary rows against the
    /// snapshot and sends them as row numbers, not buffer indices.
    #[test]
    fn copy_command_output_requests_the_block_rows_as_numbers() {
        let mut snap = snapshot_at_base(100);
        snap.command_blocks = std::sync::Arc::from(vec![CommandBlock {
            id: CommandBlockId::next(),
            fid: "t".to_owned(),
            prompt_start_row: RowNumber::new(102),
            command_start_row: Some(RowNumber::new(102)),
            output_start_row: Some(RowNumber::new(103)),
            end_row: Some(RowNumber::new(106)),
            exit_code: Some(0),
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: Some(SystemTime::UNIX_EPOCH),
            finished_at: Some(SystemTime::UNIX_EPOCH),
        }]);
        let mut vs = ViewState::new();
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut deferred = Vec::new();

        dispatch_binding_action(
            KeyAction::CopyLastCommandOutput,
            &mut vs,
            &tx,
            &snap,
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

#[cfg(test)]
mod key_encoding_characterisation_tests {
    //! Characterisation tests for the two key-encoding functions in this
    //! module.
    //!
    //! [`control_key`] and [`egui_key_to_terminal_input`] look like duplicates
    //! and are **not**. They are each correct for their own call site, and they
    //! were deliberately not de-duplicated
    //! because doing so is a semantic reconciliation, not a refactor.
    //!
    //! These tests exist so that any future attempt to merge them has to
    //! confront the actual divergence rather than discover it in production.
    //! They pin CURRENT behaviour across the entire `egui::Key` range. They are
    //! deliberately assertions about what the code does today, not about what
    //! it ought to do — if you change an encoding on purpose, update them and
    //! say why in the commit.
    //!
    //! `TerminalInput` derives only `Clone, Debug` (no `PartialEq`), so
    //! comparison is on the `Debug` rendering.

    use super::{control_key, egui_key_to_terminal_input};
    use egui::{Key, Modifiers};

    /// Render one key's `control_key` result for comparison.
    fn control_repr(key: Key) -> Option<String> {
        control_key(key).map(|c| format!("{:?}", c.as_ref()))
    }

    /// Render one key's `egui_key_to_terminal_input` result, with no modifiers
    /// held — the shape the KKP flag-2 release path calls it with.
    fn plain_repr(key: Key) -> Option<String> {
        egui_key_to_terminal_input(key, Modifiers::default(), false).map(|t| format!("{t:?}"))
    }

    /// THE DIVERGENCE, pinned. `Key::Space` is the case that makes these two
    /// functions non-interchangeable: `control_key` maps it to the C0 NUL
    /// control byte (its caller has already established Ctrl is held), while
    /// `egui_key_to_terminal_input` maps it to a literal space. Merging the two
    /// without addressing this would silently change Ctrl+Space.
    #[test]
    fn space_encodes_differently_in_the_two_functions() {
        let ctrl = control_repr(Key::Space).expect("control_key maps Space");
        let plain = plain_repr(Key::Space).expect("egui_key_to_terminal_input maps Space");

        assert!(
            ctrl.contains("Ctrl(32)"),
            "control_key(Space) should be Ctrl(0x20) = NUL, got {ctrl}"
        );
        assert!(
            plain.contains("Ascii(32)"),
            "egui_key_to_terminal_input(Space) should be a literal space, got {plain}"
        );
        assert_ne!(
            ctrl, plain,
            "these two must stay observably different until the \
             reconciliation is done deliberately"
        );
    }

    /// `control_key` maps every A-Z to `Ctrl(<uppercase byte>)`. This also
    /// covers the A-Z branch, which previously carried
    /// `assert_eq!(name.len(), 1)` — a production panic — and now returns
    /// `None` instead. This test pins that the graceful path did not change
    /// any real encoding: all 26 still resolve.
    #[test]
    fn control_key_maps_every_letter_to_its_control_byte() {
        let letters = Key::ALL
            .iter()
            .copied()
            .filter(|k| *k >= Key::A && *k <= Key::Z);

        let mut seen = 0_usize;
        for key in letters {
            seen += 1;
            let repr = control_repr(key)
                .unwrap_or_else(|| panic!("control_key returned None for {}", key.name()));
            let expected = key.name().as_bytes()[0];
            assert!(
                repr.contains(&format!("Ctrl({expected})")),
                "control_key({}) should be Ctrl({expected}), got {repr}",
                key.name()
            );
        }
        assert_eq!(seen, 26, "expected exactly 26 letter keys in Key::ALL");
    }

    /// The full `control_key` C0 table, pinned key-by-key. `egui_key_to_terminal_input`
    /// has NO such table — the second half of the divergence.
    #[test]
    fn control_key_c0_table_is_pinned_and_absent_from_the_other_function() {
        let cases: &[(Key, &str)] = &[
            (Key::OpenBracket, "Ctrl(91)"),
            (Key::CloseBracket, "Ctrl(93)"),
            (Key::Backslash, "Ctrl(92)"),
            (Key::Space, "Ctrl(32)"),
            (Key::Minus, "Ascii(31)"),
            (Key::Slash, "Ascii(31)"),
            (Key::Num7, "Ascii(31)"),
            (Key::Num2, "Ascii(0)"),
            (Key::Num3, "Ascii(27)"),
            (Key::Num4, "Ascii(28)"),
            (Key::Num5, "Ascii(29)"),
            (Key::Num6, "Ascii(30)"),
            (Key::Num8, "Ascii(127)"),
        ];

        for (key, expected) in cases {
            let repr = control_repr(*key)
                .unwrap_or_else(|| panic!("control_key returned None for {}", key.name()));
            assert!(
                repr.contains(expected),
                "control_key({}) expected {expected}, got {repr}",
                key.name()
            );
        }
    }

    /// Whole-range characterisation: which keys each function answers for at
    /// all. A change to either coverage set shows up here even if no individual
    /// encoding changed, which is the failure mode a merge attempt would cause.
    #[test]
    fn coverage_sets_of_the_two_functions_are_pinned() {
        let control_covered = Key::ALL
            .iter()
            .filter(|k| control_key(**k).is_some())
            .count();
        let plain_covered = Key::ALL
            .iter()
            .filter(|k| egui_key_to_terminal_input(**k, Modifiers::default(), false).is_some())
            .count();

        assert_eq!(
            control_covered, 39,
            "control_key coverage changed (26 letters + 13 C0-table entries)"
        );
        assert_eq!(
            plain_covered, 71,
            "egui_key_to_terminal_input coverage changed"
        );
        assert_ne!(
            control_covered, plain_covered,
            "the two functions cover different key sets by design"
        );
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
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                previous_key: None,
                scroll_amount: 0.0,
                text_modifiers: Modifiers::NONE,
            },
        });
        input_rx
            .try_iter()
            .filter_map(|event| match event {
                InputEvent::Key(bytes) => Some(bytes),
                _ => None,
            })
            .collect()
    }

    fn arrow_up() -> Vec<Event> {
        vec![key_event(Key::ArrowUp, true)]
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
            carry: InputCarryState {
                last_reported_mouse_pos: Some(tracked_mouse()),
                previous_key: None,
                scroll_amount: 0.0,
                text_modifiers: Modifiers::NONE,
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

        snap.is_alternate_screen = true;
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
            matches!(&reported.sent[0], InputEvent::Key(bytes) if bytes == b"\x1b[<64;5;3M"),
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
    fn deferred_wheel_zoom_zooms_the_active_pane_and_requests_a_frame() {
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
            let effective = win
                .tabs
                .active_tab()
                .active_pane()
                .map(|pane| pane.view_state.effective_font_size(base));
            assert_eq!(effective, Some(expected_size));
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
    use super::*;
    use freminal_common::buffer_states::modes::mouse::{MouseEncoding, MouseTrack};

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
        view_state: ViewState,
    }

    /// Run `write_input_to_terminal` over `events` for a pane in `life`.
    fn drive_on(snap: &TerminalSnapshot, events: Vec<Event>, life: &mut PaneLife) -> Driven {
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
            key_identities: &KeyIdentityTable::default(),
            macos_option_as_alt: MacosOptionAsAlt::None,
            host_platform: HostPlatform::CURRENT,
            carry: InputCarryState {
                last_reported_mouse_pos: None,
                previous_key: None,
                scroll_amount: 0.0,
                text_modifiers: Modifiers::NONE,
            },
        });

        Driven {
            sent: input_rx.try_iter().collect(),
            deferred: result.deferred_actions,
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
        let mut life = PaneLife::Running;
        let (sent, _) = drive(vec![typed("x")], &mut life);
        assert!(matches!(sent.as_slice(), [InputEvent::Key(b)] if b == b"x"));
        assert_eq!(life, PaneLife::Running);
    }

    #[test]
    fn typed_text_closes_a_held_pane_and_sends_nothing() {
        let mut life = PaneLife::Held;
        let (sent, _) = drive(vec![typed("x")], &mut life);
        assert!(sent.is_empty(), "nothing reaches the PTY: {sent:?}");
        assert_eq!(life, PaneLife::CloseRequested);
    }

    #[test]
    fn a_key_press_closes_a_held_pane_and_sends_nothing() {
        let mut life = PaneLife::Held;
        let key = Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let (sent, _) = drive(vec![key], &mut life);
        assert!(sent.is_empty(), "nothing reaches the PTY: {sent:?}");
        assert_eq!(life, PaneLife::CloseRequested);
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
        snap.is_alternate_screen = true;
        let mut life = PaneLife::Running;
        let driven = drive_on(&snap, vec![wheel_up()], &mut life);
        assert!(
            driven.sent.iter().any(|e| matches!(e, InputEvent::Key(_))),
            "arrow keys are sent: {:?}",
            driven.sent
        );
    }

    /// There is no program left to receive them: the wheel is dropped on a held
    /// pane's alternate screen, and does not close the pane.
    #[test]
    fn the_alternate_screen_wheel_is_dropped_for_a_held_pane() {
        let mut snap = snapshot(MouseTrack::XtMseBtn);
        snap.is_alternate_screen = true;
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
            driven
                .sent
                .iter()
                .any(|e| matches!(e, InputEvent::ScrollOffset { offset, .. } if *offset > 0)),
            "the scroll window is moved up: {:?}",
            driven.sent
        );
        assert!(driven.view_state.scroll_offset > 0);
        assert_eq!(life, PaneLife::Held);
    }

    #[test]
    fn a_bound_action_still_dispatches_on_a_held_pane() {
        let mut life = PaneLife::Held;
        let (sent, deferred) = drive(
            vec![Event::Key {
                key: Key::T,
                physical_key: Some(Key::T),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::CTRL | Modifiers::SHIFT,
            }],
            &mut life,
        );
        assert!(sent.is_empty(), "a bound action sends no key: {sent:?}");
        assert_eq!(
            deferred,
            vec![KeyAction::NewTab],
            "the binding still dispatches"
        );
        assert_eq!(life, PaneLife::Held, "and does not close the pane");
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

    type RawKey = (
        freminal_windowing::RawKeyEvent,
        freminal_windowing::RawKeyMods,
    );

    fn with_kitty_flags(flags: u32) -> TerminalSnapshot {
        let mut snap = snapshot(MouseTrack::NoTracking);
        snap.kitty_keyboard_flags = flags;
        snap
    }

    /// A running program that asked for key releases gets them; the control
    /// for the held-pane test below.
    #[test]
    fn a_running_pane_with_release_reporting_is_sent_the_release() {
        let mut life = PaneLife::Running;
        let driven = drive_on(
            &with_kitty_flags(0b11),
            vec![release(Key::A, Modifiers::NONE)],
            &mut life,
        );
        assert!(
            driven.sent.iter().any(|e| matches!(e, InputEvent::Key(_))),
            "the release is reported: {:?}",
            driven.sent
        );
    }

    /// The program that asked for key releases is gone: releasing the keys of
    /// a shortcut after it ran must not close the pane.
    #[test]
    fn releasing_a_bound_key_does_not_close_a_held_pane() {
        let mut life = PaneLife::Held;
        let chord = Modifiers::CTRL | Modifiers::SHIFT;
        let driven = drive_on(
            &with_kitty_flags(0b11),
            vec![
                press(Key::C, chord),
                release(Key::C, chord),
                release(Key::C, Modifiers::NONE),
            ],
            &mut life,
        );
        assert!(driven.sent.is_empty(), "nothing is sent: {:?}", driven.sent);
        assert_eq!(life, PaneLife::Held);
    }

    /// With report-all-keys a bare Ctrl or Shift press would encode as a key
    /// of its own; for a held pane they encode nothing, so the chord that
    /// follows still runs and the pane stays open.
    #[test]
    fn modifier_presses_before_a_chord_do_not_close_a_held_pane() {
        let mut life = PaneLife::Held;
        let driven = drive_on(
            &with_kitty_flags(8),
            vec![
                press(Key::ControlLeft, Modifiers::CTRL),
                press(Key::ShiftLeft, Modifiers::CTRL | Modifiers::SHIFT),
                press(Key::T, Modifiers::CTRL | Modifiers::SHIFT),
            ],
            &mut life,
        );
        assert!(driven.sent.is_empty(), "nothing is sent: {:?}", driven.sent);
        assert_eq!(driven.deferred, vec![KeyAction::NewTab]);
        assert_eq!(life, PaneLife::Held);
    }

    /// The same bare modifier press is a key for a running program that asked
    /// for it.
    #[test]
    fn a_running_pane_with_report_all_keys_is_sent_a_bare_modifier() {
        let mut life = PaneLife::Running;
        let driven = drive_on(
            &with_kitty_flags(8),
            vec![press(Key::ControlLeft, Modifiers::CTRL)],
            &mut life,
        );
        assert!(
            driven.sent.iter().any(|e| matches!(e, InputEvent::Key(_))),
            "{:?}",
            driven.sent
        );
    }

    /// A key that a plain terminal would type still closes the held pane, the
    /// kitty flags the dead program left notwithstanding.
    #[test]
    fn a_printable_key_still_closes_a_held_pane_whatever_flags_it_left() {
        for flags in [0b11, 8] {
            let mut life = PaneLife::Held;
            let driven = drive_on(&with_kitty_flags(flags), vec![typed("x")], &mut life);
            assert!(driven.sent.is_empty(), "flags {flags}: {:?}", driven.sent);
            assert_eq!(life, PaneLife::CloseRequested, "flags {flags}");
        }
    }

    fn raw_press(key_code: winit::keyboard::KeyCode) -> RawKey {
        (
            freminal_windowing::RawKeyEvent {
                key_code,
                pressed: true,
                repeat: false,
            },
            freminal_windowing::RawKeyMods::default(),
        )
    }

    fn raw_release(key_code: winit::keyboard::KeyCode) -> RawKey {
        (
            freminal_windowing::RawKeyEvent {
                key_code,
                pressed: false,
                repeat: false,
            },
            freminal_windowing::RawKeyMods::default(),
        )
    }

    /// The raw-key path (keys egui never sees) has the same rule: a release
    /// and a modifier press close nothing; a key press does.
    #[test]
    fn raw_key_releases_and_modifier_presses_do_not_close_a_held_pane() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let snap = with_kitty_flags(0b1011);
        let mut pending = vec![
            raw_release(winit::keyboard::KeyCode::Numpad1),
            raw_press(winit::keyboard::KeyCode::ShiftLeft),
        ];
        let mut life = PaneLife::Held;
        drain_pending_raw_keys(&mut pending, &tx, &snap, false, &[], &mut life);
        assert!(rx.try_recv().is_err(), "nothing is sent");
        assert_eq!(life, PaneLife::Held);

        let mut pending = vec![raw_press(winit::keyboard::KeyCode::Numpad1)];
        drain_pending_raw_keys(&mut pending, &tx, &snap, false, &[], &mut life);
        assert!(rx.try_recv().is_err(), "nothing is sent");
        assert_eq!(life, PaneLife::CloseRequested);
    }

    #[test]
    fn a_raw_key_closes_a_held_pane_and_sends_nothing() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let snap = snapshot(MouseTrack::XtMseBtn);
        let mut pending = vec![(
            freminal_windowing::RawKeyEvent {
                key_code: winit::keyboard::KeyCode::Numpad1,
                pressed: true,
                repeat: false,
            },
            freminal_windowing::RawKeyMods::default(),
        )];
        let mut life = PaneLife::Held;
        drain_pending_raw_keys(&mut pending, &tx, &snap, false, &[], &mut life);
        assert!(rx.try_recv().is_err(), "nothing reaches the PTY");
        assert_eq!(life, PaneLife::CloseRequested);
    }
}
