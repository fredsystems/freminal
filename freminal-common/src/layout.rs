// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Layout file format types and parser for Freminal.
//!
//! A layout describes a complete Freminal workspace: windows, tabs, and pane
//! trees. Layouts are stored as TOML files in
//! `~/.config/freminal/layouts/<name>.toml`.
//!
//! # Format Overview
//!
//! ```toml
//! [layout]
//! name = "Dev"
//! description = "Standard development workspace"
//!
//! [layout.variables]
//! project_dir = "~/projects/default"
//!
//! [[windows]]
//! size = [1200, 800]
//! position = [100, 200]
//!
//!   [[windows.tabs]]
//!   title = "Editor"
//!   active = true
//!
//!     [[windows.tabs.panes]]
//!     id = "root"
//!     split = "vertical"
//!     ratio = 0.65
//!
//!     [[windows.tabs.panes]]
//!     id = "editor"
//!     parent = "root"
//!     position = "first"
//!     directory = "${project_dir}"
//!     command = "nvim ."
//!     active = true
//! ```
//!
//! A single-window layout can omit `[[windows]]` and use top-level `[[tabs]]`:
//!
//! ```toml
//! [layout]
//! name = "Simple"
//!
//! [[tabs]]
//! title = "Main"
//!
//!   [[tabs.panes]]
//!   id = "main"
//!   directory = "~/projects"
//! ```

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::parse_detail::ParseDetail;
use crate::preset::{HiddenValue, PresetEnv};
use crate::tab_group::{GroupCollapse, TabGroupColor};

// ---------------------------------------------------------------------------
//  Error types
// ---------------------------------------------------------------------------

/// Errors that can occur when parsing or validating a layout file.
#[derive(Debug, Error)]
pub enum LayoutError {
    /// An I/O error occurred while reading the layout file.
    #[error("I/O error reading {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// A TOML parse error occurred.
    ///
    /// Shown as the parser's message and the line and column, never the text
    /// of the line: a pane's `env` values can hold secrets.
    #[error("TOML parse error in {path}: {detail}")]
    Parse { path: PathBuf, detail: ParseDetail },

    /// The layout definition is structurally invalid.
    #[error("Invalid layout: {0}")]
    Validation(String),

    /// A serialization error occurred when saving a layout.
    #[error("failed to serialize layout: {0}")]
    Serialize(String),

    /// An I/O error occurred while writing the layout file.
    #[error("I/O error writing {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

// ---------------------------------------------------------------------------
//  Split direction
// ---------------------------------------------------------------------------

/// The axis along which a pane is split.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutSplitDirection {
    /// Left / right split — a vertical divider between two side-by-side panes.
    Vertical,
    /// Top / bottom split — a horizontal divider between two stacked panes.
    Horizontal,
}

// ---------------------------------------------------------------------------
//  Pane node
// ---------------------------------------------------------------------------

/// The position of a pane within its parent split.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutPanePosition {
    /// The left or top pane in a split.
    First,
    /// The right or bottom pane in a split.
    Second,
}

/// A single pane entry in a `[[windows.tabs.panes]]` or `[[tabs.panes]]` list.
///
/// Each entry is either a **split node** (has `split` and `ratio`) or a
/// **leaf node** (no `split` — represents a real terminal pane).
#[derive(Clone, Serialize, Deserialize)]
pub struct LayoutPane {
    /// Unique ID within this tab.  Used as parent reference.
    pub id: String,

    /// ID of the parent split node.  Absent for the root node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,

    /// Position within the parent split ("first" or "second").
    ///
    /// Required for all non-root nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<LayoutPanePosition>,

    /// When present, this is a split node.  The value gives the split axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<LayoutSplitDirection>,

    /// Split ratio (0.0–1.0).  Only meaningful for split nodes.  Defaults
    /// to 0.5 when absent.
    #[serde(default = "default_ratio", skip_serializing_if = "is_default_ratio")]
    pub ratio: f32,

    /// Working directory for a leaf pane.  Supports `~`, `${VAR}`, `$1`, and
    /// `$ENV{NAME}` substitutions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,

    /// Command to run after the shell starts in this pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,

    /// Shell override for this pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,

    /// Extra environment variables for this pane. A value may be a secret, so
    /// no `Debug` output or load error shows one.
    #[serde(default, skip_serializing_if = "PresetEnv::is_empty")]
    pub env: PresetEnv,

    /// The name of the `[presets.<name>]` table this leaf pane is opened
    /// with. The leaf's own `shell`, `command` and `env` win over the
    /// preset's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,

    /// Initial pane title (overridden later by OSC sequences).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,

    /// When `true`, this pane receives focus after layout application.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub active: bool,
}

impl std::fmt::Debug for LayoutPane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Taken apart in full, so that a new field cannot be left out.
        let Self {
            id,
            parent,
            position,
            split,
            ratio,
            directory,
            command,
            shell,
            env,
            preset,
            title,
            active,
        } = self;
        f.debug_struct("LayoutPane")
            .field("id", id)
            .field("parent", parent)
            .field("position", position)
            .field("split", split)
            .field("ratio", ratio)
            .field("directory", directory)
            .field("command", &HiddenValue(command.as_deref()))
            .field("shell", shell)
            .field("env", env)
            .field("preset", preset)
            .field("title", title)
            .field("active", active)
            .finish()
    }
}

const fn default_ratio() -> f32 {
    0.5
}

// serde's `skip_serializing_if` requires a fn(&T) -> bool signature, so we
// must take `&f32` here.  The clippy::trivially_copy_pass_by_ref lint is
// suppressed because changing to a by-value signature would break serde.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_default_ratio(v: &f32) -> bool {
    (*v - 0.5_f32).abs() < f32::EPSILON
}

impl LayoutPane {
    /// Returns `true` if this entry is a split node (not a leaf).
    #[must_use]
    pub const fn is_split(&self) -> bool {
        self.split.is_some()
    }

    /// Returns `true` if this entry is a leaf (terminal) pane.
    #[must_use]
    pub const fn is_leaf(&self) -> bool {
        self.split.is_none()
    }
}

// ---------------------------------------------------------------------------
//  Tab
// ---------------------------------------------------------------------------

/// A tab definition within a window or at the top level.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutTab {
    /// Author-supplied initial title for the tab.
    ///
    /// This seeds the tab's shell-asserted (OSC) title when the layout is
    /// applied and a custom name is not present.  It is *not* written back
    /// when a running session is saved — see [`Self::custom_name`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,

    /// User-assigned custom tab name, persisted across save/load.
    ///
    /// Distinct from [`Self::title`]: `title` is an author seed for the OSC
    /// title, while `custom_name` is the explicit rename a user pinned (via
    /// Rename Tab or a double-click).  Backward compatible — layouts written
    /// before this field existed load with `custom_name = None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_name: Option<String>,

    /// When `true`, this tab is focused after layout application.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub active: bool,

    /// The `id` of the [`LayoutTabGroup`] this tab belongs to, if any.
    ///
    /// Backward compatible: layouts written before tab groups existed load
    /// with `group = None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,

    /// Pane tree for this tab.  Entries form a flat node list with
    /// parent-references.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panes: Vec<LayoutPane>,
}

// ---------------------------------------------------------------------------
//  Tab group
// ---------------------------------------------------------------------------

/// A tab group in a `[[windows.tab_groups]]` or `[[tab_groups]]` list.
///
/// A group is a named, coloured run of contiguous tabs. Tabs join it by
/// naming its `id` in their `group` key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutTabGroup {
    /// Identifier, unique within the window. Only tabs' `group` keys refer to
    /// it; it is not kept when the layout is loaded.
    pub id: String,

    /// The name shown on the group's chip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,

    /// The group's colour. Defaults to grey.
    #[serde(default)]
    pub color: TabGroupColor,

    /// When `true`, the group's tabs are hidden behind its chip.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
}

// ---------------------------------------------------------------------------
//  Window
// ---------------------------------------------------------------------------

/// An OS window definition within a layout.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutWindow {
    /// Preferred window size in pixels (width, height).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[u32; 2]>,

    /// Preferred window position in pixels (x, y): absolute desktop
    /// coordinates, or relative to the top-left corner of `monitor` when that
    /// is set.
    ///
    /// Ignored on Wayland; stored so that a layout saved on Wayland can be
    /// meaningfully restored on X11/macOS/Windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[i32; 2]>,

    /// Preferred monitor index (0-based, in the platform's monitor order).
    ///
    /// The window is placed on that monitor: at `position` relative to its
    /// top-left corner, or centred on it when `position` is unset. An index
    /// with no monitor behind it is logged and ignored, and so is the key on
    /// Wayland, where the compositor places windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<u32>,

    /// Tab groups within this window.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tab_groups: Vec<LayoutTabGroup>,

    /// Tabs within this window.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<LayoutTab>,
}

// ---------------------------------------------------------------------------
//  Top-level metadata
// ---------------------------------------------------------------------------

/// The `[layout]` header section.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LayoutMeta {
    /// Human-readable name shown in menus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,

    /// Optional description shown in the layout library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,

    /// Named variable defaults.  Can be overridden on the CLI via `--var`.
    #[serde(default, skip_serializing_if = "LayoutVariables::is_empty")]
    pub variables: LayoutVariables,
}

/// The `[layout.variables]` table: variable names to default values.
///
/// A value may be a token or a password, so the `Debug` output shows the names
/// only and there is no `Display` implementation. A value of the wrong type
/// needs no handling here: no parse error quotes a value.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LayoutVariables(
    #[serde(deserialize_with = "crate::preset::string_table")] BTreeMap<String, String>,
);

impl LayoutVariables {
    /// Returns `true` if no variables are set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The names and values. For substitution only: never log a value, print
    /// it or put it in an error.
    #[must_use]
    pub const fn vars(&self) -> &BTreeMap<String, String> {
        &self.0
    }
}

impl std::fmt::Debug for LayoutVariables {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LayoutVariables(names: ")?;
        f.debug_set().entries(self.0.keys()).finish()?;
        f.write_str(")")
    }
}

// ---------------------------------------------------------------------------
//  Top-level Layout struct (raw deserialization)
// ---------------------------------------------------------------------------

/// The raw deserialized layout file.
///
/// Call [`Layout::from_file`] or [`Layout::from_str_content`] to parse, then
/// [`Layout::validate`] to check structural correctness.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Layout {
    /// Layout metadata.
    #[serde(default)]
    pub layout: LayoutMeta,

    /// Multi-window format: each `[[windows]]` entry is one OS window.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<LayoutWindow>,

    /// Single-window shorthand: top-level `[[tab_groups]]` entries, the groups
    /// of the `[[tabs]]` below.
    ///
    /// Ignored whenever `windows` takes precedence.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tab_groups: Vec<LayoutTabGroup>,

    /// Single-window shorthand: top-level `[[tabs]]` entries.
    ///
    /// If both `windows` and `tabs` are non-empty, `windows` takes precedence
    /// and `tabs` is ignored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<LayoutTab>,
}

impl Layout {
    /// Parse a layout from a TOML string.
    ///
    /// # Errors
    ///
    /// Returns `LayoutError::Parse` if the TOML is malformed.
    pub fn from_str_content(path: &Path, content: &str) -> Result<Self, LayoutError> {
        toml::from_str(content).map_err(|error| LayoutError::Parse {
            path: path.to_path_buf(),
            detail: ParseDetail::new(&error, content),
        })
    }

