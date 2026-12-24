// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Host-dependent capability facts for the PTY thread.
//!
//! Resolves, from the config, the platform and what is known about the
//! Linux/BSD notification daemon, the capability facts the PTY thread cannot
//! know by itself, and re-sends them to every pane when
//! they change. Later facets are added here.

use freminal_common::colors::{BackgroundTransparency, resolve_transparent_background_colors};
use freminal_common::config::{
    Config, FileTransferPassword, KittyFileTransferPolicy, KittyFileTransmissionPolicy,
    NotificationRouting, NotificationsConfig,
};
use freminal_common::host_capabilities::{
    ClipboardMimeSupport, ClipboardRead, CommandEndModeReset, FileTransferPolicy, HostCapabilities,
    KittyClipboardSupport, KittyFileTransmission, Osc99ActivationReport, Osc99AutoExpiry,
    Osc99BodySupport, Osc99ButtonSupport, Osc99CloseEvents, Osc99Features, Osc99FocusSupport,
    Osc99IconSupport, Osc99SoundNames, Osc99Support, Osc99UrgencySupport, PrimarySelection,
};

use freminal_common::send_or_log;
use freminal_notify::{DaemonSupport, LinuxDaemon, NotifyPlatform, ServiceDemand};
use freminal_terminal_emulator::io::InputEvent;
use freminal_windowing::{MimeSupport, SelectionAvailability, SelectionKind, WindowHandle};
use tracing::error;

use super::FreminalGui;
use super::tabs::TabManager;
use super::window::PerWindowState;

/// What the live clipboard backend can do, as far as the kitty clipboard
/// protocol cares.
///
/// Only the windowing layer can say (PRIMARY depends on the compositor, not
/// only the platform), so the GUI reads it from a window handle and keeps the
/// last answer in `FreminalGui::clipboard_backend`, where pane spawns and
/// config changes find it. The [`Default`] is the conservative answer used
/// before the first window has been asked: no PRIMARY, text only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct ClipboardBackend {
    /// Whether the PRIMARY selection exists.
    primary: PrimarySelection,
    /// Which data types the clipboard carries.
    mime: ClipboardMimeSupport,
}

impl ClipboardBackend {
    /// What `handle`'s window reports. The backend answers MIME support for
    /// the whole clipboard rather than per selection, so the regular
    /// clipboard's answer is used for both.
    pub(super) const fn from_handle(handle: &WindowHandle<'_>) -> Self {
        Self::from_reports(
            handle.clipboard_supports(SelectionKind::Primary),
            handle.clipboard_mime_support(SelectionKind::Clipboard),
        )
    }

    /// The backend described by the windowing layer's two answers.
    const fn from_reports(primary: SelectionAvailability, mime: MimeSupport) -> Self {
        Self {
            primary: match primary {
                SelectionAvailability::Available => PrimarySelection::Available,
                SelectionAvailability::Unavailable => PrimarySelection::Unavailable,
            },
            mime: match mime {
                MimeSupport::AnyMime => ClipboardMimeSupport::AnyMime,
                MimeSupport::TextOnly => ClipboardMimeSupport::TextOnly,
            },
        }
    }
}

/// Resolve the host-dependent capability facts from the config, the platform,
/// what is known about the Linux/BSD notification daemon and what the live
/// clipboard backend can do.
///
/// The PTY thread cannot know these itself; the GUI computes this
/// value at pane spawn and re-sends it via `InputEvent::HostCapabilitiesChange`
/// whenever it changes.
///
/// OSC 99 is [`Osc99Support::Unsupported`] unless the master switch
/// (`notifications.enabled`) and the per-protocol switch
/// (`notifications.osc_99`) are both on. Otherwise the features follow
/// [`combine`]: each leg the `routing_osc99` setting uses has a capability
/// table, and the routing decides how the legs' tables combine.
pub(super) fn host_capabilities(
    config: &Config,
    daemon: LinuxDaemon,
    clipboard: ClipboardBackend,
) -> HostCapabilities {
    HostCapabilities {
        osc99: osc99_support(config, daemon),
        kitty_file_transmission: kitty_file_transmission(config),
        clipboard_read: clipboard_read(config),
        command_end_mode_reset: command_end_mode_reset(config),
        file_transfer: file_transfer(config),
        kitty_clipboard: kitty_clipboard(config, clipboard),
    }
}

/// The background transparency settings a pane needs to answer `OSC 21`,
/// from the config: the window `background_opacity` and the configured
/// transparent background colours.
///
/// Every pane seed (`PtyTabInitialState`) and every send of
/// `InputEvent::BackgroundTransparencyChange` builds its value here, so a
/// setting that joins the value is wired in one place.
///
/// The configured colours are `[ui] transparent_background_colors` resolved
/// into slots 1 to 7 in list order; an entry that is not a valid colour is
/// skipped (the config loader has already warned about it). A bare-key
/// `OSC 21` reset returns a slot to this list.
pub(super) fn background_transparency(config: &Config) -> BackgroundTransparency {
    BackgroundTransparency {
        window_opacity: config.ui.background_opacity,
        configured: resolve_transparent_background_colors(&config.ui.transparent_background_colors)
            .colors,
    }
}

/// The file-transfer facet of [`host_capabilities`]: follows `[security]
/// kitty_file_transfer`, and is independent of `allow_kitty_file_transfer`,
/// which only governs the graphics protocol's file media.
const fn file_transfer(config: &Config) -> FileTransferPolicy {
    match config.security.kitty_file_transfer {
        KittyFileTransferPolicy::Off => FileTransferPolicy::Refused,
        KittyFileTransferPolicy::Ask => FileTransferPolicy::Ask,
    }
}

/// The kitty clipboard facet of [`host_capabilities`]: the configured read
/// policy together with what the live clipboard backend reports.
const fn kitty_clipboard(config: &Config, clipboard: ClipboardBackend) -> KittyClipboardSupport {
    KittyClipboardSupport {
        read_policy: config.security.kitty_clipboard_read,
        primary: clipboard.primary,
        mime: clipboard.mime,
    }
}

/// The clipboard-read facet of [`host_capabilities`]: [`ClipboardRead::Allowed`]
/// only when `[security] allow_clipboard_read` is on.
const fn clipboard_read(config: &Config) -> ClipboardRead {
    if config.security.allow_clipboard_read {
        ClipboardRead::Allowed
    } else {
        ClipboardRead::Denied
    }
}

/// The command-end mode-reset facet of [`host_capabilities`]:
/// [`CommandEndModeReset::Enabled`] when `[shell_integration]
/// reset_input_modes_on_command_end` is on, which it is by default.
const fn command_end_mode_reset(config: &Config) -> CommandEndModeReset {
    if config.shell_integration.reset_input_modes_on_command_end {
        CommandEndModeReset::Enabled
    } else {
        CommandEndModeReset::Disabled
    }
}

/// The OSC 99 facet of [`host_capabilities`].
fn osc99_support(config: &Config, daemon: LinuxDaemon) -> Osc99Support {
    let notifications = &config.notifications;
    if !(notifications.enabled && notifications.osc_99) {
        return Osc99Support::Unsupported;
    }
    combine(
        notifications.routing_osc99,
        NotifyPlatform::current(),
        daemon,
    )
}

/// The kitty file-transmission facet of [`host_capabilities`]:
/// `[security] allow_kitty_file_transfer` maps `"allow"` to
/// [`KittyFileTransmission::Allowed`], `"ask"` to
/// [`KittyFileTransmission::Ask`] and `"deny"` to
/// [`KittyFileTransmission::Refused`].
const fn kitty_file_transmission(config: &Config) -> KittyFileTransmission {
    match config.security.allow_kitty_file_transfer {
        KittyFileTransmissionPolicy::Allow => KittyFileTransmission::Allowed,
        KittyFileTransmissionPolicy::Ask => KittyFileTransmission::Ask,
        KittyFileTransmissionPolicy::Deny => KittyFileTransmission::Refused,
    }
}

/// Whether `config` can route an OSC 99 notification to the system
/// (desktop-notification) leg: OSC 99 is on (`notifications.enabled` and
/// `notifications.osc_99`) and `routing_osc99` uses the system leg.
///
/// The Linux/BSD notification service is started while this holds, so the
/// daemon's `GetCapabilities` answer is normally in before an application's
/// first `p=?`.
#[must_use]
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
pub(super) const fn osc99_may_use_system_leg(config: &Config) -> bool {
    let notifications = &config.notifications;
    if !(notifications.enabled && notifications.osc_99) {
        return false;
    }
    routing_has_system_leg(notifications.routing_osc99)
}

/// Whether `routing` ever shows a desktop notification, at some focus state.
const fn routing_has_system_leg(routing: NotificationRouting) -> bool {
    // No wildcard: a new routing variant must be classified here.
    match routing {
        NotificationRouting::System
        | NotificationRouting::Both
        | NotificationRouting::SystemWhenUnfocused => true,
        NotificationRouting::Toast | NotificationRouting::Disabled => false,
    }
}

/// The way a plain notification (OSC 9, OSC 777, OSC 133 `D` command-finished,
/// the Settings "Test Notification" button) reaches the router, which decides
/// whether the `enabled` master switch applies to it.
///
/// The same on every platform, so a call site needs no `cfg` (see
/// `FreminalGui::system_notify_sink`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlainNotifyEntry {
    /// `NotificationRouter::route`: nothing is shown unless
    /// `notifications.enabled` is on.
    Routed,
    /// `NotificationRouter::route_test`, the Test Notification button: it
    /// ignores `notifications.enabled`, so the user gets feedback while they
    /// are still configuring routing. Its sample request is an OSC-text one,
    /// so only `routing_osc_text` matters.
    SettingsTest,
}

/// Whether `config` can route a plain notification that arrives through
/// `entry` to the system (desktop-notification) leg.
///
/// The Linux/BSD notification service is started while this holds, so the
/// first OSC 9 / command-finished notification does not wait for a connection
/// that was never opened. The answer errs on the side of starting: a category
/// counts when its routing uses the system leg at any focus state, whatever
/// the per-source `osc_9` / `osc_777` / `on_command_finished` toggles say,
/// because starting the service early is cheap and a missed start would drop
/// notifications.
#[must_use]
pub(super) const fn plain_notifications_may_use_system_leg(
    config: &NotificationsConfig,
    entry: PlainNotifyEntry,
) -> bool {
    match entry {
        PlainNotifyEntry::Routed => {
            config.enabled
                && (routing_has_system_leg(config.routing_osc_text)
                    || routing_has_system_leg(config.routing_command_finished)
                    || routing_has_system_leg(config.routing_error)
                    || routing_has_system_leg(config.routing_program_blocked)
                    || routing_has_system_leg(config.routing_program_done)
                    || routing_has_system_leg(config.routing_program_error))
        }
        PlainNotifyEntry::SettingsTest => routing_has_system_leg(config.routing_osc_text),
    }
}

/// Whether `config` can route any notification, OSC 99 or plain, to the
/// system (desktop-notification) leg through the normal routed path: the
/// condition for starting the Linux/BSD notification service from
/// `FreminalGui::ensure_notification_service_started`.
///
/// The Settings "Test Notification" button has its own entry
/// ([`PlainNotifyEntry::SettingsTest`]) and starts the service itself.
#[must_use]
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
pub(super) const fn notification_service_wanted(config: &Config) -> bool {
    osc99_may_use_system_leg(config)
        || plain_notifications_may_use_system_leg(&config.notifications, PlainNotifyEntry::Routed)
}

/// [`notification_service_wanted`] as the [`ServiceDemand`] the notification
/// backend takes: the policy is decided here, and the backend only obeys.
#[must_use]
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
pub(super) const fn notification_service_demand(config: &Config) -> ServiceDemand {
    if notification_service_wanted(config) {
        ServiceDemand::Wanted
    } else {
        ServiceDemand::NotWanted
    }
}

/// [`plain_notifications_may_use_system_leg`] as a [`ServiceDemand`].
#[must_use]
pub(super) const fn plain_notification_demand(
    config: &NotificationsConfig,
    entry: PlainNotifyEntry,
) -> ServiceDemand {
    if plain_notifications_may_use_system_leg(config, entry) {
        ServiceDemand::Wanted
    } else {
        ServiceDemand::NotWanted
    }
}

