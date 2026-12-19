// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The registry of consent requests an emulator has put to the user.
//!
//! [`ConsentRequests`] is the single authority for this emulator's
//! [`ConsentId`]s: it allocates them, remembers which subsystem each pending
//! request belongs to, and routes the user's decision back to that subsystem
//! exactly once.  A decision for an id that is not pending (never asked,
//! already answered, or withdrawn) is ignored.

use std::collections::HashMap;

use freminal_common::buffer_states::{
    consent::{
        ConsentAnswer, ConsentDecision, ConsentId, ConsentNotAsked, ConsentProtocol, SessionChoice,
    },
    window_manipulation::WindowManipulation,
};

use super::ProtocolOwner;

/// The most consent requests one emulator may have pending at once.
///
/// Above the GUI's per-pane prompt limit, so the GUI's limit answers first;
/// this bounds the registry against a parse batch that asks repeatedly.
pub const MAX_PENDING_CONSENTS: usize = 32;

/// Why [`ConsentRequests::request`] made no request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentRefused {
    /// [`MAX_PENDING_CONSENTS`] requests are already pending.
    TooManyPending,
    /// The 64-bit id space is used up. It takes 2^64 requests, so it cannot
    /// happen in practice; the check exists so an id is never reused.
    IdsExhausted,
}

/// What the registry made of a consent answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum ConsentReceipt {
    /// The request was pending and the user decided. It is no longer pending,
    /// and `owner` is the subsystem that made it.
    Delivered {
        /// The subsystem the request was made for.
        owner: ProtocolOwner,
        /// How the user answered.
        decision: ConsentDecision,
    },
    /// The request was pending and nobody was asked. It is no longer pending,
    /// and `owner` is the subsystem that made it.
    NotAsked {
        /// The subsystem the request was made for.
        owner: ProtocolOwner,
        /// Why no prompt was shown.
        reason: ConsentNotAsked,
    },
    /// No pending request has this id; the answer was ignored.
    Ignored,
}

/// Allocates consent ids and tracks which requests are still pending.
#[derive(Debug)]
pub struct ConsentRequests {
    /// The id the next request gets. Ids start at 1 and are never reused.
    next: u64,
    /// Requests asked of the GUI and neither answered nor withdrawn.
    pending: HashMap<ConsentId, ProtocolOwner>,
}

impl Default for ConsentRequests {
    fn default() -> Self {
        Self::new()
    }
}

impl ConsentRequests {
    /// An empty registry whose first id is 1.
    #[must_use]
    pub fn new() -> Self {
        Self {
            next: 1,
            pending: HashMap::new(),
        }
    }

    /// Ask the GUI for consent on behalf of `owner`: allocate an id, record
    /// the owner against it and push the request onto `window_commands`.
    ///
    /// # Errors
    ///
    /// [`ConsentRefused::TooManyPending`] while [`MAX_PENDING_CONSENTS`]
    /// requests are pending, [`ConsentRefused::IdsExhausted`] once the id space
    /// is used up. Nothing is pushed or recorded in either case.
    pub fn request(
        &mut self,
        protocol: ConsentProtocol,
        session: SessionChoice,
        owner: ProtocolOwner,
        window_commands: &mut Vec<WindowManipulation>,
    ) -> Result<ConsentId, ConsentRefused> {
        if self.pending.len() >= MAX_PENDING_CONSENTS {
            return Err(ConsentRefused::TooManyPending);
        }
        let after = self
            .next
            .checked_add(1)
            .ok_or(ConsentRefused::IdsExhausted)?;
        let id = ConsentId::new(self.next);
        self.next = after;
        self.pending.insert(id, owner);
        window_commands.push(WindowManipulation::RequestConsent {
            id,
            protocol,
            session,
        });
        Ok(id)
    }

    /// Take back request `id`: forget it and push a withdrawal so the GUI
    /// removes its prompt. An id that is not pending is left alone and nothing
    /// is pushed.
    pub fn withdraw(&mut self, id: ConsentId, window_commands: &mut Vec<WindowManipulation>) {
        if self.pending.remove(&id).is_some() {
            window_commands.push(WindowManipulation::WithdrawConsent(id));
        } else {
            tracing::debug!("withdrawal for a consent request that is not pending; ignored");
        }
    }

