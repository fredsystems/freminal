//! The `kitty_graphics_parse` target's committed seeds, through its parser.

use freminal_common::buffer_states::kitty_graphics::parse_kitty_graphics;

/// The seeds that are there to be refused, each named after its fault.
const REFUSED: &[(&str, &str)] = &[
    ("bad_action_and_overflow", "UnknownAction(90)"),
    // A delete target the protocol does not define.
    ("delete_unknown_target", "UnknownDeleteTarget(37)"),
    // One past the largest `z`.
    ("put_z_past_maximum", "InvalidInteger(\"2147483648\")"),
];

#[test]
fn every_seed_parses_unless_it_is_meant_not_to() {
    crate::corpus_files::assert_refusals("kitty_graphics_parse", REFUSED, |bytes| {
        parse_kitty_graphics(bytes)
            .map(drop)
            .map_err(|error| format!("{error:?}"))
    });
}

/// The parser takes one command. A second one in a seed is read as part of the
/// first's last value or payload, so it never runs as a command.
#[test]
fn every_seed_holds_one_command() {
    for (name, bytes) in crate::corpus_files::seeds("kitty_graphics_parse") {
        let ends = bytes.windows(2).filter(|pair| pair == b"\x1b\\").count();
        assert!(ends <= 1, "{name} holds {ends} commands");
    }
}