    /// Load and parse a layout from a TOML file.
    ///
    /// # Errors
    ///
    /// Returns `LayoutError::Io` if the file cannot be read, or
    /// `LayoutError::Parse` if the content is not valid TOML.
    pub fn from_file(path: &Path) -> Result<Self, LayoutError> {
        let content = std::fs::read_to_string(path).map_err(|source| LayoutError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_str_content(path, &content)
    }

    /// Serialize this layout to a TOML string.
    ///
    /// # Errors
    ///
    /// Returns `LayoutError::Serialize` if serialization fails.
    pub fn to_toml_string(&self) -> Result<String, LayoutError> {
        toml::to_string_pretty(self).map_err(|e| LayoutError::Serialize(e.to_string()))
    }

    /// Save this layout to the given path.
    ///
    /// # Errors
    ///
    /// Returns `LayoutError` on serialization or I/O failure.
    pub fn save_to_file(&self, path: &Path) -> Result<(), LayoutError> {
        let toml_str = self.to_toml_string()?;
        std::fs::write(path, toml_str).map_err(|source| LayoutError::Write {
            path: path.to_path_buf(),
            source,
        })
    }

    /// Returns the effective windows list.
    ///
    /// If `windows` is non-empty it is returned directly.  If only `tabs` are
    /// present at the top level, they are wrapped in a single default window.
    #[must_use]
    pub fn effective_windows(&self) -> Vec<LayoutWindow> {
        if !self.windows.is_empty() {
            return self.windows.clone();
        }
        if !self.tabs.is_empty() {
            return vec![LayoutWindow {
                size: None,
                position: None,
                monitor: None,
                tab_groups: self.tab_groups.clone(),
                tabs: self.tabs.clone(),
            }];
        }
        vec![]
    }

    /// Returns the display name for this layout (from metadata or a fallback).
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.layout.name.as_deref().unwrap_or("Unnamed Layout")
    }

    /// Validate the structural integrity of the layout.
    ///
    /// Checks, for each tab that has panes:
    /// - Pane `id`s are unique within the tab.
    /// - Every non-root node's `parent` references a node that exists in the
    ///   same tab.
    /// - Every non-root node has a `position` field.
    /// - Exactly one node is a root (has no `parent`).
    /// - No cycles exist (parent references are acyclic).
    ///
    /// It does not check that each split node has both a `first` and a
    /// `second` child; [`Layout::resolve`] reports that. Leaf-only fields
    /// (`directory`, `command`, `shell`, `env`, `preset`, `title`) on a split node are
    /// not rejected: a split node spawns nothing, so [`Layout::resolve`]
    /// ignores them.
    ///
    /// Checks, for each window's tab groups:
    /// - Group `id`s are unique within the window.
    /// - Every tab's `group` names a group of the window.
    /// - Every group has at least one tab.
    /// - Each group's tabs are contiguous.
    ///
    /// # Errors
    ///
    /// Returns `LayoutError::Validation` describing the first violation found.
    pub fn validate(&self) -> Result<(), LayoutError> {
        let windows = self.effective_windows();
        for (wi, window) in windows.iter().enumerate() {
            for (ti, tab) in window.tabs.iter().enumerate() {
                validate_pane_list(wi, ti, &tab.panes)?;
            }
            validate_tab_groups(wi, &window.tab_groups, &window.tabs)?;
        }
        Ok(())
    }

    /// Apply variable substitution to all string fields that support it.
    ///
    /// Substitution rules:
    /// - `$1`, `$2`, ... are replaced with values from `positional`.
    /// - `${NAME}` is replaced with `variables[NAME]` if present, else kept.
    /// - `$ENV{NAME}` is replaced with the environment variable `NAME`.
    /// - Leading `~` in path fields is expanded to the home directory.
    ///
    /// This method returns a new `Layout` with substitutions applied.
    #[must_use]
    pub fn apply_variables(
        &self,
        positional: &[String],
        overrides: &HashMap<String, String>,
    ) -> Self {
        let mut vars: HashMap<String, String> =
            self.layout.variables.vars().clone().into_iter().collect();
        for (k, v) in overrides {
            vars.insert(k.clone(), v.clone());
        }

        let substitute = |s: &str| -> String { substitute_variables(s, positional, &vars) };

        let map_pane = |p: &LayoutPane| -> LayoutPane {
            LayoutPane {
                directory: p.directory.as_deref().map(substitute),
                command: p.command.as_deref().map(substitute),
                shell: p.shell.as_deref().map(substitute),
                env: PresetEnv::new(
                    p.env
                        .vars()
                        .iter()
                        .map(|(k, v)| (k.clone(), substitute(v)))
                        .collect(),
                ),
                title: p.title.as_deref().map(substitute),
                // A preset is named literally: no variable substitution.
                preset: p.preset.clone(),
                id: p.id.clone(),
                parent: p.parent.clone(),
                position: p.position,
                split: p.split,
                ratio: p.ratio,
                active: p.active,
            }
        };

        let map_tab = |t: &LayoutTab| -> LayoutTab {
            LayoutTab {
                title: t.title.as_deref().map(substitute),
                // custom_name is a literal user rename; no variable
                // substitution is applied.
                custom_name: t.custom_name.clone(),
                active: t.active,
                group: t.group.clone(),
                panes: t.panes.iter().map(&map_pane).collect(),
            }
        };

        let map_window = |w: &LayoutWindow| -> LayoutWindow {
            LayoutWindow {
                size: w.size,
                position: w.position,
                monitor: w.monitor,
                // Group names are literal user text, like `custom_name`: no
                // variable substitution is applied.
                tab_groups: w.tab_groups.clone(),
                tabs: w.tabs.iter().map(&map_tab).collect(),
            }
        };

        Self {
            layout: self.layout.clone(),
            windows: self.windows.iter().map(&map_window).collect(),
            tab_groups: self.tab_groups.clone(),
            tabs: self.tabs.iter().map(&map_tab).collect(),
        }
    }
}

// ---------------------------------------------------------------------------
//  Variable substitution
// ---------------------------------------------------------------------------

/// Substitute variables in a string.
///
/// - `$1`, `$2`, ... → `positional[0]`, `positional[1]`, ...
/// - `${NAME}` → `named[NAME]` if present, else kept unchanged.
/// - `$ENV{NAME}` → `std::env::var(NAME)` if set, else kept unchanged.
/// - Leading `~` → home directory.
fn substitute_variables(s: &str, positional: &[String], named: &HashMap<String, String>) -> String {
    let mut result = s.to_string();

    // Expand `$ENV{NAME}` first (longest match first to avoid conflicts).
    let mut cursor = 0;
    let mut expanded = String::new();
    let bytes = result.as_bytes();
    while cursor < bytes.len() {
        if result[cursor..].starts_with("$ENV{") {
            let start = cursor + 5; // skip "$ENV{"
            if let Some(end) = result[start..].find('}') {
                let var_name = &result[start..start + end];
                let value =
                    std::env::var(var_name).unwrap_or_else(|_| format!("$ENV{{{var_name}}}"));
                expanded.push_str(&value);
                cursor = start + end + 1;
                continue;
            }
        }
        // SAFETY: cursor is always at a valid byte boundary (UTF-8 char
        // boundaries are respected because we only advance by ASCII sequences
        // or by full char lengths).
        let ch = result[cursor..].chars().next().unwrap_or('\0');
        expanded.push(ch);
        cursor += ch.len_utf8();
    }
    result = expanded;

    // Expand `${NAME}` named variables.
    let mut expanded = String::new();
    let mut cursor = 0;
    while cursor < result.len() {
        if result[cursor..].starts_with("${") {
            let start = cursor + 2;
            if let Some(end) = result[start..].find('}') {
                let var_name = &result[start..start + end];
                let value = named
                    .get(var_name)
                    .cloned()
                    .unwrap_or_else(|| format!("${{{var_name}}}"));
                expanded.push_str(&value);
                cursor = start + end + 1;
                continue;
            }
        }
        let ch = result[cursor..].chars().next().unwrap_or('\0');
        expanded.push(ch);
        cursor += ch.len_utf8();
    }
    result = expanded;

    // Expand `$N` positional args (try longest number first).
    let mut expanded = String::new();
    let chars: Vec<char> = result.chars().collect();
    let mut ci = 0;
    while ci < chars.len() {
        if chars[ci] == '$' && ci + 1 < chars.len() && chars[ci + 1].is_ascii_digit() {
            // Collect all consecutive digits for the index.
            let num_start = ci + 1;
            let mut num_end = num_start;
            while num_end < chars.len() && chars[num_end].is_ascii_digit() {
                num_end += 1;
            }
            let idx_str: String = chars[num_start..num_end].iter().collect();
            if let Ok(idx) = idx_str.parse::<usize>()
                && idx >= 1
            {
                let pos_val = positional
                    .get(idx - 1)
                    .cloned()
                    .unwrap_or_else(|| format!("${idx}"));
                expanded.push_str(&pos_val);
                ci = num_end;
                continue;
            }
        }
        expanded.push(chars[ci]);
        ci += 1;
    }
    result = expanded;

    // Tilde expansion: leading `~` → home directory.
    if result.starts_with('~')
        && let Ok(home) = std::env::var("HOME")
    {
        result = format!("{home}{}", &result[1..]);
    }

    result
}

// ---------------------------------------------------------------------------
//  Pane list validation
// ---------------------------------------------------------------------------

fn validate_pane_list(
    window_idx: usize,
    tab_idx: usize,
    panes: &[LayoutPane],
) -> Result<(), LayoutError> {
    if panes.is_empty() {
        return Ok(());
    }

    let loc =
        |msg: &str| LayoutError::Validation(format!("window[{window_idx}].tab[{tab_idx}]: {msg}"));

    // Build ID set.
    let ids: std::collections::HashSet<&str> = panes.iter().map(|p| p.id.as_str()).collect();

    // Check for duplicate IDs.
    if ids.len() != panes.len() {
        return Err(loc("duplicate pane id found"));
    }

    // Count roots and validate parent references.
    let mut roots = 0usize;
    for pane in panes {
        match &pane.parent {
            None => {
                roots += 1;
            }
            Some(parent_id) => {
                if !ids.contains(parent_id.as_str()) {
                    return Err(loc(&format!(
                        "pane '{}' references non-existent parent '{parent_id}'",
                        pane.id
                    )));
                }
                if pane.position.is_none() {
                    return Err(loc(&format!(
                        "pane '{}' has a parent but no 'position' field",
                        pane.id
                    )));
                }
            }
        }
    }

    if roots == 0 {
        return Err(loc("no root pane (a pane without 'parent') found"));
    }
    if roots > 1 {
        return Err(loc(&format!(
            "{roots} root panes found (expected exactly 1)"
        )));
    }

    // Basic cycle detection via DFS.
    detect_cycle(panes).map_err(|msg| loc(&msg))?;

    Ok(())
}

// ---------------------------------------------------------------------------
//  Tab group validation
// ---------------------------------------------------------------------------

/// Check one window's groups against its tabs. See [`Layout::validate`].
fn validate_tab_groups(
    window_idx: usize,
    groups: &[LayoutTabGroup],
    tabs: &[LayoutTab],
) -> Result<(), LayoutError> {
    let loc = |msg: &str| LayoutError::Validation(format!("window[{window_idx}]: {msg}"));

    let mut declared: HashSet<&str> = HashSet::new();
    for group in groups {
        if !declared.insert(group.id.as_str()) {
            return Err(loc(&format!("duplicate tab group id '{}'", group.id)));
        }
    }

    // `finished` holds the groups whose run of tabs has ended: seeing one of
    // them again means its tabs are not contiguous.
    let mut used: HashSet<&str> = HashSet::new();
    let mut finished: HashSet<&str> = HashSet::new();
    let mut current: Option<&str> = None;
    for (ti, tab) in tabs.iter().enumerate() {
        let member = tab.group.as_deref();
        if let Some(id) = member
            && !declared.contains(id)
        {
            return Err(loc(&format!("tab[{ti}] names unknown tab group '{id}'")));
        }
        if member == current {
            continue;
        }
        if let Some(previous) = current {
            finished.insert(previous);
        }
        if let Some(id) = member {
            if finished.contains(id) {
                return Err(loc(&format!("tabs of tab group '{id}' are not contiguous")));
            }
            used.insert(id);
        }
        current = member;
    }

    if let Some(group) = groups.iter().find(|g| !used.contains(g.id.as_str())) {
        return Err(loc(&format!("tab group '{}' has no tabs", group.id)));
    }
    Ok(())
}

