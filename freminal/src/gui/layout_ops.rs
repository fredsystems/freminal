// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::sync::{Arc, Mutex, OnceLock};

use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::layout::{LayoutTabGroup, ResolvedTabGroup};
use freminal_common::tab_group::GroupCollapse;
use freminal_terminal_emulator::io::InputEvent;
use freminal_windowing::{RepaintProxy, WindowId};
use tracing::{debug, error};

use super::effective_theme::EffectiveTheme;
use super::pane_spawn_site::PaneSpawnSite;
use super::restored_session::{LayoutOpening, LayoutSource};
use super::settings_dispatch::option_as_alt_for;
use super::tab_spawning::LeafPane;
use super::window::PerWindowState;
use super::{FreminalGui, panes, renderer, rendering, tab_groups, tabs};

/// Pre-allocated `(repaint_handle, window_post)` pair passed to
/// `build_window_from_pending_layout` for the first window.  The first
/// window reuses the handles created before the event loop started so
/// the shared shader state installed in `FreminalGui::new` is preserved.
pub(super) type FirstWindowPrealloc = (
    Arc<OnceLock<(RepaintProxy, WindowId)>>,
    Arc<Mutex<renderer::WindowPostRenderer>>,
);

/// What every pane a layout spawns shares: the window it will belong to
/// (its repaint handle and post-renderer), its starting size, and the
/// window's effective theme, so a pane's first snapshot already shows the
/// right palette.
#[derive(Clone, Copy)]
pub(super) struct LayoutPaneSpawn<'a> {
    pub(super) repaint_handle: &'a Arc<OnceLock<(RepaintProxy, WindowId)>>,
    pub(super) window_post: &'a Arc<Mutex<renderer::WindowPostRenderer>>,
    pub(super) initial_size: &'a super::pty::SpawnSize,
    pub(super) theme: &'a EffectiveTheme,
    /// Who asked for the layout, which decides whether a preset's command is
    /// typed.
    pub(super) opening: LayoutOpening,
}

/// Which tab a layout builds and the spawn site of its first pane.  Only the
/// startup window's first tab names its first pane
/// [`PaneSpawnSite::StartupLayoutFirstPane`], the pane `--hold` can hold.
pub(super) struct NewTabSpec {
    pub(super) id: tabs::TabId,
    pub(super) first_pane_site: PaneSpawnSite,
}

/// The spawn site of the first pane of a layout window's first tab.
///
/// Only the startup window, the one built from the pre-allocated handles, has
/// the startup first pane; every other window built from a layout has ordinary
/// layout panes.
const fn layout_first_pane_site(prealloc: Option<&FirstWindowPrealloc>) -> PaneSpawnSite {
    if prealloc.is_some() {
        PaneSpawnSite::StartupLayoutFirstPane
    } else {
        PaneSpawnSite::LayoutPane
    }
}

// ── Layout helpers ────────────────────────────────────────────────────────────

/// Convert a `LayoutSplitDirection` to a `panes::SplitDirection`.
pub(super) const fn layout_dir_to_pane_dir(
    dir: freminal_common::layout::LayoutSplitDirection,
) -> panes::SplitDirection {
    match dir {
        // LayoutSplitDirection::Horizontal = top/bottom (horizontal divider)
        // panes::SplitDirection::Vertical  = top/bottom (horizontal divider)
        freminal_common::layout::LayoutSplitDirection::Horizontal => {
            panes::SplitDirection::Vertical
        }
        // LayoutSplitDirection::Vertical = left/right (vertical divider)
        // panes::SplitDirection::Horizontal = left/right (vertical divider)
        freminal_common::layout::LayoutSplitDirection::Vertical => {
            panes::SplitDirection::Horizontal
        }
    }
}

/// The leftmost/topmost leaf of a `ResolvedNode` tree: the pane a tree is grown
/// from, and the first one a layout file's tab spawns.
fn first_leaf(
    node: &freminal_common::layout::ResolvedNode,
) -> &freminal_common::layout::ResolvedLeaf {
    use freminal_common::layout::ResolvedNode;
    match node {
        ResolvedNode::Leaf(leaf) => leaf,
        ResolvedNode::Split { first, .. } => first_leaf(first),
    }
}

/// A layout to open, where it was read from and who asked for it.
#[derive(Debug)]
pub(super) struct SourcedLayout {
    pub(super) layout: freminal_common::layout::ResolvedLayout,
    pub(super) source: LayoutSource,
    pub(super) opening: LayoutOpening,
}

/// A layout the user asked to load from the library, already read and
/// resolved, so that what is loaded is what was there when they asked.
///
/// Equal only to itself and its clones, under the same name. Two reads of one
/// file are two different layouts: the file may have changed between them, and
/// the parsed layout is not compared.
#[derive(Debug, Clone)]
pub(super) struct RequestedLayout {
    pub(super) layout: Arc<SourcedLayout>,
    /// The name of the library entry the user chose.
    pub(super) name: String,
}

impl PartialEq for RequestedLayout {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.layout, &other.layout) && self.name == other.name
    }
}

impl Eq for RequestedLayout {}

#[cfg(test)]
impl RequestedLayout {
    /// A request for an empty layout under `name`, for tests of code that only
    /// shows or carries one.
    pub(super) fn for_test(name: &str) -> Self {
        Self {
            layout: Arc::new(SourcedLayout {
                layout: freminal_common::layout::ResolvedLayout {
                    name: name.to_owned(),
                    windows: Vec::new(),
                },
                source: LayoutSource::Library,
                opening: LayoutOpening::Requested,
            }),
            name: name.to_owned(),
        }
    }
}

#[cfg(test)]
impl FreminalGui {
    /// [`Self::queue_layout_load`] for the window `window_id`, taken out of
    /// the app for the call as it is during its frame.
    pub(super) fn queue_layout_load_in(
        &mut self,
        window_id: WindowId,
        summary: &freminal_common::layout::LayoutSummary,
    ) {
        let mut win = self.windows.remove(&window_id).expect("the window exists");
        self.queue_layout_load(&mut win, summary);
        self.windows.insert(window_id, win);
    }
}

/// A layout window waiting for its OS window, where its layout was read from
/// and who asked for it.
#[derive(Clone)]
pub(super) struct PendingLayoutWindow {
    window: freminal_common::layout::ResolvedWindow,
    source: LayoutSource,
    opening: LayoutOpening,
    copy: WaitingWindowCopy,
}

/// Whether a copy of the session file was asked for because this window was
/// still waiting when a save was about to leave it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitingWindowCopy {
    NotAsked,
    Asked,
}

impl PendingLayoutWindow {
    pub(super) const fn new(
        window: freminal_common::layout::ResolvedWindow,
        source: LayoutSource,
        opening: LayoutOpening,
    ) -> Self {
        Self {
            window,
            source,
            opening,
            copy: WaitingWindowCopy::NotAsked,
        }
    }

    pub(super) const fn window(&self) -> &freminal_common::layout::ResolvedWindow {
        &self.window
    }
}

/// The tab groups of a window as a layout writes them, and the group each tab
/// names, in tab order.
///
/// Groups get the ids `g1`, `g2`, ... in the order their first tab appears, so
/// a window's saved ids do not depend on how many groups it once had. A window
/// without groups gives no groups and no tab membership, which writes nothing.
fn saved_tab_groups(manager: &tabs::TabManager) -> (Vec<LayoutTabGroup>, Vec<Option<String>>) {
    let mut order: Vec<tab_groups::TabGroupId> = Vec::new();
    let mut membership: Vec<Option<String>> = Vec::with_capacity(manager.tab_count());
    for tab in manager {
        membership.push(tab.group().map(|id| {
            let position = order
                .iter()
                .position(|seen| *seen == id)
                .unwrap_or_else(|| {
                    order.push(id);
                    order.len() - 1
                });
            format!("g{}", position + 1)
        }));
    }

    let groups = order
        .iter()
        .enumerate()
        .filter_map(|(position, id)| {
            let group = manager.group(*id)?;
            Some(LayoutTabGroup {
                id: format!("g{}", position + 1),
                name: group.name.clone(),
                color: group.color,
                collapsed: group.collapse == GroupCollapse::Collapsed,
            })
        })
        .collect();
    (groups, membership)
}

/// Rebuild a layout window's tab groups over the tabs that were built.
///
/// `membership` names the group of every tab in `manager`, in tab order. A
/// group none of whose tabs were built is dropped, and a group whose built
/// tabs are not one run is skipped, so the manager's groups stay contiguous
/// whatever the layout held. A group saved collapsed stays expanded if it
/// holds the active tab.
fn restore_tab_groups(
    manager: &mut tabs::TabManager,
    groups: &[ResolvedTabGroup],
    membership: &[Option<&str>],
) {
    for group in groups {
        let indices: Vec<usize> = membership
            .iter()
            .enumerate()
            .filter(|(_, member)| **member == Some(group.id.as_str()))
            .map(|(index, _)| index)
            .collect();
        let (Some(&first), Some(&last)) = (indices.first(), indices.last()) else {
            continue;
        };
        if last - first + 1 != indices.len() {
            debug!(
                "layout: tab group '{}' is not one run of tabs; skipped",
                group.id
            );
            continue;
        }
        if let Err(e) = manager.restore_group(tab_groups::RestoredGroup {
            tabs: first..last + 1,
            name: group.name.clone(),
            color: group.color,
            collapse: group.collapse,
        }) {
            debug!("layout: could not restore tab group '{}': {e}", group.id);
        }
    }
}

/// Send a startup command (a layout's or a preset's) to a pane as typed
/// input: the command text followed by a newline, in one `InputEvent::Key`.
pub(super) fn send_startup_command(
    input_tx: &crossbeam_channel::Sender<InputEvent>,
    pane_id: panes::PaneId,
    command: &str,
) {
    let mut payload = command.as_bytes().to_owned();
    payload.push(b'\n');
    if let Err(e) = input_tx.send(InputEvent::Key(payload)) {
        error!("failed to type a startup command into pane {pane_id:?}: {e}");
    }
}

impl FreminalGui {
    /// Spawn the pane of one layout leaf, noting its startup command and whether
    /// the layout marks it active.
    fn spawn_layout_leaf(
        &self,
        leaf: &freminal_common::layout::ResolvedLeaf,
        spawn: LayoutPaneSpawn<'_>,
        site: PaneSpawnSite,
        commands: &mut Vec<(panes::PaneId, String)>,
        active_pane: &mut Option<panes::PaneId>,
    ) -> Option<panes::Pane> {
        let LeafPane { pane, command } = self.spawn_pane_from_leaf(leaf, spawn, site)?;
        if leaf.active {
            *active_pane = Some(pane.id);
        }
        if let Some(command) = command {
            commands.push((pane.id, command));
        }
        Some(pane)
    }

    /// Grow `tree`, which holds the pane of `node`'s first leaf, into the whole
    /// of `node`.
    ///
    /// The second side of a split is built as a tree of its own and joined to
    /// everything on the first side at once. Splitting a single pane of a
    /// finished first side instead would put the second side inside it.
    ///
    /// Panes are spawned in tree order, whatever order the file lists them in:
    /// all of a split's first side, then its second. If the first pane of a second side cannot
    /// be spawned, that side is left out and its split is not made.
    fn add_second_sides(
        &self,
        node: &freminal_common::layout::ResolvedNode,
        tree: &mut panes::PaneTree,
        spawn: LayoutPaneSpawn<'_>,
        commands: &mut Vec<(panes::PaneId, String)>,
        active_pane: &mut Option<panes::PaneId>,
    ) {
        use freminal_common::layout::ResolvedNode;
        let ResolvedNode::Split {
            direction,
            ratio,
            first,
            second,
        } = node
        else {
            return;
        };

        self.add_second_sides(first, tree, spawn, commands, active_pane);

        let Some(pane) = self.spawn_layout_leaf(
            first_leaf(second),
            spawn,
            PaneSpawnSite::LayoutPane,
            commands,
            active_pane,
        ) else {
            return;
        };
        let mut second_tree = panes::PaneTree::new(pane);
        self.add_second_sides(second, &mut second_tree, spawn, commands, active_pane);

        if let Err(e) = tree.join_second(layout_dir_to_pane_dir(*direction), *ratio, second_tree) {
            error!("layout: failed to join the two sides of a split: {e}");
        }
    }

    /// Build a tab from a `ResolvedTab`, returning the tab and the pane the
    /// layout marks active, if any. The panes' startup commands are appended to
    /// `commands`, to be injected once the tab is in a window.
    ///
    /// Returns `None` if the tab has no panes or its first pane fails to spawn.
    pub(super) fn build_tab_from_resolved(
        &self,
        resolved_tab: &freminal_common::layout::ResolvedTab,
        spec: &NewTabSpec,
        spawn: LayoutPaneSpawn<'_>,
        commands: &mut Vec<(panes::PaneId, String)>,
    ) -> Option<(tabs::Tab, Option<panes::PaneId>)> {
        let root_node = resolved_tab.root.as_ref()?;

        // The first leaf of the tree is the tab's initial pane; the rest of the
        // tree is grown around it below.
        let mut active_pane: Option<panes::PaneId> = None;
        let root_spawned = self.spawn_layout_leaf(
            first_leaf(root_node),
            spawn,
            spec.first_pane_site,
            commands,
            &mut active_pane,
        )?;
        // Build the tab with the root pane.
        let mut tab = tabs::Tab::new(spec.id, root_spawned);
        if let Some(title) = resolved_tab.title.as_deref() {
            // `title` is an author seed for the OSC (shell-asserted) title; it
            // is overridden once the PTY asserts a real title.
            if let Ok(panes_mut) = tab.pane_tree.iter_panes_mut() {
                for p in panes_mut {
                    title.clone_into(&mut p.title);
                }
            }
        }
        // Restore the persisted user rename, if any. Distinct from the OSC
        // seed above: this is the explicit custom name and survives across
        // save/load.
        tab.custom_name.clone_from(&resolved_tab.custom_name);

        self.add_second_sides(
            root_node,
            &mut tab.pane_tree,
            spawn,
            commands,
            &mut active_pane,
        );

        Some((tab, active_pane))
    }

