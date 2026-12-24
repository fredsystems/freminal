//! Fuzz the user configuration TOML deserialiser.
//!
//! Valid UTF-8 input is fed to `freminal_common::config::Config::from_toml_str`,
//! which runs the production pipeline minus the filesystem: parse into the
//! private `ConfigPartial`, `Config::apply_partial`, then `Config::validate`.
//! Non-UTF-8 input is skipped.
//!
//! A configuration that loads then has its `[ui] transparent_background_colors`
//! list resolved to slots, the same work the terminal does with it.
//!
//! Invariants asserted: no panic, hang or out-of-memory, and a resolved list
//! has at most 7 set slots, no two set slots with the same colour, and a
//! non-empty message for every entry it skipped.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(config) = freminal_common::config::Config::from_toml_str(text) else {
        return;
    };
    let resolved = freminal_common::colors::resolve_transparent_background_colors(
        &config.ui.transparent_background_colors,
    );
    let mut colours: Vec<(u8, u8, u8)> = resolved.colors.iter().map(|color| color.rgb).collect();
    assert!(colours.len() <= 7, "more than 7 transparent colours");
    colours.sort_unstable();
    assert!(
        colours.windows(2).all(|pair| pair[0] != pair[1]),
        "two transparent slots hold the same colour"
    );
    for issue in &resolved.issues {
        assert!(!issue.to_string().is_empty(), "an issue with no message");
    }
});