fn detect_cycle(panes: &[LayoutPane]) -> Result<(), String> {
    // Build child → parent map (pane id → parent id).
    let parent_of: HashMap<&str, &str> = panes
        .iter()
        .filter_map(|p| p.parent.as_deref().map(|par| (p.id.as_str(), par)))
        .collect();

    for start in panes {
        let mut seen = std::collections::HashSet::new();
        let mut current = start.id.as_str();
        loop {
            if !seen.insert(current) {
                return Err(format!("cycle detected involving pane '{current}'"));
            }
            match parent_of.get(current) {
                Some(parent) => current = parent,
                None => break,
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
//  Resolved pane tree (post-validation data structure)
// ---------------------------------------------------------------------------

/// A leaf pane entry with all string values already substituted.
#[derive(Clone)]
pub struct ResolvedLeaf {
    /// The pane's ID in the layout spec.
    pub id: String,
    /// Working directory (expanded, absolute path or `None`).
    pub directory: Option<String>,
    /// Command to inject after shell startup.
    pub command: Option<String>,
    /// Shell override.
    pub shell: Option<String>,
    /// Extra environment variables.
    pub env: PresetEnv,
    /// The preset the pane is opened with, by name.
    pub preset: Option<String>,
    /// Initial title.
    pub title: Option<String>,
    /// Whether this pane should receive focus.
    pub active: bool,
}

impl std::fmt::Debug for ResolvedLeaf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Taken apart in full, so that a new field cannot be left out.
        let Self {
            id,
            directory,
            command,
            shell,
            env,
            preset,
            title,
            active,
        } = self;
        f.debug_struct("ResolvedLeaf")
            .field("id", id)
            .field("directory", directory)
            .field("command", &HiddenValue(command.as_deref()))
            .field("shell", shell)
            .field("env", env)
            .field("preset", preset)
            .field("title", title)
            .field("active", active)
            .finish()
    }
}

/// A node in the resolved binary pane tree.
#[derive(Debug, Clone)]
pub enum ResolvedNode {
    /// A terminal leaf pane.
    Leaf(ResolvedLeaf),
    /// A split node with two children.
    Split {
        /// Split direction.
        direction: LayoutSplitDirection,
        /// Ratio between [0.0, 1.0].
        ratio: f32,
        /// Left or top child.
        first: Box<Self>,
        /// Right or bottom child.
        second: Box<Self>,
    },
}

/// A resolved tab with a binary pane tree.
#[derive(Debug, Clone)]
pub struct ResolvedTab {
    /// Author-supplied initial (OSC seed) title.
    pub title: Option<String>,
    /// User-assigned custom tab name, persisted across save/load.
    pub custom_name: Option<String>,
    /// Whether this tab should be active.
    pub active: bool,
    /// The `id` of the tab's group in [`ResolvedWindow::tab_groups`], if any.
    pub group: Option<String>,
    /// Root of the pane tree, or `None` for an empty tab.
    pub root: Option<ResolvedNode>,
}

/// A resolved tab group.
#[derive(Debug, Clone)]
pub struct ResolvedTabGroup {
    /// Identifier tabs name in [`ResolvedTab::group`], unique in the window.
    pub id: String,
    /// The group's name, if it has one.
    pub name: Option<String>,
    /// The group's colour.
    pub color: TabGroupColor,
    /// Whether the group was saved collapsed. Applying it never hides the
    /// active tab: the group stays expanded then.
    pub collapse: GroupCollapse,
}

/// A resolved window specification.
#[derive(Debug, Clone)]
pub struct ResolvedWindow {
    /// Preferred size (width, height) in pixels.
    pub size: Option<[u32; 2]>,
    /// Preferred position (x, y) in pixels; relative to `monitor` when that
    /// is set, absolute otherwise.
    pub position: Option<[i32; 2]>,
    /// Preferred monitor index; see [`LayoutWindow::monitor`].
    pub monitor: Option<u32>,
    /// Tab groups within this window.
    pub tab_groups: Vec<ResolvedTabGroup>,
    /// Tabs within this window.
    pub tabs: Vec<ResolvedTab>,
}

/// A fully resolved layout, ready for application.
#[derive(Debug, Clone)]
pub struct ResolvedLayout {
    /// Display name.
    pub name: String,
    /// Windows to open.
    pub windows: Vec<ResolvedWindow>,
}

impl ResolvedNode {
    /// The number of panes under this node.
    fn pane_count(&self) -> usize {
        match self {
            Self::Leaf(_) => 1,
            Self::Split { first, second, .. } => first.pane_count() + second.pane_count(),
        }
    }

    /// Set `dir` as the directory of every leaf under this node that has
    /// none. Leaves with their own directory keep it.
    fn fill_default_directory(&mut self, dir: &str) {
        match self {
            Self::Leaf(leaf) => {
                if leaf.directory.is_none() {
                    leaf.directory = Some(dir.to_owned());
                }
            }
            Self::Split { first, second, .. } => {
                first.fill_default_directory(dir);
                second.fill_default_directory(dir);
            }
        }
    }
}

impl ResolvedWindow {
    /// The number of panes in all of the window's tabs.
    #[must_use]
    pub fn pane_count(&self) -> usize {
        self.tabs
            .iter()
            .filter_map(|tab| tab.root.as_ref())
            .map(ResolvedNode::pane_count)
            .sum()
    }
}

impl ResolvedLayout {
    /// Set `dir` as the directory of every pane that does not name its own,
    /// in every window and tab. A pane's own `directory` takes precedence.
    pub fn fill_default_directory(&mut self, dir: &str) {
        for node in self
            .windows
            .iter_mut()
            .flat_map(|w| w.tabs.iter_mut())
            .filter_map(|t| t.root.as_mut())
        {
            node.fill_default_directory(dir);
        }
    }
}

impl Layout {
    /// Validate and resolve this layout into a [`ResolvedLayout`].
    ///
    /// Variable substitution must be applied (via [`Layout::apply_variables`])
    /// before calling this method, or variable references will remain
    /// unexpanded in the resolved structure.
    ///
    /// # Errors
    ///
    /// Returns `LayoutError::Validation` if the layout is structurally invalid.
    pub fn resolve(&self) -> Result<ResolvedLayout, LayoutError> {
        self.validate()?;

        let name = self.display_name().to_string();
        let windows = self.effective_windows();

        let resolved_windows = windows
            .iter()
            .enumerate()
            .map(|(wi, window)| {
                let tabs = window
                    .tabs
                    .iter()
                    .enumerate()
                    .map(|(ti, tab)| resolve_tab(wi, ti, tab))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(ResolvedWindow {
                    size: window.size,
                    position: window.position,
                    monitor: window.monitor,
                    tab_groups: window
                        .tab_groups
                        .iter()
                        .map(|g| ResolvedTabGroup {
                            id: g.id.clone(),
                            name: g.name.clone(),
                            color: g.color,
                            collapse: if g.collapsed {
                                GroupCollapse::Collapsed
                            } else {
                                GroupCollapse::Expanded
                            },
                        })
                        .collect(),
                    tabs,
                })
            })
            .collect::<Result<Vec<_>, LayoutError>>()?;

        Ok(ResolvedLayout {
            name,
            windows: resolved_windows,
        })
    }
}

fn resolve_tab(wi: usize, ti: usize, tab: &LayoutTab) -> Result<ResolvedTab, LayoutError> {
    let root = if tab.panes.is_empty() {
        None
    } else {
        Some(build_pane_tree(wi, ti, &tab.panes)?)
    };

    Ok(ResolvedTab {
        title: tab.title.clone(),
        custom_name: tab.custom_name.clone(),
        active: tab.active,
        group: tab.group.clone(),
        root,
    })
}

fn build_pane_tree(
    wi: usize,
    ti: usize,
    panes: &[LayoutPane],
) -> Result<ResolvedNode, LayoutError> {
    let loc = |msg: &str| LayoutError::Validation(format!("window[{wi}].tab[{ti}]: {msg}"));

    // Find the root node (no parent).
    let root_pane = panes
        .iter()
        .find(|p| p.parent.is_none())
        .ok_or_else(|| loc("no root pane found"))?;

    build_node(root_pane, panes, wi, ti)
}

fn build_node(
    pane: &LayoutPane,
    all: &[LayoutPane],
    wi: usize,
    ti: usize,
) -> Result<ResolvedNode, LayoutError> {
    let loc = |msg: &str| LayoutError::Validation(format!("window[{wi}].tab[{ti}]: {msg}"));

    if let Some(dir) = pane.split {
        // Split node: find first and second children.
        let first_child = all
            .iter()
            .find(|p| {
                p.parent.as_deref() == Some(&pane.id)
                    && p.position == Some(LayoutPanePosition::First)
            })
            .ok_or_else(|| loc(&format!("split node '{}' missing 'first' child", pane.id)))?;

        let second_child = all
            .iter()
            .find(|p| {
                p.parent.as_deref() == Some(&pane.id)
                    && p.position == Some(LayoutPanePosition::Second)
            })
            .ok_or_else(|| loc(&format!("split node '{}' missing 'second' child", pane.id)))?;

        let first = build_node(first_child, all, wi, ti)?;
        let second = build_node(second_child, all, wi, ti)?;

        Ok(ResolvedNode::Split {
            direction: dir,
            ratio: pane.ratio,
            first: Box::new(first),
            second: Box::new(second),
        })
    } else {
        // Leaf node.
        Ok(ResolvedNode::Leaf(ResolvedLeaf {
            id: pane.id.clone(),
            directory: pane.directory.clone(),
            command: pane.command.clone(),
            shell: pane.shell.clone(),
            env: pane.env.clone(),
            preset: pane.preset.clone(),
            title: pane.title.clone(),
            active: pane.active,
        }))
    }
}

// ---------------------------------------------------------------------------
//  Layout library
// ---------------------------------------------------------------------------

/// Summary information about a layout file in the library, parsed cheaply
/// without fully resolving the pane tree.
#[derive(Debug, Clone)]
pub struct LayoutSummary {
    /// Display name from `[layout]` header.
    pub name: String,
    /// Optional description from `[layout]` header.
    pub description: Option<String>,
    /// Path to the layout file.
    pub path: PathBuf,
}

impl LayoutSummary {
    /// The value that names this layout in `--layout` or `[startup] layout`:
    /// the file name without its `.toml` extension, which the startup lookup
    /// resolves as `<layout library>/<value>.toml`.
    ///
    /// `None` when the file name is not valid UTF-8, since such a name cannot
    /// be written into the config file.
    #[must_use]
    pub fn library_key(&self) -> Option<&str> {
        self.path.file_stem().and_then(std::ffi::OsStr::to_str)
    }

    /// The value to store in `[startup] layout` (or pass to `--layout`) so
    /// that [`resolve_layout_reference`] loads exactly this file.
    ///
    /// That is the [`library_key`](Self::library_key) when the resolver looks
    /// it up in the library. A key it would read as a literal path instead
    /// (one that still ends in `.toml`, from a file such as `dev.toml.toml`)
    /// is replaced by the file's full path, which the resolver takes as given.
    /// `None` when neither is valid UTF-8, since the config file cannot hold
    /// such a value.
    #[must_use]
    pub fn startup_reference(&self) -> Option<&str> {
        match self.library_key() {
            Some(key) if !is_literal_layout_reference(key) => Some(key),
            _ => self.path.to_str(),
        }
    }
}

/// Whether [`resolve_layout_reference`] takes `value` as a literal path rather
/// than looking it up in the layout library: it ends in `.toml` or has more
/// than one path component.
fn is_literal_layout_reference(value: &str) -> bool {
    let path = Path::new(value);
    path.extension().is_some_and(|e| e == "toml") || path.components().count() > 1
}

/// The index of the layout in `summaries` that `value` (as written in
/// `--layout` or `[startup] layout`) names.
///
/// A layout whose file name matches wins over one whose display name
/// matches, as [`resolve_layout_reference`] prefers the file, so at most one
/// layout is named even when one layout's file name is another's display name.
/// A literal path (see [`LayoutSummary::startup_reference`]) names the layout
/// stored at that path.
#[must_use]
pub fn named_layout_index(summaries: &[LayoutSummary], value: &str) -> Option<usize> {
    summaries
        .iter()
        .position(|summary| {
            summary.library_key() == Some(value)
                || (is_literal_layout_reference(value) && summary.path == Path::new(value))
        })
        .or_else(|| summaries.iter().position(|summary| summary.name == value))
}

/// Resolve a `--layout` or `[startup] layout` value to the layout file it
/// names.
///
/// A value with a `.toml` extension or a path separator is a literal path.
/// Otherwise it is looked up in `library` (the layout library directory) as
/// `<value>.toml`. When that file does not exist, a layout in the library
/// whose display name is `value` is used instead, so a value naming a layout
/// by its `[layout] name` still loads. With no match, or no library, the
/// `<value>.toml` path (or the bare value) is returned and loading it reports
/// the error.
#[must_use]
pub fn resolve_layout_reference(value: &str, library: Option<&Path>) -> PathBuf {
    let literal = Path::new(value);
    if is_literal_layout_reference(value) {
        return literal.to_path_buf();
    }
    let Some(dir) = library else {
        return literal.to_path_buf();
    };
    let by_file = dir.join(format!("{value}.toml"));
    if by_file.is_file() {
        return by_file;
    }
    discover_layouts(dir)
        .into_iter()
        .find(|summary| summary.name == value)
        .map_or(by_file, |summary| summary.path)
}

/// Scan a directory for layout files and return their summaries.
///
/// Each `.toml` file in `dir` is parsed (headers only) and returned as a
/// [`LayoutSummary`].  Files that fail to parse are silently skipped — a
/// broken layout should not prevent the rest of the library from loading.
///
/// Returns an empty `Vec` if `dir` does not exist or cannot be read.
///
/// Use [`discover_layouts_with_errors`] when the caller needs to report
/// broken layouts (for example as a startup toast); this function drops
/// parse errors after logging them.
#[must_use]
pub fn discover_layouts(dir: &Path) -> Vec<LayoutSummary> {
    discover_layouts_with_errors(dir).0
}

/// Like [`discover_layouts`], but also returns parse errors for any
/// `.toml` files that could not be loaded.
///
/// The second tuple element is a list of `(path, error_message)` pairs
/// for broken layout files.  This lets the UI surface a startup notice
/// (e.g. a toast) so users notice corrupt layouts instead of them just
/// "disappearing" from menus.
///
/// Returns `(empty, empty)` if `dir` does not exist or cannot be read.
#[must_use]
pub fn discover_layouts_with_errors(dir: &Path) -> (Vec<LayoutSummary>, Vec<(PathBuf, String)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (vec![], vec![]);
    };

    let mut summaries = Vec::new();
    let mut errors = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        match Layout::from_file(&path) {
            Ok(layout) => {
                summaries.push(LayoutSummary {
                    name: layout.display_name().to_string(),
                    description: layout.layout.description.clone(),
                    path,
                });
            }
            Err(e) => {
                warn!("skipping layout {:?}: {e}", path);
                errors.push((path, e.to_string()));
            }
        }
    }
    summaries.sort_by(|a, b| a.name.cmp(&b.name));
    (summaries, errors)
}