    /// Inject startup commands into panes after layout application.
    ///
    /// Each `(pane_id, command)` pair was collected during layout application;
    /// the command is sent to the pane's input channel as an
    /// `InputEvent::Key` immediately followed by a newline.  The shell
    /// receives the text as if the user typed it, and the PTY consumer
    /// orders it with all other input.
    ///
    /// Because it travels as `InputEvent::Key`, a layout startup command is
    /// recorded to FREC as `PtyInput` exactly like typed input: its text is
    /// redacted only while the pane's echo is off (a password prompt), and is
    /// otherwise in the recording verbatim. Layout files should not carry
    /// secrets in `command`.
    pub(super) fn inject_layout_commands(&self, commands: &[(panes::PaneId, String)]) {
        if commands.is_empty() {
            return;
        }
        for (pane_id, command) in commands {
            let found = self.windows.values().find_map(|win| {
                win.tabs.iter().find_map(|tab| {
                    tab.pane_tree.iter_panes().ok().and_then(|panes| {
                        panes
                            .into_iter()
                            .find(|p| p.id == *pane_id)
                            .map(|p| p.input_tx.clone())
                    })
                })
            });
            if let Some(tx) = found {
                send_startup_command(&tx, *pane_id, command);
            } else {
                debug!("layout: pane {:?} not found for command injection", pane_id);
            }
        }
    }

    /// Read the current working directory of the shell in the given pane.
    ///
    /// Source priority (see [`crate::gui::platform::resolve_spawn_cwd`]):
    /// 1. The OSC 7 cwd carried in the pane's latest snapshot
    ///    (`snap.cwd`), used only if it names an existing directory.  When the
    ///    shell runs freminal's shell integration it emits `OSC 7` at every
    ///    prompt, so this tracks the user's perceived cwd across `cd` and
    ///    subshells.  The emulator already rejects foreign-host and malformed
    ///    URIs; the `is_dir` check guards against bogus paths that remain.
    /// 2. Fallback: [`crate::gui::platform::read_cwd`], which inspects the OS
    ///    process — Linux (`/proc/<pid>/cwd`), macOS / Windows (via `sysinfo`).
    ///    This covers users who do *not* run shell integration (where
    ///    `snap.cwd` is always `None`).  Returns `None` when the child PID is
    ///    unknown, the process has exited, the platform is unsupported, or the
    ///    path is not valid UTF-8.
    ///
    /// Returns `None` when neither source can supply a cwd — in which case the
    /// pane simply has no `directory` recorded (and contributes nothing to a
    /// session-change check, so an OSC-7-less freshly-spawned shell does not
    /// churn the saved session).
    pub(super) fn read_cwd_for_pane_with_extra(
        &self,
        pane_id: panes::PaneId,
        extra_win: Option<&PerWindowState>,
    ) -> Option<String> {
        // Locate the pane once; from it we can read both the snapshot cwd and
        // the child PID without iterating the window set twice.  A named `fn`
        // (not a closure) is used so the borrow checker ties the returned
        // `&Pane` to the input `&PerWindowState` lifetime.
        fn find_in(win: &PerWindowState, pane_id: panes::PaneId) -> Option<&panes::Pane> {
            win.tabs.iter().find_map(|tab| {
                tab.pane_tree
                    .iter_panes()
                    .ok()
                    .and_then(|ps| ps.into_iter().find(|p| p.id == pane_id))
            })
        }

        // Search extra_win first (current window removed from self.windows
        // during update()), then all other windows and tabs.
        let pane = extra_win
            .and_then(|win| find_in(win, pane_id))
            .or_else(|| self.windows.values().find_map(|win| find_in(win, pane_id)))?;

        // OSC 7 is unauthenticated, so `resolve_spawn_cwd` trusts the
        // snapshot cwd only when it names an existing directory and otherwise
        // falls back to OS process inspection of the child PID.
        crate::gui::platform::resolve_spawn_cwd(pane.arc_swap.load().cwd.as_deref(), pane.child_pid)
    }

    /// Read and resolve the library layout `summary` to replace the tabs of
    /// `win`, the window being updated, the way the Layouts menu and the
    /// layout picker load one.
    ///
    /// On success the resolved layout goes to the close guard (see
    /// [`Self::guarded_load_layout`]), which loads it at once or, when that
    /// would end a running command, asks first. A file that cannot be read,
    /// parsed or resolved loads nothing, asks nothing and raises an error
    /// toast. A library layout loads with no positional arguments and no
    /// variable overrides.
    pub(super) fn queue_layout_load(
        &mut self,
        win: &mut PerWindowState,
        summary: &freminal_common::layout::LayoutSummary,
    ) {
        match freminal_common::layout::Layout::from_file(&summary.path).and_then(|l| {
            l.apply_variables(&[], &std::collections::HashMap::new())
                .resolve()
        }) {
            Ok(resolved) => {
                let layout = Arc::new(SourcedLayout {
                    layout: resolved,
                    source: self.layout_source(&summary.path),
                    opening: LayoutOpening::Requested,
                });
                self.guarded_load_layout(
                    win,
                    RequestedLayout {
                        layout,
                        name: summary.name.clone(),
                    },
                );
            }
            Err(e) => {
                error!("Failed to load layout '{}': {e}", summary.name);
                self.note_unreadable_layout(&summary.path);
                self.push_error_toast(
                    "Failed to load layout",
                    Some(format!("{}: {e}", summary.name)),
                );
            }
        }
    }

    /// Queue `request` to replace the tabs of the window being updated.
    ///
    /// The layout goes into `pending_load_layout`, which `update()` applies to
    /// its window once the frame has the window handle, and an info toast
    /// names it. Nothing is checked here: a request from the user goes through
    /// [`Self::guarded_load_layout`] first.
    pub(super) fn load_requested_layout(&mut self, request: RequestedLayout) {
        self.pending_load_layout = Some(request.layout);
        self.route_freminal_toast(
            freminal_common::config::FreminalToastCategory::Layout,
            super::toast::ToastKind::Info,
            "Layout loaded",
            Some(request.name),
            super::toast::ToastPlacement::WINDOW_CENTERED,
        );
    }

    /// Serialise the current window/tab/pane topology as a [`freminal_common::layout::Layout`]
    /// and write it to `path` in TOML format.
    ///
    /// `extra_win` should be `Some(win)` when called during `update()`, because
    /// the current window has been removed from `self.windows` for the duration
    /// of the frame.  Pass `None` when called outside `update()` (e.g. from
    /// `maybe_auto_save_session` in `on_close_requested`) where all windows are
    /// still in `self.windows`.
    ///
    /// `name` is the human-readable name for the layout; if empty the path
    /// file stem is used as a fallback.
    ///
    /// # Errors
    ///
    /// Returns an error if the layout cannot be serialised or the file cannot be written.
    pub fn save_layout(
        &self,
        path: &std::path::Path,
        name: &str,
        extra_win: Option<&PerWindowState>,
    ) -> anyhow::Result<()> {
        // Preserve the historical behavior: an empty `name` derives the layout
        // name from the file stem.  `build_layout` itself is path-agnostic.
        let resolved_name = if name.is_empty() {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
        } else {
            name
        };
        let layout = self.build_layout(resolved_name, extra_win);
        let toml_str = layout.to_toml_string()?;
        Self::atomic_write(path, &toml_str)?;
        Ok(())
    }

    /// Atomically write `contents` to `path`.
    ///
    /// Writes to a sibling temporary file first, flushes it, then renames it
    /// over the destination.  A rename within a filesystem is atomic, so a
    /// concurrent reader (or a crash mid-write) always observes either the
    /// complete old file or the complete new file — never a truncated one.
    ///
    /// This is the fix for the "blank `last_session.toml` after an aggressive
    /// shutdown" failure mode: the previous `std::fs::write` truncated the
    /// destination on open, so a process killed between truncate and write
    /// left a zero-byte file on disk.  With temp+rename, the worst a killed
    /// write leaves behind is a stray `.tmp` sibling (harmless; overwritten
    /// on the next save), and the real file is left intact.
    pub(super) fn atomic_write(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
        use std::io::Write as _;

        // Place the temp file next to the destination so the rename stays
        // within the same filesystem (cross-filesystem renames are not
        // atomic and fail with EXDEV).  Suffix with the PID to avoid two
        // freminal processes clobbering each other's temp file.
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(format!(".tmp.{}", std::process::id()));
        let tmp = std::path::PathBuf::from(tmp);

        // Scope the file handle so it is closed (and flushed) before rename.
        {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(contents.as_bytes())?;
            f.flush()?;
        }

        match std::fs::rename(&tmp, path) {
            Ok(()) => Ok(()),
            Err(e) => {
                // Best-effort cleanup of the temp file on rename failure so we
                // don't leak it.  The original error is what the caller sees.
                let _ = std::fs::remove_file(&tmp);
                Err(e)
            }
        }
    }

    /// Build an in-memory [`Layout`](freminal_common::layout::Layout) snapshot
    /// of the current session from all open windows.
    ///
    /// Pure: performs no I/O of its own beyond the per-pane CWD lookup (which
    /// prefers the OSC 7 cwd carried in each pane's snapshot and only falls
    /// back to a `/proc` syscall when that is absent — see
    /// [`Self::read_cwd_for_pane_with_extra`]).  Separated from
    /// [`Self::save_layout`] so the auto-save path can serialize-and-fingerprint
    /// the result to decide whether a write is even necessary.
    pub(super) fn build_layout(
        &self,
        name: &str,
        extra_win: Option<&PerWindowState>,
    ) -> freminal_common::layout::Layout {
        use freminal_common::layout::{Layout, LayoutMeta, LayoutTab, LayoutWindow};

        let mut windows: Vec<LayoutWindow> = Vec::new();

        // Helper closure: build a `LayoutWindow` from any `PerWindowState`.
        // `win_extra` is the window that was removed from self.windows for the
        // current frame — used so CWD lookups can search it when it is the same
        // window being serialised.
        let build_window = |win: &PerWindowState, win_extra: Option<&PerWindowState>| {
            let active_tab_idx = win.tabs.active_index();
            let mut tabs: Vec<LayoutTab> = Vec::new();
            let (tab_groups, memberships) = saved_tab_groups(&win.tabs);
            for ((tab_idx, tab), group) in win.tabs.iter().enumerate().zip(memberships) {
                let active_pane_id = if tab_idx == active_tab_idx {
                    Some(tab.active_pane)
                } else {
                    None
                };
                let panes = tab.pane_tree.to_layout_panes(active_pane_id, |pane_id| {
                    self.read_cwd_for_pane_with_extra(pane_id, win_extra)
                });
                tabs.push(LayoutTab {
                    // `title` is an author seed for the OSC title and is not
                    // written back when saving a running session.
                    title: None,
                    // Persist the user-pinned custom name so renames survive
                    // save/load and session restore.
                    custom_name: tab.custom_name.clone(),
                    active: tab_idx == active_tab_idx,
                    group,
                    panes,
                });
            }
            LayoutWindow {
                size: win.last_known_size,
                position: win.last_known_position,
                monitor: None,
                tab_groups,
                tabs,
            }
        };

        // If a current window was extracted from self.windows, include it first.
        if let Some(win) = extra_win {
            windows.push(build_window(win, Some(win)));
        }

        // Then all other windows (or all windows when extra_win is None).
        for win in self.windows.values() {
            windows.push(build_window(win, extra_win));
        }

        let layout_name = if name.is_empty() {
            None
        } else {
            Some(name.to_owned())
        };

        Layout {
            layout: LayoutMeta {
                name: layout_name,
                description: None,
                variables: freminal_common::layout::LayoutVariables::default(),
            },
            windows,
            tab_groups: Vec::new(),
            tabs: Vec::new(),
        }
    }

    /// Apply a resolved layout to the current frontmost window and spawn any
    /// additional windows.
    ///
    /// - The first window in the layout is applied to `window_id` (replacing
    ///   existing tabs).
    /// - Additional windows are queued in `pending_layout_windows` and created
    ///   via deferred `handle.create_window()` calls.
    ///
    /// Returns a list of `(pane_id, command)` pairs for the caller to inject
    /// after shell startup.
    pub fn apply_layout(
        &mut self,
        resolved: &SourcedLayout,
        window_id: freminal_windowing::WindowId,
        handle: &freminal_windowing::WindowHandle<'_>,
    ) -> Vec<(panes::PaneId, String)> {
        let mut all_commands: Vec<(panes::PaneId, String)> = Vec::new();

        let mut windows = resolved.layout.windows.iter();

        // Apply first window to current window.
        if let Some(first_window) = windows.next() {
            all_commands.extend(self.apply_layout_to_window(
                first_window,
                resolved.source,
                resolved.opening,
                window_id,
            ));
        }

        // Queue remaining windows for creation.
        for extra_window in windows {
            self.pending_layout_windows
                .push_back(PendingLayoutWindow::new(
                    extra_window.clone(),
                    resolved.source,
                    resolved.opening,
                ));
            handle.create_window(freminal_windowing::WindowConfig {
                title: "Freminal".to_owned(),
                inner_size: extra_window.size.map(<[u32; 2]>::into),
                position: extra_window.position.map(<[i32; 2]>::into),
                monitor: extra_window.monitor,
                transparent: true,
                icon: self.icon.clone(),
                app_id: Some(self.args.window_app_id().to_owned()),
                option_as_alt: option_as_alt_for(self.config.keyboard.macos_option_as_alt),
            });
        }

        all_commands
    }

