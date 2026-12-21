// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The password bypass of the file-transfer prompt.
//!
//! A client that knows the configured password can skip the confirmation
//! prompt by sending `pw`, the base64 of `sha256:` followed by the lowercase
//! hex SHA-256 of `id;password` (kitty's file-transfer specification, "Bypassing
//! explicit user authorization"). Hashing the session id with the password
//! ties a `pw` to its id, but a captured one still works for that id again, so
//! the terminal lets an id bypass only once ([`BypassLedger`]) and stops
//! honouring `pw` after a few wrong values.
//!
//! The comparison runs through [`subtle`], so how long it takes does not tell
//! the program how many leading characters of its guess were right. Neither the
//! password, the hash nor `pw` is ever logged or returned.

use freminal_common::{
    buffer_states::file_transfer::{FtSecret, SafeString},
    config::FileTransferPassword,
};
use sha2::{Digest, Sha256};
use subtle::{Choice, ConstantTimeEq};

/// The scheme prefix of a `pw` this terminal checks. kitty also accepts a
/// public-key scheme; freminal does not, so any other prefix prompts.
const SHA256_SCHEME: &str = "sha256:";

/// What a command's `pw` came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BypassOutcome {
    /// No usable `pw`: none was sent, no password is configured, or the scheme
    /// is not `sha256:`. The user is asked as usual.
    NotAttempted,
    /// The client proved it knows the password: the prompt is skipped.
    Matched,
    /// A `sha256:` `pw` that is not the right hash: the session is refused
    /// without asking.
    Mismatched,
}

/// The lowercase hex SHA-256 of `id;password`.
fn expected_hex(id: &SafeString, password: &FileTransferPassword) -> String {
    let mut hasher = Sha256::new();
    hasher.update(id.as_str().as_bytes());
    hasher.update(b";");
    hasher.update(password.expose().as_bytes());
    hasher
        .finalize()
        .iter()
        .flat_map(|byte| [byte >> 4, byte & 0x0f])
        .filter_map(|nibble| char::from_digit(u32::from(nibble), 16))
        .collect()
}

/// Whether two digests are equal, without branching on where they differ.
///
/// Slices of different lengths compare unequal; a digest's length is not
/// secret.
fn digests_equal(expected: &[u8], offered: &[u8]) -> Choice {
    expected.ct_eq(offered)
}

/// How many wrong `sha256:` values a terminal tolerates before it stops
/// honouring `pw` altogether. The password is the only thing between a program
/// and an unprompted transfer, so guessing it online is limited.
pub const MAX_FT_BYPASS_MISMATCHES: u32 = 3;

/// How many session ids that have bypassed the prompt a terminal remembers.
/// When the list is full no further bypass is granted (the user is asked
/// instead), which is the safe direction.
pub const MAX_FT_BYPASSED_IDS: usize = 1024;

/// Whether a terminal still honours `pw`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BypassGate {
    /// Fewer than [`MAX_FT_BYPASS_MISMATCHES`] wrong values have been sent.
    Open,
    /// Too many wrong values were sent: every `pw`, even a correct one, is
    /// ignored and the user is asked, for the rest of the terminal's life.
    Closed,
}

/// What one terminal has seen of the bypass: the wrong values sent and the
/// session ids that already skipped the prompt.
///
/// Neither is reset by RIS or DECSTR, since a program could otherwise reset
/// its way to unlimited guesses or reuse a captured `pw`.
#[derive(Debug, Default)]
pub struct BypassLedger {
    mismatches: u32,
    bypassed: Vec<SafeString>,
}

impl BypassLedger {
    /// Whether `pw` is still honoured.
    pub const fn gate(&self) -> BypassGate {
        if self.mismatches >= MAX_FT_BYPASS_MISMATCHES {
            BypassGate::Closed
        } else {
            BypassGate::Open
        }
    }