// ---------------------------------------------------------------------------
//  Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const SIMPLE_LAYOUT: &str = r#"
[layout]
name = "Simple"
description = "A single-pane layout"

[[tabs]]
title = "Main"

  [[tabs.panes]]
  id = "main"
  directory = "~/projects"
  active = true
"#;

    const SPLIT_LAYOUT: &str = r#"
[layout]
name = "Split"

[[windows]]

  [[windows.tabs]]
  title = "Dev"
  active = true

    [[windows.tabs.panes]]
    id = "root"
    split = "vertical"
    ratio = 0.65

    [[windows.tabs.panes]]
    id = "editor"
    parent = "root"
    position = "first"
    directory = "~/src"
    command = "nvim ."
    active = true

    [[windows.tabs.panes]]
    id = "term"
    parent = "root"
    position = "second"
    directory = "~/src"
"#;

    const VAR_LAYOUT: &str = r#"
[layout]
name = "Vars"

[layout.variables]
project_dir = "~/default"

[[tabs]]

  [[tabs.panes]]
  id = "main"
  directory = "${project_dir}"
  command = "echo $1"
"#;

    #[test]
    fn a_parse_error_shows_a_line_and_column_and_never_an_env_value() {
        let text = "[layout]\nname = \"x\"\n\n[[tabs]]\ntitle = \"t\"\n\n  [[tabs.panes]]\n  id = \"p\"\n  env = { A = 1, SECRET = \"SECRET-ENV\" }\n";
        let err =
            Layout::from_str_content(Path::new("l.toml"), text).expect_err("A is not a string");
        let shown = err.to_string();
        assert!(matches!(err, LayoutError::Parse { .. }), "{shown}");
        assert!(shown.contains("line 9, column "), "{shown}");
        assert!(!shown.contains("SECRET-ENV"), "{shown}");
        assert!(!format!("{err:?}").contains("SECRET-ENV"));
    }

    /// A one-pane layout whose pane has `line` in it.
    fn layout_with_pane_line(line: &str) -> String {
        format!("[layout]\nname = \"x\"\n\n[[tabs]]\n\n[[tabs.panes]]\nid = \"p\"\n{line}\n")
    }

    #[test]
    fn debug_output_of_a_layout_shows_that_a_command_is_set_and_not_the_command() {
        let layout = layout_with_pane_line("command = \"login SECRET\"");
        let layout = Layout::from_str_content(Path::new("test.toml"), &layout).expect("parses");
        let resolved = layout.resolve().expect("resolves");

        for shown in [
            format!("{layout:?}"),
            format!("{layout:#?}"),
            format!("{resolved:?}"),
            format!("{resolved:#?}"),
        ] {
            assert!(!shown.contains("SECRET"), "{shown}");
        }
        let pane = format!("{:?}", layout.tabs[0].panes[0]);
        assert!(pane.contains("command: Some(<hidden>)"), "{pane}");
        let leaf = format!("{:?}", resolved.windows[0].tabs[0].root);
        assert!(leaf.contains("command: Some(<hidden>)"), "{leaf}");
    }

    /// Everything an `env` load error reaches a log or a toast as, and its
    /// `Debug`.
    #[test]
    fn a_wrongly_typed_env_is_never_quoted() {
        for (line, secret) in [
            ("env = { TOKEN = 90210 }", "90210"),
            ("env = \"TOKEN=SECRET-ENV\"", "SECRET-ENV"),
            ("env = { TOKEN = [\"SECRET-ENV\"] }", "SECRET-ENV"),
            ("env = [\"SECRET-ENV\"]", "SECRET-ENV"),
            ("env = 90210", "90210"),
            ("env = { TOKEN = SECRET-ENV }", "SECRET-ENV"),
            (
                "env = { TOKEN = \"a\", TOKEN = \"SECRET-ENV\" }",
                "SECRET-ENV",
            ),
        ] {
            let text = layout_with_pane_line(line);
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("l.toml");
            std::fs::write(&path, &text).expect("write the layout");

            let err = Layout::from_file(&path).expect_err(line);
            let (_, errors) = discover_layouts_with_errors(dir.path());

            assert!(err.to_string().contains("line 8, column "), "{err}");
            for shown in [
                err.to_string(),
                format!("{err:?}"),
                format!("{err:#?}"),
                errors[0].1.clone(),
            ] {
                assert!(!shown.contains(secret), "{line}: {shown}");
            }
        }
    }

    #[test]
    fn debug_output_of_a_layout_shows_variable_names_and_no_values() {
        let layout = Layout::from_str_content(
            Path::new("l.toml"),
            "[layout.variables]\ntoken = \"SECRET-VAR\"\n\n[[tabs]]\n\n[[tabs.panes]]\nid = \"p\"\n",
        )
        .expect("parse");
        let applied = layout.apply_variables(&[], &HashMap::new());
        let resolved = applied.resolve().expect("resolve");

        for shown in [
            format!("{layout:?}"),
            format!("{layout:#?}"),
            format!("{applied:?}"),
        ] {
            assert!(shown.contains("token"), "{shown}");
            assert!(!shown.contains("SECRET-VAR"), "{shown}");
        }
        for shown in [format!("{resolved:?}"), format!("{resolved:#?}")] {
            assert!(!shown.contains("SECRET-VAR"), "{shown}");
        }
    }

    /// The table has no error handling of its own.
    #[test]
    fn a_wrongly_typed_variable_is_never_quoted() {
        for (text, secret) in [
            ("[layout.variables]\ntoken = 90210", "90210"),
            ("[layout.variables]\ntoken = [\"SECRET-VAR\"]", "SECRET-VAR"),
            ("[layout]\nvariables = \"token=SECRET-VAR\"", "SECRET-VAR"),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("l.toml");
            std::fs::write(&path, text).expect("write the layout");

            let err = Layout::from_file(&path).expect_err(text);
            let (_, errors) = discover_layouts_with_errors(dir.path());

            assert!(err.to_string().contains(": layout.variables"), "{err}");
            for shown in [
                err.to_string(),
                format!("{err:?}"),
                format!("{err:#?}"),
                errors[0].1.clone(),
            ] {
                assert!(!shown.contains(secret), "{text}: {shown}");
            }
        }
    }

    #[test]
    fn a_date_or_time_is_not_a_table_of_variables() {
        for date in [
            "1979-05-27T07:32:00Z",
            "1979-05-27T07:32:00",
            "1979-05-27",
            "07:32:00",
        ] {
            for (text, key) in [
                (format!("[layout]\nvariables = {date}"), "layout.variables"),
                (
                    format!("[[tabs]]\n[[tabs.panes]]\nid = \"p\"\nenv = {date}"),
                    "tabs[0].panes[0].env",
                ),
            ] {
                let error = Layout::from_str_content(Path::new("l.toml"), &text)
                    .expect_err(&text)
                    .to_string();

                let expected = format!(": {key}: invalid type: datetime, expected a map");
                assert!(error.contains(&expected), "{text:?}: {error}");
                assert!(!error.contains("toml_private"), "{text:?}: {error}");
            }
        }
    }

    #[test]
    fn variables_are_written_as_a_plain_table() {
        let text = "[layout.variables]\nbeta = \"2\"\nalpha = \"1\"\n";
        let layout = Layout::from_str_content(Path::new("l.toml"), text).expect("parse");

        let written = layout.to_toml_string().expect("serialize");

        assert!(
            written.contains("[layout.variables]\nalpha = \"1\"\nbeta = \"2\"\n"),
            "{written}"
        );
    }

    #[test]
    fn a_layout_parse_error_names_the_key_in_its_arrays() {
        for (text, value, shown) in [
            (
                "[[tabs]]\n[[tabs.panes]]\nid = \"a\"\n[[tabs.panes]]\nid = \"b\"\n\
                 env = { T = 90210 }",
                "90210",
                ": tabs[0].panes[1].env",
            ),
            (
                "[[windows]]\n[[windows.tabs]]\n[[windows.tabs.panes]]\nid = 90210",
                "90210",
                ": windows[0].tabs[0].panes[0].id: invalid type: integer, expected a string",
            ),
            (
                "tabs = [{ panes = [\"SECRET\"] }]",
                "SECRET",
                ": tabs[0].panes[0]: invalid type: string, expected struct LayoutPane",
            ),
            (
                "[layout.variables]\ntoken = 90210",
                "90210",
                ": layout.variables.token: invalid type: integer, expected a string",
            ),
            (
                "layout = \"SECRET\"",
                "SECRET",
                ": layout: invalid type: string, expected struct LayoutMeta",
            ),
        ] {
            let err = Layout::from_str_content(Path::new("l.toml"), text).expect_err(text);
            assert!(err.to_string().contains(shown), "{text}: {err}");
            for shown in [err.to_string(), format!("{err:?}")] {
                assert!(!shown.contains(value), "{text}: {shown}");
            }
        }
    }

    #[test]
    fn debug_output_of_a_layout_shows_env_names_and_no_values() {
        let layout = Layout::from_str_content(
            Path::new("l.toml"),
            &layout_with_pane_line("env = { TOKEN = \"SECRET-ENV\" }"),
        )
        .expect("parse");
        let resolved = layout
            .apply_variables(&[], &HashMap::new())
            .resolve()
            .expect("resolve");

        for shown in [
            format!("{layout:?}"),
            format!("{layout:#?}"),
            format!("{resolved:?}"),
            format!("{resolved:#?}"),
        ] {
            assert!(shown.contains("TOKEN"), "{shown}");
            assert!(!shown.contains("SECRET-ENV"), "{shown}");
        }
    }

    #[test]
    fn a_normal_env_is_written_as_a_table_and_loads_back() {
        let layout = Layout::from_str_content(
            Path::new("l.toml"),
            &layout_with_pane_line("env = { B = \"two words\", A = \"1\" }"),
        )
        .expect("parse");

        let written = layout.to_toml_string().expect("serialize");

        assert!(
            written.ends_with("[tabs.panes.env]\nA = \"1\"\nB = \"two words\"\n"),
            "{written}"
        );
        let loaded = Layout::from_str_content(Path::new("l.toml"), &written).expect("reparse");
        assert_eq!(loaded.to_toml_string().expect("serialize"), written);
        assert_eq!(loaded.tabs[0].panes[0].env, layout.tabs[0].panes[0].env);
    }

    #[test]
    fn fill_default_directory_only_fills_panes_without_one() {
        fn collect(node: &ResolvedNode, out: &mut Vec<(String, Option<String>)>) {
            match node {
                ResolvedNode::Leaf(l) => out.push((l.id.clone(), l.directory.clone())),
                ResolvedNode::Split { first, second, .. } => {
                    collect(first, out);
                    collect(second, out);
                }
            }
        }
        const MIXED: &str = r#"
[layout]
name = "Mixed"

[[tabs]]

  [[tabs.panes]]
  id = "root"
  split = "vertical"

  [[tabs.panes]]
  id = "own"
  parent = "root"
  position = "first"
  directory = "/own"

  [[tabs.panes]]
  id = "none"
  parent = "root"
  position = "second"

[[tabs]]

  [[tabs.panes]]
  id = "solo"
"#;
        let mut resolved = Layout::from_str_content(Path::new("test.toml"), MIXED)
            .expect("parse failed")
            .resolve()
            .expect("resolve failed");
        resolved.fill_default_directory("/cli");

        let mut dirs = Vec::new();
        for tab in &resolved.windows[0].tabs {
            collect(tab.root.as_ref().expect("tab has panes"), &mut dirs);
        }
        assert_eq!(
            dirs,
            vec![
                ("own".to_owned(), Some("/own".to_owned())),
                ("none".to_owned(), Some("/cli".to_owned())),
                ("solo".to_owned(), Some("/cli".to_owned())),
            ]
        );
    }

    #[test]
    fn parse_simple_layout() {
        let layout =
            Layout::from_str_content(Path::new("test.toml"), SIMPLE_LAYOUT).expect("parse failed");
        assert_eq!(layout.display_name(), "Simple");
        assert_eq!(
            layout.layout.description.as_deref(),
            Some("A single-pane layout")
        );
        assert!(layout.windows.is_empty());
        assert_eq!(layout.tabs.len(), 1);
        assert_eq!(layout.tabs[0].panes.len(), 1);
    }

    #[test]
    fn effective_windows_simple_layout_wraps_tabs() {
        let layout =
            Layout::from_str_content(Path::new("test.toml"), SIMPLE_LAYOUT).expect("parse failed");
        let windows = layout.effective_windows();
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].tabs.len(), 1);
    }

    #[test]
    fn parse_split_layout() {
        let layout =
            Layout::from_str_content(Path::new("test.toml"), SPLIT_LAYOUT).expect("parse failed");
        assert_eq!(layout.display_name(), "Split");
        assert_eq!(layout.windows.len(), 1);
        let tab = &layout.windows[0].tabs[0];
        assert_eq!(tab.panes.len(), 3);
    }

    #[test]
    fn a_window_counts_the_panes_of_every_tab() {
        let resolved = Layout::from_str_content(Path::new("test.toml"), SPLIT_LAYOUT)
            .expect("parse failed")
            .resolve()
            .expect("resolve failed");
        let mut window = resolved.windows[0].clone();
        assert_eq!(window.pane_count(), 2, "splits are not panes");
        window.tabs.extend(resolved.windows[0].tabs.clone());
        assert_eq!(window.pane_count(), 4);
        window.tabs[0].root = None;
        assert_eq!(window.pane_count(), 2, "an empty tab has none");
    }

    /// A blank `last_session.toml` (e.g. a zero-byte file left by a write that
    /// was killed mid-flush) deserializes to a structurally-valid but empty
    /// `Layout` — every field is `#[serde(default)]`, so parsing *succeeds*.
    /// `resolve()` then yields zero windows.  This is the exact condition the
    /// GUI's session-restore path must detect and treat as "no usable session"
    /// (fall back to a default shell) rather than as a parse error or a usable
    /// layout.  This test pins that invariant so the empty-windows guard in the
    /// GUI cannot silently stop being load-bearing.
    #[test]
    fn empty_toml_parses_to_zero_window_layout() {
        for content in [
            "",
            "\n",
            "# just a comment\n",
            "[layout]\nname = \"Last Session\"\n",
        ] {
            let layout = Layout::from_str_content(Path::new("last_session.toml"), content)
                .expect("blank/empty TOML should parse as a valid empty layout");
            assert!(
                layout.windows.is_empty(),
                "expected no windows for content {content:?}"
            );
            assert!(
                layout.tabs.is_empty(),
                "expected no top-level tabs for content {content:?}"
            );
            let resolved = layout.resolve().expect("empty layout should resolve");
            assert!(
                resolved.windows.is_empty(),
                "empty layout must resolve to zero windows for content {content:?}"
            );
        }
    }

    #[test]
    fn validate_split_layout_ok() {
        let layout =
            Layout::from_str_content(Path::new("test.toml"), SPLIT_LAYOUT).expect("parse failed");
        layout.validate().expect("validation failed");
    }

    #[test]
    fn validate_simple_layout_ok() {
        let layout =
            Layout::from_str_content(Path::new("test.toml"), SIMPLE_LAYOUT).expect("parse failed");
        layout.validate().expect("validation failed");
    }

    #[test]
    fn validation_rejects_orphan_parent() {
        let bad = r#"
[[tabs]]
  [[tabs.panes]]
  id = "a"
  parent = "nonexistent"
  position = "first"
"#;
        let layout = Layout::from_str_content(Path::new("bad.toml"), bad).expect("parse failed");
        let err = layout.validate().expect_err("expected validation error");
        let msg = err.to_string();
        assert!(msg.contains("non-existent parent"), "got: {msg}");
    }

    #[test]
    fn validation_rejects_two_roots() {
        let bad = r#"
[[tabs]]
  [[tabs.panes]]
  id = "a"

  [[tabs.panes]]
  id = "b"
"#;
        let layout = Layout::from_str_content(Path::new("bad.toml"), bad).expect("parse failed");
        let err = layout.validate().expect_err("expected validation error");
        let msg = err.to_string();
        assert!(msg.contains("root"), "got: {msg}");
    }

    #[test]
    fn validation_rejects_missing_position() {
        let bad = r#"
[[tabs]]
  [[tabs.panes]]
  id = "root"
  split = "vertical"

  [[tabs.panes]]
  id = "child"
  parent = "root"
  # missing position
"#;
        let layout = Layout::from_str_content(Path::new("bad.toml"), bad).expect("parse failed");
        let err = layout.validate().expect_err("expected validation error");
        let msg = err.to_string();
        assert!(msg.contains("position"), "got: {msg}");
    }

    #[test]
    fn variable_substitution_named() {
        let layout =
            Layout::from_str_content(Path::new("test.toml"), VAR_LAYOUT).expect("parse failed");
        let substituted = layout.apply_variables(&[], &HashMap::new());
        let pane = &substituted.tabs[0].panes[0];
        // The default value is "~/default". After tilde expansion it should
        // point to the home directory (or keep the ~ prefix if HOME is unset).
        let dir = pane.directory.as_deref().unwrap_or("");
        if let Ok(home) = std::env::var("HOME") {
            assert_eq!(dir, format!("{home}/default"));
        } else {
            assert_eq!(dir, "~/default");
        }
    }

    #[test]
    fn variable_substitution_override() {
        let layout =
            Layout::from_str_content(Path::new("test.toml"), VAR_LAYOUT).expect("parse failed");
        let mut overrides = HashMap::new();
        overrides.insert("project_dir".to_string(), "/custom".to_string());
        let substituted = layout.apply_variables(&[], &overrides);
        let pane = &substituted.tabs[0].panes[0];
        assert_eq!(pane.directory.as_deref(), Some("/custom"));
    }

    #[test]
    fn variable_substitution_positional() {
        let layout =
            Layout::from_str_content(Path::new("test.toml"), VAR_LAYOUT).expect("parse failed");
        let positional = vec!["hello".to_string()];
        let substituted = layout.apply_variables(&positional, &HashMap::new());
        let pane = &substituted.tabs[0].panes[0];
        assert_eq!(pane.command.as_deref(), Some("echo hello"));
    }

    #[test]
    fn variable_substitution_tilde() {
        // Tilde expansion uses $HOME env var.
        let layout =
            Layout::from_str_content(Path::new("test.toml"), SIMPLE_LAYOUT).expect("parse failed");
        let substituted = layout.apply_variables(&[], &HashMap::new());
        let pane = &substituted.tabs[0].panes[0];
        // If HOME is set, the path should start with HOME; otherwise it stays
        // as is (or becomes empty prefix + /projects).
        let dir = pane.directory.as_deref().unwrap_or("");
        if let Ok(home) = std::env::var("HOME") {
            assert!(
                dir.starts_with(&home),
                "expected {home}/projects, got {dir}"
            );
        } else {
            assert!(dir.starts_with('/') || dir.starts_with('~'));
        }
    }

    #[test]
    fn resolve_simple_layout() {
        let layout =
            Layout::from_str_content(Path::new("test.toml"), SIMPLE_LAYOUT).expect("parse failed");
        let resolved = layout.resolve().expect("resolve failed");
        assert_eq!(resolved.windows.len(), 1);
        assert_eq!(resolved.windows[0].tabs.len(), 1);
        let root = resolved.windows[0].tabs[0]
            .root
            .as_ref()
            .expect("root should exist");
        assert!(matches!(root, ResolvedNode::Leaf(_)));
    }

    #[test]
    fn resolve_split_layout() {
        let layout =
            Layout::from_str_content(Path::new("test.toml"), SPLIT_LAYOUT).expect("parse failed");
        let resolved = layout.resolve().expect("resolve failed");
        let root = resolved.windows[0].tabs[0]
            .root
            .as_ref()
            .expect("root should exist");
        assert!(matches!(root, ResolvedNode::Split { .. }));
    }

    #[test]
    fn leaf_fields_on_a_split_node_are_accepted_and_ignored() {
        let content = SPLIT_LAYOUT.replace(
            "split = \"vertical\"",
            "split = \"vertical\"\n    command = \"htop\"\n    shell = \"/bin/sh\"",
        );
        let layout =
            Layout::from_str_content(Path::new("test.toml"), &content).expect("parse failed");
        layout
            .validate()
            .expect("validation accepts leaf fields on a split");

        let resolved = layout.resolve().expect("resolve failed");
        let Some(ResolvedNode::Split { first, second, .. }) = &resolved.windows[0].tabs[0].root
        else {
            panic!("the root is still a split");
        };
        let commands: Vec<Option<&str>> = [first.as_ref(), second.as_ref()]
            .iter()
            .map(|node| match node {
                ResolvedNode::Leaf(leaf) => leaf.command.as_deref(),
                ResolvedNode::Split { .. } => panic!("both children are leaves"),
            })
            .collect();
        assert_eq!(commands, vec![Some("nvim ."), None]);
    }

    #[test]
    fn round_trip_serialization() {
        let layout =
            Layout::from_str_content(Path::new("test.toml"), SPLIT_LAYOUT).expect("parse failed");
        let toml_str = layout.to_toml_string().expect("serialize failed");
        let reparsed =
            Layout::from_str_content(Path::new("test.toml"), &toml_str).expect("reparse failed");
        assert_eq!(reparsed.display_name(), layout.display_name());
        assert_eq!(reparsed.windows.len(), layout.windows.len());
    }

    #[test]
    fn layout_tab_custom_name_round_trips_through_toml() {
        let content = r#"
[layout]
name = "Named"

[[windows]]

  [[windows.tabs]]
  title = "seed-title"
  custom_name = "my-rename"

    [[windows.tabs.panes]]
    id = "p1"
    active = true
"#;
        let layout =
            Layout::from_str_content(Path::new("test.toml"), content).expect("parse failed");
        assert_eq!(
            layout.windows[0].tabs[0].custom_name.as_deref(),
            Some("my-rename")
        );
        assert_eq!(
            layout.windows[0].tabs[0].title.as_deref(),
            Some("seed-title")
        );

        // Round-trip: serialize and re-parse.
        let toml_str = layout.to_toml_string().expect("serialize failed");
        let reparsed =
            Layout::from_str_content(Path::new("test.toml"), &toml_str).expect("reparse failed");
        assert_eq!(
            reparsed.windows[0].tabs[0].custom_name.as_deref(),
            Some("my-rename")
        );
    }

    #[test]
    fn layout_tab_without_custom_name_defaults_to_none() {
        // Backward compatibility: a layout written before custom_name
        // existed must load with custom_name = None.
        let content = r#"
[layout]
name = "Legacy"

[[windows]]

  [[windows.tabs]]
  title = "old-tab"

    [[windows.tabs.panes]]
    id = "p1"
    active = true
"#;
        let layout =
            Layout::from_str_content(Path::new("test.toml"), content).expect("parse failed");
        assert!(layout.windows[0].tabs[0].custom_name.is_none());
    }

    #[test]
    fn resolve_tab_carries_custom_name() {
        let content = r#"
[layout]
name = "Resolve"

[[windows]]

  [[windows.tabs]]
  custom_name = "resolved-name"

    [[windows.tabs.panes]]
    id = "p1"
    active = true
"#;
        let layout =
            Layout::from_str_content(Path::new("test.toml"), content).expect("parse failed");
        let resolved = layout.resolve().expect("resolve failed");
        assert_eq!(
            resolved.windows[0].tabs[0].custom_name.as_deref(),
            Some("resolved-name")
        );
    }

    #[test]
    fn programmatic_layout_with_custom_name_survives_save_and_resolve() {
        // Mirrors the save path: a Layout is built in memory (as
        // `save_layout` does from running tabs), serialized to TOML, then
        // re-parsed and resolved (as session restore does on next launch).
        let layout = Layout {
            layout: LayoutMeta {
                name: Some("Last Session".to_owned()),
                ..LayoutMeta::default()
            },
            windows: vec![LayoutWindow {
                size: None,
                position: None,
                monitor: None,
                tab_groups: Vec::new(),
                tabs: vec![LayoutTab {
                    title: None,
                    custom_name: Some("pinned-rename".to_owned()),
                    active: true,
                    group: None,
                    panes: vec![LayoutPane {
                        id: "p1".to_owned(),
                        parent: None,
                        position: None,
                        split: None,
                        ratio: 0.5,
                        directory: None,
                        command: None,
                        shell: None,
                        env: PresetEnv::default(),
                        preset: None,
                        title: None,
                        active: true,
                    }],
                }],
            }],
            tab_groups: Vec::new(),
            tabs: Vec::new(),
        };

        let toml_str = layout.to_toml_string().expect("serialize failed");
        let reparsed =
            Layout::from_str_content(Path::new("last_session.toml"), &toml_str).expect("reparse");
        let resolved = reparsed.resolve().expect("resolve failed");
        assert_eq!(
            resolved.windows[0].tabs[0].custom_name.as_deref(),
            Some("pinned-rename")
        );
    }

    #[test]
    fn substitute_env_variable() {
        // Use an env var that is guaranteed to exist on all platforms.
        let (var_name, expected_value) = std::env::vars()
            .find(|(_, v)| !v.is_empty())
            .expect("at least one env var must be set");
        let content = format!(
            "[[tabs]]\n  [[tabs.panes]]\n  id = \"main\"\n  directory = \"$ENV{{{var_name}}}\"\n"
        );
        let layout = Layout::from_str_content(Path::new("test.toml"), &content).expect("parse");
        let substituted = layout.apply_variables(&[], &HashMap::new());
        assert_eq!(
            substituted.tabs[0].panes[0].directory.as_deref(),
            Some(expected_value.as_str())
        );
    }

    #[test]
    fn multi_window_layout_parses() {
        let content = r#"
[layout]
name = "Multi"

[[windows]]
size = [1920, 1080]
position = [0, 0]

  [[windows.tabs]]
  title = "Window 1"

    [[windows.tabs.panes]]
    id = "w1p1"
    active = true

[[windows]]
size = [800, 600]
position = [100, 50]

  [[windows.tabs]]
  title = "Window 2"

    [[windows.tabs.panes]]
    id = "w2p1"
    active = true
"#;
        let layout =
            Layout::from_str_content(Path::new("test.toml"), content).expect("parse failed");
        assert_eq!(layout.windows.len(), 2);
        assert_eq!(layout.windows[0].size, Some([1920, 1080]));
        assert_eq!(layout.windows[0].position, Some([0, 0]));
        assert_eq!(layout.windows[1].size, Some([800, 600]));
        assert_eq!(layout.windows[1].position, Some([100, 50]));
    }

    #[test]
    fn multi_window_layout_round_trip() {
        let content = r#"
[layout]
name = "MultiRT"

[[windows]]
size = [1280, 720]
position = [10, 20]

  [[windows.tabs]]
  title = "Tab A"

    [[windows.tabs.panes]]
    id = "pane1"
    active = true

[[windows]]
size = [640, 480]

  [[windows.tabs]]
  title = "Tab B"

    [[windows.tabs.panes]]
    id = "pane2"
    active = true
"#;
        let layout =
            Layout::from_str_content(Path::new("test.toml"), content).expect("parse failed");
        let toml_str = layout.to_toml_string().expect("serialize failed");
        let reparsed =
            Layout::from_str_content(Path::new("test.toml"), &toml_str).expect("reparse failed");
        assert_eq!(reparsed.windows.len(), 2);
        assert_eq!(reparsed.windows[0].size, Some([1280, 720]));
        assert_eq!(reparsed.windows[0].position, Some([10, 20]));
        assert_eq!(reparsed.windows[1].size, Some([640, 480]));
        assert_eq!(reparsed.windows[1].position, None);
    }

    #[test]
    fn save_to_file_and_from_file_round_trip() {
        let layout =
            Layout::from_str_content(Path::new("test.toml"), SPLIT_LAYOUT).expect("parse failed");
        let dir = crate::test_temp::tempdir().expect("a temp dir");
        let tmp = dir.path().join("layout.toml");
        layout.save_to_file(&tmp).expect("save failed");
        let reloaded = Layout::from_file(&tmp).expect("load failed");
        assert_eq!(reloaded.display_name(), layout.display_name());
        assert_eq!(reloaded.windows.len(), layout.windows.len());
    }

    #[test]
    fn from_file_rejects_malformed_toml() {
        let dir = crate::test_temp::tempdir().expect("a temp dir");
        let tmp = dir.path().join("bad.toml");
        std::fs::write(&tmp, "this is not [ valid toml !!!").expect("write failed");
        let err = Layout::from_file(&tmp).expect_err("expected parse error");
        // Should be a parse/toml error, not a panic.
        let msg = err.to_string();
        assert!(!msg.is_empty(), "error message should be non-empty");
    }

    #[test]
    fn discover_layouts_finds_valid_files() {
        let dir = crate::test_temp::tempdir().expect("a temp dir");
        let tmp_dir = dir.path();

        // Write one valid layout.
        let valid_path = tmp_dir.join("my_layout.toml");
        let layout =
            Layout::from_str_content(Path::new("test.toml"), SIMPLE_LAYOUT).expect("parse failed");
        layout.save_to_file(&valid_path).expect("save failed");

        // Write one invalid .toml file (should be skipped silently).
        let bad_path = tmp_dir.join("corrupt.toml");
        std::fs::write(&bad_path, "not toml !!!").expect("write failed");

        // Write a non-toml file (should be ignored).
        let txt_path = tmp_dir.join("readme.txt");
        std::fs::write(&txt_path, "ignore me").expect("write failed");

        let summaries = discover_layouts(tmp_dir);
        assert_eq!(summaries.len(), 1, "expected exactly 1 valid layout");
        assert_eq!(summaries[0].name, "Simple");
        assert_eq!(summaries[0].path, valid_path);
    }

    /// A layout library holding `SIMPLE_LAYOUT` (display name "Simple") as
    /// `simple-file.toml`.
    fn library_with_simple_layout() -> (tempfile::TempDir, PathBuf) {
        let dir = crate::test_temp::tempdir().expect("a temp dir");
        let path = dir.path().join("simple-file.toml");
        Layout::from_str_content(Path::new("test.toml"), SIMPLE_LAYOUT)
            .expect("parse failed")
            .save_to_file(&path)
            .expect("save failed");
        (dir, path)
    }

    #[test]
    fn layout_reference_by_file_name_resolves_in_the_library() {
        let (dir, path) = library_with_simple_layout();
        assert_eq!(
            resolve_layout_reference("simple-file", Some(dir.path())),
            path
        );
    }

    #[test]
    fn layout_reference_by_display_name_falls_back_to_the_named_layout() {
        let (dir, path) = library_with_simple_layout();
        assert_eq!(resolve_layout_reference("Simple", Some(dir.path())), path);
    }

    #[test]
    fn layout_reference_file_name_wins_over_another_layouts_display_name() {
        let (dir, _simple) = library_with_simple_layout();
        let named_file = dir.path().join("Simple.toml");
        Layout::from_str_content(Path::new("test.toml"), TWO_PANE_ENV_LAYOUT)
            .expect("parse failed")
            .save_to_file(&named_file)
            .expect("save failed");
        assert_eq!(
            resolve_layout_reference("Simple", Some(dir.path())),
            named_file
        );
    }

    #[test]
    fn layout_reference_with_no_match_names_the_missing_library_file() {
        let (dir, _path) = library_with_simple_layout();
        assert_eq!(
            resolve_layout_reference("ghost", Some(dir.path())),
            dir.path().join("ghost.toml")
        );
    }

    #[test]
    fn layout_reference_with_a_path_or_extension_is_literal() {
        let (dir, _path) = library_with_simple_layout();
        assert_eq!(
            resolve_layout_reference("Simple.toml", Some(dir.path())),
            PathBuf::from("Simple.toml")
        );
        assert_eq!(
            resolve_layout_reference("sub/Simple", Some(dir.path())),
            PathBuf::from("sub/Simple")
        );
    }

    fn summary(name: &str, file: &str) -> LayoutSummary {
        LayoutSummary {
            name: name.to_string(),
            description: None,
            path: PathBuf::from(format!("/tmp/layouts/{file}.toml")),
        }
    }

    #[test]
    fn a_layout_is_named_by_its_file_name_and_display_name() {
        let layouts = [summary("Dev Layout", "dev")];
        assert_eq!(layouts[0].library_key(), Some("dev"));
        assert_eq!(named_layout_index(&layouts, "dev"), Some(0));
        assert_eq!(named_layout_index(&layouts, "Dev Layout"), Some(0));
        assert_eq!(named_layout_index(&layouts, "Dev"), None);
    }

    #[test]
    fn a_file_name_that_reads_as_a_path_is_referenced_by_its_full_path() {
        let plain = summary("Dev", "dev");
        assert_eq!(plain.startup_reference(), Some("dev"));

        let path_like = summary("Dev", "dev.toml");
        assert_eq!(
            path_like.startup_reference(),
            Some("/tmp/layouts/dev.toml.toml")
        );
        assert_eq!(
            resolve_layout_reference(
                "/tmp/layouts/dev.toml.toml",
                Some(Path::new("/tmp/layouts"))
            ),
            path_like.path
        );
        assert_eq!(
            named_layout_index(&[path_like], "/tmp/layouts/dev.toml.toml"),
            Some(0)
        );
    }

    #[test]
    fn a_file_name_match_wins_over_another_layouts_display_name() {
        // Sorted by display name, so the display-name match comes first.
        let layouts = [summary("dev", "work"), summary("Zed", "dev")];
        assert_eq!(named_layout_index(&layouts, "dev"), Some(1));
    }

    // -----------------------------------------------------------------
    //  Per-pane env round-trip
    // -----------------------------------------------------------------

    const TWO_PANE_ENV_LAYOUT: &str = r#"
