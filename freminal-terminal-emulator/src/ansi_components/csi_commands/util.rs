// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Shared helpers for CSI command handlers.

/// Extract a parameter value at `idx` from the parsed CSI parameter list,
/// or return `default` when the index is out of bounds or the parameter
/// was omitted (i.e. the slot is `None`).
///
/// This is the standard xterm/DEC convention: "missing" and "empty" CSI
/// parameters both collapse to the caller-supplied default.
#[inline]
pub(super) fn param_or(params: &[Option<usize>], idx: usize, default: usize) -> usize {
    params.get(idx).and_then(|opt| *opt).unwrap_or(default)
}

/// A parameter field held something other than ASCII digits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct NonDigitParam;

/// Parse one CSI parameter field the way xterm accumulates it
/// (`CASE_ESC_DIGIT` in `charproc.c`, so `CSI 99999999999 A` still moves the
/// cursor to the margin instead of being refused): a run of digits
/// saturates at 65535 (`u16::MAX`, xterm's `MAX_I_PARAM`) however long it is, and an empty field is
/// `None`.
///
/// Allocation-free, one pass, so it is as cheap as a plain decimal parse for
/// the usual one-to-three digit count.
///
/// # Errors
/// [`NonDigitParam`] when the field holds any byte that is not an ASCII digit.
#[inline]
pub(super) fn parse_saturating_param(field: &[u8]) -> Result<Option<u16>, NonDigitParam> {
    if field.is_empty() {
        return Ok(None);
    }
    field
        .iter()
        .try_fold(0_u16, |value, &byte| {
            byte.is_ascii_digit().then(|| {
                value
                    .saturating_mul(10)
                    .saturating_add(u16::from(byte - b'0'))
            })
        })
        .map(Some)
        .ok_or(NonDigitParam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_field_is_none() {
        assert_eq!(parse_saturating_param(b""), Ok(None));
    }

    #[test]
    fn digits_parse_exactly_up_to_the_cap() {
        assert_eq!(parse_saturating_param(b"0"), Ok(Some(0)));
        assert_eq!(parse_saturating_param(b"007"), Ok(Some(7)));
        assert_eq!(parse_saturating_param(b"65535"), Ok(Some(65535)));
    }

    #[test]
    fn longer_runs_saturate_at_the_cap() {
        assert_eq!(parse_saturating_param(b"65536"), Ok(Some(u16::MAX)));
        assert_eq!(parse_saturating_param(b"99999999999"), Ok(Some(u16::MAX)));
        assert_eq!(
            parse_saturating_param("9".repeat(25).as_bytes()),
            Ok(Some(u16::MAX))
        );
    }

    #[test]
    fn anything_but_digits_is_rejected() {
        for field in [&b"abc"[..], b"1a", b"?1", b"1:2", b"-1", b"1 "] {
            assert_eq!(
                parse_saturating_param(field),
                Err(NonDigitParam),
                "{field:?}"
            );
        }
    }
}
