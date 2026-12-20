//! What this process owns of a selection, and how a request for it is
//! answered. The decision is pure; the owner thread performs it.

use std::fmt;
use std::sync::Arc;

use x11rb::CURRENT_TIME;
use x11rb::protocol::xproto::Atom;

use super::targets::bytes_to_serve;
use crate::ClipboardContent;

/// One selection this process owns: its content, when ownership began, and
/// the atom of each name the content is offered under.
pub struct OwnedSelection {
    pub content: Arc<ClipboardContent>,
    /// The server time ownership was taken at. A request stamped earlier than
    /// this was made against a previous owner and is refused.
    pub time: u32,
    pub targets: Vec<(Atom, String)>,
}

/// The atoms with a protocol meaning of their own.
#[derive(Debug, Clone, Copy)]
pub struct ProtocolAtoms {
    pub targets: Atom,
    pub timestamp: Atom,
    /// `MULTIPLE`: several conversions requested in one.
    pub multiple: Atom,
    /// Advertised in the `TARGETS` answer, as a marker that this client hands
    /// its copy to a clipboard manager on exit. `None` where it does not.
    pub save_targets: Option<Atom>,
}

/// Whether server time `time` is earlier than `than`.
///
/// Server times are 32-bit milliseconds that wrap after about 49.7 days, so
/// the comparison is on the distance between them: `time` is earlier when
/// `than` is less than half the range ahead of it. Equal times are not earlier.
/// `CURRENT_TIME` is not a time and is handled by the callers.
pub const fn is_older(time: u32, than: u32) -> bool {
    time != than && than.wrapping_sub(time) < 0x8000_0000
}

/// The most conversions one `MULTIPLE` request may ask for. A requestor
/// names a handful of formats at most; the cap keeps a hostile property from
/// making the owner read and answer without limit.
pub const MAX_MULTIPLE_PAIRS: usize = 32;

/// One answered pair of a `MULTIPLE` request.
#[derive(PartialEq, Eq)]
pub struct PairAnswer {
    /// The target the requestor asked for, and the property it named.
    pub target: Atom,
    pub property: Atom,
    /// What to write to `property`, or `None` when the pair is refused.
    pub answer: Answer,
}

// Hand-written so that logging a pair never prints clipboard content: the
// answer's own `Debug` shows a byte count, and this adds only atoms.
impl fmt::Debug for PairAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairAnswer")
            .field("target", &self.target)
            .field("property", &self.property)
            .field("answer", &self.answer)
            .finish()
    }
}

/// The (target, property) pairs of a `MULTIPLE` request's property value, or
/// `None` when it is malformed: an odd number of atoms, or more pairs than
/// [`MAX_MULTIPLE_PAIRS`].
pub fn parse_pairs(atoms: &[u32]) -> Option<Vec<(Atom, Atom)>> {
    if !atoms.len().is_multiple_of(2) || atoms.len() / 2 > MAX_MULTIPLE_PAIRS {
        return None;
    }
    Some(
        atoms
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| pair.into())
            .collect(),
    )
}

/// Answers each pair of a `MULTIPLE` request with the same decision a single
/// request for that target gets. A target that would need an `INCR` series
/// (`too_big`) is refused: a series cannot be run inside one request.
pub fn answer_multiple(
    owned: &OwnedSelection,
    protocol: ProtocolAtoms,
    pairs: &[(Atom, Atom)],
    request_time: u32,
    too_big: impl Fn(usize) -> bool,
) -> Vec<PairAnswer> {
    pairs
        .iter()
        .map(|&(target, property)| {
            let decided = if target == protocol.multiple {
                Answer::Refuse
            } else {
                answer(owned, protocol, target, request_time)
            };
            let answer = match decided {
                Answer::Data { bytes, .. } if too_big(bytes.len()) => Answer::Refuse,
                other => other,
            };
            PairAnswer {
                target,
                property,
                answer,
            }
        })
        .collect()
}

/// How a `SelectionRequest` is answered.
#[derive(PartialEq, Eq)]
pub enum Answer {
    /// The atoms of every offered name, then `TARGETS` and `TIMESTAMP`.
    Targets(Vec<Atom>),
    /// The time ownership began.
    Timestamp(u32),
    /// The bytes of one offered name, typed with the name's own atom.
    Data { type_: Atom, bytes: Arc<[u8]> },
    /// The request is not served: the requestor is told the conversion failed.
    Refuse,
}

// Hand-written so that logging an answer never prints clipboard content: data
// shows its type atom and its length only.
impl fmt::Debug for Answer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Targets(atoms) => f.debug_tuple("Targets").field(atoms).finish(),
            Self::Timestamp(time) => f.debug_tuple("Timestamp").field(time).finish(),
            Self::Data { type_, bytes } => f
                .debug_struct("Data")
                .field("type_", type_)
                .field("bytes", &format_args!("<{} bytes>", bytes.len()))
                .finish(),
            Self::Refuse => f.write_str("Refuse"),
        }
    }
}