[layout]
name = "EnvRoundTrip"

[layout.variables]
project_dir = "/srv/project"

[[tabs]]
title = "Work"

  [[tabs.panes]]
  id = "root"
  split = "vertical"
  ratio = 0.5

  [[tabs.panes]]
  id = "left"
  parent = "root"
  position = "first"
  active = true
  env = { FOO = "bar", PROJECT_ROOT = "${project_dir}" }

  [[tabs.panes]]
  id = "right"
  parent = "root"
  position = "second"
  env = { LANG = "en_US.UTF-8", FROM_POS = "$1" }
"#;

    /// Collect every leaf in a resolved tree, in depth-first order.
    fn collect_leaves(node: &ResolvedNode, out: &mut Vec<ResolvedLeaf>) {
        match node {
            ResolvedNode::Leaf(leaf) => out.push(leaf.clone()),
            ResolvedNode::Split { first, second, .. } => {
                collect_leaves(first, out);
                collect_leaves(second, out);
            }
        }
    }

    #[test]
    fn per_pane_env_round_trips_through_load_and_resolve() {
        let layout = Layout::from_str_content(Path::new("env.toml"), TWO_PANE_ENV_LAYOUT)
            .expect("parse failed");

        // Substitute with a positional arg so `$1` resolves.
        let positional = vec!["positional-value".to_owned()];
        let substituted = layout.apply_variables(&positional, &HashMap::new());
        let resolved = substituted.resolve().expect("resolve failed");

        let root = resolved.windows[0].tabs[0]
            .root
            .as_ref()
            .expect("root should exist");
        let mut leaves = Vec::new();
        collect_leaves(root, &mut leaves);
        assert_eq!(leaves.len(), 2, "expected two leaf panes");

        let left = leaves
            .iter()
            .find(|l| l.id == "left")
            .expect("left leaf missing");
        assert_eq!(left.env.vars().get("FOO").map(String::as_str), Some("bar"));
        // `${project_dir}` resolves to the named variable's value.
        assert_eq!(
            left.env.vars().get("PROJECT_ROOT").map(String::as_str),
            Some("/srv/project")
        );

        let right = leaves
            .iter()
            .find(|l| l.id == "right")
            .expect("right leaf missing");
        assert_eq!(
            right.env.vars().get("LANG").map(String::as_str),
            Some("en_US.UTF-8")
        );
        // `$1` resolves to the supplied positional argument.
        assert_eq!(
            right.env.vars().get("FROM_POS").map(String::as_str),
            Some("positional-value")
        );
    }

    #[test]
    fn per_pane_env_appears_in_serialized_toml() {
        // Build an in-memory layout (mirrors the save path) with two panes,
        // each carrying an env map, then serialize and confirm the keys and
        // values survive into the TOML output and re-parse identically.
        let layout = Layout {
            layout: LayoutMeta {
                name: Some("SaveEnv".to_owned()),
                ..LayoutMeta::default()
            },
            windows: Vec::new(),
            tab_groups: Vec::new(),
            tabs: vec![LayoutTab {
                title: Some("T".to_owned()),
                custom_name: None,
                active: true,
                group: None,
                panes: vec![
                    LayoutPane {
                        id: "root".to_owned(),
                        parent: None,
                        position: None,
                        split: Some(LayoutSplitDirection::Horizontal),
                        ratio: 0.5,
                        directory: None,
                        command: None,
                        shell: None,
                        env: PresetEnv::default(),
                        preset: None,
                        title: None,
                        active: false,
                    },
                    LayoutPane {
                        id: "top".to_owned(),
                        parent: Some("root".to_owned()),
                        position: Some(LayoutPanePosition::First),
                        split: None,
                        ratio: 0.5,
                        directory: None,
                        command: None,
                        shell: None,
                        env: PresetEnv::new(BTreeMap::from([(
                            "ALPHA".to_owned(),
                            "one".to_owned(),
                        )])),
                        preset: None,
                        title: None,
                        active: true,
                    },
                    LayoutPane {
                        id: "bottom".to_owned(),
                        parent: Some("root".to_owned()),
                        position: Some(LayoutPanePosition::Second),
                        split: None,
                        ratio: 0.5,
                        directory: None,
                        command: None,
                        shell: None,
                        env: PresetEnv::new(BTreeMap::from([(
                            "BETA".to_owned(),
                            "two".to_owned(),
                        )])),
                        preset: None,
                        title: None,
                        active: false,
                    },
                ],
            }],
        };

        let toml_str = layout.to_toml_string().expect("serialize failed");
        assert!(toml_str.contains("ALPHA"), "ALPHA key missing: {toml_str}");
        assert!(toml_str.contains("\"one\""), "ALPHA value missing");
        assert!(toml_str.contains("BETA"), "BETA key missing");
        assert!(toml_str.contains("\"two\""), "BETA value missing");

        // Re-parse and confirm the env maps survive.
        let reparsed =
            Layout::from_str_content(Path::new("save_env.toml"), &toml_str).expect("reparse");
        let panes = &reparsed.tabs[0].panes;
        let top = panes.iter().find(|p| p.id == "top").expect("top missing");
        assert_eq!(top.env.vars().get("ALPHA").map(String::as_str), Some("one"));
        let bottom = panes
            .iter()
            .find(|p| p.id == "bottom")
            .expect("bottom missing");
        assert_eq!(
            bottom.env.vars().get("BETA").map(String::as_str),
            Some("two")
        );
    }

    #[test]
    fn empty_pane_env_is_omitted_from_serialized_toml() {
        // A leaf with no env should not emit an empty `env = {}` table,
        // confirming the `skip_serializing_if = "BTreeMap::is_empty"` attr.
        let layout =
            Layout::from_str_content(Path::new("simple.toml"), SIMPLE_LAYOUT).expect("parse");
        let toml_str = layout.to_toml_string().expect("serialize failed");
        assert!(
            !toml_str.contains("env"),
            "empty env should be skipped: {toml_str}"
        );
    }

    #[test]
    fn validation_rejects_cycle() {
        let bad = r#"
[[tabs]]
  [[tabs.panes]]
  id = "a"
  parent = "b"
  position = "first"

  [[tabs.panes]]
  id = "b"
  parent = "a"
  position = "second"
"#;
        let layout = Layout::from_str_content(Path::new("bad.toml"), bad).expect("parse");
        // Both nodes have parents — no root — which should fail first.
        let err = layout.validate().expect_err("expected validation error");
        let msg = err.to_string();
        // Could be "no root pane" or "cycle" — both are valid failures.
        assert!(msg.contains("root") || msg.contains("cycle"), "got: {msg}");
    }

    const UNSORTED_MAPS_LAYOUT: &str = r#"