/// The capabilities to re-broadcast when the Linux/BSD daemon's state goes
/// from `old` to `new` under `config`: `Some` exactly when the resulting
/// [`HostCapabilities`] differ.
///
/// A daemon change the routing does not read (toast-only routing, OSC 99 off)
/// resolves to the same value and returns `None`.
#[cfg(all(unix, not(target_os = "macos")))]
#[must_use]
pub(super) fn daemon_state_change(
    config: &Config,
    old: LinuxDaemon,
    new: LinuxDaemon,
    clipboard: ClipboardBackend,
) -> Option<HostCapabilities> {
    let before = host_capabilities(config, old, clipboard);
    let after = host_capabilities(config, new, clipboard);
    (before != after).then_some(after)
}

/// The capabilities to broadcast when the config goes from `old` to `new` with
/// the notification daemon in state `daemon` and the clipboard backend
/// `clipboard`: `Some` exactly when the resolved [`HostCapabilities`] differ.
///
/// A config change that touches nothing [`host_capabilities`] reads (font,
/// theme, the OSC text routing, ...) returns `None`.
#[must_use]
pub(super) fn config_change(
    old: &Config,
    new: &Config,
    daemon: LinuxDaemon,
    clipboard: ClipboardBackend,
) -> Option<HostCapabilities> {
    let before = host_capabilities(old, daemon, clipboard);
    let after = host_capabilities(new, daemon, clipboard);
    (before != after).then_some(after)
}

/// The capabilities to broadcast when the clipboard backend's answers go from
/// `old` to `new` under `config`: `Some` exactly when the resolved
/// [`HostCapabilities`] differ.
///
/// With `[security] kitty_clipboard_read = "off"` the backend's facts are
/// still part of the value, so a change is broadcast regardless.
#[must_use]
pub(super) fn clipboard_backend_change(
    config: &Config,
    daemon: LinuxDaemon,
    old: ClipboardBackend,
    new: ClipboardBackend,
) -> Option<HostCapabilities> {
    let before = host_capabilities(config, daemon, old);
    let after = host_capabilities(config, daemon, new);
    (before != after).then_some(after)
}

/// What a config change does to the file-transfer bypass password.
///
/// `Debug` is safe to print: the password's own `Debug` is redacted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FileTransferPasswordChange {
    /// The configured password is the same before and after.
    Unchanged,
    /// A password is configured after the change, and it differs from before.
    Set(FileTransferPassword),
    /// A password was configured before and none is after.
    Cleared,
}

/// The file-transfer bypass password change a config change from `old` to
/// `new` makes.
#[must_use]
pub(super) fn file_transfer_password_change(
    old: &Config,
    new: &Config,
) -> FileTransferPasswordChange {
    let before = &old.security.kitty_file_transfer_password;
    let after = &new.security.kitty_file_transfer_password;
    if before == after {
        return FileTransferPasswordChange::Unchanged;
    }
    after
        .clone()
        .map_or(FileTransferPasswordChange::Cleared, |password| {
            FileTransferPasswordChange::Set(password)
        })
}

/// Send `password` to every pane of every tab in `windows` and in `in_flight`
/// (`InputEvent::FileTransferBypassChange`). The value is never logged.
fn send_file_transfer_password<'a>(
    windows: impl IntoIterator<Item = &'a TabManager>,
    in_flight: Option<&'a TabManager>,
    password: Option<&FileTransferPassword>,
) {
    for tabs in windows.into_iter().chain(in_flight) {
        for tab in tabs {
            match tab.pane_tree.iter_panes() {
                Ok(panes) => {
                    for pane in panes {
                        send_or_log!(
                            pane.input_tx,
                            InputEvent::FileTransferBypassChange(password.cloned()),
                            "Failed to send FileTransferBypassChange to PTY thread"
                        );
                    }
                }
                Err(e) => {
                    error!(
                        "iter_panes() failed on tab during file-transfer bypass \
                         broadcast: {e}; skipping this tab"
                    );
                }
            }
        }
    }
}

/// Broadcast a file-transfer bypass password change, if any, from `old` to
/// `new` to every pane of every tab in `windows` and in `in_flight`.
fn broadcast_config_file_transfer_password<'a>(
    windows: impl IntoIterator<Item = &'a TabManager>,
    in_flight: Option<&'a TabManager>,
    old: &Config,
    new: &Config,
) {
    match file_transfer_password_change(old, new) {
        FileTransferPasswordChange::Unchanged => {}
        FileTransferPasswordChange::Set(password) => {
            send_file_transfer_password(windows, in_flight, Some(&password));
        }
        FileTransferPasswordChange::Cleared => {
            send_file_transfer_password(windows, in_flight, None);
        }
    }
}

/// Broadcast the capability change, if any, a config change from `old` to
/// `new` produces to every pane of every tab in `windows` and in `in_flight`.
/// Does nothing when the capabilities are unchanged.
fn broadcast_config_change<'a>(
    windows: impl IntoIterator<Item = &'a TabManager>,
    in_flight: Option<&'a TabManager>,
    old: &Config,
    new: &Config,
    daemon: LinuxDaemon,
    clipboard: ClipboardBackend,
) {
    if let Some(capabilities) = config_change(old, new, daemon, clipboard) {
        send_host_capabilities(windows, in_flight, capabilities);
    }
}

/// Broadcast everything a config change from `old` to `new` tells the panes:
/// the bypass password, then the capabilities.
///
/// The two are separate events, and a pane's PTY thread can read the program's
/// output between them. With the password first, that read sees the new
/// password under the old policy: a policy that is still `off` refuses
/// whatever the password, and one that is already `ask` prompts or accepts the
/// new password, which is what the user now has set. Sent the other way round,
/// a policy just turned to `ask` would be paired with the password the user
/// had just removed or replaced, and a program that knew it would skip the
/// prompt.
fn broadcast_config_changes<'a, W>(
    windows: W,
    in_flight: Option<&'a TabManager>,
    old: &Config,
    new: &Config,
    daemon: LinuxDaemon,
    clipboard: ClipboardBackend,
) where
    W: IntoIterator<Item = &'a TabManager> + Clone,
{
    broadcast_config_file_transfer_password(windows.clone(), in_flight, old, new);
    broadcast_config_change(windows, in_flight, old, new, daemon, clipboard);
}

/// Send `capabilities` to every pane of every tab in `windows` and in
/// `in_flight` (`InputEvent::HostCapabilitiesChange`).
///
/// `in_flight` is the window `update()` has taken out of the map for the
/// frame; see [`FreminalGui::broadcast_host_capabilities`]. A tab whose pane
/// tree cannot be walked is logged and skipped.
fn send_host_capabilities<'a>(
    windows: impl IntoIterator<Item = &'a TabManager>,
    in_flight: Option<&'a TabManager>,
    capabilities: HostCapabilities,
) {
    for tabs in windows.into_iter().chain(in_flight) {
        for tab in tabs {
            match tab.pane_tree.iter_panes() {
                Ok(panes) => {
                    for pane in panes {
                        send_or_log!(
                            pane.input_tx,
                            InputEvent::HostCapabilitiesChange(capabilities),
                            "Failed to send HostCapabilitiesChange to PTY thread"
                        );
                    }
                }
                Err(e) => {
                    error!(
                        "iter_panes() failed on tab during host capabilities \
                         broadcast: {e}; skipping this tab"
                    );
                }
            }
        }
    }
}

impl FreminalGui {
    /// Send `capabilities` to every pane of every window, via
    /// `InputEvent::HostCapabilitiesChange`.
    ///
    /// `current` is the window being rendered. `update()` removes that window
    /// from `self.windows` for the duration of the frame, so code running
    /// inside it must pass the window here or its panes would miss the
    /// broadcast. Pass `None` when no window is out of the map (e.g. from the
    /// settings window's frame); passing a window that is also in the map
    /// would send to its panes twice.
    ///
    /// Only the notification-daemon glue calls it (a daemon state change);
    /// a config change goes through [`Self::broadcast_config_host_capabilities`].
    #[cfg(all(unix, not(target_os = "macos")))]
    pub(super) fn broadcast_host_capabilities(
        &self,
        capabilities: HostCapabilities,
        current: Option<&PerWindowState>,
    ) {
        send_host_capabilities(
            self.windows.values().map(|win| &win.tabs),
            current.map(|win| &win.tabs),
            capabilities,
        );
    }

    /// Broadcast the capability change, if any, that replacing `old` with
    /// `new` produces, and the file-transfer bypass password when it changed.
    /// See [`Self::broadcast_host_capabilities`] for `current`.
    pub(super) fn broadcast_config_host_capabilities(
        &self,
        old: &Config,
        new: &Config,
        daemon: LinuxDaemon,
        current: Option<&PerWindowState>,
    ) {
        broadcast_config_changes(
            self.windows.values().map(|win| &win.tabs),
            current.map(|win| &win.tabs),
            old,
            new,
            daemon,
            self.clipboard_backend.get(),
        );
    }

    /// Record what `handle`'s clipboard backend reports and, when that
    /// changes the resolved capabilities, send them to every pane of every
    /// window. See [`Self::broadcast_host_capabilities`] for `current`.
    ///
    /// Called every frame and before a window's first pane is spawned, so a
    /// pane never starts with the conservative answer once a window exists.
    /// The answer rarely changes (it can on a Wayland guest when the
    /// compositor's data-control support is learnt late), and an unchanged
    /// answer costs one comparison.
    pub(super) fn observe_clipboard_backend(
        &self,
        handle: &WindowHandle<'_>,
        current: Option<&PerWindowState>,
    ) {
        let observed = ClipboardBackend::from_handle(handle);
        let previous = self.clipboard_backend.replace(observed);
        if let Some(capabilities) =
            clipboard_backend_change(&self.config, self.osc99_daemon.get(), previous, observed)
        {
            send_host_capabilities(
                self.windows.values().map(|win| &win.tabs),
                current.map(|win| &win.tabs),
                capabilities,
            );
        }
    }
}

/// The in-window toast leg's capabilities. They do not depend on the platform
/// or the daemon.
///
/// The toast reports activation and close, focuses the window on activation,
/// honours expiry and urgency, and shows a body and buttons. It draws a glyph
/// for the eight standard icon names (`n=`), but never a transmitted image, so
/// `icons` (which is about a transmitted `p=icon` payload) is `Unsupported`.
/// It plays no sounds and understands only the `system` and `silent` sound
/// names.
#[must_use]
pub(super) const fn toast_leg() -> Osc99Features {
    Osc99Features {
        activation_report: Osc99ActivationReport::Reported,
        close_events: Osc99CloseEvents::Reported,
        activation_focus: Osc99FocusSupport::Supported,
        auto_expiry: Osc99AutoExpiry::Supported,
        urgency: Osc99UrgencySupport::Supported,
        sound_names: Osc99SoundNames::SystemAndSilent,
        body: Osc99BodySupport::Supported,
        buttons: Osc99ButtonSupport::Supported,
        icons: Osc99IconSupport::Unsupported,
    }
}

/// The system (desktop-notification) leg's capabilities on `platform`, or
/// `None` when the leg cannot show anything.
///
/// - **Linux/BSD** follows the daemon's advertised capabilities: activation
///   report, focus and buttons need `actions`; the body needs `body`; the
///   standard sound names need `sound`. Close events, expiry, urgency and
///   icons are always available. With no daemon the leg cannot show anything.
/// - **macOS** reports neither activation nor close, and honours neither expiry
///   nor urgency; it shows a body and icons but no buttons.
/// - **Windows** is the same as macOS. Its toast has no urgency levels (the
///   "reminder" scenario needs buttons, which this leg cannot report), so
///   urgency is not advertised.
///
/// `daemon` is read only for [`NotifyPlatform::LinuxBsd`].
#[must_use]
pub(super) const fn system_leg(
    platform: NotifyPlatform,
    daemon: LinuxDaemon,
) -> Option<Osc99Features> {
    match platform {
        NotifyPlatform::LinuxBsd => match daemon {
            LinuxDaemon::Unavailable => None,
            LinuxDaemon::Available(caps) => {
                let has_actions = matches!(caps.actions, DaemonSupport::Supported);
                Some(Osc99Features {
                    activation_report: if has_actions {
                        Osc99ActivationReport::Reported
                    } else {
                        Osc99ActivationReport::NotReported
                    },
                    close_events: Osc99CloseEvents::Reported,
                    activation_focus: if has_actions {
                        Osc99FocusSupport::Supported
                    } else {
                        Osc99FocusSupport::Unsupported
                    },
                    auto_expiry: Osc99AutoExpiry::Supported,
                    urgency: Osc99UrgencySupport::Supported,
                    sound_names: match caps.sound {
                        DaemonSupport::Supported => Osc99SoundNames::Standard,
                        DaemonSupport::Unsupported => Osc99SoundNames::SystemAndSilent,
                    },
                    body: match caps.body {
                        DaemonSupport::Supported => Osc99BodySupport::Supported,
                        DaemonSupport::Unsupported => Osc99BodySupport::Unsupported,
                    },
                    buttons: if has_actions {
                        Osc99ButtonSupport::Supported
                    } else {
                        Osc99ButtonSupport::Unsupported
                    },
                    icons: Osc99IconSupport::Supported,
                })
            }
        },
        NotifyPlatform::MacOs | NotifyPlatform::Windows => Some(untracked_system_leg()),
    }
}

