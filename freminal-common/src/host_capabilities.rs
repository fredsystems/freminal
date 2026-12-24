// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The registry of host-dependent capability facts.
//!
//! The PTY thread owns the terminal handler and answers protocol queries
//! itself, but some of the answers depend on facts it cannot know by itself:
//! what the GUI is configured to do (`config.toml`) and what the platform
//! supports. Those facts live here, as plain `Copy` values the GUI computes
//! and sends to the PTY thread (seeded at pane spawn, re-sent on config
//! change).
//!
//! Only host-dependent facts belong in this module. Answers that are intrinsic
//! to the handler's own implementation stay with that code.
//!
//! Every capability is a named domain enum rather than a bare `bool`, because
//! these values cross a thread boundary.

use crate::config::KittyClipboardReadPolicy;

/// All host-dependent capability facts, as seen by the PTY thread.
///
/// The [`Default`] is the most conservative answer: nothing is supported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HostCapabilities {
    /// What the host can do for kitty desktop notifications (OSC 99).
    pub osc99: Osc99Support,
    /// Whether the kitty graphics protocol may read local files and shared
    /// memory on the application's behalf (`t=f`, `t=t`, `t=s`).
    pub kitty_file_transmission: KittyFileTransmission,
    /// Whether an OSC 52 query may be answered with the system clipboard's
    /// contents. The PTY thread answers a denied query itself, in stream
    /// order; only a permitted one is handed to the GUI.
    pub clipboard_read: ClipboardRead,
    /// Whether a shell-integration command-end marker that closes an open
    /// command block turns off the input-reporting modes a crashed program
    /// can leave on.
    pub command_end_mode_reset: CommandEndModeReset,
    /// Whether the kitty file-transfer protocol (OSC 5113) may be used, and
    /// if so that each transfer needs the user's consent.
    pub file_transfer: FileTransferPolicy,
    /// What the kitty clipboard protocol (OSC 5522) may do on this host.
    pub kitty_clipboard: KittyClipboardSupport,
}

/// Whether the kitty file-transfer protocol (OSC 5113) is available.
///
/// A transfer reads or writes files chosen by whatever is writing to the
/// terminal, including a remote party (`ssh`, `cat` of untrusted output). The
/// default is [`Self::Refused`]; the GUI computes the value from
/// `[security] kitty_file_transfer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileTransferPolicy {
    /// Every transfer is refused without asking the user.
    #[default]
    Refused,
    /// A transfer is performed only after the user agrees to it.
    Ask,
}

/// The host facts behind the kitty clipboard protocol (OSC 5522): the user's
/// read policy and what the live clipboard backend can hold.
///
/// The policy comes from `[security] kitty_clipboard_read`; the other two
/// fields come from the clipboard backend the window runs on, which the GUI
/// asks and re-sends when the answer changes. The [`Default`] is the most
/// conservative answer: reads are refused, PRIMARY is unavailable and only
/// text can be carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KittyClipboardSupport {
    /// Whether a read may be offered to the user at all.
    pub read_policy: KittyClipboardReadPolicy,
    /// Whether the PRIMARY selection exists on this host.
    pub primary: PrimarySelection,
    /// Which data types the clipboard can carry.
    pub mime: ClipboardMimeSupport,
}

impl KittyClipboardSupport {
    /// The most conservative answer, which [`Default`] returns; a `const` for
    /// code that builds a [`HostCapabilities`] in a constant.
    pub const CONSERVATIVE: Self = Self {
        read_policy: KittyClipboardReadPolicy::Off,
        primary: PrimarySelection::Unavailable,
        mime: ClipboardMimeSupport::TextOnly,
    };
}

impl Default for KittyClipboardSupport {
    fn default() -> Self {
        Self::CONSERVATIVE
    }
}

/// Whether the PRIMARY selection can be used on this host.
///
/// PRIMARY exists on X11 and Wayland only, and on a Wayland guest it also
/// depends on the compositor, so it is asked of the live backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrimarySelection {
    /// PRIMARY can be read and set.
    Available,
    /// PRIMARY cannot be used, or the backend has not been asked yet.
    #[default]
    Unavailable,
}

/// Which data types the clipboard backend can carry.
///
/// A mirror of the clipboard crate's own type, which this crate cannot depend
/// on; the GUI maps one to the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClipboardMimeSupport {
    /// Plain text only.
    #[default]
    TextOnly,
    /// Any MIME type.
    AnyMime,
}

/// Whether a trusted command-end marker (OSC 133 `D` carrying freminal's own
/// tag) that closes an open command block resets the input-reporting modes.
///
/// A program that dies without cleaning up leaves mouse tracking, focus
/// reporting and the like switched on, so the terminal reports into a shell
/// that never asked for it. Resetting is the remedy, but it goes beyond what
/// other terminals do, so the user can turn it off. [`Default`] is
/// [`Self::Disabled`], the behaviour without the feature; the GUI computes
/// the value from `[shell_integration] reset_input_modes_on_command_end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommandEndModeReset {
    /// A command-end marker leaves the input-reporting modes as they are.
    #[default]
    Disabled,
    /// A command-end marker that closes an open command block resets the
    /// input-reporting modes.
    Enabled,
}