[layout]
name = "Unsorted"

[layout.variables]
zulu = "z"
alpha = "a"
mike = "m"
bravo = "b"

[[tabs]]

  [[tabs.panes]]
  id = "main"
  env = { ZEBRA = "1", APPLE = "2", MANGO = "3", BANANA = "4" }
"#;

    /// Positions of `needles` in `haystack`, in the order given.
    fn positions(haystack: &str, needles: &[&str]) -> Vec<usize> {
        needles
            .iter()
            .map(|needle| haystack.find(needle).expect("needle present"))
            .collect()
    }

    #[test]
    fn env_and_variables_serialize_in_sorted_key_order() {
        let layout = Layout::from_str_content(Path::new("unsorted.toml"), UNSORTED_MAPS_LAYOUT)
            .expect("parse");
        let first = layout.to_toml_string().expect("serialize");

        let variable_keys = positions(&first, &["alpha =", "bravo =", "mike =", "zulu ="]);
        assert!(
            variable_keys.is_sorted(),
            "variables not in key order: {first}"
        );
        let env_keys = positions(&first, &["APPLE =", "BANANA =", "MANGO =", "ZEBRA ="]);
        assert!(env_keys.is_sorted(), "env not in key order: {first}");

        for _ in 0..16 {
            assert_eq!(layout.to_toml_string().expect("serialize"), first);
        }

        let reparsed =
            Layout::from_str_content(Path::new("round-trip.toml"), &first).expect("reparse");
        assert_eq!(reparsed.to_toml_string().expect("serialize"), first);
    }

    #[test]
    fn multiline_variable_with_bracket_lines_round_trips_byte_identically() {
        // A multi-line literal string whose lines start with `[` sits beside
        // another variable. Any reordering of the variable keys would be
        // visible as a different document.
        let input = "[layout]\n\
name = \"x\"\n\
[layout.variables]\n\
description = '''first\n\
[not a table]\n\
[[nor this]]\n\
last'''\n\
project_dir = \"b\"\n\
[[tabs]]\n\
[[tabs.panes]]\n\
id = \"r\"\n";
        let layout = Layout::from_str_content(Path::new("bracket.toml"), input).expect("parse");
        assert_eq!(
            layout
                .layout
                .variables
                .vars()
                .get("description")
                .map(String::as_str),
            Some("first\n[not a table]\n[[nor this]]\nlast"),
        );

        let first = layout.to_toml_string().expect("serialize");
        let second = Layout::from_str_content(Path::new("bracket-round-trip.toml"), &first)
            .expect("reparse")
            .to_toml_string()
            .expect("serialize again");
        assert_eq!(first, second);
        assert!(
            first.lines().any(|line| line.starts_with("[not a table]")),
            "the bracket line should be written inside the string: {first}"
        );
    }

    // ---- tab groups ----

    const GROUPED_WINDOW_LAYOUT: &str = r#"
