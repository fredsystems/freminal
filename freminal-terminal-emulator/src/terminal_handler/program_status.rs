// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Program Status Protocol (OSC 7501) records and their lifetime.
//!
//! The parser (`ansi_components::osc_program_status`) delivers only fully
//! validated commands, so applying one never partially applies: by the time a
//! report reaches [`ProgramStatusRecords::apply`] every limit, base64 payload
//! and control-character rule has already passed.
//!
//! The records belong to the terminal, not to a screen: switching to or from
//! the alternate screen leaves them alone, RIS removes every one of them and
//! DECSTR keeps them all (spec, "Records and ids"). A program that is still running
//! owns no timer here: nothing expires on its own, and nothing requires a
//! program to repeat a report.
//!
//! `working` and `blocked` describe a program that is alive and busy, so they
//! are dropped when the child process exits and when the next `OSC 133 ; A`
//! arrives, from any emitter. `done` and `error` survive both, because they
//! report something the user has not seen yet. `idle` is kept as well; the
//! spec makes dropping it optional.
//!
//! Specification: the Program Status Protocol, revision 0.4
//! (<https://www.superlogical.com/rex/docs/build/program-status>).

use freminal_common::buffer_states::osc_terminator::OscTerminator;
use freminal_common::buffer_states::program_status::{
    MAX_PROGRAM_STATUS_RECORDS, ProgramStatusApp, ProgramStatusCommand, ProgramStatusId,
    ProgramStatusReport, ReportedState,
};

use super::TerminalHandler;

/// The reply to `OSC 7501 ; ? ST`: the bare `?`, which the spec defines as
/// exactly the five states and three kinds this terminal accepts. It is a
/// constant: nothing a program reported can reach it.
const QUERY_REPLY_BODY: &str = "7501;?";

/// One stored report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramStatusRecord {
    /// The record's id; `None` is the root record.
    pub id: Option<ProgramStatusId>,
    /// The reported state.
    pub state: ReportedState,
    /// The `app` the report carried, if any. Use
    /// [`ProgramStatusRecords::effective_app`] for the inherited value.
    pub app: Option<ProgramStatusApp>,
    /// Short human-readable label.
    pub title: Option<String>,
    /// One human-readable line.
    pub msg: Option<String>,
    /// The value of the collection's clock when this record was last set.
    /// Strictly larger for a later report, so a reader can tell that a record
    /// was re-reported even when its content is identical.
    pub updated: u64,
}

/// Whether a record is a program in flight: it is dropped when the process
/// exits and when a new prompt starts.
const fn is_in_flight(state: ReportedState) -> bool {
    matches!(
        state,
        ReportedState::Working { .. } | ReportedState::Blocked { .. }
    )
}

/// Every record the terminal holds, at most
/// [`MAX_PROGRAM_STATUS_RECORDS`], one per id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProgramStatusRecords {
    /// The records, oldest insertion first.
    records: Vec<ProgramStatusRecord>,
    /// Counts applied reports; the value a report stores as `updated`.
    ///
    /// A `u64` advanced with `saturating_add`: at one report per nanosecond it
    /// would last centuries, and saturating (rather than wrapping) keeps the
    /// ordering the eviction relies on from inverting.
    clock: u64,
    /// Changes whenever the set of records changes (a report applied, a record
    /// removed), and not otherwise, so a consumer can cache what it derived
    /// from the records and rebuild only on a different value. It is an
    /// equality token, so it wraps rather than saturates.
    generation: u64,
}

