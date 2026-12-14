// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `keybindings.json`: every keyboard action and its default shortcuts.
//!
//! Read from [`freminal_common::keybindings`]. Shortcuts are exported as
//! structured keys (a key name and three modifier flags), never as display
//! strings, so the site can write them as `Ctrl+Shift+T` or as `⌘⇧T`.

use std::collections::BTreeMap;

use color_eyre::{
    eyre::{eyre, Context},
    Result,
};
use freminal_common::keybindings::{BindingMap, KeyAction};
use serde_json::Value;

use super::{config::plain_description, output};

/// Every [`KeyAction`], in the order of [`KeyAction::ALL`], with its default
/// shortcuts. An action with no default binding has an empty list.
///
/// The description of an action is its doc comment, found in the action's JSON
/// Schema by the name serde gives the variant, which is not always the name
/// configuration files use (`name()`).
///
/// # Errors
///
/// Fails when an action has no description, so one cannot be published blank.
pub(super) fn keybindings() -> Result<Vec<output::Keybinding>> {
    let defaults = BindingMap::default();
    let descriptions = descriptions();
    KeyAction::ALL
        .iter()
        .map(|&action| keybinding(&defaults, &descriptions, action))
        .collect()
}

/// The description of every action, by the name serde gives the variant.
fn descriptions() -> BTreeMap<String, String> {
    let schema = schemars::schema_for!(KeyAction).to_value();
    schema
        .get("oneOf")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|variant| {
            Some((
                variant.get("const")?.as_str()?.to_owned(),
                plain_description(variant.get("description")?.as_str()?),
            ))
        })
        .collect()
}

/// One action as its published shape.
fn keybinding(
    defaults: &BindingMap,
    descriptions: &BTreeMap<String, String>,
    action: KeyAction,
) -> Result<output::Keybinding> {
    let serde_name = match serde_json::to_value(action)
        .wrap_err_with(|| format!("failed to serialise {}", action.name()))?
    {
        Value::String(name) => name,
        other => {
            return Err(eyre!(
                "{} serialises as {other}, not a string",
                action.name()
            ))
        }
    };
    let description = descriptions
        .get(&serde_name)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| {
            eyre!(
                "the action {} has no doc comment to describe it",
                action.name()
            )
        })?
        .clone();
    Ok(output::Keybinding {
        action: action.name().to_owned(),
        label: action.display_label().to_owned(),
        description,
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
    })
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
            .unwrap()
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
        let keybindings = keybindings().unwrap();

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
        let keybindings = keybindings().unwrap();

        // The binding map's own comment: CloseTab has no default binding.
        assert!(find(&keybindings, KeyAction::CloseTab).defaults.is_empty());
    }

    #[test]
    fn every_default_is_exported_and_every_name_is_filled_in() {
        let keybindings = keybindings().unwrap();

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

    #[test]
    fn every_action_has_a_description() {
        let keybindings = keybindings().unwrap();

        for keybinding in &keybindings {
            assert_ne!(
                keybinding.description.trim().len(),
                0,
                "{}",
                keybinding.action
            );
        }
        let new_tab = find(&keybindings, KeyAction::NewTab);
        assert_eq!(new_tab.description, "Create a new tab.");
    }

    #[test]
    fn an_action_whose_serde_name_differs_from_its_published_name_is_described() {
        // serde spells `SwitchToTab1` `switch_to_tab1`; configuration files and
        // the export use `switch_to_tab_1`.
        let keybindings = keybindings().unwrap();

        let tab_one = find(&keybindings, KeyAction::SwitchToTab1);

        assert_eq!(tab_one.action, "switch_to_tab_1");
        assert_ne!(tab_one.description.trim().len(), 0);
    }

    #[test]
    fn every_published_action_name_parses_back_to_the_same_action() {
        for (keybinding, action) in keybindings().unwrap().iter().zip(KeyAction::ALL) {
            assert_eq!(
                keybinding.action.parse::<KeyAction>().ok(),
                Some(*action),
                "{}",
                keybinding.action
            );
        }
    }
}