[layout]
name = "Grouped"

[[windows]]

  [[windows.tab_groups]]
  id = "work"
  name = "Work"
  color = "blue"
  collapsed = true

  [[windows.tab_groups]]
  id = "scratch"

  [[windows.tabs]]
  group = "work"

  [[windows.tabs]]

  [[windows.tabs]]
  group = "scratch"

  [[windows.tabs]]
  group = "scratch"
"#;

    fn parse(text: &str) -> Layout {
        Layout::from_str_content(Path::new("groups.toml"), text).expect("parse")
    }

    fn validation_message(text: &str) -> String {
        match parse(text).validate() {
            Err(LayoutError::Validation(message)) => message,
            other => panic!("expected a validation error, got {other:?}"),
        }
    }

    #[test]
    fn a_window_with_tab_groups_parses() {
        let layout = parse(GROUPED_WINDOW_LAYOUT);
        layout.validate().expect("valid");
        let window = &layout.windows[0];
        assert_eq!(window.tab_groups.len(), 2);
        assert_eq!(window.tab_groups[0].id, "work");
        assert_eq!(window.tab_groups[0].name.as_deref(), Some("Work"));
        assert_eq!(window.tab_groups[0].color, TabGroupColor::Blue);
        assert!(window.tab_groups[0].collapsed);
        let groups: Vec<_> = window.tabs.iter().map(|t| t.group.as_deref()).collect();
        assert_eq!(
            groups,
            [Some("work"), None, Some("scratch"), Some("scratch")]
        );
    }

    #[test]
    fn a_group_with_only_an_id_defaults_to_grey_expanded_and_unnamed() {
        let layout = parse(GROUPED_WINDOW_LAYOUT);
        let group = &layout.windows[0].tab_groups[1];
        assert_eq!(group.name, None);
        assert_eq!(group.color, TabGroupColor::Grey);
        assert!(!group.collapsed);
    }

    #[test]
    fn the_single_window_shorthand_takes_top_level_tab_groups() {
        let layout = parse(
            r#"
[[tab_groups]]
id = "a"
color = "red"

[[tabs]]
group = "a"

[[tabs]]
"#,
        );
        layout.validate().expect("valid");
        let windows = layout.effective_windows();
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].tab_groups.len(), 1);
        assert_eq!(windows[0].tab_groups[0].color, TabGroupColor::Red);
        assert_eq!(windows[0].tabs[0].group.as_deref(), Some("a"));
    }

    #[test]
    fn an_unknown_colour_is_a_parse_error() {
        let err = Layout::from_str_content(
            Path::new("colour.toml"),
            "[[tab_groups]]\nid = \"a\"\ncolor = \"purple\"\n",
        )
        .expect_err("purple is not a group colour");
        assert!(matches!(err, LayoutError::Parse { .. }), "{err}");
    }

    #[test]
    fn a_duplicate_group_id_in_a_window_is_rejected() {
        let message = validation_message(
            "[[tab_groups]]\nid = \"a\"\n[[tab_groups]]\nid = \"a\"\n[[tabs]]\ngroup = \"a\"\n",
        );
        assert!(message.contains("duplicate tab group id 'a'"), "{message}");
        assert!(message.contains("window[0]"), "{message}");
    }

    #[test]
    fn the_same_group_id_in_two_windows_is_accepted() {
        let layout = parse(
            r#"
[[windows]]
[[windows.tab_groups]]
id = "a"
[[windows.tabs]]
group = "a"

[[windows]]
[[windows.tab_groups]]
id = "a"
[[windows.tabs]]
group = "a"
"#,
        );
        layout.validate().expect("ids are per window");
    }

    #[test]
    fn a_tab_naming_an_unknown_group_is_rejected() {
        let message = validation_message("[[tab_groups]]\nid = \"a\"\n[[tabs]]\ngroup = \"b\"\n");
        assert!(
            message.contains("tab[0] names unknown tab group 'b'"),
            "{message}"
        );
        // Another window's group does not count.
        let message = validation_message(
            "[[windows]]\n[[windows.tab_groups]]\nid = \"a\"\n[[windows.tabs]]\ngroup = \"a\"\n\
             [[windows]]\n[[windows.tabs]]\ngroup = \"a\"\n",
        );
        assert!(message.contains("window[1]"), "{message}");
    }

    #[test]
    fn a_group_whose_tabs_are_not_contiguous_is_rejected() {
        let message = validation_message(
            "[[tab_groups]]\nid = \"a\"\n[[tabs]]\ngroup = \"a\"\n[[tabs]]\n[[tabs]]\ngroup = \"a\"\n",
        );
        assert!(
            message.contains("tabs of tab group 'a' are not contiguous"),
            "{message}"
        );
        // Interleaved with another group.
        let message = validation_message(
            "[[tab_groups]]\nid = \"a\"\n[[tab_groups]]\nid = \"b\"\n\
             [[tabs]]\ngroup = \"a\"\n[[tabs]]\ngroup = \"b\"\n[[tabs]]\ngroup = \"a\"\n",
        );
        assert!(message.contains("not contiguous"), "{message}");
    }

    #[test]
    fn a_group_with_no_tabs_is_rejected() {
        let message = validation_message("[[tab_groups]]\nid = \"a\"\n[[tabs]]\n");
        assert!(message.contains("tab group 'a' has no tabs"), "{message}");
    }

    #[test]
    fn a_layout_without_groups_loads_unchanged() {
        let layout = parse(SPLIT_LAYOUT);
        layout.validate().expect("valid");
        assert!(layout.windows[0].tab_groups.is_empty());
        assert!(layout.windows[0].tabs[0].group.is_none());
        let resolved = layout.resolve().expect("resolves");
        assert!(resolved.windows[0].tab_groups.is_empty());
        assert!(resolved.windows[0].tabs[0].group.is_none());
    }

    /// A layout without groups: two windows, tabs with names and panes with
    /// directories, commands, a shell and environment.
    const PLAIN_WINDOWS_LAYOUT: &str = r#"[layout]
