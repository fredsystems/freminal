//! The bound on atoms this backend makes the X server create.
//!
//! An atom is never freed while the server runs, and the names a copy is
//! offered under come from a program running in the terminal. One write is
//! capped (`MAX_OFFERED_NAMES`), but repeated writes under fresh names would
//! still grow the user's server without limit, so the backend spends from a
//! budget for every name it has to create.
//!
//! The budget belongs to the owner thread, so it is per backend. A process
//! normally has one X11 backend; a second one gets its own allowance, which
//! still bounds each of them.

use std::collections::HashSet;

use super::targets::OFFERED_TEXT_NAMES;

/// The most distinct atom names one backend ever makes the server create,
/// the same bound the Windows backend puts on registered format names. A name
/// the server already knows costs nothing and is not counted; past this, a
/// write drops any name it would have to create.
pub const MAX_CREATED_ATOM_NAMES: usize = 256;

/// Whether the X server already has an atom of a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerKnows {
    /// `InternAtom` with only-if-exists returned an atom.
    Yes,
    /// `InternAtom` with only-if-exists returned `NONE`.
    No,
}

/// The names this backend has made the server create, counted against a
/// limit.
#[derive(Debug)]
pub struct AtomBudget {
    limit: usize,
    created: HashSet<String>,
}

impl Default for AtomBudget {
    fn default() -> Self {
        Self::new()
    }
}

impl AtomBudget {
    /// A budget of [`MAX_CREATED_ATOM_NAMES`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_limit(MAX_CREATED_ATOM_NAMES)
    }

    /// A budget of `limit` names.
    #[must_use]
    pub fn with_limit(limit: usize) -> Self {
        Self {
            limit,
            created: HashSet::new(),
        }
    }

    /// How many names have been spent.
    #[cfg(test)]
    #[must_use]
    pub fn spent(&self) -> usize {
        self.created.len()
    }

    /// Whether a write may use `name`, spending budget when the server has to
    /// create it. A name the server knows, a name already spent, and the fixed
    /// text spellings are always allowed.
    pub fn admit(&mut self, name: &str, known: ServerKnows) -> bool {
        if known == ServerKnows::Yes
            || OFFERED_TEXT_NAMES.contains(&name)
            || self.created.contains(name)
        {
            return true;
        }
        if self.created.len() >= self.limit {
            return false;
        }
        self.created.insert(name.to_owned());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(budget: &mut AtomBudget, count: usize) {
        for n in 0..count {
            assert!(budget.admit(&format!("x/{n}"), ServerKnows::No), "{n}");
        }
    }

    #[test]
    fn the_budget_is_256() {
        assert_eq!(MAX_CREATED_ATOM_NAMES, 256);
    }

    #[test]
    fn it_admits_up_to_the_cap_and_refuses_one_past() {
        let mut budget = AtomBudget::new();
        fill(&mut budget, MAX_CREATED_ATOM_NAMES);
        assert_eq!(budget.spent(), MAX_CREATED_ATOM_NAMES);
        assert!(!budget.admit("x/new", ServerKnows::No));
        assert_eq!(budget.spent(), MAX_CREATED_ATOM_NAMES);
    }

    #[test]
    fn a_name_the_server_knows_costs_nothing() {
        let mut budget = AtomBudget::new();
        fill(&mut budget, MAX_CREATED_ATOM_NAMES);
        assert!(budget.admit("x/known", ServerKnows::Yes));
        assert_eq!(budget.spent(), MAX_CREATED_ATOM_NAMES);
        assert!(!budget.admit("x/new", ServerKnows::No), "no room was made");

        let mut fresh = AtomBudget::new();
        for n in 0..=MAX_CREATED_ATOM_NAMES {
            assert!(fresh.admit(&format!("x/known-{n}"), ServerKnows::Yes));
        }
        assert_eq!(fresh.spent(), 0);
    }

    #[test]
    fn a_repeated_name_spends_once() {
        let mut budget = AtomBudget::new();
        for _ in 0..=MAX_CREATED_ATOM_NAMES {
            assert!(budget.admit("x/shared", ServerKnows::No));
        }
        assert_eq!(budget.spent(), 1);
        fill(&mut budget, MAX_CREATED_ATOM_NAMES - 1);
        assert!(budget.admit("x/shared", ServerKnows::No), "already spent");
        assert!(!budget.admit("x/new", ServerKnows::No));
    }

    #[test]
    fn the_text_spellings_are_exempt() {
        let mut budget = AtomBudget::new();
        fill(&mut budget, MAX_CREATED_ATOM_NAMES);
        for name in OFFERED_TEXT_NAMES {
            assert!(budget.admit(name, ServerKnows::No), "{name}");
        }
        assert_eq!(budget.spent(), MAX_CREATED_ATOM_NAMES);
    }

    #[test]
    fn a_lowered_limit_applies() {
        let mut budget = AtomBudget::with_limit(2);
        assert!(budget.admit("a/1", ServerKnows::No));
        assert!(budget.admit("a/2", ServerKnows::No));
        assert!(!budget.admit("a/3", ServerKnows::No));
    }
}
