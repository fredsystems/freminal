//! The `config_toml` target's committed seeds, through its loader.

use freminal_common::config::Config;

/// The seeds that are there to be refused, each named after its fault.
const REFUSED: &[(&str, &str)] = &[
    // A list where the table of themes belongs.
    ("custom_themes_as_list", "must be a table of custom themes"),
    // A theme with too few colours.
    ("custom_themes_bad_colours", "expected exactly 16 colours"),
    // Numbers outside what validation allows.
    ("extreme_numeric_values", "out of allowed range"),
    // A preset that is a list, then one that is a string.
    ("preset_as_list", "a preset must be a table"),
    ("preset_as_string", "a preset must be a table"),
    // A preset's environment of the wrong shape, then of the wrong values.
    (
        "preset_env_as_list",
        "invalid type: sequence, expected a map",
    ),
    (
        "preset_env_as_string",
        "invalid type: string, expected a map",
    ),
    (
        "preset_env_wrong_types",
        "invalid type: integer, expected a string",
    ),
    // A string where a preset's switch belongs.
    (
        "preset_ligatures_wrong_type",
        "invalid type: string, expected a boolean",
    ),
    ("preset_wrong_types", "unknown variant"),
    // A list, then a string, where the table of presets belongs.
    ("presets_section_as_list", "presets must be a table"),
    ("presets_section_as_string", "presets must be a table"),
    ("security_as_string", "expected struct SecurityConfig"),
    (
        "transparent_background_colors_mixed_array",
        "invalid type: integer, expected a string",
    ),
    (
        "transparent_background_colors_wrong_types",
        "expected a sequence",
    ),
    ("wrong_types_and_unknown_keys", "unknown variant"),
];

#[test]
fn every_seed_loads_unless_it_is_meant_not_to() {
    crate::corpus_files::assert_refusals("config_toml", REFUSED, |bytes| {
        let text = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
        Config::from_toml_str(text)
            .map(drop)
            .map_err(|error| format!("{error:?}"))
    });
}