name = "Work"
description = "Two windows"

[layout.variables]
project = "/home/user/project"

[[windows]]
size = [1600, 900]
position = [10, 20]
monitor = 1

[[windows.tabs]]
title = "editor"
custom_name = "Edit"
active = true

[[windows.tabs.panes]]
id = "root"
split = "vertical"
ratio = 0.6

[[windows.tabs.panes]]
id = "left"
parent = "root"
position = "first"
directory = "/home/user/project"
command = "nvim"
title = "nvim"
active = true

[[windows.tabs.panes]]
id = "right"
parent = "root"
position = "second"
directory = "/home/user/project/src"
shell = "/bin/zsh"

[windows.tabs.panes.env]
FOO = "bar"

[[windows.tabs]]
title = "logs"

[[windows.tabs.panes]]
id = "only"
directory = "/var/log"
command = "tail -f syslog"

[[windows]]

[[windows.tabs]]
custom_name = "Second"
active = true

[[windows.tabs.panes]]
id = "p"
directory = "/tmp"
"#;

    /// [`PLAIN_WINDOWS_LAYOUT`] as the serializer wrote it before tab groups
    /// existed.
    const PLAIN_WINDOWS_LAYOUT_AS_WRITTEN_BEFORE_GROUPS: &str = r#"[layout]
name = "Work"
description = "Two windows"

[layout.variables]
project = "/home/user/project"

[[windows]]
size = [
    1600,
    900,
]
position = [
    10,
    20,
]
monitor = 1

[[windows.tabs]]
title = "editor"
custom_name = "Edit"
active = true

[[windows.tabs.panes]]
id = "root"
split = "vertical"
ratio = 0.6

[[windows.tabs.panes]]
id = "left"
parent = "root"
position = "first"
directory = "/home/user/project"
command = "nvim"
title = "nvim"
active = true

[[windows.tabs.panes]]
id = "right"
parent = "root"
position = "second"
directory = "/home/user/project/src"
shell = "/bin/zsh"

[windows.tabs.panes.env]
FOO = "bar"

[[windows.tabs]]
title = "logs"

[[windows.tabs.panes]]
id = "only"
directory = "/var/log"
command = "tail -f syslog"

[[windows]]

[[windows.tabs]]
custom_name = "Second"
active = true

[[windows.tabs.panes]]
id = "p"
directory = "/tmp"
"#;

    /// Fails if a layout without groups is ever written differently from
    /// older versions.
    #[test]
    fn a_layout_without_groups_serializes_exactly_as_before_groups_existed() {
        let layout = parse(PLAIN_WINDOWS_LAYOUT);
        layout.validate().expect("valid");
        assert_eq!(
            layout.to_toml_string().expect("serialize"),
            PLAIN_WINDOWS_LAYOUT_AS_WRITTEN_BEFORE_GROUPS
        );
    }

    #[test]
    fn groups_serialize_with_color_always_and_name_and_collapsed_only_when_set() {
        let layout = parse(GROUPED_WINDOW_LAYOUT);
        let text = layout.to_toml_string().expect("serialize");
        let expected_groups = "[[windows.tab_groups]]\n\
id = \"work\"\n\
name = \"Work\"\n\
color = \"blue\"\n\
collapsed = true\n\
\n\
[[windows.tab_groups]]\n\
id = \"scratch\"\n\
color = \"grey\"\n";
        assert!(text.contains(expected_groups), "{text}");
        assert_eq!(text.matches("collapsed").count(), 1, "{text}");
    }

    #[test]
    fn groups_round_trip_byte_identically() {
        let first = parse(GROUPED_WINDOW_LAYOUT)
            .to_toml_string()
            .expect("serialize");
        let reparsed = Layout::from_str_content(Path::new("again.toml"), &first).expect("reparse");
        reparsed.validate().expect("still valid");
        assert_eq!(reparsed.to_toml_string().expect("serialize"), first);
        assert_eq!(reparsed.windows[0].tab_groups.len(), 2);
    }

    #[test]
    fn resolving_carries_groups_and_membership() {
        let mut layout = parse(GROUPED_WINDOW_LAYOUT);
        for tab in &mut layout.windows[0].tabs {
            tab.panes.push(LayoutPane {
                id: "p".to_owned(),
                parent: None,
                position: None,
                split: None,
                ratio: 0.5,
                directory: None,
                command: None,
                shell: None,
                env: PresetEnv::default(),
                preset: None,
                title: None,
                active: false,
            });
        }
        let resolved = layout.resolve().expect("resolves");
        let window = &resolved.windows[0];
        assert_eq!(window.tab_groups.len(), 2);
        assert_eq!(window.tab_groups[0].id, "work");
        assert_eq!(window.tab_groups[0].name.as_deref(), Some("Work"));
        assert_eq!(window.tab_groups[0].color, TabGroupColor::Blue);
        assert_eq!(window.tab_groups[0].collapse, GroupCollapse::Collapsed);
        assert_eq!(window.tab_groups[1].collapse, GroupCollapse::Expanded);
        let groups: Vec<_> = window.tabs.iter().map(|t| t.group.as_deref()).collect();
        assert_eq!(
            groups,
            [Some("work"), None, Some("scratch"), Some("scratch")]
        );
    }

    #[test]
    fn variable_substitution_leaves_groups_alone() {
        let layout = parse(
            "[layout.variables]\nx = \"v\"\n[[tab_groups]]\nid = \"a\"\nname = \"${x}\"\n\
             [[tabs]]\ngroup = \"a\"\n",
        );
        let applied = layout.apply_variables(&[], &HashMap::new());
        assert_eq!(applied.tab_groups[0].name.as_deref(), Some("${x}"));
        assert_eq!(applied.tabs[0].group.as_deref(), Some("a"));
    }

    #[test]
    fn the_preset_of_a_leaf_is_read_literally_and_resolved() {
        let layout = parse(
            "[layout.variables]\nx = \"v\"\n[[tabs]]\n[[tabs.panes]]\nid = \"main\"\n\
             preset = \"${x}-$1\"\ncommand = \"${x}\"\n",
        );

        let resolved = layout
            .apply_variables(&["one".to_owned()], &HashMap::new())
            .resolve()
            .expect("resolves");

        let Some(ResolvedNode::Leaf(leaf)) = &resolved.windows[0].tabs[0].root else {
            panic!("a single leaf");
        };
        assert_eq!(leaf.preset.as_deref(), Some("${x}-$1"), "not substituted");
        assert_eq!(leaf.command.as_deref(), Some("v"), "setup: the rest is");
    }

    #[test]
    fn a_preset_key_is_written_only_when_set() {
        let text = "[[tabs]]\n[[tabs.panes]]\nid = \"main\"\npreset = \"work\"\n";

        let written = parse(text).to_toml_string().expect("serialize");
        assert!(written.contains("preset = \"work\""), "{written}");

        let written = parse("[[tabs]]\n[[tabs.panes]]\nid = \"main\"\n")
            .to_toml_string()
            .expect("serialize");
        assert!(!written.contains("preset"), "{written}");
    }

    #[test]
    fn a_preset_on_a_split_node_is_ignored() {
        let layout = parse(
            "[[tabs]]\n\
             [[tabs.panes]]\nid = \"root\"\nsplit = \"vertical\"\npreset = \"work\"\n\
             [[tabs.panes]]\nid = \"a\"\nparent = \"root\"\nposition = \"first\"\n\
             [[tabs.panes]]\nid = \"b\"\nparent = \"root\"\nposition = \"second\"\n",
        );

        let resolved = layout.resolve().expect("resolves");

        let Some(ResolvedNode::Split { first, second, .. }) = &resolved.windows[0].tabs[0].root
        else {
            panic!("a split");
        };
        for node in [first, second] {
            let ResolvedNode::Leaf(leaf) = node.as_ref() else {
                panic!("a leaf");
            };
            assert_eq!(leaf.preset, None, "a split's preset is not handed down");
        }
    }
}
