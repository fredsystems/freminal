//! The `sixel_parse` target's committed seeds, through its decoder.

use freminal_common::buffer_states::sixel::parse_sixel;

/// The seeds that are there to be refused. `no_introducer` has parameters and
/// no `q`, so no image data.
const REFUSED: &[&str] = &["no_introducer"];

#[test]
fn every_seed_decodes_to_an_image_unless_it_is_meant_not_to() {
    let refused: Vec<String> = crate::corpus_files::seeds("sixel_parse")
        .into_iter()
        .filter(|(_, bytes)| parse_sixel(bytes).is_none())
        .map(|(name, _)| name)
        .collect();
    assert_eq!(refused, REFUSED);
}