/// Whether an application may read the system clipboard through an OSC 52
/// query.
///
/// The clipboard can hold a password or a token, and any program writing to
/// the terminal can send the query, including a remote host over `ssh` or
/// `cat` of untrusted output. The default is [`Self::Denied`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClipboardRead {
    /// A query is answered at once with an empty payload, and the clipboard is
    /// never read.
    #[default]
    Denied,
    /// A query is answered with the clipboard's contents, read by the GUI.
    Allowed,
}

/// Whether the kitty graphics protocol's file-backed transmission media
/// (`t=f` file, `t=t` temporary file, `t=s` shared memory) may touch the host.
///
/// These media make the terminal read a path or object name chosen by
/// whatever is writing to the terminal, including a remote party (`ssh`,
/// `cat` of untrusted output). The default is [`Self::Refused`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KittyFileTransmission {
    /// File-backed transmission is refused: no file or shared-memory object
    /// is opened, read or removed, and the application receives the same
    /// failure reply as for an unreadable file.
    #[default]
    Refused,
    /// The user is asked before each file or shared-memory image; see the
    /// emulator's consent handling.
    Ask,
    /// File-backed transmission is honoured.
    Allowed,
}

/// Whether the host honours OSC 99 (kitty desktop notifications) at all, and
/// if so with which optional features.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Osc99Support {
    /// OSC 99 is not honoured: it is disabled by configuration, so no
    /// notification will be produced and the terminal must not advertise it.
    #[default]
    Unsupported,
    /// OSC 99 is honoured, with the given optional features.
    Supported(Osc99Features),
}

/// The optional OSC 99 features a host that honours the protocol can offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Osc99Features {
    /// Whether activation (the user clicking a notification) can be reported
    /// back to the application.
    pub activation_report: Osc99ActivationReport,
    /// Whether notification close events can be reported back to the
    /// application.
    pub close_events: Osc99CloseEvents,
    /// Whether activating a notification focuses the window that produced it.
    pub activation_focus: Osc99FocusSupport,
    /// Whether the host honours an application-requested auto-expiry (`w=`).
    pub auto_expiry: Osc99AutoExpiry,
    /// Whether the host honours the requested urgency level (`u=`).
    pub urgency: Osc99UrgencySupport,
    /// Which sound names (`s=`) the host understands.
    pub sound_names: Osc99SoundNames,
    /// Whether the host displays a notification body.
    pub body: Osc99BodySupport,
    /// Whether the host displays notification buttons.
    pub buttons: Osc99ButtonSupport,
    /// Whether the host displays notification icons.
    pub icons: Osc99IconSupport,
}

/// Whether the host can report notification activation (a click) back to the
/// application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Osc99ActivationReport {
    /// Activation is reported.
    Reported,
    /// Activation is never reported.
    NotReported,
}

/// Whether the host can report notification close events back to the
/// application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Osc99CloseEvents {
    /// Close events are reported.
    Reported,
    /// Close events are never reported.
    NotReported,
}

/// Whether activating a notification focuses the window that produced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Osc99FocusSupport {
    /// Activation focuses the source window.
    Supported,
    /// Activation never focuses the source window.
    Unsupported,
}

/// Whether the host honours an application-requested auto-expiry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Osc99AutoExpiry {
    /// The requested expiry is honoured.
    Supported,
    /// The requested expiry is ignored.
    Unsupported,
}

/// Whether the host honours the requested notification urgency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Osc99UrgencySupport {
    /// The requested urgency is honoured.
    Supported,
    /// The requested urgency is ignored.
    Unsupported,
}

/// Which notification sound names the host understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Osc99SoundNames {
    /// Only the OSC 99 well-known names `system` and `silent` are understood.
    SystemAndSilent,
    /// The OSC 99 standard sound names (`error`, `warn`, `warning`, `info`,
    /// `question`) are also understood.
    Standard,
}

/// Whether the host displays a notification body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Osc99BodySupport {
    /// Bodies are displayed.
    Supported,
    /// Bodies are never displayed.
    Unsupported,
}

/// Whether the host displays notification buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Osc99ButtonSupport {
    /// Buttons are displayed.
    Supported,
    /// Buttons are never displayed.
    Unsupported,
}

/// Whether the host displays notification icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Osc99IconSupport {
    /// Icons are displayed.
    Supported,
    /// Icons are never displayed.
    Unsupported,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_unsupported() {
        assert_eq!(HostCapabilities::default().osc99, Osc99Support::Unsupported);
        assert_eq!(
            HostCapabilities::default().kitty_file_transmission,
            KittyFileTransmission::Refused
        );
        assert_eq!(
            HostCapabilities::default().clipboard_read,
            ClipboardRead::Denied
        );
        assert_eq!(
            HostCapabilities::default().command_end_mode_reset,
            CommandEndModeReset::Disabled
        );
        assert_eq!(
            HostCapabilities::default().file_transfer,
            FileTransferPolicy::Refused
        );
        assert_eq!(
            HostCapabilities::default().kitty_clipboard,
            KittyClipboardSupport {
                read_policy: KittyClipboardReadPolicy::Off,
                primary: PrimarySelection::Unavailable,
                mime: ClipboardMimeSupport::TextOnly,
            }
        );
    }
}