impl ProgramStatusRecords {
    /// An empty collection.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            records: Vec::new(),
            clock: 0,
            generation: 0,
        }
    }

    /// The records, oldest insertion first.
    pub fn iter(&self) -> impl Iterator<Item = &ProgramStatusRecord> {
        self.records.iter()
    }

    /// How many records are held.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether no record is held.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// The record addressed by `id` (the root record for `None`).
    #[must_use]
    pub fn get(&self, id: Option<&ProgramStatusId>) -> Option<&ProgramStatusRecord> {
        self.records.iter().find(|record| record.id.as_ref() == id)
    }

    /// The generation: different after any change to the set of records.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// The `updated` value the most recent report received (zero before any).
    #[must_use]
    pub const fn clock(&self) -> u64 {
        self.clock
    }

    /// The `app` of `record`: its own, else the nearest ancestor record that
    /// has one, else the root record's.
    ///
    /// Ancestors with no record, or a record with no `app`, are passed over:
    /// the id `a/b/c` inherits from `a/b`, then `a`, then the root record,
    /// whichever of them holds an `app` first.
    #[must_use]
    pub fn effective_app<'a>(
        &'a self,
        record: &'a ProgramStatusRecord,
    ) -> Option<&'a ProgramStatusApp> {
        if let Some(app) = record.app.as_ref() {
            return Some(app);
        }
        let id = record.id.as_ref()?;
        id.ancestors()
            .filter_map(|ancestor| {
                self.records
                    .iter()
                    .find(|r| r.id.as_ref().is_some_and(|rid| rid.as_str() == ancestor))
            })
            .find_map(|ancestor| ancestor.app.as_ref())
            .or_else(|| self.get(None).and_then(|root| root.app.as_ref()))
    }

    /// Apply one validated report.
    ///
    /// A `Set` replaces the record with the same id wholly, or inserts a new
    /// one; inserting into a full collection first evicts the least recently
    /// updated record. A `Clear` removes the addressed record and every record
    /// beneath it, or every record when it names no id.
    pub fn apply(&mut self, report: &ProgramStatusReport) {
        match report {
            ProgramStatusReport::Set {
                id,
                state,
                app,
                title,
                msg,
            } => {
                self.clock = self.clock.saturating_add(1);
                let record = ProgramStatusRecord {
                    id: id.clone(),
                    state: *state,
                    app: app.clone(),
                    title: title.clone(),
                    msg: msg.clone(),
                    updated: self.clock,
                };
                if let Some(slot) = self
                    .records
                    .iter_mut()
                    .find(|existing| existing.id == record.id)
                {
                    *slot = record;
                } else {
                    if self.records.len() >= MAX_PROGRAM_STATUS_RECORDS {
                        self.evict_least_recently_updated();
                    }
                    self.records.push(record);
                }
                // Bumped even when the report repeats the record's content:
                // `updated` changed, and the GUI needs the new snapshot to
                // badge a re-reported done or error again after the user saw
                // the first one. A hidden pane's wake per report is paced to
                // the display and adds no terminal damage.
                self.generation = self.generation.wrapping_add(1);
            }
            ProgramStatusReport::Clear { id: Some(id) } => {
                self.remove_where(|record| {
                    record
                        .id
                        .as_ref()
                        .is_some_and(|rid| rid == id || rid.is_descendant_of(id))
                });
            }
            ProgramStatusReport::Clear { id: None } => self.clear_all(),
        }
    }

    /// A prompt started (`OSC 133 ; A`): drop `working` and `blocked` records.
    pub fn on_prompt_start(&mut self) {
        self.remove_where(|record| is_in_flight(record.state));
    }

    /// The child process exited: drop `working` and `blocked` records.
    pub fn on_process_exit(&mut self) {
        self.remove_where(|record| is_in_flight(record.state));
    }

    /// Remove every record (RIS).
    pub fn clear_all(&mut self) {
        self.remove_where(|_| true);
    }

    /// Remove the record with the smallest `updated`.
    fn evict_least_recently_updated(&mut self) {
        let oldest = self
            .records
            .iter()
            .enumerate()
            .min_by_key(|(_, record)| record.updated)
            .map(|(index, _)| index);
        if let Some(index) = oldest {
            self.records.remove(index);
        }
    }

    /// Remove every record `matches` selects, bumping the generation only
    /// when something was removed.
    fn remove_where(&mut self, matches: impl Fn(&ProgramStatusRecord) -> bool) {
        let before = self.records.len();
        self.records.retain(|record| !matches(record));
        if self.records.len() != before {
            self.generation = self.generation.wrapping_add(1);
        }
    }
}

impl TerminalHandler {
    /// The program-status records.
    #[must_use]
    pub const fn program_status(&self) -> &ProgramStatusRecords {
        &self.program_status
    }

    /// The child process exited: its `working` and `blocked` records no
    /// longer describe anything running.
    pub fn note_child_exited(&mut self) {
        self.program_status.on_process_exit();
    }