/// Decides how a request for `target`, made at `request_time`, is answered.
///
/// `SAVE_TARGETS` is refused, as is every name the content is not offered
/// under, because neither is in the offered table. `MULTIPLE` is refused here
/// too: it names no data, and the owner answers it pair by pair through
/// [`answer_multiple`], which calls this for each target.
pub fn answer(
    owned: &OwnedSelection,
    protocol: ProtocolAtoms,
    target: Atom,
    request_time: u32,
) -> Answer {
    if request_time != CURRENT_TIME && is_older(request_time, owned.time) {
        return Answer::Refuse;
    }
    if target == protocol.targets {
        let mut atoms: Vec<Atom> = owned.targets.iter().map(|(atom, _)| *atom).collect();
        atoms.push(protocol.targets);
        atoms.push(protocol.timestamp);
        atoms.push(protocol.multiple);
        atoms.extend(protocol.save_targets);
        return Answer::Targets(atoms);
    }
    if target == protocol.timestamp {
        return Answer::Timestamp(owned.time);
    }
    owned
        .targets
        .iter()
        .find(|(atom, _)| *atom == target)
        .and_then(|(_, name)| bytes_to_serve(&owned.content, name))
        .map_or(Answer::Refuse, |bytes| Answer::Data {
            type_: target,
            bytes,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MimeType;
    use crate::x11::targets::offered_names;

    const TARGETS: Atom = 100;
    const TIMESTAMP: Atom = 101;
    const MULTIPLE: Atom = 102;
    const PROTOCOL: ProtocolAtoms = ProtocolAtoms {
        targets: TARGETS,
        timestamp: TIMESTAMP,
        multiple: MULTIPLE,
        save_targets: None,
    };
    const SAVE_TARGETS: Atom = 103;

    #[test]
    fn debug_output_of_a_data_answer_and_a_pair_answer_shows_no_payload() {
        let secret: Arc<[u8]> = Arc::from(&b"SECRETPAYLOAD"[..]);
        let data = Answer::Data {
            type_: 77,
            bytes: Arc::clone(&secret),
        };
        let pair = PairAnswer {
            target: 5,
            property: 6,
            answer: Answer::Data {
                type_: 77,
                bytes: secret,
            },
        };
        // `S` is 83 and `E` is 69: the byte-list form of the payload.
        let markers = ["SECRETPAYLOAD", "83, 69, 67", "[83", "83,\n"];
        for shown in [
            format!("{data:?}"),
            format!("{data:#?}"),
            format!("{pair:?}"),
            format!("{pair:#?}"),
        ] {
            assert!(shown.contains("<13 bytes>"), "the length is shown");
            assert!(shown.contains("77"), "the type atom is shown");
            let leaked = markers.iter().any(|marker| shown.contains(marker));
            assert!(!leaked, "clipboard bytes appeared in the Debug output");
        }
    }

    fn mime(name: &str) -> MimeType {
        MimeType::new(name).expect("valid mime type")
    }

    /// A selection holding text and a PNG, taken at server time 50, with the
    /// offered names interned as atoms 1, 2, 3, ...
    fn owned() -> OwnedSelection {
        let content = ClipboardContent {
            entries: vec![
                (mime("text/plain"), Arc::from(&b"hello"[..])),
                (mime("image/png"), Arc::from(&b"png"[..])),
            ],
            aliases: Vec::new(),
        };
        let targets = offered_names(&content)
            .into_iter()
            .zip(1_u32..)
            .map(|(name, atom)| (atom, name))
            .collect();
        OwnedSelection {
            content: Arc::new(content),
            time: 50,
            targets,
        }
    }

    fn atom_of(owned: &OwnedSelection, name: &str) -> Atom {
        owned
            .targets
            .iter()
            .find(|(_, offered)| offered == name)
            .map(|(atom, _)| *atom)
            .expect("offered")
    }

    #[test]
    fn times_compare_across_the_wrap() {
        assert!(is_older(1, 2));
        assert!(!is_older(2, 1));
        assert!(!is_older(7, 7));
        // Just before the wrap is older than just after it.
        assert!(is_older(u32::MAX - 5, 3));
        assert!(!is_older(3, u32::MAX - 5));
        // Half the range apart or more reads as the other direction.
        assert!(!is_older(0, 0x8000_0000));
        assert!(is_older(0x8000_0001, 0));
    }

    #[test]
    fn a_request_stamped_before_ownership_is_refused_across_the_wrap() {
        let mut owned = owned();
        owned.time = 3;
        let text = atom_of(&owned, "text/plain");
        assert_eq!(
            answer(&owned, PROTOCOL, text, u32::MAX - 5),
            Answer::Refuse,
            "stamped before the wrap, ownership taken after it"
        );
        assert!(matches!(
            answer(&owned, PROTOCOL, text, 4),
            Answer::Data { .. }
        ));
    }

    #[test]
    fn targets_lists_every_offered_atom_then_targets_and_timestamp() {
        let owned = owned();
        let Answer::Targets(atoms) = answer(&owned, PROTOCOL, TARGETS, CURRENT_TIME) else {
            panic!("not a target list");
        };
        let offered: Vec<Atom> = owned.targets.iter().map(|(atom, _)| *atom).collect();
        assert_eq!(&atoms[..offered.len()], offered.as_slice());
        assert_eq!(&atoms[offered.len()..], [TARGETS, TIMESTAMP, MULTIPLE]);
    }

    #[test]
    fn save_targets_is_advertised_only_when_the_selection_hands_over() {
        let owned = owned();
        let with = ProtocolAtoms {
            save_targets: Some(SAVE_TARGETS),
            ..PROTOCOL
        };
        let Answer::Targets(atoms) = answer(&owned, with, TARGETS, CURRENT_TIME) else {
            panic!("not a target list");
        };
        assert_eq!(atoms.last(), Some(&SAVE_TARGETS));
        let Answer::Targets(atoms) = answer(&owned, PROTOCOL, TARGETS, CURRENT_TIME) else {
            panic!("not a target list");
        };
        assert!(!atoms.contains(&SAVE_TARGETS));
        // It is a marker, not something a requestor can convert to.
        assert_eq!(
            answer(&owned, with, SAVE_TARGETS, CURRENT_TIME),
            Answer::Refuse
        );
    }

    #[test]
    fn pairs_are_read_in_twos_and_malformed_or_oversized_lists_are_refused() {
        assert_eq!(parse_pairs(&[1, 2, 3, 4]), Some(vec![(1, 2), (3, 4)]));
        assert_eq!(parse_pairs(&[]), Some(Vec::new()));
        assert_eq!(parse_pairs(&[1, 2, 3]), None, "odd count");
        let at_cap: Vec<u32> = (0..u32::try_from(MAX_MULTIPLE_PAIRS * 2).unwrap_or(0)).collect();
        assert!(parse_pairs(&at_cap).is_some(), "exactly the cap");
        let over: Vec<u32> = (0..u32::try_from(MAX_MULTIPLE_PAIRS * 2 + 2).unwrap_or(0)).collect();
        assert_eq!(parse_pairs(&over), None, "one pair over the cap");
    }

    #[test]
    fn a_multiple_request_answers_each_pair_as_a_single_request_would() {
        let owned = owned();
        let text = atom_of(&owned, "UTF8_STRING");
        let png = atom_of(&owned, "image/png");
        let pairs = [(text, 200), (9_999, 201), (png, 202), (MULTIPLE, 203)];
        let answers = answer_multiple(&owned, PROTOCOL, &pairs, CURRENT_TIME, |len| len > 5);
        let kinds: Vec<(Atom, bool)> = answers
            .iter()
            .map(|pair| (pair.property, matches!(pair.answer, Answer::Data { .. })))
            .collect();
        // Text fits; an unknown target is refused; the PNG is 3 bytes and
        // fits; a nested MULTIPLE is refused.
        assert_eq!(
            kinds,
            [(200, true), (201, false), (202, true), (203, false)]
        );
        let answers = answer_multiple(&owned, PROTOCOL, &pairs, CURRENT_TIME, |len| len > 3);
        assert_eq!(answers[0].answer, Answer::Refuse, "5 bytes needs a series");
        assert!(matches!(answers[2].answer, Answer::Data { .. }));
    }

    #[test]
    fn timestamp_answers_the_ownership_time() {
        assert_eq!(
            answer(&owned(), PROTOCOL, TIMESTAMP, CURRENT_TIME),
            Answer::Timestamp(50)
        );
    }

    #[test]
    fn an_offered_text_name_serves_the_text() {
        let owned = owned();
        for name in ["UTF8_STRING", "text/plain;charset=utf-8", "text/plain"] {
            let atom = atom_of(&owned, name);
            assert_eq!(
                answer(&owned, PROTOCOL, atom, CURRENT_TIME),
                Answer::Data {
                    type_: atom,
                    bytes: Arc::from(&b"hello"[..])
                },
                "{name}"
            );
        }
    }

    #[test]
    fn another_offered_format_serves_its_bytes() {
        let owned = owned();
        let png = atom_of(&owned, "image/png");
        assert_eq!(
            answer(&owned, PROTOCOL, png, CURRENT_TIME),
            Answer::Data {
                type_: png,
                bytes: Arc::from(&b"png"[..])
            }
        );
    }

    #[test]
    fn a_target_that_was_not_offered_is_refused() {
        let owned = owned();
        for target in [MULTIPLE, 0, 9_999] {
            assert_eq!(
                answer(&owned, PROTOCOL, target, CURRENT_TIME),
                Answer::Refuse,
                "{target}"
            );
        }
    }

    #[test]
    fn a_request_older_than_the_ownership_is_refused() {
        let owned = owned();
        let text = atom_of(&owned, "UTF8_STRING");
        assert_eq!(answer(&owned, PROTOCOL, text, 49), Answer::Refuse);
        assert_eq!(answer(&owned, PROTOCOL, TARGETS, 49), Answer::Refuse);
        assert!(matches!(
            answer(&owned, PROTOCOL, text, 50),
            Answer::Data { .. }
        ));
        assert!(matches!(
            answer(&owned, PROTOCOL, text, 51),
            Answer::Data { .. }
        ));
    }
}
