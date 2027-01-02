//! The close-guard prompt.
//!
//! Closing a pane, tab or window while a shell in it has a running foreground
//! command, loading a layout over a window's tabs while one does, or closing a
//! window that owns a Settings modal with unsaved edits, asks first. The
//! prompt lists what is running and offers Cancel or to go ahead. `Escape`
//! cancels; `Ctrl+Enter` confirms (a deliberately awkward chord so it is not
//! pressed by reflex).

use std::time::Duration;

use crate::gui::close_guard::{CloseScope, RunningCommandInfo};

/// The widest the prompt body may grow.
pub(super) const MAX_WIDTH: f32 = 480.0;

/// A close action suspended while the prompt is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::gui) struct ClosePrompt {
    /// The scope being closed.
    pub scope: CloseScope,
    /// Panes (and their commands) blocking the close, for the prompt's list.
    pub running: Vec<RunningCommandInfo>,
}

impl ClosePrompt {
    /// The window title, specific to the scope.
    pub(super) const fn title(&self) -> &'static str {
        title(&self.scope)
    }

    /// The label of the confirm button, specific to the scope.
    pub(super) const fn confirm_label(&self) -> &'static str {
        confirm_label(&self.scope)
    }

    /// Draw the prompt's body: the banner and the list of running entries.
    pub(super) fn body(&self, ui: &mut egui::Ui) {
        ui.label(banner(&self.scope, self.running.len()));
        ui.add_space(8.0);

        egui::ScrollArea::vertical()
            .max_height(180.0)
            .show(ui, |ui| {
                for info in &self.running {
                    ui.label(format_running_entry(info));
                }
            });
    }

    /// Draw the key hint below the button row.
    pub(super) fn footer(&self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.colored_label(ui.visuals().weak_text_color(), key_hint(&self.scope));
    }
}

/// The window title for the close-guard prompt, specific to `scope`.
const fn title(scope: &CloseScope) -> &'static str {
    match scope {
        CloseScope::WindowUnsavedSettings => "Close — Unsaved Settings",
        CloseScope::Pane(_)
        | CloseScope::Tab(_)
        | CloseScope::Group { .. }
        | CloseScope::Window => "Close — Running Commands",
        CloseScope::LoadLayout(_) => "Load Layout — Running Commands",
    }
}

/// The label of the confirm button for `scope`.
const fn confirm_label(scope: &CloseScope) -> &'static str {
    match scope {
        CloseScope::Pane(_)
        | CloseScope::Tab(_)
        | CloseScope::Group { .. }
        | CloseScope::Window
        | CloseScope::WindowUnsavedSettings => "Force Close",
        CloseScope::LoadLayout(_) => "Load Anyway",
    }
}

/// The key hint for `scope`.
const fn key_hint(scope: &CloseScope) -> &'static str {
    match scope {
        CloseScope::Pane(_)
        | CloseScope::Tab(_)
        | CloseScope::Group { .. }
        | CloseScope::Window
        | CloseScope::WindowUnsavedSettings => "Esc to cancel · Ctrl+Enter to force close",
        CloseScope::LoadLayout(_) => "Esc to cancel · Ctrl+Enter to load the layout",
    }
}

/// The banner message for the close-guard prompt, specific to `scope`.
///
/// `running_count` is only meaningful for the running-command scopes, which
/// are all but `WindowUnsavedSettings` — that guard has nothing to list, just
/// the unsaved-edits warning.
fn banner(scope: &CloseScope, running_count: usize) -> String {
    if matches!(scope, CloseScope::WindowUnsavedSettings) {
        return "Closing this window also closes Settings and discards any unsaved changes."
            .to_owned();
    }
    let running = format!(
        "{running_count} pane{} {} a running command.",
        if running_count == 1 { "" } else { "s" },
        if running_count == 1 { "has" } else { "have" },
    );
    if let CloseScope::LoadLayout(request) = scope {
        return format!(
            "Loading the layout “{}” closes every tab in this window. {running} Load it anyway?",
            request.name
        );
    }
    let question = format!("{running} Close anyway?");
    if let CloseScope::Group { tabs, .. } = scope {
        let tab_count = tabs.len();
        return format!(
            "Closing this group closes {tab_count} tab{}. {question}",
            if tab_count == 1 { "" } else { "s" },
        );
    }
    question
}

/// Format one running-command entry for the prompt's list:
/// `"<tab name> · <command> (<elapsed>)"`.
fn format_running_entry(info: &RunningCommandInfo) -> String {
    let elapsed = info
        .elapsed
        .map_or_else(|| "running".to_owned(), format_elapsed);
    format!("{} · {} ({elapsed})", info.tab_name, info.command)
}