    /// Request `id` was settled with `answer`: the user's decision, or the
    /// reason nobody was asked.
    ///
    /// A pending request is forgotten and returned with its owner, so one
    /// answer is accepted once. An id that is not pending is ignored and
    /// logged without the answer.
    pub fn deliver(&mut self, id: ConsentId, answer: ConsentAnswer) -> ConsentReceipt {
        self.pending.remove(&id).map_or_else(
            || {
                tracing::debug!("consent answer for a request that is not pending; ignored");
                ConsentReceipt::Ignored
            },
            |owner| match answer {
                ConsentAnswer::Decided(decision) => ConsentReceipt::Delivered { owner, decision },
                ConsentAnswer::NotAsked(reason) => ConsentReceipt::NotAsked { owner, reason },
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal_handler::{RequestKey, SessionKey};

    fn file_owner(n: u64) -> ProtocolOwner {
        ProtocolOwner::FileTransfer(SessionKey::new(n))
    }

    fn clipboard_owner(n: u64) -> ProtocolOwner {
        ProtocolOwner::KittyClipboard(RequestKey::new(n))
    }

    fn ask(requests: &mut ConsentRequests, out: &mut Vec<WindowManipulation>) -> ConsentId {
        requests
            .request(
                ConsentProtocol::file_send(),
                SessionChoice::NotOffered,
                file_owner(1),
                out,
            )
            .expect("a request is accepted")
    }

    #[test]
    fn ids_are_never_reused_across_requests_withdrawals_and_deliveries() {
        let mut requests = ConsentRequests::new();
        let mut out = Vec::new();
        let first = ask(&mut requests, &mut out);
        let second = ask(&mut requests, &mut out);
        let third = ask(&mut requests, &mut out);
        requests.withdraw(first, &mut out);
        let _ = requests.deliver(second, ConsentAnswer::Decided(ConsentDecision::Allowed));
        let fourth = ask(&mut requests, &mut out);
        let fifth = ask(&mut requests, &mut out);

        let ids = [first, second, third, fourth, fifth].map(ConsentId::get);
        assert_eq!(ids, [1, 2, 3, 4, 5]);
    }

    #[test]
    fn request_pushes_exactly_one_request_with_its_id_protocol_and_session() {
        let mut requests = ConsentRequests::new();
        let mut out = Vec::new();
        let id = requests
            .request(
                ConsentProtocol::file_receive(["/p"]),
                SessionChoice::Offered,
                file_owner(1),
                &mut out,
            )
            .expect("a request is accepted");

        assert_eq!(
            out,
            vec![WindowManipulation::RequestConsent {
                id,
                protocol: ConsentProtocol::file_receive(["/p"]),
                session: SessionChoice::Offered,
            }]
        );
    }

    #[test]
    fn withdraw_pushes_exactly_one_withdrawal() {
        let mut requests = ConsentRequests::new();
        let mut out = Vec::new();
        let id = ask(&mut requests, &mut out);
        out.clear();

        requests.withdraw(id, &mut out);

        assert_eq!(out, vec![WindowManipulation::WithdrawConsent(id)]);
    }

    #[test]
    fn withdrawing_a_request_that_is_not_pending_pushes_nothing() {
        let mut requests = ConsentRequests::new();
        let mut out = Vec::new();
        let id = ask(&mut requests, &mut out);
        out.clear();

        requests.withdraw(ConsentId::new(99), &mut out);
        let _ = requests.deliver(id, ConsentAnswer::Decided(ConsentDecision::Denied));
        requests.withdraw(id, &mut out);
        requests.withdraw(id, &mut out);

        assert_eq!(out, Vec::<WindowManipulation>::new());
    }

    #[test]
    fn a_decision_reaches_a_file_transfer_owner_exactly_once() {
        let mut requests = ConsentRequests::new();
        let mut out = Vec::new();
        let id = requests
            .request(
                ConsentProtocol::file_send(),
                SessionChoice::NotOffered,
                file_owner(7),
                &mut out,
            )
            .expect("a request is accepted");

        assert_eq!(
            requests.deliver(
                id,
                ConsentAnswer::Decided(ConsentDecision::AllowedForSession)
            ),
            ConsentReceipt::Delivered {
                owner: file_owner(7),
                decision: ConsentDecision::AllowedForSession,
            }
        );
        assert_eq!(
            requests.deliver(id, ConsentAnswer::Decided(ConsentDecision::Allowed)),
            ConsentReceipt::Ignored,
            "an answer is accepted once"
        );
    }

    #[test]
    fn a_decision_reaches_a_clipboard_owner_exactly_once() {
        let mut requests = ConsentRequests::new();
        let mut out = Vec::new();
        let id = requests
            .request(
                ConsentProtocol::file_send(),
                SessionChoice::NotOffered,
                clipboard_owner(9),
                &mut out,
            )
            .expect("a request is accepted");

        assert_eq!(
            requests.deliver(id, ConsentAnswer::Decided(ConsentDecision::Denied)),
            ConsentReceipt::Delivered {
                owner: clipboard_owner(9),
                decision: ConsentDecision::Denied,
            }
        );
        assert_eq!(
            requests.deliver(id, ConsentAnswer::Decided(ConsentDecision::Denied)),
            ConsentReceipt::Ignored
        );
    }

    #[test]
    fn a_not_asked_answer_names_the_owner_and_reason_and_frees_the_slot() {
        let mut requests = ConsentRequests::new();
        let mut out = Vec::new();
        let id = requests
            .request(
                ConsentProtocol::file_send(),
                SessionChoice::NotOffered,
                clipboard_owner(5),
                &mut out,
            )
            .expect("a request is accepted");

        assert_eq!(
            requests.deliver(
                id,
                ConsentAnswer::NotAsked(ConsentNotAsked::PromptQueueFull)
            ),
            ConsentReceipt::NotAsked {
                owner: clipboard_owner(5),
                reason: ConsentNotAsked::PromptQueueFull,
            }
        );
        assert!(requests.pending.is_empty(), "the slot is free");
        assert_eq!(
            requests.deliver(
                id,
                ConsentAnswer::NotAsked(ConsentNotAsked::ReportBudgetFull)
            ),
            ConsentReceipt::Ignored,
            "a second answer is ignored"
        );
        assert_eq!(
            requests.deliver(id, ConsentAnswer::Decided(ConsentDecision::Allowed)),
            ConsentReceipt::Ignored
        );
    }

    #[test]
    fn a_decision_after_a_withdrawal_is_ignored() {
        let mut requests = ConsentRequests::new();
        let mut out = Vec::new();
        let id = ask(&mut requests, &mut out);
        requests.withdraw(id, &mut out);

        assert_eq!(
            requests.deliver(id, ConsentAnswer::Decided(ConsentDecision::Allowed)),
            ConsentReceipt::Ignored
        );
    }

    #[test]
    fn a_decision_for_an_unknown_id_is_ignored_and_leaves_pending_requests_alone() {
        let mut requests = ConsentRequests::new();
        let mut out = Vec::new();
        let id = ask(&mut requests, &mut out);

        assert_eq!(
            requests.deliver(
                ConsentId::new(0),
                ConsentAnswer::Decided(ConsentDecision::Allowed)
            ),
            ConsentReceipt::Ignored
        );
        assert_eq!(
            requests.deliver(
                ConsentId::new(2),
                ConsentAnswer::Decided(ConsentDecision::Allowed)
            ),
            ConsentReceipt::Ignored
        );
        assert_eq!(
            requests.deliver(id, ConsentAnswer::Decided(ConsentDecision::Denied)),
            ConsentReceipt::Delivered {
                owner: file_owner(1),
                decision: ConsentDecision::Denied,
            }
        );
    }

    #[test]
    fn an_exhausted_id_space_requests_nothing_and_pushes_nothing() {
        let mut requests = ConsentRequests::new();
        requests.next = u64::MAX;
        let mut out = Vec::new();

        let id = requests.request(
            ConsentProtocol::file_send(),
            SessionChoice::NotOffered,
            file_owner(1),
            &mut out,
        );

        assert_eq!(id, Err(ConsentRefused::IdsExhausted));
        assert_eq!(out, Vec::<WindowManipulation>::new());
        assert!(requests.pending.is_empty());
    }

    #[test]
    fn requests_are_accepted_up_to_the_cap_and_refused_past_it() {
        let mut requests = ConsentRequests::new();
        let mut out = Vec::new();
        for _ in 0..MAX_PENDING_CONSENTS {
            let _ = ask(&mut requests, &mut out);
        }
        assert_eq!(out.len(), MAX_PENDING_CONSENTS);

        let refused = requests.request(
            ConsentProtocol::file_send(),
            SessionChoice::NotOffered,
            file_owner(1),
            &mut out,
        );

        assert_eq!(refused, Err(ConsentRefused::TooManyPending));
        assert_eq!(out.len(), MAX_PENDING_CONSENTS, "nothing was pushed");
        assert_eq!(requests.pending.len(), MAX_PENDING_CONSENTS);
        assert_eq!(requests.next, 33, "no id was spent on the refusal");
    }

    #[test]
    fn delivering_or_withdrawing_one_request_frees_a_slot() {
        let mut requests = ConsentRequests::new();
        let mut out = Vec::new();
        let ids: Vec<ConsentId> = (0..MAX_PENDING_CONSENTS)
            .map(|_| ask(&mut requests, &mut out))
            .collect();

        let _ = requests.deliver(ids[0], ConsentAnswer::Decided(ConsentDecision::Denied));
        assert!(
            requests
                .request(
                    ConsentProtocol::file_send(),
                    SessionChoice::NotOffered,
                    file_owner(1),
                    &mut out,
                )
                .is_ok(),
            "a delivery frees a slot"
        );
        assert_eq!(
            requests.request(
                ConsentProtocol::file_send(),
                SessionChoice::NotOffered,
                file_owner(1),
                &mut out,
            ),
            Err(ConsentRefused::TooManyPending)
        );

        requests.withdraw(ids[1], &mut out);
        assert!(
            requests
                .request(
                    ConsentProtocol::file_send(),
                    SessionChoice::NotOffered,
                    file_owner(1),
                    &mut out,
                )
                .is_ok(),
            "a withdrawal frees a slot"
        );
    }
}
