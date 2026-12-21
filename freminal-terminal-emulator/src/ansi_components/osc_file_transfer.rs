// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! OSC 5113 — kitty file-transfer command parser.
//!
//! The body after `5113;` is a `;`-separated list of `key=value` items
//! (<https://sw.kovidgoyal.net/kitty/file-transfer-protocol/>). The parser turns
//! it into an [`FtCommand`] and never acts on it: sessions, consent and file
//! access are the handler's.
//!
//! Rules:
//!
//! - ASCII spaces around a key or a value are ignored (the spec's own example
//!   has them).
//! - A key outside `[a-zA-Z0-9_]`, a key the protocol does not define, an item
//!   with no `=`, and an item with an empty value are skipped.
//! - A key given twice keeps its last value.
//! - Integers are `[0-9]+` with an optional leading `-`; `-1` means
//!   "unspecified" and is `None`, as is anything that is not an `i64`.
//! - An invalid `safe_string`, `pw` or `st` value leaves its key absent; an
//!   invalid `n` or `d` is kept as invalid so the handler can answer `EINVAL`.
//! - The command is malformed (`None`) when `ac` is missing or not an action,
//!   when `zip`, `ft` or `tt` is not one of its values, or when there are more
//!   than [`MAX_FT_KEYS`] items.

use freminal_common::buffer_states::file_transfer::{
    FtAction, FtCommand, FtCompression, FtData, FtFileType, FtName, FtQuiet, FtSecret,
    FtTransmission, MAX_FT_KEYS, SafeString, decode_status,
};
use freminal_common::key_value::{KeyValueItem, KeyValueSeparator, tokenize};

/// Parse the body of an OSC 5113 sequence, which is everything after `5113;`.
///
/// `None` means the command is malformed and the program is told nothing.
#[must_use]
pub fn parse_file_transfer(body: &[u8]) -> Option<FtCommand> {
    let mut action = None;
    let mut command = FtCommand::new(FtAction::Send);

    for item in tokenize(body, KeyValueSeparator::Semicolon, MAX_FT_KEYS) {
        let KeyValueItem::Pair { key, value } = item.ok()? else {
            continue;
        };
        let (key, value) = (trim_spaces(key), trim_spaces(value));
        if value.is_empty() || !is_key(key) {
            continue;
        }

        match key {
            b"ac" => action = Some(FtAction::from_wire(value)?),
            b"zip" => command.compression = FtCompression::from_wire(value)?,
            b"ft" => command.file_type = FtFileType::from_wire(value)?,
            b"tt" => command.transmission = FtTransmission::from_wire(value)?,
            b"id" => command.id = SafeString::from_bytes(value),
            b"fid" => command.file_id = SafeString::from_bytes(value),
            b"pr" => command.parent = SafeString::from_bytes(value),
            b"pw" => command.bypass = FtSecret::from_base64(value),
            b"q" => command.quiet = FtQuiet::from_integer(parse_integer(value)),
            b"mod" => command.mtime = parse_integer(value),
            b"prm" => command.permissions = parse_integer(value),
            b"sz" => command.size = parse_integer(value),
            b"n" => command.name = FtName::from_base64(value),
            b"st" => command.status = decode_status(value),
            b"d" => command.data = FtData::from_base64(value),
            _ => {}
        }
    }

    command.action = action?;
    Some(command)
}

/// `bytes` without leading and trailing ASCII spaces.
const fn trim_spaces(mut bytes: &[u8]) -> &[u8] {
    while let [b' ', rest @ ..] = bytes {
        bytes = rest;
    }
    while let [rest @ .., b' '] = bytes {
        bytes = rest;
    }
    bytes
}

