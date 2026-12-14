// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `keybindings.json`: every keyboard action and its default shortcuts.
//!
//! Read from [`freminal_common::keybindings`]. Shortcuts are exported as
//! structured keys (a key name and three modifier flags), never as display
//! strings, so the site can write them as `Ctrl+Shift+T` or as `⌘⇧T`.

use freminal_common::keybindings::{BindingMap, KeyAction};

use super::output;

/// Every [`KeyAction`], in the order of [`KeyAction::ALL`], with its default
/// shortcuts. An action with no default binding has an empty list.
///
/// The description is empty until the action carries one in its schema.
pub(super) fn keybindings() -> Vec<output::Keybinding> {
    let defaults = BindingMap::default();
    KeyAction::ALL
        .iter()
        .map(|&action| keybinding(&defaults, action))
        .collect()
}

/// One action as its published shape.
fn keybinding(defaults: &BindingMap, action: KeyAction) -> output::Keybinding {
    output::Keybinding {
        action: action.name().to_owned(),
        label: action.display_label().to_owned(),
        description: String::new(),
        // `all_combos_for` sorts, so the order does not depend on the map's
        // iteration order.
        defaults: defaults
            .all_combos_for(action)
            .into_iter()
            .map(|combo| output::KeyCombo {
                key: combo.key.name().to_owned(),
                ctrl: combo.modifiers.ctrl,
                shift: combo.modifiers.shift,
                alt: combo.modifiers.alt,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(keybindings: &[output::Keybinding], action: KeyAction) -> &output::Keybinding {
        keybindings
            .iter()
            .find(|keybinding| keybinding.action == action.name())
            .unwrap()
    }

    #[test]
    fn every_action_appears_once_in_declaration_order() {
        let exported: Vec<String> = keybindings()
            .into_iter()
            .map(|keybinding| keybinding.action)
            .collect();
        let declared: Vec<&str> = KeyAction::ALL.iter().map(|action| action.name()).collect();

        assert_eq!(exported, declared);
        let mut unique = exported;
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), declared.len(), "an action name repeats");
    }

    #[test]
    fn new_tab_default_is_exported_as_a_structured_combo() {
        let keybindings = keybindings();

        let new_tab = find(&keybindings, KeyAction::NewTab);

        assert_eq!(new_tab.label, "New Tab");
        assert_eq!(new_tab.defaults.len(), 1);
        let combo = &new_tab.defaults[0];
        assert_eq!(combo.key, "T");
        assert!(combo.ctrl);
        assert!(combo.shift);
        assert!(!combo.alt);
    }

    #[test]
    fn an_action_without_a_default_binding_has_an_empty_list() {
        let keybindings = keybindings();

        // The binding map's own comment: CloseTab has no default binding.
        assert!(find(&keybindings, KeyAction::CloseTab).defaults.is_empty());
    }

    #[test]
    fn every_default_is_exported_and_every_name_is_filled_in() {
        let keybindings = keybindings();

        for keybinding in &keybindings {
            assert!(!keybinding.label.is_empty(), "{}", keybinding.action);
            for combo in &keybinding.defaults {
                assert!(!combo.key.is_empty(), "{}", keybinding.action);
            }
        }
        let exported: usize = keybindings
            .iter()
            .map(|keybinding| keybinding.defaults.len())
            .sum();
        assert_eq!(exported, BindingMap::default().len());
    }
}