    /// Check a command's `pw` for session `id` and remember the result.
    ///
    /// A closed gate, an id that already bypassed, and a full list of such ids
    /// all give [`BypassOutcome::NotAttempted`], so the user is asked. A wrong
    /// value always counts, whatever the id.
    pub fn judge(
        &mut self,
        pw: Option<&FtSecret>,
        id: &SafeString,
        password: Option<&FileTransferPassword>,
    ) -> BypassOutcome {
        if self.gate() == BypassGate::Closed {
            return BypassOutcome::NotAttempted;
        }
        match check_bypass(pw, id, password) {
            BypassOutcome::Mismatched => {
                self.mismatches = self.mismatches.saturating_add(1);
                BypassOutcome::Mismatched
            }
            BypassOutcome::Matched => {
                if self.bypassed.len() >= MAX_FT_BYPASSED_IDS || self.bypassed.contains(id) {
                    tracing::debug!("OSC 5113 bypass not granted: id reused or list full");
                    BypassOutcome::NotAttempted
                } else {
                    self.bypassed.push(id.clone());
                    BypassOutcome::Matched
                }
            }
            BypassOutcome::NotAttempted => BypassOutcome::NotAttempted,
        }
    }
}

/// Check a command's `pw` against the configured password for session `id`.
fn check_bypass(
    pw: Option<&FtSecret>,
    id: &SafeString,
    password: Option<&FileTransferPassword>,
) -> BypassOutcome {
    let (Some(pw), Some(password)) = (pw, password) else {
        return BypassOutcome::NotAttempted;
    };
    let Some(offered) = pw.expose().strip_prefix(SHA256_SCHEME) else {
        return BypassOutcome::NotAttempted;
    };
    let expected = expected_hex(id, password);
    let offered = offered.to_ascii_lowercase();
    if bool::from(digests_equal(expected.as_bytes(), offered.as_bytes())) {
        BypassOutcome::Matched
    } else {
        BypassOutcome::Mismatched
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The worked example in the specification: id `mysession`, password
    /// `mypassword`.
    const SPEC_PW: &str = "sha256:192bd215915eeaa8c2b2a4c0f8f851826497d12b30036d8b5b1b4fc4411caf2c";

    fn id(text: &str) -> SafeString {
        SafeString::new(text).expect("a valid id")
    }

    fn password(text: &str) -> FileTransferPassword {
        FileTransferPassword::new(text.to_owned()).expect("a non-empty password")
    }

    fn secret(text: &str) -> FtSecret {
        FtSecret::new(text.to_owned()).expect("a secret within the cap")
    }

    #[test]
    fn the_specification_example_matches() {
        let outcome = check_bypass(
            Some(&secret(SPEC_PW)),
            &id("mysession"),
            Some(&password("mypassword")),
        );
        assert_eq!(outcome, BypassOutcome::Matched);
    }

    #[test]
    fn the_expected_digest_is_the_specification_value() {
        let hex = expected_hex(&id("mysession"), &password("mypassword"));
        assert_eq!(Some(hex.as_str()), SPEC_PW.strip_prefix(SHA256_SCHEME));
    }

    #[test]
    fn uppercase_hex_matches() {
        let upper = SPEC_PW.replace("sha256:", "").to_ascii_uppercase();
        let outcome = check_bypass(
            Some(&secret(&format!("sha256:{upper}"))),
            &id("mysession"),
            Some(&password("mypassword")),
        );
        assert_eq!(outcome, BypassOutcome::Matched);
    }

    #[test]
    fn a_wrong_password_is_mismatched() {
        let outcome = check_bypass(
            Some(&secret(SPEC_PW)),
            &id("mysession"),
            Some(&password("otherpassword")),
        );
        assert_eq!(outcome, BypassOutcome::Mismatched);
    }

    #[test]
    fn the_hash_is_bound_to_the_session_id() {
        let outcome = check_bypass(
            Some(&secret(SPEC_PW)),
            &id("another"),
            Some(&password("mypassword")),
        );
        assert_eq!(outcome, BypassOutcome::Mismatched);
    }

    #[test]
    fn a_hash_of_the_wrong_length_is_mismatched() {
        for pw in [
            "sha256:",
            "sha256:192bd2",
            &format!("{SPEC_PW}0"),
            &SPEC_PW[..SPEC_PW.len() - 1],
        ] {
            let outcome = check_bypass(
                Some(&secret(pw)),
                &id("mysession"),
                Some(&password("mypassword")),
            );
            assert_eq!(outcome, BypassOutcome::Mismatched, "{pw}");
        }
    }

    #[test]
    fn no_pw_or_no_configured_password_is_not_attempted() {
        assert_eq!(
            check_bypass(None, &id("mysession"), Some(&password("mypassword"))),
            BypassOutcome::NotAttempted
        );
        assert_eq!(
            check_bypass(Some(&secret(SPEC_PW)), &id("mysession"), None),
            BypassOutcome::NotAttempted
        );
        assert_eq!(
            check_bypass(None, &id("mysession"), None),
            BypassOutcome::NotAttempted
        );
    }

    #[test]
    fn another_scheme_or_a_bare_password_is_not_attempted() {
        for pw in [
            "kitty-1:anything",
            "mypassword",
            "SHA256:192bd215915eeaa8c2b2a4c0f8f851826497d12b30036d8b5b1b4fc4411caf2c",
            "",
        ] {
            let outcome = check_bypass(
                Some(&secret(pw)),
                &id("mysession"),
                Some(&password("mypassword")),
            );
            assert_eq!(outcome, BypassOutcome::NotAttempted, "{pw}");
        }
    }

    #[test]
    fn the_comparison_is_a_constant_time_choice() {
        // `digests_equal` returns `subtle::Choice`, so the only way to branch
        // on it is an explicit conversion; a plain `==` on the digests would
        // not type-check here.
        let equal: Choice = digests_equal(b"abc", b"abc");
        let different: Choice = digests_equal(b"abc", b"abx");
        let shorter: Choice = digests_equal(b"abc", b"ab");
        assert!(bool::from(equal));
        assert!(!bool::from(different));
        assert!(!bool::from(shorter));
    }

    fn pw_for(session: &str, pass: &FileTransferPassword) -> FtSecret {
        secret(&format!(
            "{SHA256_SCHEME}{}",
            expected_hex(&id(session), pass)
        ))
    }

    #[test]
    fn the_list_of_used_ids_is_bounded_and_a_full_list_asks_the_user() {
        let pass = password("mypassword");
        let mut ledger = BypassLedger::default();
        for n in 0..MAX_FT_BYPASSED_IDS {
            let name = format!("id{n}");
            assert_eq!(
                ledger.judge(Some(&pw_for(&name, &pass)), &id(&name), Some(&pass)),
                BypassOutcome::Matched,
                "{name}"
            );
        }
        assert_eq!(ledger.bypassed.len(), MAX_FT_BYPASSED_IDS);
        assert_eq!(
            ledger.judge(
                Some(&pw_for("one-more", &pass)),
                &id("one-more"),
                Some(&pass)
            ),
            BypassOutcome::NotAttempted
        );
        assert_eq!(
            ledger.bypassed.len(),
            MAX_FT_BYPASSED_IDS,
            "it did not grow"
        );
        assert_eq!(
            ledger.judge(Some(&secret("sha256:00")), &id("one-more"), Some(&pass)),
            BypassOutcome::Mismatched,
            "a wrong value is still refused when the list is full"
        );
    }

    #[test]
    fn the_gate_closes_at_the_third_wrong_value_and_not_before() {
        let pass = password("mypassword");
        let mut ledger = BypassLedger::default();
        for n in 0..MAX_FT_BYPASS_MISMATCHES {
            assert_eq!(ledger.gate(), BypassGate::Open, "before wrong value {n}");
            assert_eq!(
                ledger.judge(Some(&secret("sha256:00")), &id("a"), Some(&pass)),
                BypassOutcome::Mismatched
            );
        }
        assert_eq!(ledger.gate(), BypassGate::Closed);
        assert_eq!(
            ledger.judge(Some(&pw_for("a", &pass)), &id("a"), Some(&pass)),
            BypassOutcome::NotAttempted
        );
    }
}