    /// Handle a validated `OSC 7501` command.
    ///
    /// A query is answered on the spot, in stream order, with the bare `?`
    /// (never anything a report carried). A report is applied to the records.
    /// Logging names the kind and state only: ids, apps, titles and messages
    /// are program-supplied text and stay out of the log.
    pub(super) fn handle_program_status(
        &mut self,
        command: &ProgramStatusCommand,
        terminator: OscTerminator,
    ) {
        match command {
            ProgramStatusCommand::Query => {
                tracing::debug!("OSC 7501: query answered");
                self.write_osc_response(QUERY_REPLY_BODY, terminator);
            }
            ProgramStatusCommand::Report(report) => {
                match report {
                    ProgramStatusReport::Set {
                        state, title, msg, ..
                    } => tracing::debug!(
                        "OSC 7501: set {state:?} (title {} bytes, msg {} bytes)",
                        title.as_ref().map_or(0, String::len),
                        msg.as_ref().map_or(0, String::len)
                    ),
                    ProgramStatusReport::Clear { id } => {
                        tracing::debug!("OSC 7501: clear (addressed: {})", id.is_some());
                    }
                }
                self.program_status.apply(report);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::program_status::{BlockedKind, Progress};

    fn id(text: &str) -> Option<ProgramStatusId> {
        ProgramStatusId::parse(text.as_bytes())
    }

    fn app(text: &str) -> Option<ProgramStatusApp> {
        ProgramStatusApp::parse(text.as_bytes())
    }

    const WORKING: ReportedState = ReportedState::Working {
        progress: Progress::Indeterminate,
    };
    const BLOCKED: ReportedState = ReportedState::Blocked {
        kind: Some(BlockedKind::Question),
        progress: Progress::Indeterminate,
    };

    fn set(
        id: Option<ProgramStatusId>,
        state: ReportedState,
        app: Option<ProgramStatusApp>,
    ) -> ProgramStatusReport {
        ProgramStatusReport::Set {
            id,
            state,
            app,
            title: None,
            msg: None,
        }
    }

    fn clear(id: Option<ProgramStatusId>) -> ProgramStatusReport {
        ProgramStatusReport::Clear { id }
    }

    fn ids(records: &ProgramStatusRecords) -> Vec<Option<String>> {
        records
            .iter()
            .map(|r| r.id.as_ref().map(|i| i.as_str().to_owned()))
            .collect()
    }

    #[test]
    fn set_inserts_then_replaces_the_record_wholly() {
        let mut records = ProgramStatusRecords::new();
        records.apply(&ProgramStatusReport::Set {
            id: id("build"),
            state: WORKING,
            app: app("cargo"),
            title: Some("t".to_owned()),
            msg: Some("m".to_owned()),
        });
        assert_eq!(records.len(), 1);

        records.apply(&set(id("build"), ReportedState::Done, None));

        assert_eq!(records.len(), 1);
        let record = records.get(id("build").as_ref()).expect("record");
        assert_eq!(record.state, ReportedState::Done);
        assert_eq!(record.app, None, "app is replaced, not merged");
        assert_eq!(record.title, None, "title is replaced, not merged");
        assert_eq!(record.msg, None, "msg is replaced, not merged");
    }

    #[test]
    fn root_and_children_coexist() {
        let mut records = ProgramStatusRecords::new();
        records.apply(&set(None, ReportedState::Idle, None));
        records.apply(&set(id("a"), WORKING, None));
        records.apply(&set(id("a/b"), WORKING, None));

        assert_eq!(records.len(), 3);
        assert!(records.get(None).is_some());
    }

    #[test]
    fn updated_is_strictly_increasing_even_for_an_identical_report() {
        let mut records = ProgramStatusRecords::new();
        records.apply(&set(None, ReportedState::Done, None));
        let first = records.get(None).expect("record").updated;
        records.apply(&set(None, ReportedState::Done, None));
        let second = records.get(None).expect("record").updated;

        assert!(second > first);
        assert_eq!(records.clock(), second);
    }

    #[test]
    fn clear_with_an_id_removes_it_and_every_descendant_only() {
        let mut records = ProgramStatusRecords::new();
        for text in ["a", "a/b", "a/b/c", "ab", "x/a"] {
            records.apply(&set(id(text), ReportedState::Done, None));
        }
        records.apply(&set(None, ReportedState::Done, None));

        records.apply(&clear(id("a")));

        assert_eq!(
            ids(&records),
            vec![Some("ab".to_owned()), Some("x/a".to_owned()), None],
            "a, a/b and a/b/c go; ab, x/a and the root stay"
        );
    }

    #[test]
    fn clear_of_an_absent_id_changes_nothing_and_keeps_the_generation() {
        let mut records = ProgramStatusRecords::new();
        records.apply(&set(id("a"), ReportedState::Done, None));
        let generation = records.generation();

        records.apply(&clear(id("zzz")));

        assert_eq!(records.len(), 1);
        assert_eq!(records.generation(), generation);
    }

    #[test]
    fn clear_without_an_id_removes_every_record() {
        let mut records = ProgramStatusRecords::new();
        records.apply(&set(None, ReportedState::Done, None));
        records.apply(&set(id("a"), ReportedState::Done, None));

        records.apply(&clear(None));

        assert!(records.is_empty());
    }

    #[test]
    fn a_report_changes_the_generation() {
        let mut records = ProgramStatusRecords::new();
        let before = records.generation();
        records.apply(&set(None, ReportedState::Idle, None));
        assert_ne!(records.generation(), before);
    }

    #[test]
    fn eviction_removes_the_least_recently_updated_record() {
        let mut records = ProgramStatusRecords::new();
        for n in 0..MAX_PROGRAM_STATUS_RECORDS {
            records.apply(&set(id(&format!("r{n}")), ReportedState::Done, None));
        }
        assert_eq!(records.len(), MAX_PROGRAM_STATUS_RECORDS);

        // Touch the oldest, so the next oldest (r1) is now the least recent.
        records.apply(&set(id("r0"), ReportedState::Idle, None));
        assert_eq!(records.len(), MAX_PROGRAM_STATUS_RECORDS);

        records.apply(&set(id("new"), ReportedState::Done, None));

        assert_eq!(records.len(), MAX_PROGRAM_STATUS_RECORDS);
        assert!(records.get(id("r1").as_ref()).is_none(), "r1 was evicted");
        assert!(records.get(id("r0").as_ref()).is_some(), "r0 was refreshed");
        assert!(records.get(id("r2").as_ref()).is_some());
        assert!(records.get(id("new").as_ref()).is_some());
    }

    #[test]
    fn replacing_at_the_cap_evicts_nothing() {
        let mut records = ProgramStatusRecords::new();
        for n in 0..MAX_PROGRAM_STATUS_RECORDS {
            records.apply(&set(id(&format!("r{n}")), ReportedState::Done, None));
        }

        records.apply(&set(id("r7"), ReportedState::Error, None));

        assert_eq!(records.len(), MAX_PROGRAM_STATUS_RECORDS);
        assert!(records.get(id("r0").as_ref()).is_some());
    }

    #[test]
    fn effective_app_is_own_then_nearest_ancestor_then_root() {
        let mut records = ProgramStatusRecords::new();
        records.apply(&set(None, ReportedState::Idle, app("root-app")));
        records.apply(&set(id("a"), WORKING, app("outer")));
        // `a/b` has a record without an app; `a/b/c/d` has no `a/b/c` record.
        records.apply(&set(id("a/b"), WORKING, None));
        records.apply(&set(id("a/b/c/d"), WORKING, None));
        records.apply(&set(id("a/b/own"), WORKING, app("mine")));
        records.apply(&set(id("z/y"), WORKING, None));

        let name = |text: &str| {
            let record = records.get(id(text).as_ref()).expect("record");
            records.effective_app(record).map(|a| a.as_str().to_owned())
        };

        assert_eq!(name("a/b/own"), Some("mine".to_owned()));
        assert_eq!(name("a/b"), Some("outer".to_owned()));
        assert_eq!(name("a/b/c/d"), Some("outer".to_owned()));
        assert_eq!(name("z/y"), Some("root-app".to_owned()), "falls to root");
        let root = records.get(None).expect("root");
        assert_eq!(
            records.effective_app(root).map(ProgramStatusApp::as_str),
            Some("root-app")
        );
    }

    #[test]
    fn effective_app_is_none_without_any_app_in_the_chain() {
        let mut records = ProgramStatusRecords::new();
        records.apply(&set(id("a"), WORKING, None));
        records.apply(&set(id("a/b"), WORKING, None));
        let record = records.get(id("a/b").as_ref()).expect("record");
        assert_eq!(records.effective_app(record), None);
    }

    #[test]
    fn prompt_start_and_process_exit_drop_working_and_blocked_only() {
        for exit in [true, false] {
            let mut records = ProgramStatusRecords::new();
            records.apply(&set(id("w"), WORKING, None));
            records.apply(&set(id("b"), BLOCKED, None));
            records.apply(&set(id("i"), ReportedState::Idle, None));
            records.apply(&set(id("d"), ReportedState::Done, None));
            records.apply(&set(id("e"), ReportedState::Error, None));

            if exit {
                records.on_process_exit();
            } else {
                records.on_prompt_start();
            }

            assert_eq!(
                ids(&records),
                vec![
                    Some("i".to_owned()),
                    Some("d".to_owned()),
                    Some("e".to_owned())
                ],
                "process exit: {exit}"
            );
        }
    }

    #[test]
    fn a_lifetime_event_that_removes_nothing_keeps_the_generation() {
        let mut records = ProgramStatusRecords::new();
        records.apply(&set(id("d"), ReportedState::Done, None));
        let generation = records.generation();

        records.on_prompt_start();
        records.on_process_exit();

        assert_eq!(records.generation(), generation);

        records.apply(&set(id("w"), WORKING, None));
        let generation = records.generation();
        records.on_process_exit();
        assert_ne!(records.generation(), generation, "removal changes it");
    }

    #[test]
    fn clear_all_empties_the_collection_and_changes_the_generation() {
        let mut records = ProgramStatusRecords::new();
        records.apply(&set(id("d"), ReportedState::Done, None));
        let generation = records.generation();

        records.clear_all();

        assert!(records.is_empty());
        assert_ne!(records.generation(), generation);
    }
}
