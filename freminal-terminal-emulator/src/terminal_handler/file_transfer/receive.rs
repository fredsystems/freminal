// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The receive direction: the terminal reads local files for the client.
//!
//! Once the user has agreed, the terminal lists what the client asked for: one
//! `file` reply per entry, with the client's `fid` for the request it came
//! from, the entry's own id (`st`), its parent's (`pr`), its absolute path, and
//! its size, modification time, permissions and type. A link carries `d`, the
//! id of the entry it points at when that entry is listed. The listing ends
//! with an `OK` that names the home directory.
//!
//! A [`ListingJob`] does this inside the session's paced reply source, in two
//! stages. First it resolves and walks the requested paths a bounded number of
//! filesystem calls at a time ([`FT_LISTING_STEPS_PER_PUMP`]), giving the
//! thread back between turns. Then it sends what it found one reply at a time,
//! as the writer takes them. A request that cannot be listed is answered with
//! one uniform `ENOENT` carrying its `fid`, ahead of every entry. A walk that a
//! cap stopped sends the entries it gathered and then an error instead of `OK`.

use std::collections::VecDeque;

use freminal_common::buffer_states::{
    consent::RequestedKind,
    file_transfer::{FtError, FtName, FtQuiet, FtReply, FtStatus, SafeString},
};

use super::{
    fs_read::{
        Advance, Completeness, FT_LISTING_STEPS_PER_PUMP, ListedEntry, Listing, ListingLimits,
        StepBudget, Traversal, resolve_request, wire_path,
    },
    fs_write::DestinationRoot,
    session::FtReceiveSpec,
};

/// The id a listing gives the entry at `position`: its position, as text.
fn entry_id(position: usize) -> Option<SafeString> {
    SafeString::new(&position.to_string())
}

/// What a listing job did when it was asked to go on.
pub enum ListingStep {
    /// One reply to send.
    Reply(FtReply),
    /// The job has used its share of filesystem calls for this turn.
    Yield,
    /// Everything has been sent. The listing is what the session keeps.
    Finished(Listing),
}

/// The requested paths of a session, until they have all been walked.
struct Gather {
    /// The requests not yet resolved, with their positions and the kind each
    /// was shown to the user as.
    pending: VecDeque<(usize, FtName, Option<RequestedKind>)>,
    /// Where `~` and relative names start; `None` when home is unknown.
    root: Option<DestinationRoot>,
    traversal: Traversal,
}

impl Gather {
    /// Resolve and walk for one turn.
    fn run(&mut self) -> Advance {
        let mut budget = StepBudget::new(FT_LISTING_STEPS_PER_PUMP);
        while !budget.is_spent() {
            let Some((index, name, shown)) = self.pending.pop_front() else {
                break;
            };
            budget.spend();
            match resolve_request(&name, self.root.as_ref()) {
                Ok(path) => match shown {
                    Some(shown) => self.traversal.add_shown_root(index, path, shown),
                    None => self.traversal.add_root(index, path),
                },
                Err(error) => {
                    tracing::debug!("OSC 5113 listing: a request was refused: {error:?}");
                    self.traversal.fail(index);
                }
            }
        }
        if self.pending.is_empty() {
            self.traversal.advance(&mut budget)
        } else {
            Advance::Yielded
        }
    }
}

/// Where the sending of a gathered listing has got to.
#[derive(Debug, Clone, Copy)]
enum Stage {
    /// The errors for requests that could not be listed, from this one on.
    Failures(usize),
    /// The entries, from this one on.
    Entries(usize),
    /// The closing reply.
    Closing,
    /// Nothing is left.
    Done,
}

/// A gathered listing, being sent.
struct Sending {
    listing: Listing,
    stage: Stage,
}

/// Which of the three kinds of phase a job is in. `Gone` is the job after it
/// has handed over its listing.
enum Phase {
    Gathering(Box<Gather>),
    Sending(Box<Sending>),
    Gone,
}

/// The listing of one receive session, as work for its paced source.
pub struct ListingJob {
    id: SafeString,
    quiet: FtQuiet,
    /// The client's id for each request, by position.
    fids: Vec<SafeString>,
    /// The home directory as it goes in the closing reply.
    home: String,
    phase: Phase,
}

impl std::fmt::Debug for ListingJob {
    /// Names nothing: the requests and the listing are local paths.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ListingJob").finish_non_exhaustive()
    }
}