    /// The PTY size a layout loaded into the running window `win` spawns its
    /// panes at, chosen as the startup sites choose theirs:
    ///
    /// 1. the grid of the window's published central rect, measured with the
    ///    same cell and gutter arithmetic the frame uses, when a frame has
    ///    rendered and published the scale factor it measured at;
    /// 2. else the grid that fits the window's last known inner size;
    /// 3. else the default grid.
    ///
    /// The scale factor comes from the active pane's published pointer
    /// geometry: no egui context is reachable here, and the font manager's
    /// synced value is private to the terminal widget.
    fn runtime_layout_spawn_size(&self, win: &PerWindowState) -> super::pty::SpawnSize {
        use conv2::ApproxFrom as _;

        let (cell_w, cell_h) = win.terminal_widget.cell_size();

        let pixels_per_point = win
            .published
            .pane_pointer_report_inputs(win.tabs.active_tab().active_pane)
            .map(|inputs| inputs.pixels_per_point)
            .filter(|ppp| ppp.is_finite() && *ppp > 0.0);

        if let (Some(central_rect), Some(ppp)) =
            (win.published.cached_central_rect(), pixels_per_point)
            && cell_w > 0
            && cell_h > 0
        {
            // Mirrors the per-frame computation: the logical cell is the
            // physical cell over the scale factor, and the command-block
            // gutter is reserved off the width only when it is enabled.
            let gutter_inset_logical = if self.config.command_blocks.enabled {
                self.config.command_blocks.gutter.total_inset_px() / ppp
            } else {
                0.0
            };
            let grid = super::pane_grid::pane_grid(
                super::geometry_interop::rect_from_egui(central_rect),
                &super::pane_grid::PaneGridMetrics {
                    logical_char_w: f32::approx_from(cell_w).unwrap_or(0.0) / ppp,
                    logical_char_h: f32::approx_from(cell_h).unwrap_or(0.0) / ppp,
                    gutter_inset_logical,
                    // This grid is the whole window's, which holds no pane
                    // title bar.
                    pane_title_bar: freminal_common::config::PaneTitleBar::Never,
                },
            );
            return super::tab_spawning::spawn_size_for_grid(grid.cols, grid.rows, cell_w, cell_h);
        }

        if let Some([width, height]) = win.last_known_size {
            return Self::compute_initial_size(width, height, cell_w, cell_h);
        }

        super::tab_spawning::spawn_size_for_grid(
            usize::from(freminal_common::terminal_size::DEFAULT_WIDTH),
            usize::from(freminal_common::terminal_size::DEFAULT_HEIGHT),
            cell_w,
            cell_h,
        )
    }

    /// Replace the tabs of the window `window_id` with those of
    /// `first_window`, spawning every pane at the window's own grid (see
    /// [`Self::runtime_layout_spawn_size`]).
    ///
    /// Every pane of the layout is spawned at that one grid, whatever its
    /// share of the split: the active pane loop corrects the visible tab's
    /// panes on the next frame, and hidden-tab sizing corrects the others.
    /// What matters is that a layout's panes do not start at an arbitrary
    /// default grid and reflow on first show.
    ///
    /// Does nothing when the window is gone. It asks about no running command:
    /// a caller replacing tabs the user has open does that first (see
    /// [`Self::guarded_load_layout`]). The panes are ordinary layout
    /// panes ([`PaneSpawnSite::LayoutPane`]): a layout loaded at runtime is
    /// never the startup layout, so none of its panes is held. Returns the
    /// `(pane_id, command)` pairs to inject after shell startup.
    pub(super) fn apply_layout_to_window(
        &mut self,
        first_window: &freminal_common::layout::ResolvedWindow,
        source: LayoutSource,
        opening: LayoutOpening,
        window_id: freminal_windowing::WindowId,
    ) -> Vec<(panes::PaneId, String)> {
        let mut commands: Vec<(panes::PaneId, String)> = Vec::new();
        // Extract the Arc handles before any &self method calls to avoid borrow conflicts.
        if let Some(win) = self.windows.get(&window_id) {
            let repaint_handle = Arc::clone(&win.repaint_handle);
            let window_post = Arc::clone(&win.window_post);
            let initial_size = self.runtime_layout_spawn_size(win);
            let theme = self.shown_theme(win.os_color_scheme);
            // `win` borrow ends here; we can now call &self methods.

            let (new_tabs_opt, cmds) = self.build_tabs_for_window(
                first_window,
                LayoutPaneSpawn {
                    repaint_handle: &repaint_handle,
                    window_post: &window_post,
                    initial_size: &initial_size,
                    theme: &theme,
                    opening,
                },
                PaneSpawnSite::LayoutPane,
            );
            commands.extend(cmds);
            self.note_restored_window(source, first_window, new_tabs_opt.as_ref());

            if let Some(new_tabs) = new_tabs_opt
                && let Some(win) = self.windows.get_mut(&window_id)
            {
                win.tabs = new_tabs;
                // The panes started with this theme; the push also tells each
                // the window's colour scheme.
                win.send_effective_theme(&self.config, self.preview_theme.as_ref());
                // The old tabs' recency, targets and in-flight resizes name
                // panes that no longer exist; the new tabs are sized afresh,
                // like a new window's.
                win.hidden_sizing = super::hidden_sizing::HiddenSizing::new();
                // Schedule geometry restoration for this window — applied on the
                // next frame via ctx.send_viewport_cmd in update().
                if let Some(geometry) =
                    super::window::PendingGeometry::of_layout_window(first_window)
                {
                    win.pending_geometry = Some(geometry);
                }
            }
        }
        commands
    }

    /// Build a `TabManager` from all tabs in a `ResolvedWindow`.
    ///
    /// Returns `(Some(TabManager), commands)` on success, `(None, commands)` if no
    /// tabs could be built.
    pub(super) fn build_tabs_for_window(
        &self,
        resolved_window: &freminal_common::layout::ResolvedWindow,
        spawn: LayoutPaneSpawn<'_>,
        first_pane_site: PaneSpawnSite,
    ) -> (Option<tabs::TabManager>, Vec<(panes::PaneId, String)>) {
        let mut commands: Vec<(panes::PaneId, String)> = Vec::new();

        if resolved_window.tabs.is_empty() {
            return (None, commands);
        }

        let mut built_tabs: Vec<tabs::Tab> = Vec::new();
        // The layout group of each built tab; a tab that failed to build has
        // no entry, so the two lists stay in step.
        let mut built_groups: Vec<Option<&str>> = Vec::new();
        let mut active_tab_idx: Option<usize> = None;

        for (i, resolved_tab) in resolved_window.tabs.iter().enumerate() {
            let tab_id = if i == 0 {
                tabs::TabId::first()
            } else {
                tabs::TabId::offset(u64::try_from(i).unwrap_or(u64::MAX))
            };
            // Only the first pane of the first tab has the startup site. If
            // that tab fails to build (its first pane did not spawn), the later
            // tabs are ordinary layout panes and nothing is held.
            let spec = NewTabSpec {
                id: tab_id,
                first_pane_site: if i == 0 {
                    first_pane_site
                } else {
                    PaneSpawnSite::LayoutPane
                },
            };
            if let Some((mut tab, active_pane)) =
                self.build_tab_from_resolved(resolved_tab, &spec, spawn, &mut commands)
            {
                if resolved_tab.active || active_tab_idx.is_none() {
                    active_tab_idx = Some(built_tabs.len());
                }
                // Apply the active pane from the layout if one was marked.
                if let Some(id) = active_pane {
                    tab.active_pane = id;
                }
                built_tabs.push(tab);
                built_groups.push(resolved_tab.group.as_deref());
            }
        }

        if built_tabs.is_empty() {
            return (None, commands);
        }

        let first = built_tabs.remove(0);
        let mut tab_mgr = tabs::TabManager::new(first);
        for extra in built_tabs {
            tab_mgr.add_tab(extra);
        }
        if let Some(idx) = active_tab_idx
            && let Err(e) = tab_mgr.switch_to(idx)
        {
            debug!("layout: could not switch to active tab {idx}: {e}");
        }
        // Groups go on after the active tab is chosen, so a collapsed group
        // that holds it stays expanded.
        restore_tab_groups(&mut tab_mgr, &resolved_window.tab_groups, &built_groups);

        (Some(tab_mgr), commands)
    }

    /// How many windows of the session file are waiting to open and have not
    /// been counted before. A window the system refused to open waits until
    /// another window is opened, and a save made meanwhile leaves it out.
    pub(super) fn take_waiting_session_windows(&mut self) -> usize {
        let mut count = 0;
        for pending in &mut self.pending_layout_windows {
            if pending.source == LayoutSource::LastSession
                && pending.copy == WaitingWindowCopy::NotAsked
            {
                pending.copy = WaitingWindowCopy::Asked;
                count += 1;
            }
        }
        count
    }

    /// Where the layout file at `path` stands: auto-save writes to one file only.
    ///
    /// A relative path or a link to that file is still that file.
    pub(super) fn layout_source(&self, path: &std::path::Path) -> LayoutSource {
        let Some(session) = self.last_session_path() else {
            return LayoutSource::Library;
        };
        let same_file = path == session
            || path
                .canonicalize()
                .is_ok_and(|path| session.canonicalize().is_ok_and(|session| path == session));
        if same_file {
            LayoutSource::LastSession
        } else {
            LayoutSource::Library
        }
    }

    /// Record that the layout file at `path` could not be opened. If it is the
    /// session file, it is copied before a save replaces it.
    pub(super) fn note_unreadable_layout(&self, path: &std::path::Path) {
        if self.layout_source(path) == LayoutSource::LastSession {
            self.request_session_copy();
        }
    }

    /// Record the panes `built` from a window of the session file, and that the
    /// file must be copied if some of the window's panes are missing.
    fn note_restored_window(
        &mut self,
        source: LayoutSource,
        window: &freminal_common::layout::ResolvedWindow,
        built: Option<&tabs::TabManager>,
    ) {
        if source != LayoutSource::LastSession {
            return;
        }
        let ids: Vec<_> = built
            .into_iter()
            .flatten()
            .filter_map(|tab| tab.pane_tree.iter_panes().ok())
            .flatten()
            .map(|pane| pane.id)
            .collect();
        if ids.len() < window.pane_count() {
            self.request_session_copy();
        }
        self.restored_session.add_panes(ids);
    }

    /// Consume the next pending layout window and build a `PerWindowState` for it.
    ///
    /// Called from `on_window_created` when `pending_layout_windows` is non-empty.
    ///
    /// `prealloc` supplies an existing `(repaint_handle, window_post)` pair
    /// instead of allocating fresh ones.  The first window uses this to
    /// reuse the handles created by `main::normal_run` before the event
    /// loop started (so the shared shader state set during
    /// `FreminalGui::new` is not lost).  Subsequent windows pass `None`.
    ///
    /// `proxy` is the only thing the function needs from the event loop: it is
    /// installed in the window's repaint handle so background threads can wake
    /// the window.  Tests have no event loop and pass `None`, which leaves the
    /// repaint handle unset.
    pub(super) fn build_window_from_pending_layout(
        &mut self,
        window_id: freminal_windowing::WindowId,
        ctx: &egui::Context,
        proxy: Option<RepaintProxy>,
        inner_size: (u32, u32),
        os_color_scheme: ColorScheme,
        prealloc: Option<FirstWindowPrealloc>,
    ) -> Option<Vec<(panes::PaneId, String)>> {
        let PendingLayoutWindow {
            window: resolved_window,
            source,
            opening,
            copy: _,
        } = self.pending_layout_windows.pop_front()?;

        let effective = self.shown_theme(os_color_scheme);
        rendering::set_egui_options(
            ctx,
            &effective.palette,
            self.config.ui.background_opacity,
            &self.gui_theme,
        );

        let is_first_window = prealloc.is_some();
        let first_pane_site = layout_first_pane_site(prealloc.as_ref());
        let (repaint_handle, window_post) = if let Some((rh, wp)) = prealloc {
            // First window: the repaint handle was allocated before the
            // event loop started and has not yet been populated.  Install
            // the real proxy now.
            if let Some(proxy) = proxy {
                let _ = rh.set((proxy, window_id));
            }
            (rh, wp)
        } else {
            let rh = Arc::new(OnceLock::new());
            if let Some(proxy) = proxy {
                let _ = rh.set((proxy, window_id));
            }
            let wp = Arc::new(Mutex::new(renderer::WindowPostRenderer::new()));
            // A pane retired after `update()` returned must still get a
            // draining frame.
            wp.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .wake_window_on_retire(Arc::clone(&rh));
            (rh, wp)
        };

        let terminal_widget = self.new_terminal_widget_or_exit(ctx);
        let (cell_w, cell_h) = terminal_widget.cell_size();
        let initial_size = Self::compute_initial_size(inner_size.0, inner_size.1, cell_w, cell_h);

        let (tab_mgr_opt, commands) = self.build_tabs_for_window(
            &resolved_window,
            LayoutPaneSpawn {
                repaint_handle: &repaint_handle,
                window_post: &window_post,
                initial_size: &initial_size,
                theme: &effective,
                opening,
            },
            first_pane_site,
        );
        self.note_restored_window(source, &resolved_window, tab_mgr_opt.as_ref());
        let tab_mgr = tab_mgr_opt?;

        // When the first window is going through this code path, the OS
        // window has already been created with geometry seeded from
        // window_state.toml.  If the layout/session specifies size or
        // position, apply it as a pending viewport command on the next
        // frame.  Subsequent windows use the layout's size/position when
        // the OS window is created, so no pending_geometry is needed
        // there.
        let pending_geometry = if is_first_window {
            super::window::PendingGeometry::of_layout_window(&resolved_window)
        } else {
            None
        };

        let mut win = Self::new_per_window_state_with_tabs(
            tab_mgr,
            terminal_widget,
            os_color_scheme,
            window_post,
            repaint_handle,
        );
        win.pending_geometry = pending_geometry;
        self.insert_terminal_window(window_id, win);

        self.emit_window_create_recording(window_id, inner_size);

        Some(commands)
    }

