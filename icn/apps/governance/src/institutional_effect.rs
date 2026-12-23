//! Durable artifact of an accepted proposal's translated institutional effect.
//!
//! `InstitutionalEffectRecord` is the governance-app answer to the question
//! "what artifact did this decision actually create?" It is NOT a dispatch
//! receipt (that lives downstream — e.g. commons steward registration, ledger
//! freeze status) and it is NOT a cryptographic proof (see
//! `GovernanceDecisionReceipt` / `GovernanceProof`). It is the app-layer
//! record that translation from [`crate::http::configure::GovernanceEffect`]
//! occurred at acceptance time, what its targets and reason were, and when.
//!
//! Economic effects (Budget, Treasury, Allocation, SurplusAllocation) are
//! already recorded as `AllocationReceipt`s and are NOT duplicated here.
//! This record type covers the non-economic translation targets:
//!
//! - `freeze_member`, `unfreeze_member`
//! - `deploy_charter`
//! - `appoint_steward`, `revoke_steward`
//!
//! `Unhandled` payloads are never persisted.

use icn_kernel_api::receipts::Hash;
use serde::{Deserialize, Serialize};

use crate::receipt_backend::GovernanceReceiptBackend;

/// Persisted artifact of an accepted proposal's translated institutional effect.
///
/// One record per accepted proposal that translates to a structured
/// `GovernanceEffect`. Keyed by `record_id` (uuid). Indexed by `proposal_id`
/// for read-model retrieval.
///
/// `decision_hash` is `Some` when the governance decision receipt was
/// available at record-persistence time, which binds this record into the
/// INV-5 provenance chain. It is `None` only in edge cases where the
/// governance receipt lookup fails at record time — the proposal_id and
/// recorded_at still locate the record unambiguously.
///
/// `payload` carries the full translation details so audit consumers don't
/// need a case-split on `effect_kind` to recover context. The typed fields
/// (`target_did`, `target_ref`, `reason`) are duplicated out of `payload`
/// for cheap read-model queries.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstitutionalEffectRecord {
    /// Stable identifier (uuidv4) for this record.
    pub record_id: String,
    /// Proposal whose acceptance emitted this record.
    pub proposal_id: String,
    /// Governance domain the proposal ran in.
    pub domain_id: String,
    /// Hash of the governance decision receipt, if available at record time.
    /// Links this record into the INV-5 provenance chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_hash: Option<Hash>,
    /// Lowercase snake_case effect label, matching
    /// `crate::http::configure::GovernanceEffect` variants:
    /// `"freeze_member"`, `"unfreeze_member"`, `"deploy_charter"`,
    /// `"appoint_steward"`, `"revoke_steward"`.
    pub effect_kind: String,
    /// DID affected by the effect (frozen/unfrozen member, appointed/revoked
    /// steward). `None` for payloads where no member is targeted (e.g. charter
    /// deployment).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_did: Option<String>,
    /// Secondary targeting reference — charter_id for deploy_charter, region
    /// for appoint_steward, etc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_ref: Option<String>,
    /// Textual reason carried by the proposal payload, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Unix seconds when the record was written.
    pub recorded_at: u64,
    /// Full translation details as structured JSON. Consumers that need
    /// specifics beyond the typed fields (e.g. bond_amount, term_length,
    /// duration_seconds) read from here.
    pub payload: serde_json::Value,
}

impl InstitutionalEffectRecord {
    /// Construct a new record with a freshly generated `record_id`.
    pub fn new(
        proposal_id: impl Into<String>,
        domain_id: impl Into<String>,
        decision_hash: Option<Hash>,
        effect_kind: impl Into<String>,
        target_did: Option<String>,
        target_ref: Option<String>,
        reason: Option<String>,
        recorded_at: u64,
        payload: serde_json::Value,
    ) -> Self {
        Self {
            record_id: uuid::Uuid::new_v4().to_string(),
            proposal_id: proposal_id.into(),
            domain_id: domain_id.into(),
            decision_hash,
            effect_kind: effect_kind.into(),
            target_did,
            target_ref,
            reason,
            recorded_at,
            payload,
        }
    }
}