/// The macOS / Windows system leg: fire-and-forget, with no reports, expiry,
/// urgency or buttons.
const fn untracked_system_leg() -> Osc99Features {
    Osc99Features {
        activation_report: Osc99ActivationReport::NotReported,
        close_events: Osc99CloseEvents::NotReported,
        activation_focus: Osc99FocusSupport::Unsupported,
        auto_expiry: Osc99AutoExpiry::Unsupported,
        urgency: Osc99UrgencySupport::Unsupported,
        sound_names: Osc99SoundNames::SystemAndSilent,
        body: Osc99BodySupport::Supported,
        buttons: Osc99ButtonSupport::Unsupported,
        icons: Osc99IconSupport::Supported,
    }
}

/// `yes` if `a` or `b` is `yes`, otherwise `no`. One field of [`union`].
fn either<T: Copy + PartialEq>(a: T, b: T, yes: T, no: T) -> T {
    if a == yes || b == yes { yes } else { no }
}

/// `yes` if both `a` and `b` are `yes`, otherwise `no`. One field of
/// [`intersection`].
fn both<T: Copy + PartialEq>(a: T, b: T, yes: T, no: T) -> T {
    if a == yes && b == yes { yes } else { no }
}

/// The features present in **either** `a` or `b`. For sound names, `Standard`
/// if either understands it.
///
/// The struct literal names every field, so a new [`Osc99Features`] field
/// fails to compile here until it is classified.
fn union(a: Osc99Features, b: Osc99Features) -> Osc99Features {
    Osc99Features {
        activation_report: either(
            a.activation_report,
            b.activation_report,
            Osc99ActivationReport::Reported,
            Osc99ActivationReport::NotReported,
        ),
        close_events: either(
            a.close_events,
            b.close_events,
            Osc99CloseEvents::Reported,
            Osc99CloseEvents::NotReported,
        ),
        activation_focus: either(
            a.activation_focus,
            b.activation_focus,
            Osc99FocusSupport::Supported,
            Osc99FocusSupport::Unsupported,
        ),
        auto_expiry: either(
            a.auto_expiry,
            b.auto_expiry,
            Osc99AutoExpiry::Supported,
            Osc99AutoExpiry::Unsupported,
        ),
        urgency: either(
            a.urgency,
            b.urgency,
            Osc99UrgencySupport::Supported,
            Osc99UrgencySupport::Unsupported,
        ),
        sound_names: either(
            a.sound_names,
            b.sound_names,
            Osc99SoundNames::Standard,
            Osc99SoundNames::SystemAndSilent,
        ),
        body: either(
            a.body,
            b.body,
            Osc99BodySupport::Supported,
            Osc99BodySupport::Unsupported,
        ),
        buttons: either(
            a.buttons,
            b.buttons,
            Osc99ButtonSupport::Supported,
            Osc99ButtonSupport::Unsupported,
        ),
        icons: either(
            a.icons,
            b.icons,
            Osc99IconSupport::Supported,
            Osc99IconSupport::Unsupported,
        ),
    }
}

/// The features present in **both** `a` and `b`. For sound names, `Standard`
/// only if both understand it.
///
/// Exhaustive in the same way as [`union`].
fn intersection(a: Osc99Features, b: Osc99Features) -> Osc99Features {
    Osc99Features {
        activation_report: both(
            a.activation_report,
            b.activation_report,
            Osc99ActivationReport::Reported,
            Osc99ActivationReport::NotReported,
        ),
        close_events: both(
            a.close_events,
            b.close_events,
            Osc99CloseEvents::Reported,
            Osc99CloseEvents::NotReported,
        ),
        activation_focus: both(
            a.activation_focus,
            b.activation_focus,
            Osc99FocusSupport::Supported,
            Osc99FocusSupport::Unsupported,
        ),
        auto_expiry: both(
            a.auto_expiry,
            b.auto_expiry,
            Osc99AutoExpiry::Supported,
            Osc99AutoExpiry::Unsupported,
        ),
        urgency: both(
            a.urgency,
            b.urgency,
            Osc99UrgencySupport::Supported,
            Osc99UrgencySupport::Unsupported,
        ),
        sound_names: both(
            a.sound_names,
            b.sound_names,
            Osc99SoundNames::Standard,
            Osc99SoundNames::SystemAndSilent,
        ),
        body: both(
            a.body,
            b.body,
            Osc99BodySupport::Supported,
            Osc99BodySupport::Unsupported,
        ),
        buttons: both(
            a.buttons,
            b.buttons,
            Osc99ButtonSupport::Supported,
            Osc99ButtonSupport::Unsupported,
        ),
        icons: both(
            a.icons,
            b.icons,
            Osc99IconSupport::Supported,
            Osc99IconSupport::Unsupported,
        ),
    }
}

