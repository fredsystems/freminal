// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The `vulnerable_version_range` of an advisory: comma-separated bounds, each
//! an operator and a `SemVer` version, all of which must hold.
//!
//! Versions are compared by `SemVer` precedence. `semver::VersionReq` is not
//! used because it leaves a pre-release out of a range that does not name one.

use std::{cmp::Ordering, fmt};

use semver::Version;

/// How a version must compare with a bound's version.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Operator {
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    Equal,
}

/// The operators as written, the two-character ones first so that `<=` is not
/// read as `<`.
const OPERATORS: [(&str, Operator); 5] = [
    ("<=", Operator::LessOrEqual),
    (">=", Operator::GreaterOrEqual),
    ("<", Operator::Less),
    (">", Operator::Greater),
    ("=", Operator::Equal),
];

impl Operator {
    /// Whether a version that compares as `ordering` with the bound satisfies
    /// it.
    const fn admits(self, ordering: Ordering) -> bool {
        match self {
            Self::Less => ordering.is_lt(),
            Self::LessOrEqual => ordering.is_le(),
            Self::Greater => ordering.is_gt(),
            Self::GreaterOrEqual => ordering.is_ge(),
            Self::Equal => ordering.is_eq(),
        }
    }
}

/// A part of a range that is not an operator followed by a version.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RangeError {
    part: String,
}

impl fmt::Display for RangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?} is not `<`, `<=`, `>`, `>=` or `=` followed by a SemVer version",
            self.part
        )
    }
}

/// A parsed range. It always has at least one bound.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VersionRange {
    bounds: Vec<(Operator, Version)>,
}

impl VersionRange {
    /// Parse a range such as `>= 0.1.1, <= 0.13.4`.
    ///
    /// # Errors
    ///
    /// Returns the first part that is not a bound, an empty text included.
    pub fn parse(text: &str) -> Result<Self, RangeError> {
        let bounds = text
            .split(',')
            .map(|part| {
                let part = part.trim();
                parse_bound(part).ok_or_else(|| RangeError {
                    part: part.to_owned(),
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { bounds })
    }

    /// Whether some bound (`<`, `<=` or `=`) limits the range from above.
    #[must_use]
    pub fn has_upper_bound(&self) -> bool {
        self.bounds.iter().any(|(operator, _)| {
            matches!(
                operator,
                Operator::Less | Operator::LessOrEqual | Operator::Equal
            )
        })
    }

    /// Whether some upper bound excludes `version`: the range stops before it.
    /// A range that only starts after `version` does not, and neither does
    /// `= v` for a later `v`.
    #[must_use]
    pub fn ends_before(&self, version: &Version) -> bool {
        self.bounds.iter().any(|(operator, bound)| {
            let ordering = version.cmp_precedence(bound);
            match operator {
                Operator::Less => ordering.is_ge(),
                Operator::LessOrEqual | Operator::Equal => ordering.is_gt(),
                Operator::Greater | Operator::GreaterOrEqual => false,
            }
        })
    }

    /// Whether `version` satisfies every bound.
    #[must_use]
    pub fn contains(&self, version: &Version) -> bool {
        self.bounds
            .iter()
            .all(|(operator, bound)| operator.admits(version.cmp_precedence(bound)))
    }
}

fn parse_bound(part: &str) -> Option<(Operator, Version)> {
    let (operator, rest) = OPERATORS
        .iter()
        .find_map(|&(symbol, operator)| part.strip_prefix(symbol).map(|rest| (operator, rest)))?;
    Version::parse(rest.trim())
        .ok()
        .map(|version| (operator, version))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(text: &str) -> VersionRange {
        VersionRange::parse(text).unwrap()
    }

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn assert_membership(text: &str, inside: &[&str], outside: &[&str]) {
        for candidate in inside {
            assert!(
                range(text).contains(&version(candidate)),
                "{candidate} in {text}"
            );
        }
        for candidate in outside {
            assert!(
                !range(text).contains(&version(candidate)),
                "{candidate} not in {text}"
            );
        }
    }

    #[test]
    fn a_closed_range_includes_both_ends() {
        assert_membership(
            ">= 0.1.1, <= 0.13.4",
            &["0.1.1", "0.9.0", "0.13.4", "0.13.0-beta.1"],
            &["0.1.0", "0.13.5", "0.14.0", "0.14.0-beta.1"],
        );
    }

    #[test]
    fn pre_releases_are_ordered_by_precedence() {
        assert_membership(
            "< 0.13.0-beta.2",
            &["0.12.0", "0.13.0-beta.1", "0.13.0-alpha"],
            &["0.13.0-beta.2", "0.13.0-beta.10", "0.13.0"],
        );
    }

    #[test]
    fn each_operator_treats_its_own_version_correctly() {
        assert_membership("< 1.0.0", &["0.9.9"], &["1.0.0"]);
        assert_membership("<= 1.0.0", &["1.0.0", "1.0.0+build"], &["1.0.1"]);
        assert_membership("> 1.0.0", &["1.0.1"], &["1.0.0"]);
        assert_membership(">= 1.0.0", &["1.0.0"], &["0.9.9"]);
        assert_membership("= 1.0.0", &["1.0.0"], &["1.0.1", "0.9.9"]);
        assert_membership("<1.0.0", &["0.9.9"], &["1.0.0"]);
    }

    #[test]
    fn only_less_than_and_equal_bound_a_range_from_above() {
        for closed in [
            "< 1.0.0",
            "<= 1.0.0",
            "= 1.0.0",
            ">= 0.1.1, <= 0.13.4",
            "< 0.13.0-beta.2",
        ] {
            assert!(range(closed).has_upper_bound(), "{closed}");
        }
        for open in ["> 1.0.0", ">= 1.0.0", ">= 0.1.0, > 0.2.0"] {
            assert!(!range(open).has_upper_bound(), "{open}");
        }
    }

    #[test]
    fn a_range_ends_before_a_version_only_when_an_upper_bound_excludes_it() {
        let released = version("0.14.0");
        for ended in [
            "<= 0.13.4",
            "< 0.14.0",
            "= 0.13.0",
            "< 0.14.0-beta.1",
            ">= 0.1.0, <= 0.13.4",
            ">= 0.15.0, < 0.14.0",
        ] {
            assert!(range(ended).ends_before(&released), "{ended}");
        }
        for not_ended in [
            "<= 0.14.0",
            "<= 0.14.0+build",
            "< 0.15.0",
            "= 0.14.0",
            "= 0.15.0",
            ">= 0.1.0",
            ">= 0.15.0",
            "> 0.14.0",
            ">= 0.15.0-beta.1, < 0.16.0",
        ] {
            assert!(!range(not_ended).ends_before(&released), "{not_ended}");
        }
    }

    #[test]
    fn anything_else_is_an_error() {
        for bad in [
            "",
            "   ",
            "1.0.0",
            "~> 1.0.0",
            "^1.0.0",
            "!= 1.0.0",
            "<= 1.0",
            "<= v1.0.0",
            "<= ",
            "<= 1.0.0,",
            ">= 0.1.1 <= 0.13.4",
            "=< 1.0.0",
        ] {
            assert!(VersionRange::parse(bad).is_err(), "{bad:?}");
        }
        let error = VersionRange::parse(">= 1.0.0, soon").unwrap_err();
        assert!(error.to_string().starts_with("\"soon\" is not"), "{error}");
    }
}