/// Whether `key` is non-empty and only `[a-zA-Z0-9_]`.
fn is_key(key: &[u8]) -> bool {
    !key.is_empty() && key.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

/// An integer value: `[0-9]+` with an optional leading `-`. `-1`, which the
/// protocol uses for "unspecified", and anything that is not an `i64` are
/// `None`.
fn parse_integer(value: &[u8]) -> Option<i64> {
    let digits = value.strip_prefix(b"-").unwrap_or(value);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    // Only ASCII digits and a `-` are left, so this is valid UTF-8.
    let parsed = std::str::from_utf8(value).ok()?.parse::<i64>().ok()?;
    (parsed != -1).then_some(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::base64;
    use freminal_common::buffer_states::file_transfer::{
        FtDataEnd, FtError, FtReply, FtStatus, MAX_FT_BYPASS_BYTES, MAX_FT_DATA_BYTES,
        MAX_FT_PATH_BYTES, MAX_FT_PATH_COMPONENT_BYTES, MAX_FT_SAFE_STRING_BYTES,
        MAX_FT_STATUS_BYTES,
    };
    use std::fmt::Write as _;

    fn parse(body: &str) -> Option<FtCommand> {
        parse_file_transfer(body.as_bytes())
    }

    fn id_text(id: Option<&SafeString>) -> Option<&str> {
        id.map(SafeString::as_str)
    }

    // ── the spec's examples ─────────────────────────────────────────────────

    #[test]
    fn the_spec_example_parses() {
        let command = parse("ac=send;id=test;n=c29tZWZpbGU=;sz=3;d=AQID").expect("a command");
        assert_eq!(command.action, FtAction::Send);
        assert_eq!(id_text(command.id.as_ref()), Some("test"));
        assert_eq!(command.name, FtName::Valid("somefile".to_owned()));
        assert_eq!(command.size, Some(3));
        assert_eq!(command.data, FtData::Bytes(vec![1, 2, 3]));
    }

    #[test]
    fn the_spec_example_with_its_clarity_spaces_parses_the_same() {
        let tight = parse("ac=send;id=test;n=c29tZWZpbGU=;sz=3;d=AQID");
        let spaced = parse("ac=send ; id=test ; n=c29tZWZpbGU= ; sz=3 ; d=AQID");
        assert_eq!(spaced, tight);
        assert!(spaced.is_some());
        let padded = parse("  ac = send  ;  id = test  ").expect("a command");
        assert_eq!(padded.action, FtAction::Send);
        assert_eq!(id_text(padded.id.as_ref()), Some("test"));
    }

    #[test]
    fn the_spec_bypass_example_yields_the_hash() {
        let command = parse(
            "ac=send;id=mysession;pw=c2hhMjU2OjE5MmJkMjE1OTE1ZWVhYThjMmIyYTRjMGY4Zjg1MTgyNjQ5N2QxMmIzMDAzNmQ4YjViMWI0ZmM0NDExY2FmMmM=",
        )
        .expect("a command");
        assert_eq!(
            command.bypass.as_ref().map(FtSecret::expose),
            Some("sha256:192bd215915eeaa8c2b2a4c0f8f851826497d12b30036d8b5b1b4fc4411caf2c")
        );
    }

    // ── every key and value type ────────────────────────────────────────────

    #[test]
    fn every_key_parses_to_its_field() {
        let name = base64::encode(b"/dir/f");
        let status = base64::encode(b"OK");
        let body = format!(
            "ac=file;id=s1;fid=f1;pr=p1;zip=zlib;ft=symlink;tt=rsync;q=2;pw={};mod=123456789;prm=420;sz=77;n={name};st={status};d=AQID",
            base64::encode(b"hash")
        );
        let command = parse(&body).expect("a command");
        assert_eq!(command.action, FtAction::File);
        assert_eq!(id_text(command.id.as_ref()), Some("s1"));
        assert_eq!(id_text(command.file_id.as_ref()), Some("f1"));
        assert_eq!(id_text(command.parent.as_ref()), Some("p1"));
        assert_eq!(command.compression, FtCompression::Zlib);
        assert_eq!(command.file_type, FtFileType::Symlink);
        assert_eq!(command.transmission, FtTransmission::Rsync);
        assert_eq!(command.quiet, FtQuiet::Silent);
        assert_eq!(command.bypass.as_ref().map(FtSecret::expose), Some("hash"));
        assert_eq!(command.mtime, Some(123_456_789));
        assert_eq!(command.permissions, Some(420));
        assert_eq!(command.size, Some(77));
        assert_eq!(command.name, FtName::Valid("/dir/f".to_owned()));
        assert_eq!(command.status.as_deref(), Some("OK"));
        assert_eq!(command.data, FtData::Bytes(vec![1, 2, 3]));
    }

    #[test]
    fn every_action_parses() {
        for (wire, action) in [
            ("send", FtAction::Send),
            ("file", FtAction::File),
            ("data", FtAction::Data),
            ("end_data", FtAction::EndData),
            ("receive", FtAction::Receive),
            ("cancel", FtAction::Cancel),
            ("status", FtAction::Status),
            ("finish", FtAction::Finish),
        ] {
            let command = parse(&format!("ac={wire}")).expect("a command");
            assert_eq!(command.action, action);
            assert_eq!(command, FtCommand::new(action));
        }
    }

    #[test]
    fn every_enum_value_parses_and_a_bad_one_makes_the_command_malformed() {
        for (value, expected) in [("none", FtCompression::None), ("zlib", FtCompression::Zlib)] {
            let command = parse(&format!("ac=data;zip={value}")).expect("a command");
            assert_eq!(command.compression, expected);
        }
        for (value, expected) in [
            ("regular", FtFileType::Regular),
            ("directory", FtFileType::Directory),
            ("symlink", FtFileType::Symlink),
            ("link", FtFileType::Link),
        ] {
            let command = parse(&format!("ac=file;ft={value}")).expect("a command");
            assert_eq!(command.file_type, expected);
        }
        for (value, expected) in [
            ("simple", FtTransmission::Simple),
            ("rsync", FtTransmission::Rsync),
        ] {
            let command = parse(&format!("ac=file;tt={value}")).expect("a command");
            assert_eq!(command.transmission, expected);
        }
        for bad in [
            "ac=bogus",
            "ac=SEND",
            "ac=send;zip=gzip",
            "ac=file;ft=fifo",
            "ac=file;tt=delta",
            "ac=send;zip=ZLIB",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_missing_action_is_malformed() {
        for body in ["", ";;", "id=x", "id=x;fid=y", "ac=", "ac= ", "send"] {
            assert_eq!(parse(body), None, "{body:?}");
        }
    }

    #[test]
    fn a_later_bad_action_overrides_an_earlier_good_one() {
        assert_eq!(parse("ac=send;ac=bogus"), None);
        assert_eq!(
            parse("ac=bogus;ac=send").map(|command| command.action),
            None,
            "a bad enum is malformed at once, whatever follows"
        );
    }

    // ── integers ────────────────────────────────────────────────────────────

    #[test]
    fn integers_accept_digits_and_a_leading_minus() {
        let command = parse("ac=file;sz=0;mod=-5;prm=0").expect("a command");
        assert_eq!(command.size, Some(0));
        assert_eq!(command.mtime, Some(-5));
        assert_eq!(command.permissions, Some(0));
        let big = parse("ac=file;sz=9223372036854775807").expect("a command");
        assert_eq!(big.size, Some(i64::MAX));
        let small = parse("ac=file;mod=-9223372036854775808").expect("a command");
        assert_eq!(small.mtime, Some(i64::MIN));
    }

    #[test]
    fn minus_one_means_unspecified() {
        let command = parse("ac=file;sz=-1;mod=-1;prm=-1").expect("a command");
        assert_eq!(
            (command.size, command.mtime, command.permissions),
            (None, None, None)
        );
        assert_eq!(
            parse("ac=file;q=-1").map(|c| c.quiet),
            Some(FtQuiet::Verbose)
        );
    }

    #[test]
    fn bad_integers_leave_the_key_absent() {
        for value in [
            "+5",
            "5.0",
            "1e3",
            "0x10",
            "--1",
            "-",
            "9223372036854775808",
            "-9223372036854775809",
            "99999999999999999999999999",
            "5 5",
            "٣",
            "abc",
        ] {
            let command = parse(&format!("ac=file;sz={value}")).expect("still a command");
            assert_eq!(command.size, None, "{value:?}");
        }
    }

    #[test]
    fn a_later_invalid_value_replaces_an_earlier_valid_one() {
        let command = parse("ac=file;sz=5;sz=abc").expect("a command");
        assert_eq!(command.size, None, "the last value wins, and it is invalid");
        let command = parse("ac=file;sz=5;sz=7").expect("a command");
        assert_eq!(command.size, Some(7));
        let command = parse("ac=file;sz=5;sz=").expect("a command");
        assert_eq!(command.size, Some(5), "an empty value is skipped");
    }

    #[test]
    fn quiet_levels() {
        for (value, expected) in [
            ("0", FtQuiet::Verbose),
            ("1", FtQuiet::ErrorsOnly),
            ("2", FtQuiet::Silent),
            ("3", FtQuiet::Verbose),
            ("-2", FtQuiet::Verbose),
            ("x", FtQuiet::Verbose),
        ] {
            let command = parse(&format!("ac=send;q={value}")).expect("a command");
            assert_eq!(command.quiet, expected, "q={value}");
        }
        assert_eq!(parse("ac=send").map(|c| c.quiet), Some(FtQuiet::Verbose));
    }

    // ── safe_strings ────────────────────────────────────────────────────────

    #[test]
    fn an_invalid_safe_string_leaves_its_key_absent() {
        for value in ["a b", "é", "a\\b", "a,b", "a+b", "a\"b"] {
            let command =
                parse(&format!("ac=send;id={value};fid={value};pr={value}")).expect("a command");
            assert!(command.id.is_none(), "{value:?}");
            assert!(command.file_id.is_none(), "{value:?}");
            assert!(command.parent.is_none(), "{value:?}");
        }
        let command = parse("ac=send;id=a-Z_0:./@").expect("a command");
        assert_eq!(id_text(command.id.as_ref()), Some("a-Z_0:./@"));
    }

    #[test]
    fn a_safe_string_is_capped_at_its_limit() {
        let at = "a".repeat(MAX_FT_SAFE_STRING_BYTES);
        let over = "a".repeat(MAX_FT_SAFE_STRING_BYTES + 1);
        let command = parse(&format!("ac=send;id={at};fid={over}")).expect("a command");
        assert_eq!(id_text(command.id.as_ref()), Some(at.as_str()));
        assert!(command.file_id.is_none());
    }

    // ── base64 values ───────────────────────────────────────────────────────

    #[test]
    fn base64_values_accept_padded_and_unpadded_input() {
        for value in ["YQ==", "YQ", "YQ="] {
            let body = format!("ac=send;n={value};st={value};pw={value};d={value}");
            let command = parse(&body).expect("a command");
            assert_eq!(command.name, FtName::Valid("a".to_owned()), "{value}");
            assert_eq!(command.status.as_deref(), Some("a"), "{value}");
            assert_eq!(
                command.bypass.as_ref().map(FtSecret::expose),
                Some("a"),
                "{value}"
            );
            assert_eq!(command.data, FtData::Bytes(vec![b'a']), "{value}");
        }
        for value in ["YWI=", "YWI"] {
            let command = parse(&format!("ac=send;n={value}")).expect("a command");
            assert_eq!(command.name, FtName::Valid("ab".to_owned()), "{value}");
        }
    }

    #[test]
    fn base64_text_that_is_not_utf8_is_invalid_or_absent() {
        // 0xff is not UTF-8.
        let command = parse("ac=send;n=/w==;st=/w==;pw=/w==").expect("a command");
        assert_eq!(command.name, FtName::Invalid);
        assert_eq!(command.status, None);
        assert!(command.bypass.is_none());
    }

    #[test]
    fn base64_that_is_garbage_is_invalid_or_absent() {
        let command = parse("ac=send;n=!!!!;st=!!!!;pw=!!!!;d=!!!!").expect("a command");
        assert_eq!(command.name, FtName::Invalid);
        assert_eq!(command.status, None);
        assert!(command.bypass.is_none());
        assert_eq!(command.data, FtData::Invalid);
    }

    #[test]
    fn name_cap_through_the_parser() {
        let component = "a".repeat(MAX_FT_PATH_COMPONENT_BYTES);
        let at = format!("/{}", vec![component.as_str(); 16].join("/"));
        assert_eq!(at.len(), MAX_FT_PATH_BYTES);
        let over = at.clone() + "/";
        let command =
            parse(&format!("ac=file;n={}", base64::encode(at.as_bytes()))).expect("a command");
        assert_eq!(command.name, FtName::Valid(at));
        let command =
            parse(&format!("ac=file;n={}", base64::encode(over.as_bytes()))).expect("a command");
        assert_eq!(command.name, FtName::Invalid);

        let long_component = "a".repeat(MAX_FT_PATH_COMPONENT_BYTES + 1);
        let command = parse(&format!(
            "ac=file;n={}",
            base64::encode(long_component.as_bytes())
        ))
        .expect("a command");
        assert_eq!(command.name, FtName::Invalid);
        let command = parse(&format!("ac=file;n={}", base64::encode(b"a\0b"))).expect("a command");
        assert_eq!(command.name, FtName::Invalid);
    }

    #[test]
    fn data_cap_through_the_parser() {
        let at = vec![9_u8; MAX_FT_DATA_BYTES];
        let over = vec![9_u8; MAX_FT_DATA_BYTES + 1];
        for encoded in [base64::encode(&at), base64::encode_unpadded(&at)] {
            let command = parse(&format!("ac=data;d={encoded}")).expect("a command");
            assert_eq!(command.data, FtData::Bytes(at.clone()));
        }
        let command = parse(&format!("ac=data;d={}", base64::encode(&over))).expect("a command");
        assert_eq!(command.data, FtData::Invalid);
    }

    #[test]
    fn status_cap_through_the_parser() {
        let at = "s".repeat(MAX_FT_STATUS_BYTES);
        let over = "s".repeat(MAX_FT_STATUS_BYTES + 1);
        let command =
            parse(&format!("ac=status;st={}", base64::encode(at.as_bytes()))).expect("a command");
        assert_eq!(command.status, Some(at));
        let command =
            parse(&format!("ac=status;st={}", base64::encode(over.as_bytes()))).expect("a command");
        assert_eq!(command.status, None);
    }

    #[test]
    fn bypass_cap_through_the_parser() {
        let at = "p".repeat(MAX_FT_BYPASS_BYTES);
        let over = "p".repeat(MAX_FT_BYPASS_BYTES + 1);
        let command =
            parse(&format!("ac=send;pw={}", base64::encode(at.as_bytes()))).expect("a command");
        assert_eq!(
            command.bypass.as_ref().map(FtSecret::expose),
            Some(at.as_str())
        );
        let command =
            parse(&format!("ac=send;pw={}", base64::encode(over.as_bytes()))).expect("a command");
        assert!(command.bypass.is_none());
    }

    // ── the key cap ─────────────────────────────────────────────────────────

    #[test]
    fn the_key_cap_is_at_the_limit_and_refuses_one_past() {
        let mut at = String::from("ac=send");
        for index in 1..MAX_FT_KEYS {
            let _ = write!(at, ";k{index}=v");
        }
        assert_eq!(at.split(';').count(), MAX_FT_KEYS);
        assert!(parse(&at).is_some(), "exactly the cap is accepted");
        at.push_str(";one=more");
        assert_eq!(parse(&at), None, "one past the cap is malformed");
    }

    #[test]
    fn empty_items_do_not_count_toward_the_key_cap() {
        let mut body = String::from("ac=send");
        for index in 1..MAX_FT_KEYS {
            let _ = write!(body, ";;k{index}=v");
        }
        body.push_str(";;;");
        assert!(parse(&body).is_some());
    }

    // ── unknown and invalid keys ────────────────────────────────────────────

    #[test]
    fn unknown_keys_are_ignored() {
        let with = parse("ac=send;id=x;future=1;zzz=abc").expect("a command");
        let without = parse("ac=send;id=x").expect("a command");
        assert_eq!(with, without);
    }

    #[test]
    fn keys_outside_the_alphabet_are_skipped() {
        let bare = parse("ac=send;id=x").expect("a command");
        for item in [
            "a-c=1", "a c=1", "é=1", "=1", "a.b=1", "id\t=x", "\"id\"=y", "i d=y", "a/b=1",
        ] {
            let body = format!("ac=send;{item};id=x");
            assert_eq!(parse(&body), Some(bare.clone()), "{item:?}");
        }
        // A key padded out of the alphabet does not shadow the real one.
        let command = parse("ac=send;id=real;i-d=fake").expect("a command");
        assert_eq!(id_text(command.id.as_ref()), Some("real"));
    }

    #[test]
    fn bare_items_and_empty_values_are_skipped() {
        let command = parse("ac=send;stray;id=x;;sz=;n=").expect("a command");
        assert_eq!(id_text(command.id.as_ref()), Some("x"));
        assert_eq!(command.size, None);
        assert_eq!(command.name, FtName::Absent);
    }

    #[test]
    fn a_duplicate_key_keeps_the_last_value() {
        let command = parse("ac=send;id=first;id=second").expect("a command");
        assert_eq!(id_text(command.id.as_ref()), Some("second"));
        let command = parse("ac=send;ac=cancel").expect("a command");
        assert_eq!(command.action, FtAction::Cancel);
    }

    #[test]
    fn a_value_may_contain_an_equals_sign() {
        // Base64 padding is `=`, and the first `=` is the separator.
        let command = parse("ac=send;n=YQ==").expect("a command");
        assert_eq!(command.name, FtName::Valid("a".to_owned()));
    }

    // ── debug output ────────────────────────────────────────────────────────

    #[test]
    fn a_parsed_command_prints_no_payload() {
        let body = format!(
            "ac=file;id=idmark;n={};st={};pw={};d={}",
            base64::encode(b"/home/PATHMARK"),
            base64::encode(b"STATUSMARK"),
            base64::encode(b"PASSWORDMARK"),
            base64::encode(b"DATAMARK"),
        );
        let command = parse(&body).expect("a command");
        for shown in [format!("{command:?}"), format!("{command:#?}")] {
            for secret in [
                "PATHMARK",
                "STATUSMARK",
                "PASSWORDMARK",
                "DATAMARK",
                "idmark",
            ] {
                assert!(!shown.contains(secret), "{secret} in {shown}");
            }
        }
    }

    // ── a reply parses back to what was sent ────────────────────────────────

    fn reply_body(reply: &FtReply) -> String {
        let mut out = String::new();
        reply.serialize_into(&mut out);
        out.strip_prefix("5113;").expect("introducer").to_owned()
    }

    fn safe(text: &str) -> SafeString {
        SafeString::new(text).expect("a valid safe string")
    }

    #[test]
    fn a_status_reply_round_trips() {
        let reply = FtReply::Status {
            id: safe("sess"),
            file_id: Some(safe("f1")),
            status: FtStatus::Error(FtError::PathRefused),
            size: Some(1234),
            transmission: Some(FtTransmission::Rsync),
            name: Some("some name".to_owned()),
        };
        let command = parse(&reply_body(&reply)).expect("a command");
        assert_eq!(command.action, FtAction::Status);
        assert_eq!(id_text(command.id.as_ref()), Some("sess"));
        assert_eq!(id_text(command.file_id.as_ref()), Some("f1"));
        assert_eq!(command.status.as_deref(), Some("EPERM:Path not allowed"));
        assert_eq!(command.size, Some(1234));
        assert_eq!(command.transmission, FtTransmission::Rsync);
        assert_eq!(command.name, FtName::Valid("some name".to_owned()));
    }

    #[test]
    fn every_acknowledgement_round_trips() {
        for status in [
            FtStatus::Ok,
            FtStatus::Started,
            FtStatus::Progress,
            FtStatus::Canceled,
        ] {
            let reply = FtReply::Status {
                id: safe("s"),
                file_id: None,
                status,
                size: None,
                transmission: None,
                name: None,
            };
            let command = parse(&reply_body(&reply)).expect("a command");
            assert_eq!(command.status.as_deref(), Some(status.wire()));
            assert_eq!(command.size, None);
            assert_eq!(command.transmission, FtTransmission::Simple);
        }
    }

    #[test]
    fn every_error_round_trips() {
        for error in [
            FtError::RefusedByUser,
            FtError::Disabled,
            FtError::NotAsked,
            FtError::PathRefused,
            FtError::InvalidName,
            FtError::DuplicateFileId,
            FtError::InvalidData,
            FtError::WriteFailed,
            FtError::ReadFailed,
            FtError::NotFound,
            FtError::IsDirectory,
            FtError::UnknownLinkTarget,
            FtError::UnknownLinkFile,
            FtError::TooManyFiles,
            FtError::TooManyFileSpecs,
            FtError::NoFiles,
            FtError::SymlinkUnsupported,
            FtError::InvalidDelta,
            FtError::SignatureTooLarge,
            FtError::CommitFailed,
            FtError::PacketTooLarge,
            FtError::PacketLost,
            FtError::ProtocolViolation,
        ] {
            let reply = FtReply::Status {
                id: safe("s"),
                file_id: None,
                status: FtStatus::Error(error),
                size: None,
                transmission: None,
                name: None,
            };
            let command = parse(&reply_body(&reply)).expect("a command");
            assert_eq!(command.status.as_deref(), Some(error.wire()), "{error:?}");
        }
    }

    #[test]
    fn a_listing_entry_round_trips() {
        let reply = FtReply::ListingEntry {
            id: safe("sess"),
            file_id: safe("cf"),
            entry_id: safe("7"),
            parent: Some(safe("3")),
            name: "/home/user/link".to_owned(),
            size: 99,
            mtime: 1_700_000_000_123_456_789,
            permissions: 0o755,
            file_type: FtFileType::Symlink,
            link_target: Some(safe("4")),
        };
        let command = parse(&reply_body(&reply)).expect("a command");
        assert_eq!(command.action, FtAction::File);
        assert_eq!(id_text(command.id.as_ref()), Some("sess"));
        assert_eq!(id_text(command.file_id.as_ref()), Some("cf"));
        assert_eq!(command.status.as_deref(), Some("7"));
        assert_eq!(id_text(command.parent.as_ref()), Some("3"));
        assert_eq!(command.name, FtName::Valid("/home/user/link".to_owned()));
        assert_eq!(command.size, Some(99));
        assert_eq!(command.mtime, Some(1_700_000_000_123_456_789));
        assert_eq!(command.permissions, Some(0o755));
        assert_eq!(command.file_type, FtFileType::Symlink);
        assert_eq!(command.data, FtData::Bytes(b"4".to_vec()));

        let regular = FtReply::ListingEntry {
            id: safe("sess"),
            file_id: safe("cf"),
            entry_id: safe("0"),
            parent: None,
            name: "/f".to_owned(),
            size: 0,
            mtime: 0,
            permissions: 0,
            file_type: FtFileType::Regular,
            link_target: None,
        };
        let command = parse(&reply_body(&regular)).expect("a command");
        assert_eq!(command.file_type, FtFileType::Regular);
        assert_eq!(command.mtime, Some(0));
        assert_eq!(command.permissions, Some(0));
        assert_eq!(command.data, FtData::Absent);
    }

    #[test]
    fn a_listing_done_round_trips() {
        let reply = FtReply::ListingDone {
            id: safe("sess"),
            home: "/home/user".to_owned(),
        };
        let command = parse(&reply_body(&reply)).expect("a command");
        assert_eq!(command.action, FtAction::Status);
        assert_eq!(command.status.as_deref(), Some("OK"));
        assert_eq!(command.name, FtName::Valid("/home/user".to_owned()));
        assert!(command.file_id.is_none());
    }

    #[test]
    fn data_replies_round_trip() {
        for (chunk, end, action) in [
            (vec![1_u8, 2, 3, 4], FtDataEnd::More, FtAction::Data),
            (
                vec![9_u8; MAX_FT_DATA_BYTES],
                FtDataEnd::More,
                FtAction::Data,
            ),
            (vec![5_u8, 6], FtDataEnd::Last, FtAction::EndData),
            (Vec::new(), FtDataEnd::Last, FtAction::EndData),
        ] {
            let reply = FtReply::Data {
                id: safe("sess"),
                file_id: safe("f"),
                chunk: chunk.clone(),
                end,
            };
            let command = parse(&reply_body(&reply)).expect("a command");
            assert_eq!(command.action, action);
            assert_eq!(id_text(command.file_id.as_ref()), Some("f"));
            if chunk.is_empty() {
                assert_eq!(command.data, FtData::Absent);
            } else {
                assert_eq!(command.data, FtData::Bytes(chunk));
            }
        }
    }
}