impl ListingJob {
    /// The listing of `specs`, for session `id` whose client wants `quiet`
    /// replies, relative to `root` and held to `limits`.
    #[must_use]
    pub fn new(
        id: SafeString,
        quiet: FtQuiet,
        specs: Vec<FtReceiveSpec>,
        root: Option<DestinationRoot>,
        limits: ListingLimits,
    ) -> Self {
        let home = root
            .as_ref()
            .and_then(|root| wire_path(&root.home))
            .unwrap_or_default();
        let mut fids = Vec::with_capacity(specs.len());
        let mut pending = VecDeque::with_capacity(specs.len());
        for (index, spec) in specs.into_iter().enumerate() {
            fids.push(spec.file_id);
            pending.push_back((index, spec.name, spec.resolved.map(|found| found.kind)));
        }
        Self {
            id,
            quiet,
            fids,
            home,
            phase: Phase::Gathering(Box::new(Gather {
                pending,
                root,
                traversal: Traversal::new(limits),
            })),
        }
    }

    /// Go on: gather for one turn, or produce the next reply.
    pub fn step(&mut self) -> ListingStep {
        loop {
            match std::mem::replace(&mut self.phase, Phase::Gone) {
                Phase::Gathering(mut gather) => match gather.run() {
                    Advance::Yielded => {
                        self.phase = Phase::Gathering(gather);
                        return ListingStep::Yield;
                    }
                    Advance::Finished => {
                        self.phase = Phase::Sending(Box::new(Sending {
                            listing: gather.traversal.finish(),
                            stage: Stage::Failures(0),
                        }));
                    }
                },
                Phase::Sending(mut sending) => match self.next_reply(&mut sending) {
                    Some(reply) => {
                        self.phase = Phase::Sending(sending);
                        return ListingStep::Reply(reply);
                    }
                    None => return ListingStep::Finished(sending.listing),
                },
                Phase::Gone => return ListingStep::Finished(Listing::default()),
            }
        }
    }

    /// The next reply of a gathered listing the client's `q` level lets
    /// through, or `None` once everything has been sent.
    ///
    /// The entries and the closing `OK` are the data the client asked for and
    /// are never suppressed; an error is, at `q=2`.
    fn next_reply(&self, sending: &mut Sending) -> Option<FtReply> {
        loop {
            let reply = match sending.stage {
                Stage::Failures(next) => {
                    let Some(&spec) = sending.listing.failed.get(next) else {
                        sending.stage = Stage::Entries(0);
                        continue;
                    };
                    sending.stage = Stage::Failures(next + 1);
                    self.not_found(spec)
                }
                Stage::Entries(next) => {
                    let Some(entry) = sending.listing.entries.get(next) else {
                        sending.stage = Stage::Closing;
                        continue;
                    };
                    sending.stage = Stage::Entries(next + 1);
                    self.entry_reply(next, entry)
                }
                Stage::Closing => {
                    sending.stage = Stage::Done;
                    Some(self.closing_reply(sending.listing.completeness))
                }
                Stage::Done => return None,
            };
            if let Some(reply) = reply
                && self.quiet.allows(reply.class())
            {
                return Some(reply);
            }
        }
    }

    /// The error for request `spec`: nothing there, or nothing the client may
    /// know about.
    fn not_found(&self, spec: usize) -> Option<FtReply> {
        Some(FtReply::Status {
            id: self.id.clone(),
            file_id: Some(self.fids.get(spec)?.clone()),
            status: FtStatus::Error(FtError::NotFound),
            size: None,
            transmission: None,
            name: None,
        })
    }

    /// The `file` reply for entry `index`, or `None` for one that has no wire
    /// form (which the walk already left out).
    fn entry_reply(&self, index: usize, entry: &ListedEntry) -> Option<FtReply> {
        let parent = match entry.parent {
            Some(parent) => Some(entry_id(parent)?),
            None => None,
        };
        let link_target = match entry.link_target {
            Some(target) => Some(entry_id(target)?),
            None => None,
        };
        Some(FtReply::ListingEntry {
            id: self.id.clone(),
            file_id: self.fids.get(entry.spec)?.clone(),
            entry_id: entry_id(index)?,
            parent,
            name: wire_path(&entry.path)?,
            size: entry.size,
            mtime: entry.mtime,
            permissions: entry.permissions,
            file_type: entry.kind,
            link_target,
        })
    }

    /// The reply that ends the listing: `OK` with the home directory, or the
    /// error that says a cap cut it short.
    fn closing_reply(&self, completeness: Completeness) -> FtReply {
        match completeness {
            Completeness::Complete => FtReply::ListingDone {
                id: self.id.clone(),
                home: self.home.clone(),
            },
            Completeness::Truncated => FtReply::Status {
                id: self.id.clone(),
                file_id: None,
                status: FtStatus::Error(FtError::TooManyFiles),
                size: None,
                transmission: None,
                name: None,
            },
        }
    }
}
