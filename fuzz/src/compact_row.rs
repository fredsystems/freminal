//! How the `compact_row` target decodes an input as a stored row, and the
//! check that every committed seed is such a row.

use std::sync::Arc;

use freminal_buffer::compact_row::CompactRow;
use freminal_common::buffer_states::url::Url;

/// Decode `data` as one stored row whose runs name one of two links, returning
/// the row and the bytes it took. Any other link number is malformed.
#[must_use]
pub fn decode(data: &[u8]) -> Option<(CompactRow, usize)> {
    let links = ["https://example.com/x", "https://example.com/y"]
        .map(|url| Arc::new(Url::new(None, url.to_string())));
    CompactRow::from_bytes(data, &links)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus_files;
    use std::path::Path;

    /// The seeds that are meant to be refused, with why.
    const REFUSED: [(&str, &str); 0] = [];

    #[test]
    fn every_committed_seed_decodes_and_is_consumed_whole() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds/compact_row");
        let mut decoded = 0;
        let mut refused = Vec::new();
        let mut problems = Vec::new();
        for entry in corpus_files::entries(&dir) {
            let name = entry.file_name().to_string_lossy().into_owned();
            let bytes = corpus_files::read(&entry.path());
            let expected_refusal = REFUSED.iter().find(|(listed, _)| *listed == name);
            match (decode(&bytes), expected_refusal) {
                (Some((_, consumed)), None) if consumed == bytes.len() => decoded += 1,
                (Some((_, consumed)), None) => problems.push(format!(
                    "{name}: decodes {consumed} of its {} bytes",
                    bytes.len()
                )),
                (None, None) => problems.push(format!("{name}: does not decode")),
                (None, Some(_)) => refused.push(name),
                (Some(_), Some((_, reason))) => {
                    problems.push(format!("{name}: decodes, but is listed as {reason}"));
                }
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
        assert_eq!(refused.len(), REFUSED.len(), "a listed seed is missing");
        assert!(decoded > 0, "no seed in {}", dir.display());
    }
}