/// Format a duration as a compact `"3s"` / `"2m15s"` / `"1h3m"` label.
fn format_elapsed(d: Duration) -> String {
    let secs = d.as_secs();
    if secs < 60 {
        return format!("{secs}s");
    }
    if secs < 3600 {
        let (m, s) = (secs / 60, secs % 60);
        return if s == 0 {
            format!("{m}m")
        } else {
            format!("{m}m{s}s")
        };
    }
    let (h, m) = (secs / 3600, (secs % 3600) / 60);
    if m == 0 {
        format!("{h}h")
    } else {
        format!("{h}h{m}m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::panes::PaneId;
    use crate::gui::tabs::TabId;

    fn info(tab_name: &str, command: &str, elapsed: Option<Duration>) -> RunningCommandInfo {
        RunningCommandInfo {
            pane_id: PaneId::first(),
            tab_id: TabId::first(),
            tab_name: tab_name.to_owned(),
            command: command.to_owned(),
            elapsed,
        }
    }

    #[test]
    fn format_elapsed_compact_units() {
        assert_eq!(format_elapsed(Duration::from_secs(3)), "3s");
        assert_eq!(format_elapsed(Duration::from_secs(59)), "59s");
        assert_eq!(format_elapsed(Duration::from_mins(1)), "1m");
        assert_eq!(format_elapsed(Duration::from_secs(135)), "2m15s");
        assert_eq!(format_elapsed(Duration::from_hours(1)), "1h");
        assert_eq!(format_elapsed(Duration::from_mins(63)), "1h3m");
    }

    #[test]
    fn format_running_entry_includes_tab_command_and_elapsed() {
        let entry = format_running_entry(&info("Work", "vim", Some(Duration::from_secs(5))));
        assert_eq!(entry, "Work · vim (5s)");
    }

    #[test]
    fn format_running_entry_missing_elapsed_reads_running() {
        let entry = format_running_entry(&info("T", "<unknown command>", None));
        assert_eq!(entry, "T · <unknown command> (running)");
    }

    #[test]
    fn banner_running_commands_pluralizes() {
        assert_eq!(
            banner(&CloseScope::Window, 1),
            "1 pane has a running command. Close anyway?"
        );
        assert_eq!(
            banner(&CloseScope::Tab(TabId::first()), 3),
            "3 panes have a running command. Close anyway?"
        );
    }

    #[test]
    fn banner_group_says_how_many_tabs_close_and_how_many_panes_run() {
        let group = |tab_count: u64| CloseScope::Group {
            id: crate::gui::tab_groups::TabGroupId::first(),
            tabs: (0..tab_count)
                .map(crate::gui::tabs::TabId::offset)
                .collect(),
        };
        assert_eq!(
            banner(&group(3), 2),
            "Closing this group closes 3 tabs. 2 panes have a running command. Close anyway?"
        );
        assert_eq!(
            banner(&group(1), 1),
            "Closing this group closes 1 tab. 1 pane has a running command. Close anyway?"
        );
        assert_eq!(title(&group(2)), "Close — Running Commands");
    }

    #[test]
    fn banner_unsaved_settings_ignores_running_count() {
        assert_eq!(
            banner(&CloseScope::WindowUnsavedSettings, 0),
            "Closing this window also closes Settings and discards any unsaved changes."
        );
    }

    fn load_layout(name: &str) -> CloseScope {
        CloseScope::LoadLayout(crate::gui::layout_ops::RequestedLayout::for_test(name))
    }

    #[test]
    fn a_layout_load_prompt_says_what_loading_ends() {
        let scope = load_layout("Dev");

        assert_eq!(title(&scope), "Load Layout — Running Commands");
        assert_eq!(
            banner(&scope, 1),
            "Loading the layout “Dev” closes every tab in this window. \
             1 pane has a running command. Load it anyway?"
        );
        assert_eq!(
            banner(&scope, 2),
            "Loading the layout “Dev” closes every tab in this window. \
             2 panes have a running command. Load it anyway?"
        );
        assert_eq!(confirm_label(&scope), "Load Anyway");
        assert_eq!(
            key_hint(&scope),
            "Esc to cancel · Ctrl+Enter to load the layout"
        );
    }

    #[test]
    fn every_close_keeps_the_force_close_wording() {
        for scope in [
            CloseScope::Pane(PaneId::first()),
            CloseScope::Tab(TabId::first()),
            CloseScope::Group {
                id: crate::gui::tab_groups::TabGroupId::first(),
                tabs: vec![TabId::first()],
            },
            CloseScope::Window,
            CloseScope::WindowUnsavedSettings,
        ] {
            assert_eq!(confirm_label(&scope), "Force Close", "{scope:?}");
            assert_eq!(
                key_hint(&scope),
                "Esc to cancel · Ctrl+Enter to force close",
                "{scope:?}"
            );
        }
    }

    #[test]
    fn title_distinguishes_settings_from_running_commands() {
        assert_eq!(
            title(&CloseScope::WindowUnsavedSettings),
            "Close — Unsaved Settings"
        );
        assert_eq!(title(&CloseScope::Window), "Close — Running Commands");
        assert_eq!(
            title(&CloseScope::Pane(PaneId::first())),
            "Close — Running Commands"
        );
        assert_eq!(
            title(&CloseScope::Tab(TabId::first())),
            "Close — Running Commands"
        );
    }
}