/// Translate an accepted proposal's payload into the record to persist.
///
/// Returns `None` for payload types that do not produce a structured
/// institutional effect record:
///
/// - `Text`, `Membership`, `ConfigChange`, `SchedulingPolicy`,
///   `VetoProposal`, `ForceCloseProposal`, `RollbackLedger`,
///   `DisputeResolution`, `ProtocolUpgrade`: not translated to a
///   `GovernanceEffect` variant today — `Unhandled`, no record.
/// - `Budget`, `Treasury`, `Allocation`, `SurplusAllocation`: already
///   persisted as `AllocationReceipt`; not duplicated here.
/// - `Sdis` variants other than `AppointSteward` / `RemoveSteward`:
///   not yet wired.
///
/// Kept in lockstep with the match in `http::handlers::close_proposal` and
/// with `payload_effect_kind` in `manager.rs`. If that mapping changes,
/// this must change with it.
pub fn record_from_accepted_payload(
    proposal_id: &str,
    domain_id: &str,
    decision_hash: Option<Hash>,
    payload: &icn_governance::ProposalPayload,
    recorded_at: u64,
) -> Option<InstitutionalEffectRecord> {
    use icn_governance::ProposalPayload;

    match payload {
        ProposalPayload::FreezeMember {
            member,
            reason,
            duration_seconds,
        } => {
            let payload_json = serde_json::json!({
                "member": member.to_string(),
                "reason": reason,
                "duration_seconds": duration_seconds,
            });
            Some(InstitutionalEffectRecord::new(
                proposal_id,
                domain_id,
                decision_hash,
                "freeze_member",
                Some(member.to_string()),
                None,
                Some(reason.clone()),
                recorded_at,
                payload_json,
            ))
        }
        ProposalPayload::UnfreezeMember { member, reason } => {
            let payload_json = serde_json::json!({
                "member": member.to_string(),
                "reason": reason,
            });
            Some(InstitutionalEffectRecord::new(
                proposal_id,
                domain_id,
                decision_hash,
                "unfreeze_member",
                Some(member.to_string()),
                None,
                Some(reason.clone()),
                recorded_at,
                payload_json,
            ))
        }
        ProposalPayload::Charter {
            charter_id,
            charter_yaml,
        } => {
            // charter_yaml can be large; store a hash reference, not the body.
            let yaml_len = charter_yaml.len();
            let payload_json = serde_json::json!({
                "charter_id": charter_id,
                "charter_yaml_bytes": yaml_len,
            });
            Some(InstitutionalEffectRecord::new(
                proposal_id,
                domain_id,
                decision_hash,
                "deploy_charter",
                None,
                Some(charter_id.clone()),
                None,
                recorded_at,
                payload_json,
            ))
        }
        ProposalPayload::Sdis {
            proposal: sdis_prop,
        } => match sdis_prop {
            icn_governance::sdis::SdisProposal::AppointSteward {
                candidate,
                bond_amount,
                term_length,
                region,
                ..
            } => {
                let payload_json = serde_json::json!({
                    "candidate": candidate.to_string(),
                    "region": region,
                    "bond_amount": bond_amount,
                    "term_length_seconds": term_length,
                });
                Some(InstitutionalEffectRecord::new(
                    proposal_id,
                    domain_id,
                    decision_hash,
                    "appoint_steward",
                    Some(candidate.to_string()),
                    Some(region.clone()),
                    None,
                    recorded_at,
                    payload_json,
                ))
            }
            icn_governance::sdis::SdisProposal::RemoveSteward {
                steward, reason, ..
            } => {
                let payload_json = serde_json::json!({
                    "steward": steward.to_string(),
                    "reason": reason,
                });
                Some(InstitutionalEffectRecord::new(
                    proposal_id,
                    domain_id,
                    decision_hash,
                    "revoke_steward",
                    Some(steward.to_string()),
                    None,
                    Some(reason.clone()),
                    recorded_at,
                    payload_json,
                ))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Outcome of a canonical acceptance-effect emission attempt.
///
/// - `Emitted { record_id }` — a new record was just written.
/// - `AlreadyEmitted { record_id }` — a record for this
///   (proposal_id, effect_kind) already existed; no write occurred.
/// - `NoEffect` — the payload translates to no structured effect (Unhandled).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcceptanceEmissionOutcome {
    Emitted { record_id: String },
    AlreadyEmitted { record_id: String },
    NoEffect,
}

impl AcceptanceEmissionOutcome {
    /// Record id if one was produced or already existed, else None.
    pub fn record_id(&self) -> Option<&str> {
        match self {
            AcceptanceEmissionOutcome::Emitted { record_id }
            | AcceptanceEmissionOutcome::AlreadyEmitted { record_id } => Some(record_id),
            AcceptanceEmissionOutcome::NoEffect => None,
        }
    }
}

/// Prefix of the error a [`GovernanceReceiptBackend`] returns from
/// `put_institutional_effect` when a record with the same semantic identity,
/// `(proposal_id, effect_kind)`, is already stored under a different
/// `record_id`. A backend that enforces identity atomically (the production
/// receipt store does) reports a lost race this way; [`emit_accepted_effect`]
/// turns it into [`AcceptanceEmissionOutcome::AlreadyEmitted`].
pub const INSTITUTIONAL_EFFECT_IDENTITY_TAKEN: &str =
    "institutional effect already recorded for this (proposal_id, effect_kind)";

/// Canonical institutional-effect emission for an accepted proposal.
///
/// This is the ONE code path where the translation
/// `ProposalPayload → InstitutionalEffectRecord` is turned into a durable
/// artifact. Called from both:
///
/// - the HTTP `close_proposal` handler (standalone or actor-backed normal
///   close) through `GovernanceManager::apply_acceptance_effects`;
/// - the actor's `CloseProposal::Accept` and `ForceCloseProposal::Accept`
///   branches (when the actor has been given a receipt store).
///
/// Idempotent: if a record for `(proposal_id, effect_kind)` already exists,
/// returns `AlreadyEmitted` and does NOT write again. This is what lets
/// the HTTP and actor paths both call through without duplicating records,
/// and lets the same acceptance be re-handled (e.g. on retry) safely.
///
/// Caller contract: only invoke after the proposal has been recorded as
/// accepted and after any governance decision receipt has been stored
/// (so `decision_hash` can be non-None and bind into the INV-5 chain).
pub fn emit_accepted_effect(
    backend: &dyn GovernanceReceiptBackend,
    proposal_id: &str,
    domain_id: &str,
    decision_hash: Option<Hash>,
    payload: &icn_governance::ProposalPayload,
    now: u64,
) -> Result<AcceptanceEmissionOutcome, String> {
    let Some(record) =
        record_from_accepted_payload(proposal_id, domain_id, decision_hash, payload, now)
    else {
        return Ok(AcceptanceEmissionOutcome::NoEffect);
    };

    // Dedup: same (proposal_id, effect_kind) keyspace.
    let existing = backend.list_institutional_effects_by_proposal(proposal_id)?;
    if let Some(prior) = existing
        .iter()
        .find(|r| r.effect_kind == record.effect_kind)
    {
        return Ok(AcceptanceEmissionOutcome::AlreadyEmitted {
            record_id: prior.record_id.clone(),
        });
    }

    let record_id = record.record_id.clone();
    match backend.put_institutional_effect(&record) {
        Ok(()) => Ok(AcceptanceEmissionOutcome::Emitted { record_id }),
        // A concurrent emitter stored the same effect between the check above
        // and this write. The backend refused the duplicate atomically; report
        // the record that won.
        Err(e) if e.starts_with(INSTITUTIONAL_EFFECT_IDENTITY_TAKEN) => {
            let winner = backend
                .list_institutional_effects_by_proposal(proposal_id)?
                .into_iter()
                .find(|r| r.effect_kind == record.effect_kind)
                .ok_or_else(|| {
                    format!("{e}; but no stored record of that identity could be listed")
                })?;
            Ok(AcceptanceEmissionOutcome::AlreadyEmitted {
                record_id: winner.record_id,
            })
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use icn_governance::ProposalPayload;
    use icn_identity::Did;

    fn did(seed: u8) -> Did {
        Did::from_anchor_id(&[seed; 32])
    }

    #[test]
    fn text_payload_produces_no_record() {
        let r = record_from_accepted_payload(
            "p1",
            "d",
            None,
            &ProposalPayload::Text { body: "hi".into() },
            123,
        );
        assert!(r.is_none(), "Text is Unhandled → no record");
    }

    #[test]
    fn budget_payload_produces_no_record() {
        let r = record_from_accepted_payload(
            "p1",
            "d",
            None,
            &ProposalPayload::Budget {
                amount: 1,
                currency: "HOURS".into(),
                recipient: did(1),
                purpose: "x".into(),
            },
            123,
        );
        assert!(
            r.is_none(),
            "Budget already has AllocationReceipt — no duplicate institutional record",
        );
    }

    #[test]
    fn freeze_member_populates_typed_fields_and_payload() {
        let target = did(7);
        let r = record_from_accepted_payload(
            "prop-1",
            "coop-a",
            None,
            &ProposalPayload::FreezeMember {
                member: target.clone(),
                reason: "bad behavior".into(),
                duration_seconds: Some(3600),
            },
            1000,
        )
        .expect("FreezeMember must produce a record");

        assert_eq!(r.proposal_id, "prop-1");
        assert_eq!(r.domain_id, "coop-a");
        assert_eq!(r.effect_kind, "freeze_member");
        assert_eq!(r.target_did.as_deref(), Some(target.to_string().as_str()));
        assert_eq!(r.reason.as_deref(), Some("bad behavior"));
        assert_eq!(r.recorded_at, 1000);
        assert_eq!(r.payload["duration_seconds"], 3600);
        assert_eq!(r.payload["reason"], "bad behavior");
    }

    #[test]
    fn deploy_charter_stores_charter_id_as_target_ref_not_yaml_body() {
        let r = record_from_accepted_payload(
            "prop-c",
            "coop-a",
            None,
            &ProposalPayload::Charter {
                charter_id: "charter-v1".into(),
                charter_yaml: "some: large yaml body".into(),
            },
            1000,
        )
        .expect("Charter must produce a record");

        assert_eq!(r.effect_kind, "deploy_charter");
        assert_eq!(r.target_ref.as_deref(), Some("charter-v1"));
        assert!(r.target_did.is_none());
        // Body is NOT duplicated — only a length reference is kept.
        assert!(r.payload.get("charter_yaml").is_none());
        assert_eq!(r.payload["charter_yaml_bytes"], 21);
    }

    // ------------------------------------------------------------------
    // emit_accepted_effect — canonical helper tests
    //
    // Proves the dedup contract that makes the unified canonical path
    // safe to call from BOTH the HTTP handler and the actor's
    // ForceCloseProposal / CloseProposal accept branches.
    // ------------------------------------------------------------------

    use crate::receipt_backend::GovernanceReceiptBackend;
    use std::sync::Mutex;

    struct MemoryBackend {
        effects: Mutex<Vec<InstitutionalEffectRecord>>,
    }

    impl MemoryBackend {
        fn new() -> Self {
            Self {
                effects: Mutex::new(vec![]),
            }
        }
    }

    impl GovernanceReceiptBackend for MemoryBackend {
        fn put_governance(
            &self,
            _: &icn_governance::GovernanceDecisionReceipt,
        ) -> Result<(), String> {
            Ok(())
        }
        fn get_governance_by_proposal(
            &self,
            _: &str,
        ) -> Result<Option<icn_governance::GovernanceDecisionReceipt>, String> {
            Ok(None)
        }

        fn get_governance_by_proposal_strict(
            &self,
            proposal_id: &str,
        ) -> Result<Option<icn_governance::GovernanceDecisionReceipt>, String> {
            // No persistent index to damage: the strict read is the lenient read.
            self.get_governance_by_proposal(proposal_id)
        }
        fn put_allocation(
            &self,
            _: &icn_kernel_api::AllocationReceipt,
        ) -> Result<icn_kernel_api::Hash, String> {
            Ok([0u8; 32])
        }
        fn get_governance_by_decision(
            &self,
            _: &icn_kernel_api::Hash,
        ) -> Result<Option<icn_governance::GovernanceDecisionReceipt>, String> {
            Ok(None)
        }
        fn list_allocations_by_decision(
            &self,
            _: &icn_kernel_api::Hash,
        ) -> Result<Vec<icn_kernel_api::AllocationReceipt>, String> {
            Ok(vec![])
        }
        fn put_institutional_effect(
            &self,
            record: &InstitutionalEffectRecord,
        ) -> Result<(), String> {
            self.effects.lock().unwrap().push(record.clone());
            Ok(())
        }
        fn list_institutional_effects_by_proposal(
            &self,
            proposal_id: &str,
        ) -> Result<Vec<InstitutionalEffectRecord>, String> {
            Ok(self
                .effects
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r.proposal_id == proposal_id)
                .cloned()
                .collect())
        }
    }

    /// Models a lost race deterministically: the emitter's dedup read sees no
    /// record, a concurrent emitter's record then lands, and the emitter's own
    /// write is refused by the backend's identity check.
    struct RacingBackend {
        inner: MemoryBackend,
        lists: std::sync::atomic::AtomicUsize,
        refusal: String,
        winner_listable: bool,
    }

    impl GovernanceReceiptBackend for RacingBackend {
        fn put_governance(
            &self,
            r: &icn_governance::GovernanceDecisionReceipt,
        ) -> Result<(), String> {
            self.inner.put_governance(r)
        }
        fn get_governance_by_proposal(
            &self,
            p: &str,
        ) -> Result<Option<icn_governance::GovernanceDecisionReceipt>, String> {
            self.inner.get_governance_by_proposal(p)
        }
        fn get_governance_by_proposal_strict(
            &self,
            p: &str,
        ) -> Result<Option<icn_governance::GovernanceDecisionReceipt>, String> {
            // A wrapper forwards the strict read, never its own lenient one.
            self.inner.get_governance_by_proposal_strict(p)
        }
        fn put_allocation(
            &self,
            a: &icn_kernel_api::AllocationReceipt,
        ) -> Result<icn_kernel_api::Hash, String> {
            self.inner.put_allocation(a)
        }
        fn get_governance_by_decision(
            &self,
            h: &icn_kernel_api::Hash,
        ) -> Result<Option<icn_governance::GovernanceDecisionReceipt>, String> {
            self.inner.get_governance_by_decision(h)
        }
        fn list_allocations_by_decision(
            &self,
            h: &icn_kernel_api::Hash,
        ) -> Result<Vec<icn_kernel_api::AllocationReceipt>, String> {
            self.inner.list_allocations_by_decision(h)
        }
        fn put_institutional_effect(&self, r: &InstitutionalEffectRecord) -> Result<(), String> {
            // The concurrent winner lands first, under its own record id.
            let mut winner = r.clone();
            winner.record_id = "winner".into();
            if self.winner_listable {
                self.inner.put_institutional_effect(&winner)?;
            }
            Err(self.refusal.clone())
        }
        fn list_institutional_effects_by_proposal(
            &self,
            p: &str,
        ) -> Result<Vec<InstitutionalEffectRecord>, String> {
            let n = self.lists.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                return Ok(vec![]); // the stale pre-race view
            }
            self.inner.list_institutional_effects_by_proposal(p)
        }
    }

    fn racing(refusal: &str, winner_listable: bool) -> RacingBackend {
        RacingBackend {
            inner: MemoryBackend::new(),
            lists: std::sync::atomic::AtomicUsize::new(0),
            refusal: refusal.into(),
            winner_listable,
        }
    }

    #[test]
    fn a_lost_emission_race_reports_the_winner_and_writes_nothing() {
        let backend = racing(
            &format!("{INSTITUTIONAL_EFFECT_IDENTITY_TAKEN}: already recorded as 'winner'"),
            true,
        );
        let outcome =
            emit_accepted_effect(&backend, "p1", "coop", None, &freeze_payload(), 100).unwrap();
        assert!(
            matches!(&outcome, AcceptanceEmissionOutcome::AlreadyEmitted { record_id } if record_id == "winner"),
            "{outcome:?}"
        );
        assert_eq!(backend.inner.effects.lock().unwrap().len(), 1);
    }

    #[test]
    fn any_other_backend_error_is_propagated_not_reported_as_emitted() {
        let backend = racing("disk on fire", true);
        let err =
            emit_accepted_effect(&backend, "p1", "coop", None, &freeze_payload(), 100).unwrap_err();
        assert_eq!(err, "disk on fire");
    }

    #[test]
    fn an_identity_refusal_without_a_listable_winner_is_an_error() {
        let backend = racing(INSTITUTIONAL_EFFECT_IDENTITY_TAKEN, false);
        let err =
            emit_accepted_effect(&backend, "p1", "coop", None, &freeze_payload(), 100).unwrap_err();
        assert!(err.contains("no stored record of that identity"), "{err}");
    }

    fn freeze_payload() -> ProposalPayload {
        ProposalPayload::FreezeMember {
            member: did(7),
            reason: "audit".into(),
            duration_seconds: None,
        }
    }

    #[test]
    fn emit_accepted_effect_writes_on_first_call() {
        let backend = MemoryBackend::new();
        let outcome = emit_accepted_effect(&backend, "p1", "coop-a", None, &freeze_payload(), 100)
            .expect("emit must not error");
        match outcome {
            AcceptanceEmissionOutcome::Emitted { record_id } => assert!(!record_id.is_empty()),
            other => panic!("expected Emitted, got {other:?}"),
        }
        assert_eq!(backend.effects.lock().unwrap().len(), 1);
    }

    #[test]
    fn emit_accepted_effect_dedups_by_effect_kind() {
        let backend = MemoryBackend::new();
        let a = emit_accepted_effect(&backend, "p1", "coop", None, &freeze_payload(), 100).unwrap();
        let first_id = a.record_id().unwrap().to_string();

        // Same proposal + same effect_kind → AlreadyEmitted, no new record.
        let b = emit_accepted_effect(&backend, "p1", "coop", None, &freeze_payload(), 200).unwrap();
        match b {
            AcceptanceEmissionOutcome::AlreadyEmitted { record_id } => {
                assert_eq!(record_id, first_id);
            }
            other => panic!("expected AlreadyEmitted, got {other:?}"),
        }
        assert_eq!(backend.effects.lock().unwrap().len(), 1);
    }

    #[test]
    fn emit_accepted_effect_distinct_effect_kinds_coexist_on_same_proposal() {
        // Pathological case: if the same proposal could ever yield two
        // different effect_kinds (future payloads), dedup is scoped to
        // effect_kind not proposal_id, so both records are preserved.
        let backend = MemoryBackend::new();
        emit_accepted_effect(&backend, "p1", "coop", None, &freeze_payload(), 10).unwrap();
        let unfreeze = ProposalPayload::UnfreezeMember {
            member: did(7),
            reason: "resolved".into(),
        };
        emit_accepted_effect(&backend, "p1", "coop", None, &unfreeze, 20).unwrap();
        let stored = backend
            .list_institutional_effects_by_proposal("p1")
            .unwrap();
        assert_eq!(stored.len(), 2);
    }

    #[test]
    fn emit_accepted_effect_text_payload_is_no_effect() {
        let backend = MemoryBackend::new();
        let outcome = emit_accepted_effect(
            &backend,
            "p1",
            "coop",
            None,
            &ProposalPayload::Text { body: "x".into() },
            10,
        )
        .unwrap();
        assert_eq!(outcome, AcceptanceEmissionOutcome::NoEffect);
        assert!(backend.effects.lock().unwrap().is_empty());
    }
}