/// The OSC 99 support `routing` yields on `platform` with `daemon`.
///
/// - `Disabled` is [`Osc99Support::Unsupported`]; `Toast` and `System` use their
///   one leg (`System` with no leg is `Unsupported`).
/// - `Both` shows both legs together. A feature one leg suffices for (activation
///   report, focus, urgency, sound names, body, buttons, icons) is advertised if
///   either leg has it. A per-notification guarantee (close events, auto-expiry)
///   is advertised only if both legs have it. With no system leg, only the toast
///   shows.
/// - `SystemWhenUnfocused` shows one leg or the other depending on focus, so
///   every feature needs both. With no system leg the notification routes to
///   the toast leg at every focus state (as `Both` does), so the toast leg's
///   features are advertised.
///
/// Exposed with `platform` as a parameter so every platform's row is testable
/// on any host.
#[must_use]
pub(super) fn combine(
    routing: NotificationRouting,
    platform: NotifyPlatform,
    daemon: LinuxDaemon,
) -> Osc99Support {
    // No wildcard: a new routing variant must be classified here.
    match routing {
        NotificationRouting::Disabled => Osc99Support::Unsupported,
        NotificationRouting::Toast => Osc99Support::Supported(toast_leg()),
        NotificationRouting::System => {
            system_leg(platform, daemon).map_or(Osc99Support::Unsupported, Osc99Support::Supported)
        }
        // With no system leg both routings show the toast alone.
        NotificationRouting::Both => system_leg(platform, daemon).map_or_else(
            || Osc99Support::Supported(toast_leg()),
            |system| {
                let toast = toast_leg();
                let either = union(toast, system);
                let both = intersection(toast, system);
                Osc99Support::Supported(Osc99Features {
                    close_events: both.close_events,
                    auto_expiry: both.auto_expiry,
                    ..either
                })
            },
        ),
        NotificationRouting::SystemWhenUnfocused => system_leg(platform, daemon).map_or_else(
            || Osc99Support::Supported(toast_leg()),
            |system| Osc99Support::Supported(intersection(toast_leg(), system)),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::config::KittyClipboardReadPolicy;

    /// No optional feature: what a leg that cannot be relied on contributes to an
    /// intersection.
    fn no_features() -> Osc99Features {
        Osc99Features {
            activation_report: Osc99ActivationReport::NotReported,
            close_events: Osc99CloseEvents::NotReported,
            activation_focus: Osc99FocusSupport::Unsupported,
            auto_expiry: Osc99AutoExpiry::Unsupported,
            urgency: Osc99UrgencySupport::Unsupported,
            sound_names: Osc99SoundNames::SystemAndSilent,
            body: Osc99BodySupport::Unsupported,
            buttons: Osc99ButtonSupport::Unsupported,
            icons: Osc99IconSupport::Unsupported,
        }
    }

    use crate::gui::test_support::window_of;

    #[test]
    fn background_transparency_carries_the_window_opacity_and_resolved_colours() {
        use freminal_common::colors::{TransparentColorIndex, TransparentOpacity};

        let mut config = Config::default();
        config.ui.background_opacity = 0.4;
        config.ui.transparent_background_colors = vec![
            "red@0.5".to_owned(),
            "not-a-colour".to_owned(),
            "#00ff00".to_owned(),
        ];

        let transparency = background_transparency(&config);

        assert!((transparency.window_opacity - 0.4).abs() < f32::EPSILON);
        let slot = |n: u8| {
            TransparentColorIndex::new(n).and_then(|index| transparency.configured.get(index))
        };
        // The invalid entry is skipped, so the green colour fills slot 2.
        assert_eq!(slot(1).map(|color| color.rgb), Some((255, 0, 0)));
        assert_eq!(slot(2).map(|color| color.rgb), Some((0, 255, 0)));
        assert_eq!(
            slot(2).map(|color| color.opacity),
            Some(TransparentOpacity::Window)
        );
        assert_eq!(slot(3), None);
    }

    #[test]
    fn background_transparency_without_configured_colours_has_none() {
        assert!(
            background_transparency(&Config::default())
                .configured
                .is_empty()
        );
    }

    // The tests below run against the conservative clipboard backend unless
    // they say otherwise, so these shadow the production functions with the
    // two-argument forms.

    fn host_capabilities(config: &Config, daemon: LinuxDaemon) -> HostCapabilities {
        super::host_capabilities(config, daemon, ClipboardBackend::default())
    }

    fn config_change(old: &Config, new: &Config, daemon: LinuxDaemon) -> Option<HostCapabilities> {
        super::config_change(old, new, daemon, ClipboardBackend::default())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    fn daemon_state_change(
        config: &Config,
        old: LinuxDaemon,
        new: LinuxDaemon,
    ) -> Option<HostCapabilities> {
        super::daemon_state_change(config, old, new, ClipboardBackend::default())
    }

    fn broadcast_config_change<'a>(
        windows: impl IntoIterator<Item = &'a TabManager>,
        in_flight: Option<&'a TabManager>,
        old: &Config,
        new: &Config,
        daemon: LinuxDaemon,
    ) {
        super::broadcast_config_change(
            windows,
            in_flight,
            old,
            new,
            daemon,
            ClipboardBackend::default(),
        );
    }
    use crossbeam_channel::Receiver;
    use freminal_common::pty_write::PtyWrite;
    use freminal_notify::DaemonCapabilities;
    use freminal_terminal_emulator::state::internal::TerminalState;

    const ALL_ROUTINGS: [NotificationRouting; 5] = [
        NotificationRouting::Toast,
        NotificationRouting::System,
        NotificationRouting::Both,
        NotificationRouting::SystemWhenUnfocused,
        NotificationRouting::Disabled,
    ];
    const ALL_PLATFORMS: [NotifyPlatform; 3] = [
        NotifyPlatform::LinuxBsd,
        NotifyPlatform::MacOs,
        NotifyPlatform::Windows,
    ];

    /// A daemon advertising `["body", "actions", "body-markup", "sound"]`.
    fn full_daemon() -> LinuxDaemon {
        LinuxDaemon::Available(DaemonCapabilities {
            sound: DaemonSupport::Supported,
            ..DaemonCapabilities::ASSUMED
        })
    }

    /// The assumed daemon: `body` and `actions`, no `sound`.
    fn assumed_daemon() -> LinuxDaemon {
        LinuxDaemon::Available(DaemonCapabilities::ASSUMED)
    }

    /// A daemon advertising `body` only: no `actions`, no `sound`.
    fn body_only_daemon() -> LinuxDaemon {
        LinuxDaemon::Available(DaemonCapabilities {
            actions: DaemonSupport::Unsupported,
            ..DaemonCapabilities::ASSUMED
        })
    }

    fn all_daemons() -> [LinuxDaemon; 4] {
        [
            full_daemon(),
            assumed_daemon(),
            body_only_daemon(),
            LinuxDaemon::Unavailable,
        ]
    }

    /// A config with notifications and OSC 99 enabled and the given routing.
    fn config_with(routing: NotificationRouting) -> Config {
        let mut config = Config::default();
        config.notifications.enabled = true;
        config.notifications.osc_99 = true;
        config.notifications.routing_osc99 = routing;
        config
    }

    /// The capabilities a default config resolves to, with `osc99` replaced.
    ///
    /// Not `HostCapabilities::default()`: that is the conservative answer, and
    /// the config default turns the command-end mode reset on and asks before
    /// file-backed image transmission.
    fn default_config_capabilities_with(osc99: Osc99Support) -> HostCapabilities {
        HostCapabilities {
            osc99,
            command_end_mode_reset: CommandEndModeReset::Enabled,
            kitty_file_transmission: KittyFileTransmission::Ask,
            kitty_clipboard: KittyClipboardSupport {
                read_policy: KittyClipboardReadPolicy::Ask,
                ..KittyClipboardSupport::default()
            },
            ..HostCapabilities::default()
        }
    }

    #[test]
    fn host_capabilities_unsupported_when_master_switch_off() {
        for routing in ALL_ROUTINGS {
            for daemon in all_daemons() {
                let mut config = config_with(routing);
                config.notifications.enabled = false;
                assert_eq!(
                    host_capabilities(&config, daemon).osc99,
                    Osc99Support::Unsupported,
                    "enabled = false with routing {routing:?}, daemon {daemon:?}"
                );
            }
            let mut config = config_with(routing);
            config.notifications.enabled = false;
            assert_eq!(
                host_capabilities(&config, LinuxDaemon::assumed()).osc99,
                Osc99Support::Unsupported
            );
        }
    }

    #[test]
    fn host_capabilities_unsupported_when_osc_99_off() {
        for routing in ALL_ROUTINGS {
            for daemon in all_daemons() {
                let mut config = config_with(routing);
                config.notifications.osc_99 = false;
                assert_eq!(
                    host_capabilities(&config, daemon).osc99,
                    Osc99Support::Unsupported,
                    "osc_99 = false with routing {routing:?}, daemon {daemon:?}"
                );
            }
        }
    }

    #[test]
    fn host_capabilities_default_config_is_unsupported() {
        // `notifications.enabled` defaults to false (opt-in); the command-end
        // mode reset defaults to on and file media default to "ask", so those
        // differ from the conservative `HostCapabilities::default()`.
        assert_eq!(
            host_capabilities(&Config::default(), LinuxDaemon::assumed()),
            default_config_capabilities_with(Osc99Support::Unsupported)
        );
    }

    #[test]
    fn kitty_file_transmission_asks_by_default() {
        assert_eq!(
            host_capabilities(&Config::default(), LinuxDaemon::assumed()).kitty_file_transmission,
            KittyFileTransmission::Ask
        );
    }

    #[test]
    fn kitty_file_transmission_follows_the_security_toggle_both_ways() {
        for daemon in all_daemons() {
            let mut config = Config::default();
            for (policy, expected) in [
                (
                    KittyFileTransmissionPolicy::Allow,
                    KittyFileTransmission::Allowed,
                ),
                (KittyFileTransmissionPolicy::Ask, KittyFileTransmission::Ask),
                (
                    KittyFileTransmissionPolicy::Deny,
                    KittyFileTransmission::Refused,
                ),
            ] {
                config.security.allow_kitty_file_transfer = policy;
                assert_eq!(
                    host_capabilities(&config, daemon).kitty_file_transmission,
                    expected,
                    "{daemon:?} {policy:?}"
                );
            }
        }
    }

    #[test]
    fn kitty_file_transmission_is_independent_of_the_notification_switches() {
        for routing in ALL_ROUTINGS {
            let mut config = config_with(routing);
            config.security.allow_kitty_file_transfer = KittyFileTransmissionPolicy::Allow;
            assert_eq!(
                host_capabilities(&config, LinuxDaemon::assumed()).kitty_file_transmission,
                KittyFileTransmission::Allowed
            );
            config.notifications.enabled = false;
            let caps = host_capabilities(&config, LinuxDaemon::assumed());
            assert_eq!(caps.osc99, Osc99Support::Unsupported);
            assert_eq!(caps.kitty_file_transmission, KittyFileTransmission::Allowed);
        }
    }

    #[test]
    fn toggling_kitty_file_transfer_is_a_host_capabilities_change() {
        // `apply_new_config` rebroadcasts exactly when the resolved value
        // differs, so the toggle must change it.
        let mut on = Config::default();
        on.security.allow_kitty_file_transfer = KittyFileTransmissionPolicy::Allow;
        let daemon = LinuxDaemon::assumed();
        assert_ne!(
            host_capabilities(&on, daemon),
            host_capabilities(&Config::default(), daemon)
        );
    }

    #[test]
    fn clipboard_read_is_denied_by_default() {
        assert_eq!(
            host_capabilities(&Config::default(), LinuxDaemon::assumed()).clipboard_read,
            ClipboardRead::Denied
        );
    }

    #[test]
    fn clipboard_read_follows_the_security_toggle_both_ways() {
        for daemon in all_daemons() {
            let mut config = Config::default();
            config.security.allow_clipboard_read = true;
            assert_eq!(
                host_capabilities(&config, daemon).clipboard_read,
                ClipboardRead::Allowed,
                "{daemon:?}"
            );
            config.security.allow_clipboard_read = false;
            assert_eq!(
                host_capabilities(&config, daemon).clipboard_read,
                ClipboardRead::Denied,
                "{daemon:?}"
            );
        }
    }

    #[test]
    fn clipboard_read_is_independent_of_the_notification_switches_and_file_transfer() {
        for routing in ALL_ROUTINGS {
            let mut config = config_with(routing);
            config.security.allow_clipboard_read = true;
            config.notifications.enabled = false;
            let caps = host_capabilities(&config, LinuxDaemon::assumed());
            assert_eq!(caps.osc99, Osc99Support::Unsupported);
            assert_eq!(caps.clipboard_read, ClipboardRead::Allowed);
            assert_eq!(caps.kitty_file_transmission, KittyFileTransmission::Ask);
        }
    }

    #[test]
    fn toggling_clipboard_read_is_a_host_capabilities_change() {
        // The PTY thread decides a denied query from this value, so a config
        // reload that flips the toggle must be re-sent to every pane.
        let mut on = Config::default();
        on.security.allow_clipboard_read = true;
        let daemon = LinuxDaemon::assumed();
        assert_eq!(
            config_change(&Config::default(), &on, daemon).map(|caps| caps.clipboard_read),
            Some(ClipboardRead::Allowed)
        );
        assert_eq!(
            config_change(&on, &Config::default(), daemon).map(|caps| caps.clipboard_read),
            Some(ClipboardRead::Denied)
        );
    }

    #[test]
    fn command_end_mode_reset_is_enabled_by_default() {
        assert_eq!(
            host_capabilities(&Config::default(), LinuxDaemon::assumed()).command_end_mode_reset,
            CommandEndModeReset::Enabled
        );
    }

    #[test]
    fn command_end_mode_reset_follows_the_shell_integration_toggle_both_ways() {
        for daemon in all_daemons() {
            let mut config = Config::default();
            config.shell_integration.reset_input_modes_on_command_end = false;
            assert_eq!(
                host_capabilities(&config, daemon).command_end_mode_reset,
                CommandEndModeReset::Disabled,
                "{daemon:?}"
            );
            config.shell_integration.reset_input_modes_on_command_end = true;
            assert_eq!(
                host_capabilities(&config, daemon).command_end_mode_reset,
                CommandEndModeReset::Enabled,
                "{daemon:?}"
            );
        }
    }

    #[test]
    fn command_end_mode_reset_is_independent_of_the_other_capabilities() {
        for routing in ALL_ROUTINGS {
            let mut config = config_with(routing);
            config.security.allow_clipboard_read = true;
            config.security.allow_kitty_file_transfer = KittyFileTransmissionPolicy::Allow;
            config.shell_integration.reset_input_modes_on_command_end = false;
            let caps = host_capabilities(&config, LinuxDaemon::assumed());
            assert_eq!(caps.command_end_mode_reset, CommandEndModeReset::Disabled);
            assert_eq!(caps.clipboard_read, ClipboardRead::Allowed);
            assert_eq!(caps.kitty_file_transmission, KittyFileTransmission::Allowed);
        }
    }

    #[test]
    fn toggling_command_end_mode_reset_is_a_host_capabilities_change() {
        // The PTY thread reads this value when a command ends, so a config
        // change that flips the toggle must be re-sent to running panes.
        let mut off = Config::default();
        off.shell_integration.reset_input_modes_on_command_end = false;
        let daemon = LinuxDaemon::assumed();
        assert_eq!(
            config_change(&Config::default(), &off, daemon).map(|caps| caps.command_end_mode_reset),
            Some(CommandEndModeReset::Disabled)
        );
        assert_eq!(
            config_change(&off, &Config::default(), daemon).map(|caps| caps.command_end_mode_reset),
            Some(CommandEndModeReset::Enabled)
        );
    }

    #[test]
    fn toggling_command_end_mode_reset_reaches_every_pane() {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (in_map, rxs_map) = window_of(&mut ids, 2);
        let (in_flight, rxs_flight) = window_of(&mut ids, 1);
        let old = Config::default();
        let mut new = old.clone();
        new.shell_integration.reset_input_modes_on_command_end = false;
        let daemon = LinuxDaemon::assumed();

        broadcast_config_change([&in_map], Some(&in_flight), &old, &new, daemon);

        for rx in rxs_map.iter().chain(&rxs_flight) {
            assert_eq!(
                received(rx),
                vec![host_capabilities(&new, daemon)],
                "one event with the new capabilities"
            );
        }
    }

    // ── Kitty clipboard facet ─────────────────────────────

    /// A backend with PRIMARY and any MIME type, as X11 reports.
    fn rich_backend() -> ClipboardBackend {
        ClipboardBackend::from_reports(SelectionAvailability::Available, MimeSupport::AnyMime)
    }

    #[test]
    fn kitty_clipboard_defaults_to_ask_with_a_conservative_backend() {
        assert_eq!(
            host_capabilities(&Config::default(), LinuxDaemon::assumed()).kitty_clipboard,
            KittyClipboardSupport {
                read_policy: KittyClipboardReadPolicy::Ask,
                primary: PrimarySelection::Unavailable,
                mime: ClipboardMimeSupport::TextOnly,
            }
        );
    }

    #[test]
    fn kitty_clipboard_read_policy_follows_the_security_setting_both_ways() {
        for daemon in all_daemons() {
            for policy in [KittyClipboardReadPolicy::Ask, KittyClipboardReadPolicy::Off] {
                let mut config = Config::default();
                config.security.kitty_clipboard_read = policy;
                assert_eq!(
                    host_capabilities(&config, daemon)
                        .kitty_clipboard
                        .read_policy,
                    policy,
                    "{daemon:?}"
                );
            }
        }
    }

    #[test]
    fn kitty_clipboard_read_policy_is_independent_of_the_osc52_read_toggle() {
        let mut config = Config::default();
        config.security.allow_clipboard_read = true;
        config.security.kitty_clipboard_read = KittyClipboardReadPolicy::Off;
        let caps = host_capabilities(&config, LinuxDaemon::assumed());
        assert_eq!(caps.clipboard_read, ClipboardRead::Allowed);
        assert_eq!(
            caps.kitty_clipboard.read_policy,
            KittyClipboardReadPolicy::Off
        );

        config.security.allow_clipboard_read = false;
        config.security.kitty_clipboard_read = KittyClipboardReadPolicy::Ask;
        let caps = host_capabilities(&config, LinuxDaemon::assumed());
        assert_eq!(caps.clipboard_read, ClipboardRead::Denied);
        assert_eq!(
            caps.kitty_clipboard.read_policy,
            KittyClipboardReadPolicy::Ask
        );
    }

    #[test]
    fn the_clipboard_backend_reports_map_to_the_capability_facts() {
        for (primary, mime, expected_primary, expected_mime) in [
            (
                SelectionAvailability::Available,
                MimeSupport::AnyMime,
                PrimarySelection::Available,
                ClipboardMimeSupport::AnyMime,
            ),
            (
                SelectionAvailability::Available,
                MimeSupport::TextOnly,
                PrimarySelection::Available,
                ClipboardMimeSupport::TextOnly,
            ),
            (
                SelectionAvailability::Unavailable,
                MimeSupport::AnyMime,
                PrimarySelection::Unavailable,
                ClipboardMimeSupport::AnyMime,
            ),
            (
                SelectionAvailability::Unavailable,
                MimeSupport::TextOnly,
                PrimarySelection::Unavailable,
                ClipboardMimeSupport::TextOnly,
            ),
        ] {
            let caps = super::host_capabilities(
                &Config::default(),
                LinuxDaemon::assumed(),
                ClipboardBackend::from_reports(primary, mime),
            );
            assert_eq!(caps.kitty_clipboard.primary, expected_primary);
            assert_eq!(caps.kitty_clipboard.mime, expected_mime);
        }
    }

    #[test]
    fn toggling_the_kitty_clipboard_policy_is_a_host_capabilities_change() {
        let mut off = Config::default();
        off.security.kitty_clipboard_read = KittyClipboardReadPolicy::Off;
        let daemon = LinuxDaemon::assumed();
        assert_eq!(
            config_change(&Config::default(), &off, daemon)
                .map(|caps| caps.kitty_clipboard.read_policy),
            Some(KittyClipboardReadPolicy::Off)
        );
        assert_eq!(
            config_change(&off, &Config::default(), daemon)
                .map(|caps| caps.kitty_clipboard.read_policy),
            Some(KittyClipboardReadPolicy::Ask)
        );
    }

    #[test]
    fn a_config_change_keeps_the_live_backend_facts() {
        // The re-sent capabilities must carry what the backend reported, not
        // the conservative default.
        let mut off = Config::default();
        off.security.kitty_clipboard_read = KittyClipboardReadPolicy::Off;
        let sent = super::config_change(
            &Config::default(),
            &off,
            LinuxDaemon::assumed(),
            rich_backend(),
        )
        .expect("the policy changed");
        assert_eq!(
            sent.kitty_clipboard,
            KittyClipboardSupport {
                read_policy: KittyClipboardReadPolicy::Off,
                primary: PrimarySelection::Available,
                mime: ClipboardMimeSupport::AnyMime,
            }
        );
    }

    #[test]
    fn a_daemon_change_keeps_the_live_backend_facts() {
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let config = config_with(NotificationRouting::System);
            let sent = super::daemon_state_change(
                &config,
                assumed_daemon(),
                body_only_daemon(),
                rich_backend(),
            )
            .expect("the daemon change alters the OSC 99 features");
            assert_eq!(sent.kitty_clipboard.primary, PrimarySelection::Available);
            assert_eq!(sent.kitty_clipboard.mime, ClipboardMimeSupport::AnyMime);
        }
    }

    #[test]
    fn a_backend_change_is_a_host_capabilities_change_only_when_the_facts_differ() {
        let config = Config::default();
        let daemon = LinuxDaemon::assumed();
        let conservative = ClipboardBackend::default();

        assert_eq!(
            clipboard_backend_change(&config, daemon, conservative, conservative),
            None
        );
        assert_eq!(
            clipboard_backend_change(&config, daemon, rich_backend(), rich_backend()),
            None
        );

        let gained = clipboard_backend_change(&config, daemon, conservative, rich_backend())
            .expect("PRIMARY and MIME support were gained");
        assert_eq!(gained.kitty_clipboard.primary, PrimarySelection::Available);
        assert_eq!(gained.kitty_clipboard.mime, ClipboardMimeSupport::AnyMime);

        let lost = clipboard_backend_change(&config, daemon, rich_backend(), conservative)
            .expect("PRIMARY and MIME support were lost");
        assert_eq!(lost.kitty_clipboard.primary, PrimarySelection::Unavailable);
        assert_eq!(lost.kitty_clipboard.mime, ClipboardMimeSupport::TextOnly);
    }

    #[test]
    fn a_kitty_clipboard_policy_change_reaches_every_pane() {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (in_map, rxs_map) = window_of(&mut ids, 2);
        let (in_flight, rxs_flight) = window_of(&mut ids, 1);
        let old = Config::default();
        let mut new = old.clone();
        new.security.kitty_clipboard_read = KittyClipboardReadPolicy::Off;
        let daemon = LinuxDaemon::assumed();

        broadcast_config_change([&in_map], Some(&in_flight), &old, &new, daemon);

        for rx in rxs_map.iter().chain(&rxs_flight) {
            let events = received(rx);
            assert_eq!(events, vec![host_capabilities(&new, daemon)]);
            assert_eq!(
                events[0].kitty_clipboard.read_policy,
                KittyClipboardReadPolicy::Off
            );
        }
    }

    #[test]
    fn a_backend_change_reaches_every_pane_with_the_new_facts() {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (in_map, rxs_map) = window_of(&mut ids, 2);
        let (in_flight, rxs_flight) = window_of(&mut ids, 1);
        let capabilities = clipboard_backend_change(
            &Config::default(),
            LinuxDaemon::assumed(),
            ClipboardBackend::default(),
            rich_backend(),
        )
        .expect("the facts differ");

        send_host_capabilities([&in_map], Some(&in_flight), capabilities);

        for rx in rxs_map.iter().chain(&rxs_flight) {
            assert_eq!(received(rx), vec![capabilities]);
        }
    }

    #[test]
    fn host_capabilities_follows_combine_on_the_current_platform() {
        for routing in ALL_ROUTINGS {
            for daemon in all_daemons() {
                assert_eq!(
                    host_capabilities(&config_with(routing), daemon).osc99,
                    combine(routing, NotifyPlatform::current(), daemon),
                    "routing {routing:?}, daemon {daemon:?}"
                );
            }
            assert_eq!(
                host_capabilities(&config_with(routing), LinuxDaemon::assumed()).osc99,
                combine(routing, NotifyPlatform::current(), LinuxDaemon::assumed()),
                "routing {routing:?}, assumed daemon"
            );
        }
    }

    #[test]
    fn toast_leg_capabilities() {
        assert_eq!(
            toast_leg(),
            Osc99Features {
                activation_report: Osc99ActivationReport::Reported,
                close_events: Osc99CloseEvents::Reported,
                activation_focus: Osc99FocusSupport::Supported,
                auto_expiry: Osc99AutoExpiry::Supported,
                urgency: Osc99UrgencySupport::Supported,
                sound_names: Osc99SoundNames::SystemAndSilent,
                body: Osc99BodySupport::Supported,
                buttons: Osc99ButtonSupport::Supported,
                icons: Osc99IconSupport::Unsupported,
            }
        );
    }

    #[test]
    fn disabled_routing_is_unsupported_everywhere() {
        for platform in ALL_PLATFORMS {
            for daemon in all_daemons() {
                assert_eq!(
                    combine(NotificationRouting::Disabled, platform, daemon),
                    Osc99Support::Unsupported,
                    "{platform:?}, {daemon:?}"
                );
            }
        }
    }

    #[test]
    fn toast_routing_is_the_toast_leg_on_every_platform_and_daemon() {
        for platform in ALL_PLATFORMS {
            for daemon in all_daemons() {
                assert_eq!(
                    combine(NotificationRouting::Toast, platform, daemon),
                    Osc99Support::Supported(toast_leg()),
                    "{platform:?}, {daemon:?}"
                );
            }
        }
    }

    #[test]
    fn macos_and_windows_ignore_the_linux_daemon() {
        for platform in [NotifyPlatform::MacOs, NotifyPlatform::Windows] {
            for routing in ALL_ROUTINGS {
                let reference = combine(routing, platform, assumed_daemon());
                for daemon in all_daemons() {
                    assert_eq!(
                        combine(routing, platform, daemon),
                        reference,
                        "{routing:?} on {platform:?} with {daemon:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn both_on_linux_with_a_full_daemon() {
        // `p=?` reply: a=focus,report, u, p with body/icon/buttons, c=1, w=1,
        // standard sound names.
        assert_eq!(
            combine(
                NotificationRouting::Both,
                NotifyPlatform::LinuxBsd,
                full_daemon()
            ),
            Osc99Support::Supported(Osc99Features {
                activation_report: Osc99ActivationReport::Reported,
                close_events: Osc99CloseEvents::Reported,
                activation_focus: Osc99FocusSupport::Supported,
                auto_expiry: Osc99AutoExpiry::Supported,
                urgency: Osc99UrgencySupport::Supported,
                sound_names: Osc99SoundNames::Standard,
                body: Osc99BodySupport::Supported,
                buttons: Osc99ButtonSupport::Supported,
                icons: Osc99IconSupport::Supported,
            })
        );
    }

    #[test]
    fn both_on_linux_without_standard_sounds_keeps_system_and_silent() {
        let Osc99Support::Supported(features) = combine(
            NotificationRouting::Both,
            NotifyPlatform::LinuxBsd,
            assumed_daemon(),
        ) else {
            panic!("expected Supported");
        };
        assert_eq!(features.sound_names, Osc99SoundNames::SystemAndSilent);
    }

    #[test]
    fn both_on_macos_and_windows_keeps_per_notification_guarantees_off() {
        // Either leg suffices for report, focus, urgency and buttons (the toast
        // has them) and icons (the system leg has them); close events and
        // expiry need both legs, and the desktop leg has neither.
        for platform in [NotifyPlatform::MacOs, NotifyPlatform::Windows] {
            assert_eq!(
                combine(NotificationRouting::Both, platform, assumed_daemon()),
                Osc99Support::Supported(Osc99Features {
                    activation_report: Osc99ActivationReport::Reported,
                    close_events: Osc99CloseEvents::NotReported,
                    activation_focus: Osc99FocusSupport::Supported,
                    auto_expiry: Osc99AutoExpiry::Unsupported,
                    urgency: Osc99UrgencySupport::Supported,
                    sound_names: Osc99SoundNames::SystemAndSilent,
                    body: Osc99BodySupport::Supported,
                    buttons: Osc99ButtonSupport::Supported,
                    icons: Osc99IconSupport::Supported,
                }),
                "{platform:?}"
            );
        }
    }

    #[test]
    fn system_when_unfocused_on_macos_is_the_intersection() {
        // No `a`, `u`, `c` or `w`; a body but no buttons; no icons (the toast
        // shows no transmitted image); only the `system` and `silent` sound
        // names.
        assert_eq!(
            combine(
                NotificationRouting::SystemWhenUnfocused,
                NotifyPlatform::MacOs,
                assumed_daemon()
            ),
            Osc99Support::Supported(Osc99Features {
                activation_report: Osc99ActivationReport::NotReported,
                close_events: Osc99CloseEvents::NotReported,
                activation_focus: Osc99FocusSupport::Unsupported,
                auto_expiry: Osc99AutoExpiry::Unsupported,
                urgency: Osc99UrgencySupport::Unsupported,
                sound_names: Osc99SoundNames::SystemAndSilent,
                body: Osc99BodySupport::Supported,
                buttons: Osc99ButtonSupport::Unsupported,
                icons: Osc99IconSupport::Unsupported,
            })
        );
    }

    #[test]
    fn system_when_unfocused_on_linux_with_a_full_daemon() {
        // The toast shows no transmitted icon image and has no standard sound
        // names, so neither can be promised even though the daemon has both.
        assert_eq!(
            combine(
                NotificationRouting::SystemWhenUnfocused,
                NotifyPlatform::LinuxBsd,
                full_daemon()
            ),
            Osc99Support::Supported(Osc99Features {
                activation_report: Osc99ActivationReport::Reported,
                close_events: Osc99CloseEvents::Reported,
                activation_focus: Osc99FocusSupport::Supported,
                auto_expiry: Osc99AutoExpiry::Supported,
                urgency: Osc99UrgencySupport::Supported,
                sound_names: Osc99SoundNames::SystemAndSilent,
                body: Osc99BodySupport::Supported,
                buttons: Osc99ButtonSupport::Supported,
                icons: Osc99IconSupport::Unsupported,
            })
        );
    }

    #[test]
    fn system_on_windows() {
        // No `a`, `c`, `w` or `u` (the Windows toast has no urgency levels);
        // a body and icons; no buttons.
        assert_eq!(
            combine(
                NotificationRouting::System,
                NotifyPlatform::Windows,
                LinuxDaemon::Unavailable
            ),
            Osc99Support::Supported(Osc99Features {
                activation_report: Osc99ActivationReport::NotReported,
                close_events: Osc99CloseEvents::NotReported,
                activation_focus: Osc99FocusSupport::Unsupported,
                auto_expiry: Osc99AutoExpiry::Unsupported,
                urgency: Osc99UrgencySupport::Unsupported,
                sound_names: Osc99SoundNames::SystemAndSilent,
                body: Osc99BodySupport::Supported,
                buttons: Osc99ButtonSupport::Unsupported,
                icons: Osc99IconSupport::Supported,
            })
        );
    }

    #[test]
    fn system_on_macos_honours_no_urgency() {
        let Osc99Support::Supported(features) = combine(
            NotificationRouting::System,
            NotifyPlatform::MacOs,
            LinuxDaemon::Unavailable,
        ) else {
            panic!("expected Supported");
        };
        assert_eq!(features.urgency, Osc99UrgencySupport::Unsupported);
        assert_eq!(features.icons, Osc99IconSupport::Supported);
        assert_eq!(features.buttons, Osc99ButtonSupport::Unsupported);
    }

    #[test]
    fn system_on_linux_without_actions_drops_report_focus_and_buttons() {
        assert_eq!(
            combine(
                NotificationRouting::System,
                NotifyPlatform::LinuxBsd,
                body_only_daemon()
            ),
            Osc99Support::Supported(Osc99Features {
                activation_report: Osc99ActivationReport::NotReported,
                close_events: Osc99CloseEvents::Reported,
                activation_focus: Osc99FocusSupport::Unsupported,
                auto_expiry: Osc99AutoExpiry::Supported,
                urgency: Osc99UrgencySupport::Supported,
                sound_names: Osc99SoundNames::SystemAndSilent,
                body: Osc99BodySupport::Supported,
                buttons: Osc99ButtonSupport::Unsupported,
                icons: Osc99IconSupport::Supported,
            })
        );
    }

    #[test]
    fn system_on_linux_without_body_drops_the_body() {
        let daemon = LinuxDaemon::Available(DaemonCapabilities {
            body: DaemonSupport::Unsupported,
            ..DaemonCapabilities::ASSUMED
        });
        let Some(features) = system_leg(NotifyPlatform::LinuxBsd, daemon) else {
            panic!("expected a system leg");
        };
        assert_eq!(features.body, Osc99BodySupport::Unsupported);
        assert_eq!(features.buttons, Osc99ButtonSupport::Supported);
    }

    #[test]
    fn standard_sound_names_need_the_daemon_sound_capability() {
        let sound_names = |daemon| {
            system_leg(NotifyPlatform::LinuxBsd, daemon).map(|features| features.sound_names)
        };
        assert_eq!(sound_names(full_daemon()), Some(Osc99SoundNames::Standard));
        assert_eq!(
            sound_names(assumed_daemon()),
            Some(Osc99SoundNames::SystemAndSilent)
        );
    }

    #[test]
    fn linux_without_a_daemon_has_no_system_leg() {
        assert_eq!(
            system_leg(NotifyPlatform::LinuxBsd, LinuxDaemon::Unavailable),
            None
        );
        assert_eq!(
            combine(
                NotificationRouting::System,
                NotifyPlatform::LinuxBsd,
                LinuxDaemon::Unavailable
            ),
            Osc99Support::Unsupported
        );
    }

    #[test]
    fn both_on_linux_without_a_daemon_is_the_toast_leg() {
        assert_eq!(
            combine(
                NotificationRouting::Both,
                NotifyPlatform::LinuxBsd,
                LinuxDaemon::Unavailable
            ),
            Osc99Support::Supported(toast_leg())
        );
    }

    #[test]
    fn system_when_unfocused_on_linux_without_a_daemon_is_the_toast_leg() {
        // The routing falls back to the toast at every focus state, as `Both`
        // does, so the toast leg's features are what is advertised.
        assert_eq!(
            combine(
                NotificationRouting::SystemWhenUnfocused,
                NotifyPlatform::LinuxBsd,
                LinuxDaemon::Unavailable
            ),
            Osc99Support::Supported(toast_leg())
        );
    }

    #[test]
    fn union_and_intersection_are_field_by_field() {
        let toast = toast_leg();
        let none = no_features();
        // Union with nothing is identity; intersection with nothing is nothing.
        assert_eq!(union(toast, none), toast);
        assert_eq!(union(none, toast), toast);
        assert_eq!(intersection(toast, none), none);
        assert_eq!(intersection(none, toast), none);
        // Both are idempotent.
        assert_eq!(union(toast, toast), toast);
        assert_eq!(intersection(toast, toast), toast);
    }

    #[test]
    fn sound_names_are_standard_in_a_union_if_either_and_in_an_intersection_only_if_both() {
        let standard = Osc99Features {
            sound_names: Osc99SoundNames::Standard,
            ..toast_leg()
        };
        let plain = toast_leg();
        assert_eq!(
            union(standard, plain).sound_names,
            Osc99SoundNames::Standard
        );
        assert_eq!(
            union(plain, standard).sound_names,
            Osc99SoundNames::Standard
        );
        assert_eq!(
            union(plain, plain).sound_names,
            Osc99SoundNames::SystemAndSilent
        );
        assert_eq!(
            intersection(standard, plain).sound_names,
            Osc99SoundNames::SystemAndSilent
        );
        assert_eq!(
            intersection(standard, standard).sound_names,
            Osc99SoundNames::Standard
        );
    }
    // ── Daemon state changes ──────────────────────────────

    /// A daemon reply that differs from [`DaemonCapabilities::ASSUMED`]
    /// only in lacking `actions`.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn no_actions_caps() -> DaemonCapabilities {
        DaemonCapabilities {
            actions: DaemonSupport::Unsupported,
            ..DaemonCapabilities::ASSUMED
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn daemon_change_is_invisible_when_osc_99_is_off_or_toast_only() {
        let mut switched_off = config_with(NotificationRouting::System);
        switched_off.notifications.enabled = false;
        let mut osc_99_off = config_with(NotificationRouting::System);
        osc_99_off.notifications.osc_99 = false;
        for config in [
            config_with(NotificationRouting::Toast),
            config_with(NotificationRouting::Disabled),
            switched_off,
            osc_99_off,
        ] {
            for old in all_daemons() {
                for new in all_daemons() {
                    assert_eq!(
                        daemon_state_change(&config, old, new),
                        None,
                        "{:?}: {old:?} -> {new:?}",
                        config.notifications.routing_osc99
                    );
                }
            }
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn an_unchanged_daemon_changes_nothing() {
        for routing in ALL_ROUTINGS {
            for daemon in all_daemons() {
                assert_eq!(
                    daemon_state_change(&config_with(routing), daemon, daemon),
                    None,
                    "{routing:?}, {daemon:?}"
                );
            }
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_capability_reply_matching_the_assumption_changes_nothing() {
        for routing in ALL_ROUTINGS {
            assert_eq!(
                daemon_state_change(&config_with(routing), assumed_daemon(), assumed_daemon()),
                None,
                "{routing:?}"
            );
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_reply_differing_only_in_unadvertised_capabilities_changes_nothing() {
        // `body-markup` only decides whether the service escapes the body; it
        // is not a feature the `p=?` reply carries.
        let markup_less = LinuxDaemon::Available(DaemonCapabilities {
            body_markup: DaemonSupport::Unsupported,
            ..DaemonCapabilities::ASSUMED
        });
        for routing in ALL_ROUTINGS {
            assert_eq!(
                daemon_state_change(&config_with(routing), assumed_daemon(), markup_less),
                None,
                "{routing:?}"
            );
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn system_routing_without_actions_drops_report_focus_and_buttons() {
        let config = config_with(NotificationRouting::System);
        let reply = LinuxDaemon::Available(no_actions_caps());
        let Some(HostCapabilities {
            osc99: Osc99Support::Supported(features),
            ..
        }) = daemon_state_change(&config, assumed_daemon(), reply)
        else {
            panic!("a reply without actions must change a System-routed pane's capabilities");
        };
        assert_eq!(
            features.activation_report,
            Osc99ActivationReport::NotReported
        );
        assert_eq!(features.activation_focus, Osc99FocusSupport::Unsupported);
        assert_eq!(features.buttons, Osc99ButtonSupport::Unsupported);
        // Everything the daemon still offers stays.
        assert_eq!(features.close_events, Osc99CloseEvents::Reported);
        assert_eq!(features.body, Osc99BodySupport::Supported);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn system_routing_with_the_bus_down_is_unsupported() {
        let config = config_with(NotificationRouting::System);
        assert_eq!(
            daemon_state_change(&config, assumed_daemon(), LinuxDaemon::Unavailable),
            Some(default_config_capabilities_with(Osc99Support::Unsupported))
        );
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn both_routing_with_the_bus_down_is_the_toast_leg_only() {
        let config = config_with(NotificationRouting::Both);
        assert_eq!(
            daemon_state_change(&config, full_daemon(), LinuxDaemon::Unavailable),
            Some(default_config_capabilities_with(Osc99Support::Supported(
                toast_leg()
            )))
        );
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn system_when_unfocused_with_the_bus_down_is_the_toast_leg() {
        let config = config_with(NotificationRouting::SystemWhenUnfocused);
        // A daemon without `actions` advertises less than the toast leg, so
        // losing it (the toast then shows at every focus state) is a change.
        assert_eq!(
            daemon_state_change(&config, body_only_daemon(), LinuxDaemon::Unavailable),
            Some(default_config_capabilities_with(Osc99Support::Supported(
                toast_leg()
            )))
        );
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn the_bus_coming_back_restores_the_capabilities() {
        let config = config_with(NotificationRouting::System);
        assert_eq!(
            daemon_state_change(&config, LinuxDaemon::Unavailable, assumed_daemon()),
            Some(host_capabilities(&config, assumed_daemon()))
        );
    }

    #[test]
    fn a_daemon_change_never_alters_the_macos_and_windows_rows() {
        // `daemon_state_change` is `host_capabilities` before and after, and
        // `host_capabilities` follows `combine`, which ignores the daemon off
        // Linux/BSD, so no change can ever be reported there.
        for platform in [NotifyPlatform::MacOs, NotifyPlatform::Windows] {
            for routing in ALL_ROUTINGS {
                for old in all_daemons() {
                    for new in all_daemons() {
                        assert_eq!(
                            combine(routing, platform, old),
                            combine(routing, platform, new),
                            "{routing:?} on {platform:?}: {old:?} -> {new:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_system_leg_is_wanted_only_when_osc_99_is_on_and_routing_uses_it() {
        for routing in ALL_ROUTINGS {
            let expected = matches!(
                routing,
                NotificationRouting::System
                    | NotificationRouting::Both
                    | NotificationRouting::SystemWhenUnfocused
            );
            assert_eq!(
                osc99_may_use_system_leg(&config_with(routing)),
                expected,
                "{routing:?}"
            );
            let mut switched_off = config_with(routing);
            switched_off.notifications.enabled = false;
            assert!(!osc99_may_use_system_leg(&switched_off), "{routing:?}");
            let mut osc_99_off = config_with(routing);
            osc_99_off.notifications.osc_99 = false;
            assert!(!osc99_may_use_system_leg(&osc_99_off), "{routing:?}");
        }
        assert!(!osc99_may_use_system_leg(&Config::default()));
    }

    #[test]
    fn the_system_leg_of_a_routing_is_every_variant_but_toast_and_disabled() {
        for routing in ALL_ROUTINGS {
            assert_eq!(
                routing_has_system_leg(routing),
                !matches!(
                    routing,
                    NotificationRouting::Toast | NotificationRouting::Disabled
                ),
                "{routing:?}"
            );
        }
    }

    /// A `[notifications]` config with every routing toast-only, so a test
    /// turns on exactly the categories it is about.
    fn toast_only_notifications() -> NotificationsConfig {
        NotificationsConfig {
            enabled: true,
            routing_osc_text: NotificationRouting::Toast,
            routing_command_finished: NotificationRouting::Toast,
            routing_error: NotificationRouting::Toast,
            routing_program_blocked: NotificationRouting::Toast,
            routing_program_done: NotificationRouting::Toast,
            routing_program_error: NotificationRouting::Toast,
            ..NotificationsConfig::default()
        }
    }

    #[test]
    fn a_program_status_routing_alone_starts_the_service_when_enabled() {
        type Setter = fn(&mut NotificationsConfig, NotificationRouting);
        let setters: [Setter; 3] = [
            |config, routing| config.routing_program_blocked = routing,
            |config, routing| config.routing_program_done = routing,
            |config, routing| config.routing_program_error = routing,
        ];
        for set in setters {
            let mut config = all_toast_config();
            assert!(!notification_service_wanted(&config));
            set(&mut config.notifications, NotificationRouting::System);
            assert!(plain_notifications_may_use_system_leg(
                &config.notifications,
                PlainNotifyEntry::Routed
            ));
            assert!(notification_service_wanted(&config));
            // The test button's sample is OSC text and reads none of them.
            assert!(!plain_notifications_may_use_system_leg(
                &config.notifications,
                PlainNotifyEntry::SettingsTest
            ));

            config.notifications.enabled = false;
            assert!(!plain_notifications_may_use_system_leg(
                &config.notifications,
                PlainNotifyEntry::Routed
            ));
            assert!(!notification_service_wanted(&config));
        }
    }

    #[test]
    fn routed_plain_notifications_need_the_master_switch_and_a_system_routing() {
        assert!(!plain_notifications_may_use_system_leg(
            &toast_only_notifications(),
            PlainNotifyEntry::Routed
        ));
        for routing in ALL_ROUTINGS {
            let expected = routing_has_system_leg(routing);
            for category in 0..6 {
                let mut config = toast_only_notifications();
                match category {
                    0 => config.routing_osc_text = routing,
                    1 => config.routing_command_finished = routing,
                    2 => config.routing_error = routing,
                    3 => config.routing_program_blocked = routing,
                    4 => config.routing_program_done = routing,
                    _ => config.routing_program_error = routing,
                }
                assert_eq!(
                    plain_notifications_may_use_system_leg(&config, PlainNotifyEntry::Routed),
                    expected,
                    "category {category}: {routing:?}"
                );
                config.enabled = false;
                assert!(
                    !plain_notifications_may_use_system_leg(&config, PlainNotifyEntry::Routed),
                    "the master switch is off: category {category}: {routing:?}"
                );
            }
        }
    }

    #[test]
    fn the_test_button_ignores_the_master_switch_and_reads_only_the_osc_text_routing() {
        for routing in ALL_ROUTINGS {
            for enabled in [true, false] {
                let mut config = toast_only_notifications();
                config.enabled = enabled;
                config.routing_osc_text = routing;
                assert_eq!(
                    plain_notifications_may_use_system_leg(&config, PlainNotifyEntry::SettingsTest),
                    routing_has_system_leg(routing),
                    "{routing:?}, enabled = {enabled}"
                );
            }
            // The other categories do not matter to the sample request.
            let mut config = toast_only_notifications();
            config.routing_command_finished = routing;
            config.routing_error = routing;
            assert!(
                !plain_notifications_may_use_system_leg(&config, PlainNotifyEntry::SettingsTest),
                "{routing:?}"
            );
        }
    }

    /// A config with notifications on and every routing toast-only, OSC 99
    /// included, so a test turns on exactly the legs it is about.
    fn all_toast_config() -> Config {
        Config {
            notifications: NotificationsConfig {
                osc_99: true,
                routing_osc99: NotificationRouting::Toast,
                ..toast_only_notifications()
            },
            ..Config::default()
        }
    }

    #[test]
    fn the_service_is_wanted_when_any_routed_notification_can_use_the_system_leg() {
        assert!(!notification_service_wanted(&Config::default()));
        assert!(!notification_service_wanted(&all_toast_config()));

        // OSC 99 is off, but the error category can show a system notification.
        let mut osc_99_off = all_toast_config();
        osc_99_off.notifications.osc_99 = false;
        osc_99_off.notifications.routing_osc99 = NotificationRouting::Toast;
        osc_99_off.notifications.routing_error = NotificationRouting::System;
        assert!(notification_service_wanted(&osc_99_off));

        // OSC 99 is toast-only, but OSC 9 / 777 text can show a system one.
        let mut osc_text = all_toast_config();
        osc_text.notifications.routing_osc_text = NotificationRouting::System;
        assert!(notification_service_wanted(&osc_text));

        // Only OSC 99 uses the system leg.
        let mut osc_99_alone = all_toast_config();
        osc_99_alone.notifications.routing_osc99 = NotificationRouting::System;
        assert!(notification_service_wanted(&osc_99_alone));

        // The master switch off silences every one of them.
        for mut config in [osc_99_off, osc_text, osc_99_alone] {
            config.notifications.enabled = false;
            assert!(!notification_service_wanted(&config));
        }
        let everything_system = Config {
            notifications: NotificationsConfig {
                enabled: false,
                osc_99: true,
                routing_osc99: NotificationRouting::System,
                routing_osc_text: NotificationRouting::System,
                routing_command_finished: NotificationRouting::System,
                routing_error: NotificationRouting::System,
                ..NotificationsConfig::default()
            },
            ..Config::default()
        };
        assert!(!notification_service_wanted(&everything_system));
    }

    #[test]
    fn the_service_demand_is_wanted_exactly_when_the_service_is_wanted() {
        let mut osc_text_system = all_toast_config();
        osc_text_system.notifications.routing_osc_text = NotificationRouting::System;
        let mut osc_99_system = all_toast_config();
        osc_99_system.notifications.routing_osc99 = NotificationRouting::System;
        let mut switched_off = osc_99_system.clone();
        switched_off.notifications.enabled = false;

        for (config, demand) in [
            (Config::default(), ServiceDemand::NotWanted),
            (all_toast_config(), ServiceDemand::NotWanted),
            (switched_off, ServiceDemand::NotWanted),
            (osc_text_system, ServiceDemand::Wanted),
            (osc_99_system, ServiceDemand::Wanted),
        ] {
            assert_eq!(
                notification_service_demand(&config),
                demand,
                "{:?}",
                config.notifications
            );
            assert_eq!(
                notification_service_demand(&config) == ServiceDemand::Wanted,
                notification_service_wanted(&config)
            );
        }
    }

    #[test]
    fn the_plain_demand_is_wanted_exactly_when_the_plain_gate_is_open() {
        let toast_only = toast_only_notifications();
        let mut osc_text_system = toast_only_notifications();
        osc_text_system.routing_osc_text = NotificationRouting::System;
        let mut error_system = toast_only_notifications();
        error_system.routing_error = NotificationRouting::Both;
        let mut switched_off = osc_text_system.clone();
        switched_off.enabled = false;

        // (config, entry, wanted)
        for (config, entry, wanted) in [
            (&toast_only, PlainNotifyEntry::Routed, false),
            (&toast_only, PlainNotifyEntry::SettingsTest, false),
            (&osc_text_system, PlainNotifyEntry::Routed, true),
            (&osc_text_system, PlainNotifyEntry::SettingsTest, true),
            (&error_system, PlainNotifyEntry::Routed, true),
            // Only OSC text matters to the Test button.
            (&error_system, PlainNotifyEntry::SettingsTest, false),
            // The master switch gates the routed path and not the Test button.
            (&switched_off, PlainNotifyEntry::Routed, false),
            (&switched_off, PlainNotifyEntry::SettingsTest, true),
        ] {
            let expected = if wanted {
                ServiceDemand::Wanted
            } else {
                ServiceDemand::NotWanted
            };
            assert_eq!(
                plain_notification_demand(config, entry),
                expected,
                "{entry:?}, {config:?}"
            );
            assert_eq!(
                plain_notification_demand(config, entry) == ServiceDemand::Wanted,
                plain_notifications_may_use_system_leg(config, entry)
            );
        }
    }

    // ── End to end through a pane's handler ───────────────

    /// A pane's terminal state seeded with `capabilities`, and its PTY write
    /// receiver.
    fn pane_state(
        capabilities: HostCapabilities,
    ) -> (TerminalState, crossbeam_channel::Receiver<PtyWrite>) {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut state = TerminalState::new(tx, None);
        state.handler.set_host_capabilities(capabilities);
        (state, rx)
    }

    /// What the pane writes to the PTY after a `p=?` query.
    fn query(state: &mut TerminalState, rx: &crossbeam_channel::Receiver<PtyWrite>) -> String {
        state.handle_incoming_data(b"\x1b]99;i=q:p=?;\x1b\\");
        let mut bytes = Vec::new();
        while let Ok(message) = rx.try_recv() {
            if let PtyWrite::Write(written) = message {
                bytes.extend_from_slice(&written);
            }
        }
        String::from_utf8(bytes).unwrap()
    }

    /// The Linux/BSD capabilities of `routing` with `daemon`, on any host.
    fn linux_capabilities(routing: NotificationRouting, daemon: LinuxDaemon) -> HostCapabilities {
        HostCapabilities {
            osc99: combine(routing, NotifyPlatform::LinuxBsd, daemon),
            ..HostCapabilities::default()
        }
    }

    #[test]
    fn a_reply_without_actions_removes_a_and_buttons_from_the_next_query() {
        let routing = NotificationRouting::System;
        let (mut state, rx) = pane_state(linux_capabilities(routing, assumed_daemon()));

        assert_eq!(
            query(&mut state, &rx),
            "\x1b]99;i=q:p=?;a=focus,report:o=always,unfocused,invisible:u=0,1,2:\
             p=title,body,?,close,icon,alive,buttons:c=1:w=1:s=system,silent\x1b\\",
            "before the daemon answers, the assumed capabilities are advertised"
        );

        // The daemon answers without `actions`; the pane gets the recomputed
        // capabilities exactly as `InputEvent::HostCapabilitiesChange` delivers
        // them (the PTY thread calls `set_host_capabilities`).
        state
            .handler
            .set_host_capabilities(linux_capabilities(routing, body_only_daemon()));

        assert_eq!(
            query(&mut state, &rx),
            "\x1b]99;i=q:p=?;o=always,unfocused,invisible:u=0,1,2:\
             p=title,body,?,close,icon,alive:c=1:w=1:s=system,silent\x1b\\"
        );
    }

    #[test]
    fn an_unavailable_bus_makes_a_system_routed_pane_answer_no_query() {
        let routing = NotificationRouting::System;
        let (mut state, rx) = pane_state(linux_capabilities(routing, assumed_daemon()));
        assert!(!query(&mut state, &rx).is_empty(), "sanity: it answered");

        state
            .handler
            .set_host_capabilities(linux_capabilities(routing, LinuxDaemon::Unavailable));

        assert_eq!(query(&mut state, &rx), "");
    }

    #[test]
    fn an_unavailable_bus_makes_a_both_routed_pane_advertise_the_toast_leg_only() {
        let routing = NotificationRouting::Both;
        let (mut state, rx) = pane_state(linux_capabilities(routing, full_daemon()));
        assert!(
            query(&mut state, &rx).contains("icon"),
            "sanity: the system leg's icons were advertised"
        );

        state
            .handler
            .set_host_capabilities(linux_capabilities(routing, LinuxDaemon::Unavailable));

        // The toast leg: focus and report, buttons, no icons, `system`/`silent`
        // sounds only.
        assert_eq!(
            query(&mut state, &rx),
            "\x1b]99;i=q:p=?;a=focus,report:o=always,unfocused,invisible:u=0,1,2:\
             p=title,body,?,close,alive,buttons:c=1:w=1:s=system,silent\x1b\\"
        );
    }

    // ── Broadcast to every pane, in-flight window included ──────────────

    /// The `HostCapabilitiesChange` payloads waiting on `rx`.
    fn received(rx: &Receiver<InputEvent>) -> Vec<HostCapabilities> {
        let mut out = Vec::new();
        while let Ok(event) = rx.try_recv() {
            match event {
                InputEvent::HostCapabilitiesChange(caps) => out.push(caps),
                other => panic!("unexpected event {other:?}"),
            }
        }
        out
    }

    #[test]
    fn broadcast_reaches_every_pane_of_every_window_and_the_in_flight_window() {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (in_map_a, rxs_a) = window_of(&mut ids, 2);
        let (in_map_b, rxs_b) = window_of(&mut ids, 1);
        let (in_flight, rxs_flight) = window_of(&mut ids, 3);
        let capabilities = HostCapabilities {
            osc99: Osc99Support::Supported(toast_leg()),
            ..HostCapabilities::default()
        };

        send_host_capabilities([&in_map_a, &in_map_b], Some(&in_flight), capabilities);

        for rx in rxs_a.iter().chain(&rxs_b).chain(&rxs_flight) {
            assert_eq!(received(rx), vec![capabilities], "exactly one event");
        }
    }

    #[test]
    fn broadcast_without_an_in_flight_window_reaches_only_the_windows_given() {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (in_map, rxs) = window_of(&mut ids, 2);
        let (_untouched, untouched_rxs) = window_of(&mut ids, 1);
        let capabilities = HostCapabilities::default();

        send_host_capabilities([&in_map], None, capabilities);

        for rx in &rxs {
            assert_eq!(received(rx), vec![capabilities]);
        }
        for rx in &untouched_rxs {
            assert_eq!(received(rx), Vec::<HostCapabilities>::new());
        }
    }

    /// The configs a settings change moves between: OSC 99 routed to the toast,
    /// then disabled (a capability change on every platform).
    fn changed_config_pair() -> (Config, Config) {
        (
            config_with(NotificationRouting::Toast),
            config_with(NotificationRouting::Disabled),
        )
    }

    #[test]
    fn an_unchanged_config_is_not_a_capability_change() {
        for routing in ALL_ROUTINGS {
            for daemon in all_daemons() {
                let config = config_with(routing);
                assert_eq!(
                    config_change(&config, &config.clone(), daemon),
                    None,
                    "{routing:?}, {daemon:?}"
                );
            }
        }
        assert_eq!(
            config_change(
                &Config::default(),
                &Config::default(),
                LinuxDaemon::assumed()
            ),
            None
        );
    }

    #[test]
    fn a_routing_change_is_a_capability_change_carrying_the_new_value() {
        let (old, new) = changed_config_pair();
        let daemon = LinuxDaemon::assumed();
        assert_eq!(
            config_change(&old, &new, daemon),
            Some(host_capabilities(&new, daemon))
        );
        assert_eq!(
            config_change(&new, &old, daemon),
            Some(host_capabilities(&old, daemon))
        );
    }

    #[test]
    fn toggling_a_capability_switch_is_a_capability_change() {
        let daemon = LinuxDaemon::assumed();
        let on = config_with(NotificationRouting::Toast);
        let mut master_off = on.clone();
        master_off.notifications.enabled = false;
        let mut osc_99_off = on.clone();
        osc_99_off.notifications.osc_99 = false;
        let mut file_transfer = on.clone();
        file_transfer.security.allow_kitty_file_transfer = KittyFileTransmissionPolicy::Allow;
        for changed in [master_off, osc_99_off, file_transfer] {
            assert_eq!(
                config_change(&on, &changed, daemon),
                Some(host_capabilities(&changed, daemon))
            );
        }
    }

    #[test]
    fn fields_host_capabilities_does_not_read_are_not_a_capability_change() {
        let daemon = LinuxDaemon::assumed();
        let old = config_with(NotificationRouting::Both);
        let mut new = old.clone();
        new.notifications.routing_osc_text = NotificationRouting::System;
        new.notifications.routing_command_finished = NotificationRouting::System;
        new.notifications.routing_error = NotificationRouting::Disabled;
        new.font.size += 2.0;
        new.cursor.blink = !old.cursor.blink;
        assert_eq!(config_change(&old, &new, daemon), None);

        // A routing change while OSC 99 is off resolves to Unsupported both
        // ways, so it changes nothing either.
        let mut off_old = config_with(NotificationRouting::Toast);
        off_old.notifications.osc_99 = false;
        let mut off_new = off_old.clone();
        off_new.notifications.routing_osc99 = NotificationRouting::Disabled;
        assert_eq!(config_change(&off_old, &off_new, daemon), None);
    }

    #[test]
    fn a_routing_change_sends_one_event_to_every_pane() {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (in_map, rxs_map) = window_of(&mut ids, 2);
        let (in_flight, rxs_flight) = window_of(&mut ids, 2);
        let (old, new) = changed_config_pair();
        let daemon = LinuxDaemon::assumed();

        broadcast_config_change([&in_map], Some(&in_flight), &old, &new, daemon);

        let expected = vec![host_capabilities(&new, daemon)];
        for rx in rxs_map.iter().chain(&rxs_flight) {
            assert_eq!(received(rx), expected);
        }
    }

    #[test]
    fn an_unchanged_config_and_a_non_capability_change_send_no_events() {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (in_map, rxs_map) = window_of(&mut ids, 2);
        let (in_flight, rxs_flight) = window_of(&mut ids, 1);
        let daemon = LinuxDaemon::assumed();
        let old = config_with(NotificationRouting::Both);
        let mut font_only = old.clone();
        font_only.font.size += 2.0;
        font_only.notifications.routing_error = NotificationRouting::Disabled;

        broadcast_config_change([&in_map], Some(&in_flight), &old, &old.clone(), daemon);
        broadcast_config_change([&in_map], Some(&in_flight), &old, &font_only, daemon);

        for rx in rxs_map.iter().chain(&rxs_flight) {
            assert_eq!(received(rx), Vec::<HostCapabilities>::new());
        }
    }

    // ── File-transfer policy and bypass password ─────────────────────────

    #[test]
    fn file_transfer_policy_is_refused_by_default() {
        assert_eq!(
            host_capabilities(&Config::default(), LinuxDaemon::assumed()).file_transfer,
            FileTransferPolicy::Refused
        );
    }

    #[test]
    fn file_transfer_policy_follows_the_security_key_both_ways() {
        for daemon in all_daemons() {
            let mut config = Config::default();
            config.security.kitty_file_transfer = KittyFileTransferPolicy::Ask;
            assert_eq!(
                host_capabilities(&config, daemon).file_transfer,
                FileTransferPolicy::Ask,
                "{daemon:?}"
            );
            config.security.kitty_file_transfer = KittyFileTransferPolicy::Off;
            assert_eq!(
                host_capabilities(&config, daemon).file_transfer,
                FileTransferPolicy::Refused,
                "{daemon:?}"
            );
        }
    }

    #[test]
    fn file_transfer_policy_and_graphics_file_media_are_independent() {
        let daemon = LinuxDaemon::assumed();
        let mut ask_only = Config::default();
        ask_only.security.kitty_file_transfer = KittyFileTransferPolicy::Ask;
        let caps = host_capabilities(&ask_only, daemon);
        assert_eq!(caps.file_transfer, FileTransferPolicy::Ask);
        assert_eq!(caps.kitty_file_transmission, KittyFileTransmission::Ask);

        let mut media_only = Config::default();
        media_only.security.allow_kitty_file_transfer = KittyFileTransmissionPolicy::Allow;
        let caps = host_capabilities(&media_only, daemon);
        assert_eq!(caps.file_transfer, FileTransferPolicy::Refused);
        assert_eq!(caps.kitty_file_transmission, KittyFileTransmission::Allowed);
    }

    #[test]
    fn toggling_the_file_transfer_policy_is_a_host_capabilities_change() {
        let daemon = LinuxDaemon::assumed();
        let mut ask = Config::default();
        ask.security.kitty_file_transfer = KittyFileTransferPolicy::Ask;
        assert_eq!(
            config_change(&Config::default(), &ask, daemon),
            Some(host_capabilities(&ask, daemon))
        );
        assert_eq!(
            config_change(&ask, &Config::default(), daemon),
            Some(host_capabilities(&Config::default(), daemon))
        );
    }

    fn config_with_password(password: Option<&str>) -> Config {
        let mut config = Config::default();
        config.security.kitty_file_transfer_password =
            password.and_then(|text| FileTransferPassword::new(text.to_owned()));
        config
    }

    #[test]
    fn password_change_is_reported_only_when_the_password_differs() {
        let none = config_with_password(None);
        let first = config_with_password(Some("one"));
        let second = config_with_password(Some("two"));

        let set = |config: &Config| {
            config
                .security
                .kitty_file_transfer_password
                .clone()
                .map(FileTransferPasswordChange::Set)
                .expect("test config has a password")
        };

        assert_eq!(
            file_transfer_password_change(&none, &none.clone()),
            FileTransferPasswordChange::Unchanged
        );
        assert_eq!(
            file_transfer_password_change(&first, &first.clone()),
            FileTransferPasswordChange::Unchanged
        );
        assert_eq!(file_transfer_password_change(&none, &first), set(&first));
        assert_eq!(file_transfer_password_change(&first, &second), set(&second));
        assert_eq!(
            file_transfer_password_change(&first, &none),
            FileTransferPasswordChange::Cleared
        );
    }

    /// The bypass-password events waiting on `rx`, as the password text.
    fn received_passwords(rx: &Receiver<InputEvent>) -> Vec<Option<String>> {
        let mut out = Vec::new();
        while let Ok(event) = rx.try_recv() {
            match event {
                InputEvent::FileTransferBypassChange(password) => {
                    out.push(password.map(|p| p.expose().to_owned()));
                }
                other => panic!("unexpected event {other:?}"),
            }
        }
        out
    }

    #[test]
    fn a_password_change_reaches_every_pane_including_the_in_flight_window() {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (in_map, rxs_map) = window_of(&mut ids, 2);
        let (in_flight, rxs_flight) = window_of(&mut ids, 2);
        let old = config_with_password(None);
        let new = config_with_password(Some("fresh"));

        broadcast_config_file_transfer_password([&in_map], Some(&in_flight), &old, &new);

        for rx in rxs_map.iter().chain(&rxs_flight) {
            assert_eq!(received_passwords(rx), vec![Some("fresh".to_owned())]);
        }
    }

    #[test]
    fn an_unchanged_password_sends_nothing() {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (in_map, rxs) = window_of(&mut ids, 2);
        let old = config_with_password(Some("same"));
        let mut new = old.clone();
        new.font.size += 2.0;

        broadcast_config_file_transfer_password([&in_map], None, &old, &new);

        for rx in &rxs {
            assert_eq!(received_passwords(rx), Vec::<Option<String>>::new());
        }
    }

    #[test]
    fn a_cleared_password_is_sent_as_none() {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (in_map, rxs) = window_of(&mut ids, 1);

        broadcast_config_file_transfer_password(
            [&in_map],
            None,
            &config_with_password(Some("old")),
            &config_with_password(None),
        );

        for rx in &rxs {
            assert_eq!(received_passwords(rx), vec![None]);
        }
    }

    #[test]
    fn a_combined_policy_and_password_change_sends_the_password_first() {
        use freminal_common::config::KittyFileTransferPolicy;

        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (in_map, rxs_map) = window_of(&mut ids, 1);
        let (in_flight, rxs_flight) = window_of(&mut ids, 1);
        let mut old = config_with_password(Some("old"));
        old.security.kitty_file_transfer = KittyFileTransferPolicy::Off;
        let mut new = config_with_password(None);
        new.security.kitty_file_transfer = KittyFileTransferPolicy::Ask;

        broadcast_config_changes(
            [&in_map],
            Some(&in_flight),
            &old,
            &new,
            LinuxDaemon::assumed(),
            ClipboardBackend::default(),
        );

        for rx in rxs_map.iter().chain(&rxs_flight) {
            let events: Vec<InputEvent> = rx.try_iter().collect();
            assert!(
                matches!(
                    events.as_slice(),
                    [
                        InputEvent::FileTransferBypassChange(None),
                        InputEvent::HostCapabilitiesChange(_)
                    ]
                ),
                "the password goes first, then the policy: {events:?}"
            );
        }
    }

    #[test]
    fn broadcast_survives_a_pane_whose_pty_thread_is_gone() {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (dead, dead_rxs) = window_of(&mut ids, 1);
        let (alive, alive_rxs) = window_of(&mut ids, 1);
        drop(dead_rxs);
        let capabilities = HostCapabilities::default();

        send_host_capabilities([&dead, &alive], None, capabilities);

        assert_eq!(received(&alive_rxs[0]), vec![capabilities]);
    }
}
