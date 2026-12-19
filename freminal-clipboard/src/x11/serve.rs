//! What this process owns of a selection, and how a request for it is
//! answered. The decision is pure; the owner thread performs it.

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
    /// Advertised in the `TARGETS` answer, as a marker that this client hands
    /// its copy to a clipboard manager on exit. `None` where it does not.
    pub save_targets: Option<Atom>,
}

/// How a `SelectionRequest` is answered.
#[derive(Debug, PartialEq, Eq)]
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

/// Decides how a request for `target`, made at `request_time`, is answered.
///
/// `MULTIPLE` and `SAVE_TARGETS` are refused, as is every name the content is
/// not offered under, because none of them is in the offered table.
pub fn answer(
    owned: &OwnedSelection,
    protocol: ProtocolAtoms,
    target: Atom,
    request_time: u32,
) -> Answer {
    if request_time != CURRENT_TIME && request_time < owned.time {
        return Answer::Refuse;
    }
    if target == protocol.targets {
        let mut atoms: Vec<Atom> = owned.targets.iter().map(|(atom, _)| *atom).collect();
        atoms.push(protocol.targets);
        atoms.push(protocol.timestamp);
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
        save_targets: None,
    };
    const SAVE_TARGETS: Atom = 103;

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
    fn targets_lists_every_offered_atom_then_targets_and_timestamp() {
        let owned = owned();
        let Answer::Targets(atoms) = answer(&owned, PROTOCOL, TARGETS, CURRENT_TIME) else {
            panic!("not a target list");
        };
        let offered: Vec<Atom> = owned.targets.iter().map(|(atom, _)| *atom).collect();
        assert_eq!(&atoms[..offered.len()], offered.as_slice());
        assert_eq!(&atoms[offered.len()..], [TARGETS, TIMESTAMP]);
        assert!(!atoms.contains(&MULTIPLE));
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