    /// Emit a `WindowCreate` recording event for a newly built window, and
    /// then its layout, if a recording is active. Every path that builds a
    /// terminal window calls this once, after inserting it.
    pub(super) fn emit_window_create_recording(
        &mut self,
        window_id: freminal_windowing::WindowId,
        inner_size: (u32, u32),
    ) {
        let rec_wid = self.recording_window_id(window_id);
        if let Some(h) = self.recording_swap.load_full() {
            h.emit(
                freminal_terminal_emulator::recording::EventPayload::WindowCreate {
                    window_id: rec_wid,
                    width_px: inner_size.0,
                    height_px: inner_size.1,
                    x: 0,
                    y: 0,
                },
            );
        }
        // After the event, so that a reader learns of the window first.
        self.record_layouts();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FirstWindowPrealloc, FreminalGui, LayoutOpening, LayoutSource, layout_first_pane_site,
        send_startup_command,
    };
    use crate::gui::pane_spawn_site::PaneSpawnSite;
    use crate::gui::panes::PaneId;
    use crate::gui::test_support::gui_with_windows;
    use freminal_common::config::Config;
    use freminal_terminal_emulator::io::InputEvent;

    pub(super) fn startup_window_handles() -> FirstWindowPrealloc {
        (
            std::sync::Arc::new(std::sync::OnceLock::new()),
            std::sync::Arc::new(std::sync::Mutex::new(
                crate::gui::renderer::WindowPostRenderer::new(),
            )),
        )
    }

    /// Only the startup window (built from the pre-allocated handles) has the
    /// startup first pane; a later layout window's panes are ordinary ones, so
    /// they can never be held.
    #[test]
    fn only_the_startup_layout_window_has_the_startup_first_pane() {
        let handles = startup_window_handles();
        assert_eq!(
            layout_first_pane_site(Some(&handles)),
            PaneSpawnSite::StartupLayoutFirstPane
        );
        assert_eq!(layout_first_pane_site(None), PaneSpawnSite::LayoutPane);
    }

    /// A startup command reaches the pane's input channel as a single
    /// `InputEvent::Key` carrying the exact bytes plus a trailing newline.
    /// The PTY consumer records every `Key` as `PtyInput` (see the
    /// `echo_off` redaction tests in `pty.rs`), so startup commands are
    /// recorded and ordered with all other input.
    #[test]
    fn startup_command_arrives_as_key_event_with_newline() {
        let (tx, rx) = crossbeam_channel::unbounded::<InputEvent>();

        send_startup_command(&tx, PaneId::first(), "echo hi");

        match rx.try_recv() {
            Ok(InputEvent::Key(bytes)) => assert_eq!(bytes, b"echo hi\n".to_vec()),
            other => panic!("expected InputEvent::Key(b\"echo hi\\n\"), got {other:?}"),
        }
        assert!(rx.try_recv().is_err(), "exactly one event expected");
    }

    /// Startup commands are ordered with other input already queued on the
    /// channel: they land after it, not on a side channel.
    #[test]
    fn startup_command_is_ordered_with_queued_input() {
        let (tx, rx) = crossbeam_channel::unbounded::<InputEvent>();
        tx.send(InputEvent::Key(b"a".to_vec())).expect("send");

        send_startup_command(&tx, PaneId::first(), "ls");

        assert!(matches!(rx.try_recv(), Ok(InputEvent::Key(b)) if b == b"a"));
        assert!(matches!(rx.try_recv(), Ok(InputEvent::Key(b)) if b == b"ls\n"));
    }

    /// Saved group ids are `g1`, `g2`, ... in tab order, whatever the
    /// manager's own ids were, and a window without groups saves none.
    #[test]
    fn saved_groups_are_numbered_in_tab_order() {
        use crate::gui::tab_groups::test_support::manager_with;

        let manager = manager_with(&[Some(5), None, Some(2), Some(2)]);
        let (groups, membership) = super::saved_tab_groups(&manager);
        assert_eq!(
            groups.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            ["g1", "g2"]
        );
        assert_eq!(
            membership,
            [
                Some("g1".to_owned()),
                None,
                Some("g2".to_owned()),
                Some("g2".to_owned())
            ]
        );

        let (groups, membership) = super::saved_tab_groups(&manager_with(&[None, None]));
        assert!(groups.is_empty());
        assert_eq!(membership, [None, None]);
    }

    /// A library entry for the file at `path`, named `name`.
    fn summary(path: std::path::PathBuf, name: &str) -> freminal_common::layout::LayoutSummary {
        freminal_common::layout::LayoutSummary {
            name: name.to_owned(),
            description: None,
            path,
        }
    }

    /// A window for a load to be asked of.
    fn gui_window() -> crate::gui::window::PerWindowState {
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        gui.windows
            .remove(&freminal_windowing::WindowId::for_test(1))
            .expect("window 1 exists")
    }

    #[test]
    fn queue_layout_load_queues_the_resolved_layout_and_toasts() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("dev.toml");
        std::fs::write(
            &path,
            "[layout]\nname = \"Dev\"\n\n[[tabs]]\n\n  [[tabs.panes]]\n  id = \"main\"\n",
        )
        .expect("write layout");
        let (mut gui, _) = gui_with_windows(&Config::default(), &[]);

        let mut win = gui_window();
        gui.queue_layout_load(&mut win, &summary(path, "Dev"));

        let queued = gui
            .pending_load_layout
            .as_ref()
            .expect("a layout is queued");
        assert_eq!(queued.layout.name, "Dev");
        assert_eq!(queued.layout.windows.len(), 1);
        assert_eq!(queued.source, LayoutSource::Library);
        assert_eq!(queued.opening, LayoutOpening::Requested);
        let toasts = gui.toasts.borrow();
        assert_eq!(toasts.len(), 1);
        assert_eq!(toasts.last_kind(), Some(crate::gui::toast::ToastKind::Info));
    }

    #[test]
    fn queue_layout_load_of_a_bad_file_queues_nothing_and_raises_an_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("broken.toml");
        std::fs::write(&path, "this is not = = toml").expect("write layout");
        let (mut gui, _) = gui_with_windows(&Config::default(), &[]);

        // Even over a pane that would have to be asked about.
        gui.config.close_guard.unknown_blocks = true;
        let mut win = gui_window();
        gui.queue_layout_load(&mut win, &summary(path, "Broken"));
        // A file that vanished since discovery fails the same way.
        gui.queue_layout_load(&mut win, &summary(dir.path().join("gone.toml"), "Gone"));

        assert!(gui.pending_load_layout.is_none());
        assert!(!win.consent.is_open(), "there is nothing to ask about");
        let toasts = gui.toasts.borrow();
        assert_eq!(toasts.len(), 2);
        assert_eq!(
            toasts.last_kind(),
            Some(crate::gui::toast::ToastKind::Error)
        );
    }

    /// `atomic_write` creates the destination with the given contents.
    #[test]
    fn atomic_write_creates_file() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("session.toml");

        FreminalGui::atomic_write(&path, "hello = 1").expect("write");

        let read_back = std::fs::read_to_string(&path).expect("read");
        assert_eq!(read_back, "hello = 1");
    }

    /// A second write fully replaces the first — no truncation, no leftover
    /// bytes from a longer previous value.
    #[test]
    fn atomic_write_overwrites_completely() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("session.toml");

        FreminalGui::atomic_write(&path, "a-long-initial-value = true").expect("first write");
        FreminalGui::atomic_write(&path, "short = 1").expect("second write");

        let read_back = std::fs::read_to_string(&path).expect("read");
        assert_eq!(read_back, "short = 1");
    }

    /// After a successful write the temporary sibling file is renamed away,
    /// so no `.tmp.<pid>` artifact is left in the directory.
    #[test]
    fn atomic_write_leaves_no_temp_file() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("session.toml");

        FreminalGui::atomic_write(&path, "x = 1").expect("write");

        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .expect("read_dir")
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            entries,
            vec!["session.toml".to_owned()],
            "stray files: {entries:?}"
        );
    }

    /// The destination directory must exist; writing into a missing directory
    /// surfaces an error rather than silently succeeding (callers create the
    /// layout dir first).
    #[test]
    fn atomic_write_errors_when_parent_missing() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("no-such-subdir").join("session.toml");

        let result = FreminalGui::atomic_write(&path, "x = 1");
        assert!(
            result.is_err(),
            "expected error writing into missing parent"
        );
    }

    /// The command for each pane lands on that pane's own input channel, in
    /// whichever window and tab the pane lives, as one `InputEvent::Key`.
    #[test]
    fn inject_layout_commands_reaches_the_right_pane_in_any_window() {
        let (gui, windows) = gui_with_windows(&Config::default(), &[2, 1]);
        let panes: Vec<_> = windows.iter().flatten().collect();
        assert_eq!(panes.len(), 3, "setup: three panes");
        let (second_window_pane, _) = panes[2];
        let (second_tab_pane, _) = panes[1];

        gui.inject_layout_commands(&[
            (*second_window_pane, "echo one".to_owned()),
            (*second_tab_pane, "echo two".to_owned()),
        ]);

        let received = |rx: &crossbeam_channel::Receiver<InputEvent>| -> Vec<Vec<u8>> {
            rx.try_iter()
                .map(|event| match event {
                    InputEvent::Key(bytes) => bytes,
                    other => panic!("expected InputEvent::Key, got {other:?}"),
                })
                .collect()
        };
        assert_eq!(received(&panes[0].1), Vec::<Vec<u8>>::new(), "untouched");
        assert_eq!(received(&panes[1].1), vec![b"echo two\n".to_vec()]);
        assert_eq!(received(&panes[2].1), vec![b"echo one\n".to_vec()]);
    }

    /// A command for a pane that no longer exists is dropped; the other
    /// commands still go out.
    #[test]
    fn inject_layout_commands_skips_an_unknown_pane_and_continues() {
        let (gui, windows) = gui_with_windows(&Config::default(), &[1]);
        let (pane, rx) = &windows[0][0];
        let unknown = crate::gui::panes::PaneIdGenerator::new(9_999).next_id();

        gui.inject_layout_commands(&[(unknown, "gone".to_owned()), (*pane, "ls".to_owned())]);

        assert!(matches!(rx.try_recv(), Ok(InputEvent::Key(b)) if b == b"ls\n"));
        assert!(rx.try_recv().is_err(), "exactly one event expected");
    }
}

/// The spawn sites a layout builds its panes with, observed through the spawns
/// the layout entry points make. Each spawns a real child (a plain shell), so
/// this is Unix only.
///
/// Every leaf names an existing working directory: with none, the child starts
/// in `$HOME`, which does not exist in a build sandbox, and the spawn fails.
#[cfg(test)]
#[cfg(unix)]
mod spawn_site_tests {
    use super::{
        FreminalGui, LayoutOpening, LayoutPaneSpawn, LayoutSource, NewTabSpec, PendingLayoutWindow,
    };
    use crate::gui::effective_theme::EffectiveTheme;
    use crate::gui::pane_exit::PaneExitPolicy;
    use crate::gui::pane_preset::PanePreset;
    use crate::gui::pane_preset::test_support::{ask_shell, private_shell, with_presets};
    use crate::gui::pane_spawn_site::PaneSpawnSite;
    use crate::gui::pty::spawn_recorder::{self, RecordedProgram, RecordedSpawn};
    use crate::gui::published_frame_state::PanePointerReportInputs;
    use crate::gui::renderer::WindowPostRenderer;
    use crate::gui::tab_groups::test_support::{assert_invariants, dummy_tab, members};
    use crate::gui::tab_spawning::spawn_size_for_grid;
    use crate::gui::tabs::TabId;
    use crate::gui::test_support::{gui_with_layout_library, gui_with_windows};
    use freminal_common::args::Args;
    use freminal_common::buffer_states::modes::theme::ColorScheme;
    use freminal_common::config::{Config, GutterPosition, ThemeMode};
    use freminal_common::layout::{
        LayoutSplitDirection, ResolvedLeaf, ResolvedNode, ResolvedTab, ResolvedTabGroup,
        ResolvedWindow,
    };
    use freminal_common::preset::{Preset, PresetEnv};
    use freminal_common::tab_group::GroupCollapse;
    use freminal_common::tab_group::TabGroupColor;
    use freminal_common::terminal_size::{DEFAULT_HEIGHT, DEFAULT_WIDTH};
    use freminal_common::themes::{CATPPUCCIN_LATTE, CATPPUCCIN_MOCHA};
    use freminal_windowing::WindowId;
    use std::sync::{Arc, Mutex, OnceLock};

    /// A GUI started with `freminal --hold btop` and one window of one tab.
    ///
    /// The command line makes the spawn sites tell apart: `--hold` holds only
    /// the first pane spawned at startup, and `btop` is the startup pane's
    /// command, which no layout pane may repeat.
    fn gui_started_with_hold_and_a_command() -> FreminalGui {
        use clap::Parser as _;
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        gui.args = Args::parse_from(["freminal", "--hold", "btop"]).with_execute_folded();
        gui
    }

