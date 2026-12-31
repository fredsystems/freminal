//! The `osc99_parse` target's split of its input into the two regions the
//! parser takes.

/// Metadata and payload: split at the first `;`, or all metadata when there is
/// none.
#[must_use]
pub fn split(data: &[u8]) -> (&[u8], &[u8]) {
    data.iter().position(|&b| b == b';').map_or_else(
        || (data, &[][..]),
        |at| {
            let (metadata, rest) = data.split_at(at);
            (metadata, rest.get(1..).unwrap_or_default())
        },
    )
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::osc_notify_99::{Osc99PayloadType, parse_osc_99};

    use super::split;

    /// The seeds whose payload type is meant not to be understood.
    /// `malformed_keys` gives `p` no value.
    const UNKNOWN_TYPE: &[&str] = &["malformed_keys"];

    /// The parser refuses only input past its size limits, so parsing alone
    /// says little: a seed must also carry a payload type it understands.
    #[test]
    fn every_committed_seed_parses_to_a_known_payload_type() {
        let mut unknown = Vec::new();
        for (name, bytes) in crate::corpus_files::seeds("osc99_parse") {
            let (metadata, payload) = split(&bytes);
            let parsed = parse_osc_99(metadata, payload);
            assert!(parsed.is_ok(), "{name}: {parsed:?}");
            if parsed.is_ok_and(|command| command.payload_type == Osc99PayloadType::Unknown) {
                unknown.push(name);
            }
        }
        assert_eq!(unknown, UNKNOWN_TYPE);
    }
}