    /// A leaf whose shell is a plain `/bin/sh`, started in `/`, a directory
    /// that exists wherever the tests run.
    fn leaf(id: &str) -> ResolvedLeaf {
        ResolvedLeaf {
            id: id.to_owned(),
            directory: Some("/".to_owned()),
            command: None,
            shell: Some("/bin/sh".to_owned()),
            env: PresetEnv::default(),
            preset: None,
            title: None,
            active: false,
        }
    }

    /// A tab of two side-by-side leaves.
    fn split_tab() -> ResolvedTab {
        ResolvedTab {
            title: None,
            custom_name: None,
            active: false,
            group: None,
            root: Some(ResolvedNode::Split {
                direction: LayoutSplitDirection::Vertical,
                ratio: 0.5,
                first: Box::new(ResolvedNode::Leaf(leaf("left"))),
                second: Box::new(ResolvedNode::Leaf(leaf("right"))),
            }),
        }
    }

    /// What a window in dark mode shows with no theme configured.
    static DEFAULT_DARK: EffectiveTheme = EffectiveTheme {
        palette: freminal_common::themes::SharedTheme::BuiltIn(
            &freminal_common::themes::CATPPUCCIN_MOCHA,
        ),
        color_scheme: ColorScheme::Dark,
    };

    /// A layout spawn into a detached window with the default theme.
    fn test_spawn<'a>(
        repaint_handle: &'a Arc<OnceLock<(freminal_windowing::RepaintProxy, WindowId)>>,
        window_post: &'a Arc<Mutex<WindowPostRenderer>>,
        initial_size: &'a crate::gui::pty::SpawnSize,
    ) -> LayoutPaneSpawn<'a> {
        LayoutPaneSpawn {
            repaint_handle,
            window_post,
            initial_size,
            theme: &DEFAULT_DARK,
            opening: LayoutOpening::Requested,
        }
    }

    /// A tab of one leaf.
    fn single_tab(id: &str) -> ResolvedTab {
        ResolvedTab {
            title: None,
            custom_name: None,
            active: false,
            group: None,
            root: Some(ResolvedNode::Leaf(leaf(id))),
        }
    }

    /// `window` waiting for its OS window, from a layout that is not the session.
    const fn from_library(window: ResolvedWindow) -> PendingLayoutWindow {
        PendingLayoutWindow::new(window, LayoutSource::Library, LayoutOpening::Requested)
    }

    const fn window_of(tabs: Vec<ResolvedTab>) -> ResolvedWindow {
        ResolvedWindow {
            size: None,
            position: None,
            monitor: None,
            tab_groups: Vec::new(),
            tabs,
        }
    }

    /// A tab of one leaf, in the layout group `group` if given.
    fn tab_in(group: Option<&str>) -> ResolvedTab {
        ResolvedTab {
            group: group.map(str::to_owned),
            ..single_tab("t")
        }
    }

    /// [`tab_in`], and the active tab of its window.
    fn active_tab_in(group: Option<&str>) -> ResolvedTab {
        ResolvedTab {
            active: true,
            ..tab_in(group)
        }
    }

    /// A layout group with the given id, name, colour and collapse state.
    fn group_named(
        id: &str,
        name: Option<&str>,
        color: TabGroupColor,
        collapse: GroupCollapse,
    ) -> ResolvedTabGroup {
        ResolvedTabGroup {
            id: id.to_owned(),
            name: name.map(str::to_owned),
            color,
            collapse,
        }
    }

    /// Build `window`'s tabs the way a layout load does.
    fn build_tabs(gui: &FreminalGui, window: &ResolvedWindow) -> crate::gui::tabs::TabManager {
        let repaint_handle = Arc::new(OnceLock::new());
        let window_post = Arc::new(Mutex::new(WindowPostRenderer::new()));
        let (tabs, _commands) = gui.build_tabs_for_window(
            window,
            test_spawn(
                &repaint_handle,
                &window_post,
                &spawn_size_for_grid(80, 24, 8, 16),
            ),
            PaneSpawnSite::LayoutPane,
        );
        tabs.expect("the tabs were built")
    }

    /// A layout window of four tabs: one ungrouped, two in a collapsed group
    /// `a`, and one in an expanded group `b`.
    fn grouped_window(active: usize) -> ResolvedWindow {
        let tabs: Vec<ResolvedTab> = [None, Some("a"), Some("a"), Some("b")]
            .into_iter()
            .enumerate()
            .map(|(i, group)| {
                if i == active {
                    active_tab_in(group)
                } else {
                    tab_in(group)
                }
            })
            .collect();
        ResolvedWindow {
            tab_groups: vec![
                group_named(
                    "a",
                    Some("Work"),
                    TabGroupColor::Blue,
                    GroupCollapse::Collapsed,
                ),
                group_named("b", None, TabGroupColor::Orange, GroupCollapse::Expanded),
            ],
            ..window_of(tabs)
        }
    }

    /// Groups of a layout window come back as groups of the built tabs, with
    /// their name, colour, collapse state and membership.
    #[test]
    fn a_layout_window_builds_its_tab_groups() {
        let (gui, _) = gui_with_windows(&Config::default(), &[1]);
        let tabs = build_tabs(&gui, &grouped_window(0));

        assert_eq!(tabs.tab_count(), 4);
        assert_eq!(tabs.groups().len(), 2);
        let (a, b) = (&tabs.groups()[0], &tabs.groups()[1]);
        assert_eq!(
            members(&tabs),
            [None, Some(a.id.raw()), Some(a.id.raw()), Some(b.id.raw())]
        );
        assert_eq!(a.name.as_deref(), Some("Work"));
        assert_eq!(a.color, TabGroupColor::Blue);
        assert_eq!(a.collapse, GroupCollapse::Collapsed);
        assert_eq!(b.name, None);
        assert_eq!(b.color, TabGroupColor::Orange);
        assert_eq!(b.collapse, GroupCollapse::Expanded);
        assert_invariants(&tabs);
    }

    /// A group saved collapsed that holds the layout's active tab is expanded:
    /// the active tab is never hidden.
    #[test]
    fn a_collapsed_group_holding_the_active_tab_loads_expanded() {
        let (gui, _) = gui_with_windows(&Config::default(), &[1]);
        let tabs = build_tabs(&gui, &grouped_window(2));

        assert_eq!(tabs.active_index(), 2);
        assert_eq!(tabs.groups()[0].collapse, GroupCollapse::Expanded);
        assert_invariants(&tabs);
    }

    /// A tab with no panes is not built, and its group keeps the tabs that
    /// were; a group left with no built tab is dropped.
    #[test]
    fn groups_follow_the_tabs_that_were_built() {
        let (gui, _) = gui_with_windows(&Config::default(), &[1]);
        let rootless = |group: &str| ResolvedTab {
            root: None,
            ..tab_in(Some(group))
        };
        let window = ResolvedWindow {
            tab_groups: vec![
                group_named("a", None, TabGroupColor::Red, GroupCollapse::Expanded),
                group_named("gone", None, TabGroupColor::Green, GroupCollapse::Expanded),
            ],
            ..window_of(vec![
                tab_in(Some("a")),
                rootless("a"),
                tab_in(Some("a")),
                rootless("gone"),
                tab_in(None),
            ])
        };
        let tabs = build_tabs(&gui, &window);

        assert_eq!(tabs.tab_count(), 3);
        assert_eq!(tabs.groups().len(), 1);
        let a = tabs.groups()[0].id.raw();
        assert_eq!(members(&tabs), [Some(a), Some(a), None]);
        assert_invariants(&tabs);
    }

    /// A window with no groups builds no groups.
    #[test]
    fn a_layout_window_without_groups_builds_none() {
        let (gui, _) = gui_with_windows(&Config::default(), &[1]);
        let tabs = build_tabs(&gui, &window_of(vec![single_tab("x"), single_tab("y")]));

        assert_eq!(tabs.groups(), []);
        assert_eq!(members(&tabs), [None, None]);
    }

    /// Saving a session with groups and loading the file back gives the same
    /// groups: names, colours, collapse state and membership (ids are
    /// renamed). A session without groups saves no group keys.
    #[test]
    fn saved_groups_load_back_as_the_same_groups() {
        use clap::Parser as _;
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        // The panes must not run `$SHELL` and the startup files of whoever
        // runs the tests.
        gui.args = Args::parse_from(["freminal", "--shell", "/bin/sh"]);
        let plain = gui
            .build_layout("plain", None)
            .to_toml_string()
            .expect("the layout serializes");
        assert!(!plain.contains("group"), "{plain}");
        assert!(!plain.contains("collapsed"), "{plain}");

        let win = gui
            .windows
            .get_mut(&WindowId::for_test(1))
            .expect("the window exists");
        for i in 1..4 {
            win.tabs.add_tab(dummy_tab(i));
        }
        let a = win.tabs.create_group_from_tab(1).expect("group a");
        win.tabs.add_tab_to_group(2, a).expect("tab 2 joins a");
        win.tabs
            .set_group_name(a, Some("Work".to_owned()))
            .expect("named");
        win.tabs
            .set_group_color(a, TabGroupColor::Magenta)
            .expect("coloured");
        let b = win.tabs.create_group_from_tab(3).expect("group b");
        win.tabs.switch_to(0).expect("tab 0 is active");
        win.tabs
            .set_group_collapse(a, GroupCollapse::Collapsed)
            .expect("a collapses");
        assert_invariants(&win.tabs);

        let saved = gui.build_layout("saved", None);
        let text = saved.to_toml_string().expect("the layout serializes");
        assert!(text.contains("id = \"g1\""), "{text}");
        assert!(text.contains("id = \"g2\""), "{text}");
        assert_eq!(text.matches("collapsed = true").count(), 1, "{text}");

        let loaded = freminal_common::layout::Layout::from_str_content(
            std::path::Path::new("saved.toml"),
            &text,
        )
        .expect("the layout parses")
        .resolve()
        .expect("the layout resolves");
        let window = loaded.windows.first().expect("one window");
        let tabs = build_tabs(&gui, window);

        assert_eq!(tabs.tab_count(), 4);
        let [first, second] = tabs.groups() else {
            panic!("expected two groups, got {:?}", tabs.groups());
        };
        assert_eq!(
            members(&tabs),
            [
                None,
                Some(first.id.raw()),
                Some(first.id.raw()),
                Some(second.id.raw())
            ]
        );
        assert_eq!(first.name.as_deref(), Some("Work"));
        assert_eq!(first.color, TabGroupColor::Magenta);
        assert_eq!(first.collapse, GroupCollapse::Collapsed);
        assert_eq!(second.name, None);
        assert_eq!(
            second.color,
            gui.windows[&WindowId::for_test(1)]
                .tabs
                .group(b)
                .expect("group b")
                .color
        );
        assert_eq!(second.collapse, GroupCollapse::Expanded);
        assert_invariants(&tabs);
    }

    /// A leaf titled `name`, so a built tree can be compared by pane name.
    fn named(name: &str) -> ResolvedNode {
        ResolvedNode::Leaf(ResolvedLeaf {
            title: Some(name.to_owned()),
            ..leaf(name)
        })
    }

    /// [`named`], and the active pane of its tab.
    fn named_active(name: &str) -> ResolvedNode {
        ResolvedNode::Leaf(ResolvedLeaf {
            title: Some(name.to_owned()),
            active: true,
            ..leaf(name)
        })
    }

    /// `first` left of `second`.
    fn beside(ratio: f32, first: ResolvedNode, second: ResolvedNode) -> ResolvedNode {
        ResolvedNode::Split {
            direction: LayoutSplitDirection::Vertical,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    /// `first` above `second`.
    fn above(ratio: f32, first: ResolvedNode, second: ResolvedNode) -> ResolvedNode {
        ResolvedNode::Split {
            direction: LayoutSplitDirection::Horizontal,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    /// The tree written out: direction, ratio and pane titles, with `*` on the
    /// active pane.
    fn shape(node: &ResolvedNode) -> String {
        match node {
            ResolvedNode::Leaf(leaf) => format!(
                "{}{}",
                leaf.title.as_deref().unwrap_or("?"),
                if leaf.active { "*" } else { "" }
            ),
            ResolvedNode::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                let name = match direction {
                    LayoutSplitDirection::Vertical => "beside",
                    LayoutSplitDirection::Horizontal => "above",
                };
                format!("{name} {ratio} ({}, {})", shape(first), shape(second))
            }
        }
    }

    /// Load `root` as the only tab of a window, save that window to layout
    /// text, and return the tree the text describes.
    fn load_and_save(root: ResolvedNode) -> ResolvedNode {
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        let tabs = build_tabs(
            &gui,
            &window_of(vec![ResolvedTab {
                root: Some(root),
                ..single_tab("t")
            }]),
        );
        gui.windows
            .get_mut(&WindowId::for_test(1))
            .expect("the window exists")
            .tabs = tabs;

        let text = gui
            .build_layout("saved", None)
            .to_toml_string()
            .expect("the layout serializes");
        let mut saved = freminal_common::layout::Layout::from_str_content(
            std::path::Path::new("saved.toml"),
            &text,
        )
        .expect("the layout parses")
        .resolve()
        .expect("the layout resolves");
        saved
            .windows
            .remove(0)
            .tabs
            .remove(0)
            .root
            .expect("the tab has panes")
    }

    /// A split whose first side is itself split keeps every pane of that side.
    /// The loader used to keep only the side's first pane, so `B` was lost.
    #[test]
    fn a_layout_split_on_its_first_side_keeps_every_pane() {
        let root = || beside(0.5, above(0.5, named_active("A"), named("B")), named("C"));

        assert_eq!(shape(&load_and_save(root())), shape(&root()));
    }

    /// A second side whose own first side is split keeps its nesting: `D` is
    /// beside both `B` and `C`. The loader used to put it inside `C`.
    #[test]
    fn a_nested_layout_split_on_its_first_side_keeps_its_nesting() {
        let root = || {
            beside(
                0.3,
                named("A"),
                beside(0.6, above(0.7, named("B"), named("C")), named_active("D")),
            )
        };

        assert_eq!(shape(&load_and_save(root())), shape(&root()));
    }

    /// Loading a layout and saving it again gives the same tree: every pane,
    /// where it was, with every ratio and the active pane.
    #[test]
    fn loaded_layouts_save_back_as_the_same_tree() {
        let trees: [fn() -> ResolvedNode; 4] = [
            // Two columns of two.
            || {
                beside(
                    0.3,
                    above(0.6, named("A"), named("B")),
                    above(0.7, named_active("C"), named("D")),
                )
            },
            // Two rows of two.
            || {
                above(
                    0.3,
                    beside(0.6, named("A"), named_active("B")),
                    beside(0.7, named("C"), named("D")),
                )
            },
            // Every split on the first side, all in one direction.
            || {
                beside(
                    0.7,
                    beside(0.6, beside(0.4, named("A"), named("B")), named_active("C")),
                    named("D"),
                )
            },
            // Every split on the second side.
            || {
                beside(
                    0.3,
                    named("A"),
                    above(0.4, named("B"), beside(0.6, named("C"), named_active("D"))),
                )
            },
        ];

        for tree in trees {
            assert_eq!(shape(&load_and_save(tree())), shape(&tree()));
        }
    }

    /// A leaf whose startup command is its own name.
    fn running(name: &str) -> ResolvedNode {
        ResolvedNode::Leaf(ResolvedLeaf {
            command: Some(name.to_owned()),
            ..leaf(name)
        })
    }

    /// Load `root`, made of [`running`] leaves, and return the startup commands
    /// in the order they were queued, having checked that the panes were
    /// spawned in that order too.
    fn start_order(root: ResolvedNode) -> Vec<String> {
        let (gui, _) = gui_with_windows(&Config::default(), &[1]);
        let repaint_handle = Arc::new(OnceLock::new());
        let window_post = Arc::new(Mutex::new(WindowPostRenderer::new()));

        let (_tabs, commands) = gui.build_tabs_for_window(
            &window_of(vec![ResolvedTab {
                root: Some(root),
                ..single_tab("t")
            }]),
            test_spawn(
                &repaint_handle,
                &window_post,
                &spawn_size_for_grid(80, 24, 8, 16),
            ),
            PaneSpawnSite::LayoutPane,
        );

        assert!(
            commands.is_sorted_by_key(|(id, _)| id.raw()),
            "pane ids are handed out in start order: {commands:?}"
        );
        commands.into_iter().map(|(_, name)| name).collect()
    }

    /// Panes start, and their commands are queued, first side before second,
    /// when only second sides are split.
    #[test]
    fn layout_panes_split_on_second_sides_start_first_side_first() {
        let root = beside(
            0.5,
            running("A"),
            above(0.5, running("B"), beside(0.5, running("C"), running("D"))),
        );

        assert_eq!(start_order(root), ["A", "B", "C", "D"]);
    }

    /// The same order holds when a first side is split.
    #[test]
    fn layout_panes_split_on_first_sides_start_first_side_first() {
        let root = beside(
            0.5,
            above(0.5, running("A"), running("B")),
            above(0.5, running("C"), running("D")),
        );

        assert_eq!(start_order(root), ["A", "B", "C", "D"]);
    }

    /// A leaf with a startup command that cannot start: its shell does not
    /// exist.
    fn broken() -> ResolvedNode {
        ResolvedNode::Leaf(ResolvedLeaf {
            shell: Some("/nonexistent/freminal-test-shell".to_owned()),
            command: Some("broken".to_owned()),
            ..leaf("broken")
        })
    }

    /// A pane that cannot start leaves out its own split only: `D`, further out
    /// in the tree, still loads where it belongs. The loader used to leave it
    /// out too.
    #[test]
    fn a_layout_pane_that_cannot_start_does_not_stop_panes_further_out() {
        let root = beside(
            0.3,
            named_active("A"),
            beside(0.6, above(0.7, named("B"), broken()), named("D")),
        );
        let expected = beside(0.3, named_active("A"), beside(0.6, named("B"), named("D")));

        assert_eq!(shape(&load_and_save(root)), shape(&expected));
    }

    /// When the first pane of a second side cannot start, that whole side is
    /// left out, and none of its startup commands is queued.
    #[test]
    fn a_layout_second_side_whose_first_pane_cannot_start_is_left_out() {
        let root = beside(0.5, running("A"), above(0.5, broken(), running("C")));

        assert_eq!(start_order(root), ["A"]);
    }

    /// A tab whose first pane cannot start is not built; the other tabs are.
    #[test]
    fn a_layout_tab_whose_first_pane_cannot_start_is_not_built() {
        let (gui, _) = gui_with_windows(&Config::default(), &[1]);
        let tab = |root| ResolvedTab {
            root: Some(root),
            ..single_tab("t")
        };

        let tabs = build_tabs(
            &gui,
            &window_of(vec![
                tab(beside(0.5, broken(), named("B"))),
                tab(named("C")),
            ]),
        );

        assert_eq!(tabs.tab_count(), 1);
        let panes = tabs
            .active_tab()
            .pane_tree
            .iter_panes()
            .expect("the tab has panes");
        let titles: Vec<&str> = panes.iter().map(|pane| pane.title.as_str()).collect();
        assert_eq!(titles, ["C"]);
    }

    /// The spawn of a shell pane that is held when its child exits.
    const fn shell_and_hold() -> RecordedSpawn {
        RecordedSpawn {
            program: RecordedProgram::Shell,
            exit_policy: PaneExitPolicy::Hold,
        }
    }

    /// The spawn of a shell pane that closes when its child exits.
    const fn shell_and_close() -> RecordedSpawn {
        RecordedSpawn {
            program: RecordedProgram::Shell,
            exit_policy: PaneExitPolicy::Close,
        }
    }

    /// In the startup layout's first tab only its first pane gets the startup
    /// site (held with `--hold`); the other leaves are ordinary layout panes.
    /// None of them runs the command-line command.
    #[test]
    fn a_startup_layout_tab_holds_only_its_first_pane() {
        let gui = gui_started_with_hold_and_a_command();
        let repaint_handle = Arc::new(OnceLock::new());
        let window_post = Arc::new(Mutex::new(WindowPostRenderer::new()));
        drop(spawn_recorder::take());

        let built = gui.build_tab_from_resolved(
            &split_tab(),
            &NewTabSpec {
                id: TabId::first(),
                first_pane_site: PaneSpawnSite::StartupLayoutFirstPane,
            },
            test_spawn(
                &repaint_handle,
                &window_post,
                &spawn_size_for_grid(80, 24, 8, 16),
            ),
            &mut Vec::new(),
        );

        assert!(built.is_some(), "the tab was built");
        assert_eq!(
            spawn_recorder::take(),
            vec![shell_and_hold(), shell_and_close()]
        );
    }

    /// When the first side of the startup tab's root split is itself split,
    /// `--hold` still holds the tab's first pane, the first one spawned, and no
    /// other.
    #[test]
    fn a_startup_layout_tab_split_on_its_first_side_holds_only_its_first_pane() {
        let gui = gui_started_with_hold_and_a_command();
        let repaint_handle = Arc::new(OnceLock::new());
        let window_post = Arc::new(Mutex::new(WindowPostRenderer::new()));
        drop(spawn_recorder::take());

        let built = gui.build_tab_from_resolved(
            &ResolvedTab {
                root: Some(beside(0.5, above(0.5, named("A"), named("B")), named("C"))),
                ..single_tab("t")
            },
            &NewTabSpec {
                id: TabId::first(),
                first_pane_site: PaneSpawnSite::StartupLayoutFirstPane,
            },
            test_spawn(
                &repaint_handle,
                &window_post,
                &spawn_size_for_grid(80, 24, 8, 16),
            ),
            &mut Vec::new(),
        );

        assert_eq!(
            spawn_recorder::take(),
            vec![shell_and_hold(), shell_and_close(), shell_and_close()]
        );
        let (tab, _) = built.expect("the tab was built");
        let panes = tab.pane_tree.iter_panes().expect("the tab has panes");
        let titles: Vec<&str> = panes.iter().map(|pane| pane.title.as_str()).collect();
        assert_eq!(titles, ["A", "B", "C"]);
        assert!(
            panes
                .iter()
                .skip(1)
                .all(|pane| panes[0].id.raw() < pane.id.raw()),
            "the held spawn, the first one made, is the tab's first pane"
        );
    }

    /// Of a window's tabs only the first can hold its first pane: a later tab's
    /// first pane is an ordinary layout pane.
    #[test]
    fn only_the_first_tab_of_a_startup_layout_window_has_the_startup_site() {
        let gui = gui_started_with_hold_and_a_command();
        let repaint_handle = Arc::new(OnceLock::new());
        let window_post = Arc::new(Mutex::new(WindowPostRenderer::new()));
        drop(spawn_recorder::take());

        let (tabs, _commands) = gui.build_tabs_for_window(
            &window_of(vec![single_tab("one"), single_tab("two")]),
            test_spawn(
                &repaint_handle,
                &window_post,
                &spawn_size_for_grid(80, 24, 8, 16),
            ),
            PaneSpawnSite::StartupLayoutFirstPane,
        );

        assert_eq!(tabs.map(|t| t.iter().count()), Some(2), "both tabs built");
        assert_eq!(
            spawn_recorder::take(),
            vec![shell_and_hold(), shell_and_close()]
        );
    }

    /// A layout loaded into a running window is never the startup layout:
    /// every pane is an ordinary layout pane, so none is held and none runs the
    /// command-line command.
    #[test]
    fn a_layout_loaded_at_runtime_holds_no_pane() {
        let mut gui = gui_started_with_hold_and_a_command();
        drop(spawn_recorder::take());

        let _commands = gui.apply_layout_to_window(
            &window_of(vec![split_tab(), single_tab("other")]),
            LayoutSource::Library,
            LayoutOpening::Requested,
            WindowId::for_test(1),
        );

        assert_eq!(
            spawn_recorder::take(),
            vec![shell_and_close(), shell_and_close(), shell_and_close()]
        );
        let tab_count = gui
            .windows
            .get(&WindowId::for_test(1))
            .map(|win| win.tabs.iter().count());
        assert_eq!(
            tab_count,
            Some(2),
            "the layout's tabs replaced the window's"
        );
    }

    /// A layout loaded into a running window starts that window's hidden-pane
    /// sizing over: the old tabs' recency, targets and in-flight resizes name
    /// panes that no longer exist.
    #[test]
    fn a_runtime_layout_load_resets_the_windows_hidden_sizing() {
        use crate::gui::hidden_sizing::{CellSizes, FontSizes, HiddenGeometry};
        use crate::gui::pane_grid::PaneGridMetrics;
        use freminal_common::geometry::{Rect, point};

        // Two tabs: a window with no hidden pane runs no hidden-pane sizing,
        // so only this one records a frame.
        let (mut gui, _) = gui_with_windows(&Config::default(), &[2]);
        {
            let win = gui
                .windows
                .get_mut(&WindowId::for_test(1))
                .unwrap_or_else(|| panic!("window 1 exists"));
            assert!(
                !win.hidden_sizing.has_laid_out(),
                "a new window starts fresh"
            );
            win.hidden_sizing.frame(
                &mut win.tabs,
                std::time::Instant::now(),
                HiddenGeometry {
                    central_rect: Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0)),
                    metrics: PaneGridMetrics {
                        logical_char_w: 10.0,
                        logical_char_h: 20.0,
                        gutter_inset_logical: 0.0,
                        pane_title_bar: freminal_common::config::PaneTitleBar::Never,
                    },
                    fonts: FontSizes {
                        base: 14.0,
                        active: 14.0,
                    },
                },
                CellSizes::new((10, 20), 1.0, &|_| None),
                0,
            );
            assert!(win.hidden_sizing.has_laid_out(), "the frame was recorded");
        }

        let _commands = gui.apply_layout_to_window(
            &window_of(vec![single_tab("only")]),
            LayoutSource::Library,
            LayoutOpening::Requested,
            WindowId::for_test(1),
        );

        let win = gui
            .windows
            .get(&WindowId::for_test(1))
            .unwrap_or_else(|| panic!("window 1 exists"));
        assert!(
            !win.hidden_sizing.has_laid_out(),
            "the replaced tabs are sized afresh"
        );
    }

    /// A layout window asking for a monitor, with no size or position.
    fn window_on_monitor(monitor: u32) -> ResolvedWindow {
        ResolvedWindow {
            monitor: Some(monitor),
            ..window_of(vec![single_tab("only")])
        }
    }

    /// The geometry a window on monitor `monitor` with nothing else set asks
    /// for.
    const fn monitor_only(monitor: u32) -> crate::gui::window::PendingGeometry {
        crate::gui::window::PendingGeometry {
            size: None,
            position: None,
            monitor: Some(monitor),
        }
    }

    /// A layout loaded into a running window carries its `monitor` to the
    /// window, so the window is moved there on its next frame.
    #[test]
    fn a_runtime_layout_load_carries_the_windows_monitor() {
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);

        let _commands = gui.apply_layout_to_window(
            &window_on_monitor(1),
            LayoutSource::Library,
            LayoutOpening::Requested,
            WindowId::for_test(1),
        );

        let pending = gui
            .windows
            .get(&WindowId::for_test(1))
            .and_then(|win| win.pending_geometry);
        assert_eq!(pending, Some(monitor_only(1)));
    }

    /// The startup layout's first window already exists when the layout
    /// applies, so its monitor is applied on its next frame.
    #[test]
    fn the_startup_layout_window_carries_its_monitor() {
        let mut gui = gui_started_with_hold_and_a_command();
        gui.pending_layout_windows
            .push_back(from_library(window_on_monitor(2)));
        let ctx = egui::Context::default();

        let built = gui.build_window_from_pending_layout(
            WindowId::for_test(2),
            &ctx,
            None,
            (800, 600),
            ColorScheme::Dark,
            Some(super::tests::startup_window_handles()),
        );

        assert!(built.is_some(), "the startup window was built");
        let pending = gui
            .windows
            .get(&WindowId::for_test(2))
            .and_then(|win| win.pending_geometry);
        assert_eq!(pending, Some(monitor_only(2)));
    }

    /// A window built from a pending layout makes its own widget, which in a
    /// test must not depend on the fonts the host has installed.
    #[test]
    fn a_window_built_from_a_pending_layout_reads_no_host_fonts() {
        let mut gui = gui_started_with_hold_and_a_command();
        gui.pending_layout_windows
            .push_back(from_library(window_on_monitor(1)));
        let ctx = egui::Context::default();

        let built = gui.build_window_from_pending_layout(
            WindowId::for_test(2),
            &ctx,
            None,
            (800, 600),
            ColorScheme::Dark,
            None,
        );

        assert!(built.is_some(), "the window was built");
        let win = gui
            .windows
            .get(&WindowId::for_test(2))
            .expect("the built window is registered");
        assert_eq!(
            win.terminal_widget.chrome_font_source(),
            crate::gui::fonts::FontSource::Test,
            "the chrome fonts read the host"
        );
        assert_eq!(
            win.terminal_widget.terminal_font_source(),
            crate::gui::fonts::FontSource::Test,
            "the terminal fonts read the host"
        );
    }

    /// A saved layout records each window's absolute desktop position and no
    /// monitor, so loading it asks for that same absolute position: the
    /// window goes back where it was.
    #[test]
    fn a_saved_window_position_loads_back_as_the_same_absolute_position() {
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        if let Some(win) = gui.windows.get_mut(&WindowId::for_test(1)) {
            win.last_known_size = Some([900, 700]);
            win.last_known_position = Some([2000, 150]);
        }

        let saved = gui.build_layout("saved", None);
        let toml = saved.to_toml_string().expect("the layout serializes");
        let loaded = freminal_common::layout::Layout::from_str_content(
            std::path::Path::new("saved.toml"),
            &toml,
        )
        .expect("the layout parses")
        .resolve()
        .expect("the layout resolves");

        let window = loaded.windows.first().expect("one window");
        assert_eq!(
            crate::gui::window::PendingGeometry::of_layout_window(window),
            Some(crate::gui::window::PendingGeometry {
                size: Some([900, 700]),
                position: Some([2000, 150]),
                monitor: None,
            })
        );
    }

    /// The window built from the pre-allocated startup handles is the startup
    /// window: only its first pane is held. The next layout window, built with
    /// no pre-allocated handles, is an ordinary one: none of its panes is.
    /// This pins the hand-off from `build_window_from_pending_layout` to
    /// `build_tabs_for_window`, which neither half's own test covers.
    #[test]
    fn the_startup_layout_window_alone_holds_its_first_pane() {
        let mut gui = gui_started_with_hold_and_a_command();
        gui.pending_layout_windows
            .push_back(from_library(window_of(vec![
                split_tab(),
                single_tab("other"),
            ])));
        gui.pending_layout_windows
            .push_back(from_library(window_of(vec![split_tab()])));
        let ctx = egui::Context::default();
        drop(spawn_recorder::take());

        let startup = gui.build_window_from_pending_layout(
            WindowId::for_test(2),
            &ctx,
            None,
            (800, 600),
            ColorScheme::Dark,
            Some(super::tests::startup_window_handles()),
        );
        assert!(startup.is_some(), "the startup window was built");
        assert_eq!(
            spawn_recorder::take(),
            vec![shell_and_hold(), shell_and_close(), shell_and_close()],
            "only the startup window's first pane is held"
        );

        let later = gui.build_window_from_pending_layout(
            WindowId::for_test(3),
            &ctx,
            None,
            (800, 600),
            ColorScheme::Dark,
            None,
        );
        assert!(later.is_some(), "the later window was built");
        assert_eq!(
            spawn_recorder::take(),
            vec![shell_and_close(), shell_and_close()],
            "no pane of a later layout window is held"
        );
    }

    /// The scale factor the fixture window publishes in the tests below.
    const PUBLISHED_PPP: f32 = 2.0;

    /// A GUI with one window; its terminal cell size in physical pixels.
    fn gui_with_one_window(config: &Config) -> (FreminalGui, (u32, u32)) {
        let (gui, _) = gui_with_windows(config, &[1]);
        let cell = gui
            .windows
            .get(&WindowId::for_test(1))
            .map_or((0, 0), |win| win.terminal_widget.cell_size());
        assert!(cell.0 > 0 && cell.1 > 0, "the fixture font is measured");
        (gui, cell)
    }

    /// Make the window look as if a frame had rendered at `central_rect`.
    fn publish_frame(gui: &mut FreminalGui, central_rect: egui::Rect, ppp: f32) {
        let win = gui
            .windows
            .get_mut(&WindowId::for_test(1))
            .unwrap_or_else(|| panic!("window 1 exists"));
        let active = win.tabs.active_tab().active_pane;
        win.published.publish_cached_central_rect(central_rect);
        win.published.publish_pane_pointer_report_inputs(
            active,
            PanePointerReportInputs {
                pixels_per_point: ppp,
                ..PanePointerReportInputs::default()
            },
        );
    }

    /// Load a layout of three panes into window 1 and return the grid each
    /// pane was spawned at.
    fn grids_of_a_runtime_layout_load(gui: &mut FreminalGui) -> Vec<(usize, usize)> {
        let _commands = gui.apply_layout_to_window(
            &window_of(vec![split_tab(), single_tab("other")]),
            LayoutSource::Library,
            LayoutOpening::Requested,
            WindowId::for_test(1),
        );
        let Some(win) = gui.windows.get(&WindowId::for_test(1)) else {
            panic!("window 1 exists");
        };
        let mut grids = Vec::new();
        for tab in &win.tabs {
            let Ok(panes) = tab.pane_tree.iter_panes() else {
                panic!("a layout tab has panes");
            };
            grids.extend(panes.into_iter().map(|pane| pane.view_state.last_sent_size));
        }
        grids
    }

    /// A window that has rendered a frame hands its layout's panes the grid
    /// of its central rect, gutter and scale factor included, not the default
    /// grid, so the visible panes do not reflow on first show.
    #[test]
    fn a_runtime_layout_load_spawns_at_the_grid_of_the_published_central_rect() {
        let (mut gui, (cell_w, cell_h)) = gui_with_one_window(&Config::default());
        let logical_w = f32::from(u16::try_from(cell_w).unwrap_or(u16::MAX)) / PUBLISHED_PPP;
        let logical_h = f32::from(u16::try_from(cell_h).unwrap_or(u16::MAX)) / PUBLISHED_PPP;
        let gutter = GutterPosition::Left.total_inset_px() / PUBLISHED_PPP;
        // 50 columns and 20 rows, plus half a cell of slack on each axis.
        let central_rect = egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(logical_w.mul_add(50.5, gutter), logical_h * 20.5),
        );
        publish_frame(&mut gui, central_rect, PUBLISHED_PPP);

        let grids = grids_of_a_runtime_layout_load(&mut gui);

        assert_eq!(grids, vec![(50, 20); 3]);
    }

    /// With the command-block gutter disabled no width is reserved for it.
    #[test]
    fn a_runtime_layout_load_reserves_no_gutter_when_command_blocks_are_off() {
        let mut config = Config::default();
        config.command_blocks.enabled = false;
        let (mut gui, (cell_w, cell_h)) = gui_with_one_window(&config);
        let logical_w = f32::from(u16::try_from(cell_w).unwrap_or(u16::MAX)) / PUBLISHED_PPP;
        let logical_h = f32::from(u16::try_from(cell_h).unwrap_or(u16::MAX)) / PUBLISHED_PPP;
        let central_rect = egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(logical_w * 50.5, logical_h * 20.5),
        );
        publish_frame(&mut gui, central_rect, PUBLISHED_PPP);

        let grids = grids_of_a_runtime_layout_load(&mut gui);

        assert_eq!(grids, vec![(50, 20); 3]);
    }

    /// Without a published scale factor the central rect cannot be measured,
    /// so the window's inner size is used.
    #[test]
    fn a_runtime_layout_load_without_a_published_scale_uses_the_inner_size() {
        let (mut gui, (cell_w, cell_h)) = gui_with_one_window(&Config::default());
        if let Some(win) = gui.windows.get_mut(&WindowId::for_test(1)) {
            win.published
                .publish_cached_central_rect(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(10_000.0, 10_000.0),
                ));
            win.last_known_size = Some([cell_w * 60 + 1, cell_h * 30 + 1]);
        }

        let grids = grids_of_a_runtime_layout_load(&mut gui);

        assert_eq!(grids, vec![(60, 30); 3]);
    }

    /// A window that has not rendered yet but has a known inner size spawns
    /// the grid that size fits, as the startup sites do.
    #[test]
    fn a_runtime_layout_load_into_an_unrendered_window_uses_the_inner_size() {
        let (mut gui, (cell_w, cell_h)) = gui_with_one_window(&Config::default());
        if let Some(win) = gui.windows.get_mut(&WindowId::for_test(1)) {
            win.last_known_size = Some([cell_w * 70 + 1, cell_h * 25 + 1]);
        }

        let grids = grids_of_a_runtime_layout_load(&mut gui);

        assert_eq!(grids, vec![(70, 25); 3]);
    }

    /// A window with neither a published frame nor a known size spawns the
    /// default grid.
    #[test]
    fn a_runtime_layout_load_with_no_geometry_uses_the_default_grid() {
        let (mut gui, _) = gui_with_one_window(&Config::default());

        let grids = grids_of_a_runtime_layout_load(&mut gui);

        let default = (usize::from(DEFAULT_WIDTH), usize::from(DEFAULT_HEIGHT));
        assert_eq!(grids, vec![default; 3]);
    }

    fn config_with_mode(mode: ThemeMode) -> Config {
        let mut config = Config::default();
        config.theme.mode = mode;
        config
    }

    /// `(mode, OS preference, expected palette, expected scheme)` for the
    /// default theme pair (Catppuccin Mocha dark, Catppuccin Latte light).
    const THEME_CASES: [(
        ThemeMode,
        ColorScheme,
        &freminal_common::themes::ThemePalette,
        ColorScheme,
    ); 6] = [
        (
            ThemeMode::Auto,
            ColorScheme::Dark,
            &CATPPUCCIN_MOCHA,
            ColorScheme::Dark,
        ),
        (
            ThemeMode::Auto,
            ColorScheme::Light,
            &CATPPUCCIN_LATTE,
            ColorScheme::Light,
        ),
        (
            ThemeMode::Dark,
            ColorScheme::Dark,
            &CATPPUCCIN_MOCHA,
            ColorScheme::Dark,
        ),
        (
            ThemeMode::Dark,
            ColorScheme::Light,
            &CATPPUCCIN_MOCHA,
            ColorScheme::Dark,
        ),
        (
            ThemeMode::Light,
            ColorScheme::Dark,
            &CATPPUCCIN_LATTE,
            ColorScheme::Light,
        ),
        (
            ThemeMode::Light,
            ColorScheme::Light,
            &CATPPUCCIN_LATTE,
            ColorScheme::Light,
        ),
    ];

    /// The state a layout pane is seeded with before its PTY thread starts
    /// carries the window's effective palette and scheme, in both layout
    /// paths: a window built from a pending layout (the OS preference the
    /// window is created with) and a layout loaded into a running window
    /// (the window's stored preference). Nothing is spawned.
    #[test]
    fn layout_panes_are_seeded_with_the_effective_theme() {
        for (mode, os_scheme, palette, scheme) in THEME_CASES {
            let (mut gui, _) = gui_with_windows(&config_with_mode(mode), &[1]);
            let win = gui
                .windows
                .get_mut(&WindowId::for_test(1))
                .unwrap_or_else(|| panic!("window 1 exists"));
            win.os_color_scheme = os_scheme;
            let running_window = win.os_color_scheme;

            for (path, os_preference) in [
                ("pending layout window", os_scheme),
                ("layout loaded at runtime", running_window),
            ] {
                let seed = gui.pane_initial_state(gui.shown_theme(os_preference));
                assert_eq!(
                    seed.theme.name, palette.name,
                    "{path}, {mode:?}, OS {os_scheme:?}: palette"
                );
                assert_eq!(
                    seed.color_scheme, scheme,
                    "{path}, {mode:?}, OS {os_scheme:?}: scheme"
                );
            }
        }
    }

    /// A running window whose OS preference changes after a layout was loaded
    /// corrects its panes: `send_effective_theme` sends each the new palette,
    /// and each pane's published snapshot EVENTUALLY shows it. The PTY thread
    /// applies the change asynchronously and offers the test no publish
    /// notification, so this polls each pane's latest snapshot.
    #[test]
    fn a_running_window_corrects_its_layout_panes_after_an_os_change() {
        let (mut gui, _) = gui_with_windows(&config_with_mode(ThemeMode::Auto), &[1]);
        let _commands = gui.apply_layout_to_window(
            &window_of(vec![split_tab(), single_tab("other")]),
            LayoutSource::Library,
            LayoutOpening::Requested,
            WindowId::for_test(1),
        );
        let win = gui
            .windows
            .get_mut(&WindowId::for_test(1))
            .unwrap_or_else(|| panic!("window 1 exists"));
        win.os_color_scheme = ColorScheme::Dark;

        win.send_effective_theme(&gui.config, None);

        let mut count = 0;
        for tab in &win.tabs {
            let panes = tab
                .pane_tree
                .iter_panes()
                .unwrap_or_else(|e| panic!("iter_panes: {e}"));
            for pane in panes {
                count += 1;
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
                // The placeholder snapshot a pane starts with (zero width)
                // also carries the dark palette, so only a published one counts.
                loop {
                    let snap = pane.arc_swap.load();
                    if snap.term_width > 0 && snap.theme.name == CATPPUCCIN_MOCHA.name {
                        break;
                    }
                    assert!(
                        std::time::Instant::now() < deadline,
                        "pane {} never showed the dark palette",
                        pane.id
                    );
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
        }
        assert!(count > 1, "the layout built several panes");
    }

    /// A leaf opened with `preset` that has no shell of its own.
    fn preset_leaf(preset: &str) -> ResolvedLeaf {
        ResolvedLeaf {
            preset: Some(preset.to_owned()),
            shell: None,
            ..leaf("main")
        }
    }

    fn tab_of(leaf: ResolvedLeaf) -> ResolvedTab {
        ResolvedTab {
            root: Some(ResolvedNode::Leaf(leaf)),
            ..single_tab("main")
        }
    }

    /// A GUI whose config has the preset `work`: `shell`, a command, two
    /// variables and its own themes.
    fn gui_with_work_preset(shell: &str) -> FreminalGui {
        let preset = Preset {
            dark_theme: Some("dracula".to_owned()),
            light_theme: Some("solarized-light".to_owned()),
            shell: Some(shell.to_owned()),
            command: Some(": preset".to_owned()),
            env: PresetEnv::new(std::collections::BTreeMap::from([
                ("PRESET_VAR".to_owned(), "preset".to_owned()),
                ("SHARED_VAR".to_owned(), "preset".to_owned()),
            ])),
            ..Preset::default()
        };
        let config = with_presets(Config::default(), &[("work", preset)]);
        gui_with_windows(&config, &[1]).0
    }

    /// Load `leaf` into the fixture window and return its pane's commands.
    fn load(gui: &mut FreminalGui, leaf: ResolvedLeaf, opening: LayoutOpening) -> Vec<String> {
        gui.apply_layout_to_window(
            &window_of(vec![tab_of(leaf)]),
            LayoutSource::Library,
            opening,
            WindowId::for_test(1),
        )
        .into_iter()
        .map(|(_, command)| command)
        .collect()
    }

    fn loaded_pane(gui: &FreminalGui) -> &crate::gui::panes::Pane {
        gui.windows
            .get(&WindowId::for_test(1))
            .and_then(|win| win.tabs.active_tab().active_pane())
            .expect("the loaded pane")
    }

    #[test]
    fn a_leaf_with_a_preset_opens_with_it() {
        let (_dir, shell) = private_shell();
        let mut gui = gui_with_work_preset(&shell);

        let commands = load(&mut gui, preset_leaf("work"), LayoutOpening::Requested);

        assert_eq!(commands, [": preset"]);
        let pane = loaded_pane(&gui);
        assert_eq!(pane.preset.name(), Some("work"));
        assert_eq!(
            pane.shell_program.as_deref(),
            Some(std::path::Path::new(&shell))
        );
        let answer = ask_shell(&pane.input_tx, &["PRESET_VAR", "SHARED_VAR"]);
        assert!(
            answer.ends_with("|PRESET_VAR=preset|SHARED_VAR=preset"),
            "{answer}"
        );
        assert_eq!(gui.toasts.borrow().len(), 0);
    }

    #[test]
    fn values_set_on_a_leaf_win_over_its_preset() {
        let (_preset_dir, preset_shell) = private_shell();
        let (_leaf_dir, leaf_shell) = private_shell();
        let mut gui = gui_with_work_preset(&preset_shell);
        let leaf = ResolvedLeaf {
            shell: Some(leaf_shell.clone()),
            command: Some(": leaf".to_owned()),
            env: PresetEnv::new(std::collections::BTreeMap::from([(
                "SHARED_VAR".to_owned(),
                "leaf".to_owned(),
            )])),
            ..preset_leaf("work")
        };

        let commands = load(&mut gui, leaf, LayoutOpening::Requested);

        assert_eq!(commands, [": leaf"]);
        let pane = loaded_pane(&gui);
        assert_eq!(
            pane.shell_program.as_deref(),
            Some(std::path::Path::new(&leaf_shell))
        );
        let answer = ask_shell(&pane.input_tx, &["PRESET_VAR", "SHARED_VAR"]);
        assert!(
            answer.ends_with("|PRESET_VAR=preset|SHARED_VAR=leaf"),
            "{answer}"
        );
    }

    #[test]
    fn a_leaf_naming_an_unconfigured_preset_opens_without_it_and_says_so() {
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        let leaf = ResolvedLeaf {
            preset: Some("nowhere".to_owned()),
            ..leaf("main")
        };

        let commands = load(&mut gui, leaf, LayoutOpening::Requested);

        assert_eq!(commands, Vec::<String>::new());
        assert_eq!(loaded_pane(&gui).preset.name(), Some("nowhere"));
        let toasts = gui.toasts.borrow();
        assert_eq!(toasts.len(), 1);
        assert_eq!(
            toasts.last_text(),
            Some((
                "Layout pane 'main' opened without its preset",
                Some("Preset 'nowhere' is not configured.")
            ))
        );
    }

    #[test]
    fn an_empty_preset_name_on_a_leaf_is_no_preset() {
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        let leaf = ResolvedLeaf {
            preset: Some(String::new()),
            ..leaf("main")
        };

        let commands = load(&mut gui, leaf, LayoutOpening::Requested);

        assert_eq!(commands, Vec::<String>::new());
        assert_eq!(loaded_pane(&gui).preset.name(), None);
        assert_eq!(gui.toasts.borrow().len(), 0);
        let saved = gui
            .build_layout("saved", None)
            .to_toml_string()
            .expect("serialize");
        assert!(!saved.contains("preset"), "{saved}");
    }

    #[test]
    fn a_restored_session_types_the_command_of_a_leaf_but_no_preset_command() {
        let (_dir, shell) = private_shell();
        let mut gui = gui_with_work_preset(&shell);

        let commands = load(&mut gui, preset_leaf("work"), LayoutOpening::StartupRestore);
        assert_eq!(commands, Vec::<String>::new());

        let own = ResolvedLeaf {
            command: Some(": leaf".to_owned()),
            ..preset_leaf("work")
        };
        let commands = load(&mut gui, own, LayoutOpening::StartupRestore);
        assert_eq!(commands, [": leaf"]);
    }

    /// The startup layout and its extra windows are built from pending
    /// windows rather than loaded into a running one, and follow the same
    /// rules.
    #[test]
    fn a_pending_layout_window_types_a_preset_command_unless_restored_at_startup() {
        let (_dir, shell) = private_shell();
        for (source, opening, expected) in [
            (
                LayoutSource::Library,
                LayoutOpening::Requested,
                vec![": preset"],
            ),
            (
                LayoutSource::LastSession,
                LayoutOpening::Requested,
                vec![": preset"],
            ),
            (
                LayoutSource::LastSession,
                LayoutOpening::StartupRestore,
                vec![],
            ),
        ] {
            let mut gui = gui_with_work_preset(&shell);
            gui.pending_layout_windows
                .push_back(PendingLayoutWindow::new(
                    window_of(vec![tab_of(preset_leaf("work"))]),
                    source,
                    opening,
                ));

            let commands = gui
                .build_window_from_pending_layout(
                    WindowId::for_test(2),
                    &egui::Context::default(),
                    None,
                    (640, 480),
                    ColorScheme::Dark,
                    None,
                )
                .expect("the window was built");

            let commands: Vec<&str> = commands.iter().map(|(_, c)| c.as_str()).collect();
            assert_eq!(commands, expected, "{source:?} {opening:?}");
            let pane = gui
                .windows
                .get(&WindowId::for_test(2))
                .and_then(|win| win.tabs.active_tab().active_pane())
                .expect("the built pane");
            assert_eq!(pane.preset.name(), Some("work"));
            assert_eq!(
                pane.shell_program.as_deref(),
                Some(std::path::Path::new(&shell))
            );
        }
    }

    // -----------------------------------------------------------------------
    //  Saving presets
    // -----------------------------------------------------------------------

    /// A GUI with the presets `work` and `play`, whose window has loaded one
    /// tab of three panes, left to right: `work`, `play` and no preset.
    fn gui_with_three_preset_panes() -> FreminalGui {
        let preset = |shell: &str| Preset {
            shell: Some(shell.to_owned()),
            ..Preset::default()
        };
        let config = with_presets(
            Config::default(),
            &[("work", preset("/bin/sh")), ("play", preset("/bin/sh"))],
        );
        let mut gui = gui_with_windows(&config, &[1]).0;
        let pane = |preset: Option<&str>| {
            ResolvedNode::Leaf(ResolvedLeaf {
                preset: preset.map(str::to_owned),
                ..leaf("pane")
            })
        };
        let tab = ResolvedTab {
            root: Some(beside(
                0.5,
                pane(Some("work")),
                beside(0.5, pane(Some("play")), pane(None)),
            )),
            ..single_tab("main")
        };
        gui.apply_layout_to_window(
            &window_of(vec![tab]),
            LayoutSource::Library,
            LayoutOpening::Requested,
            WindowId::for_test(1),
        );
        gui
    }

    /// The preset written for each leaf of the first saved tab, in tree
    /// order, after checking that no split node has one.
    fn saved_presets(gui: &FreminalGui) -> Vec<Option<String>> {
        let layout = gui.build_layout("saved", None);
        let panes = &layout.windows[0].tabs[0].panes;
        assert!(panes.iter().all(|p| p.is_leaf() || p.preset.is_none()));
        panes
            .iter()
            .filter(|pane| pane.is_leaf())
            .map(|pane| pane.preset.clone())
            .collect()
    }

    /// Give the pane at `index` of the fixture tab the preset `name`, or none.
    fn switch_preset(gui: &mut FreminalGui, index: usize, name: Option<&str>) {
        let preset = name.map_or_else(PanePreset::default, |name| {
            PanePreset::named(name, &gui.config)
        });
        let theme = gui.shown_theme(ColorScheme::Dark);
        let win = gui
            .windows
            .get_mut(&WindowId::for_test(1))
            .expect("the window");
        let id = win.tabs.active_tab().pane_tree.iter_panes().expect("panes")[index].id;
        win.set_pane_preset(id, preset, theme, None);
    }

    fn names(names: [Option<&str>; 3]) -> Vec<Option<String>> {
        names.map(|name| name.map(str::to_owned)).to_vec()
    }

    #[test]
    fn a_saved_tab_writes_each_panes_preset() {
        let gui = gui_with_three_preset_panes();

        assert_eq!(
            saved_presets(&gui),
            names([Some("work"), Some("play"), None])
        );
        let text = gui
            .build_layout("saved", None)
            .to_toml_string()
            .expect("serialize");
        assert_eq!(text.matches("preset =").count(), 2, "{text}");
    }

    #[test]
    fn a_switched_pane_is_saved_with_the_preset_it_has_now() {
        let mut gui = gui_with_three_preset_panes();

        switch_preset(&mut gui, 0, Some("play"));
        switch_preset(&mut gui, 1, None);
        switch_preset(&mut gui, 2, Some("gone"));

        assert_eq!(
            saved_presets(&gui),
            names([Some("play"), None, Some("gone")])
        );
    }

    /// Only the name is saved: a preset's values written beside it would win
    /// over later edits to the preset.
    #[test]
    fn a_saved_layout_opened_from_the_library_types_the_preset_command() {
        let (_shell_dir, shell) = private_shell();
        let preset = Preset {
            shell: Some(shell.clone()),
            command: Some(": preset".to_owned()),
            env: PresetEnv::new(std::collections::BTreeMap::from([(
                "PRESET_VAR".to_owned(),
                "PRESET-SECRET".to_owned(),
            )])),
            ..Preset::default()
        };
        let config = with_presets(Config::default(), &[("work", preset)]);
        let (mut gui, _, dir) = gui_with_layout_library(&config, &[1]);
        load(&mut gui, preset_leaf("work"), LayoutOpening::Requested);
        let path = dir.path().join("dev.toml");

        gui.save_layout(&path, "Dev", None).expect("save");

        let text = std::fs::read_to_string(&path).expect("read the layout");
        assert!(text.contains("preset = \"work\""), "{text}");
        for part in [
            "command",
            "shell",
            "env",
            "PRESET_VAR",
            "PRESET-SECRET",
            shell.as_str(),
        ] {
            assert!(!text.contains(part), "{part}: {text}");
        }

        gui.queue_layout_load_in(
            WindowId::for_test(1),
            &freminal_common::layout::LayoutSummary {
                path,
                name: "Dev".to_owned(),
                description: None,
            },
        );
        let queued = gui.pending_load_layout.take().expect("it is queued");
        let commands = gui.apply_layout_to_window(
            &queued.layout.windows[0],
            queued.source,
            queued.opening,
            WindowId::for_test(1),
        );

        let commands: Vec<&str> = commands.iter().map(|(_, c)| c.as_str()).collect();
        assert_eq!(commands, [": preset"]);
        let pane = loaded_pane(&gui);
        assert_eq!(pane.preset.name(), Some("work"));
        assert_eq!(
            pane.shell_program.as_deref(),
            Some(std::path::Path::new(&shell))
        );
    }
}
