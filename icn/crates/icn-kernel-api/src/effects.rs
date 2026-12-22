//! Kernel-safe effect types for governance execution.
//!
//! These types contain ONLY primitive data (IDs, hashes, amounts, DIDs)
//! and NO domain-specific types from governance, trust, or other apps.
//!
//! The governance app translates domain-specific proposal payloads into
//! these kernel-safe effects. The kernel executes effects without needing
//! to understand domain semantics.
//!
//! # Architecture
//!
//! ```text
//! [Governance App]                    [Kernel]
//!      |                                  |
//! ProposalPayload                         |
//!      |                                  |
//!      v                                  |
//! translate() ─────> KernelEffect ─────> execute()
//!      |                                  |
//! (understands                     (only sees IDs,
//!  domain types)                    hashes, amounts)
//! ```

use serde::{Deserialize, Serialize};

/// Aggregate enum for all kernel-safe effects
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum KernelEffect {
    /// Treasury-related effects
    Treasury(TreasuryEffect),
    /// Membership-related effects
    Membership(MembershipEffect),
    /// Protocol parameter effects
    Protocol(ProtocolEffect),
    /// Governance control effects (veto, force close)
    Control(ControlEffect),
    /// Federation effects
    Federation(FederationEffect),
    /// Dispute resolution effects
    Dispute(DisputeEffect),
    /// Resource access effects
    Resource(ResourceEffect),
    /// SDIS effects
    Sdis(SdisEffect),
    /// No-op effect (e.g., for text proposals)
    NoOp { reason: String },
}

// =============================================================================
// Treasury Effects
// =============================================================================

/// Treasury-related effects
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum TreasuryEffect {
    /// Create a budget allocation
    CreateBudget {
        treasury_did: String,
        budget_id: String,
        total_amount: i64,
        currency: String,
        name: String,
        validity_start: u64,
        validity_end: u64,
        /// Links back to governance decision receipt
        decision_receipt_id: String,
        /// Canonical content hash for verification
        decision_hash: String,
    },
    /// Spend from treasury to recipient
    Spend {
        treasury_did: String,
        recipient_did: String,
        amount: i64,
        currency: String,
        memo: String,
        /// Optional budget to charge this spend against.
        /// When present, the executor enforces the budget limit
        /// before submitting the ledger entry.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        budget_id: Option<String>,
        /// Expected treasury nonce provided by the policy layer for spend ordering.
        ///
        /// The translator/wiring passes this value through without reading ledger
        /// state. The ledger boundary enforces it against stored nonce before append.
        /// Mismatch rejects stale/out-of-order spends deterministically.
        #[serde(default)]
        expected_nonce: u64,
        /// Links back to governance decision receipt
        decision_receipt_id: String,
        /// Canonical content hash for verification
        decision_hash: String,
    },
    /// Allocate funds to a budget category
    Allocate {
        treasury_did: String,
        budget_id: String,
        /// DID of the member or entity receiving this allocation.
        /// Empty string indicates a general budget reservation without a specific recipient.
        /// Carried as audit metadata; does NOT change the budget-liability ledger routing key.
        #[serde(default)]
        recipient_did: String,
        amount: i64,
        currency: String,
        /// Governance decision hash used as idempotency key by the treasury executor.
        /// Empty string (default) causes the executor to defer this effect until a
        /// decision hash is available — preserving backward compat with older serialized effects.
        #[serde(default)]
        decision_hash: String,
    },
    /// Transfer between accounts
    Transfer {
        from_did: String,
        to_did: String,
        amount: i64,
        currency: String,
        memo: String,
        /// Governance decision hash used as idempotency key by the treasury executor.
        /// Empty string (default) causes the executor to defer this effect until a
        /// decision hash is available — preserving backward compat with older serialized effects.
        #[serde(default)]
        decision_hash: String,
    },
    /// Surplus distribution to members
    DistributeSurplus {
        treasury_did: String,
        total_amount: i64,
        currency: String,
        /// List of (member_did, share_amount) pairs
        distributions: Vec<(String, i64)>,
        /// Governance decision receipt (pilot provenance; default for older serialized effects).
        #[serde(default)]
        decision_receipt_id: String,
        /// Canonical decision hash (pilot provenance; default for older serialized effects).
        #[serde(default)]
        decision_hash: String,
    },
    /// Share redemption payout
    RedeemShares {
        treasury_did: String,
        member_did: String,
        share_count: u64,
        payout_amount: i64,
        currency: String,
        /// Governance decision hash for provenance tracking and idempotency.
        decision_hash: String,
    },
    /// Bond issuance
    IssueBond {
        treasury_did: String,
        bond_id: String,
        principal: i64,
        interest_rate_bps: u32,
        maturity_date: u64,
        currency: String,
        /// Governance decision hash for provenance tracking and idempotency.
        decision_hash: String,
    },
    /// Release an escrow — governance decided, now move the money.
    ///
    /// The escrow store provides domain-level idempotency: even if the
    /// decision-level executor replays this effect, the escrow record's
    /// `release_decision_hash` prevents double-disbursement.
    ReleaseEscrow {
        /// The escrow being released.
        escrow_id: String,
        /// Treasury funding the escrow (debit side).
        treasury_did: String,
        /// Beneficiary receiving funds (credit side).
        beneficiary_did: String,
        /// Amount to release.
        amount: i64,
        /// Currency / asset type.
        currency: String,
        /// Links back to governance decision receipt.
        decision_receipt_id: String,
        /// Canonical content hash for verification + idempotency.
        decision_hash: String,
    },
}

// =============================================================================
// Membership Effects
// =============================================================================

/// Membership-related effects
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum MembershipEffect {
    /// Add a new member
    AddMember {
        entity_id: String,
        member_did: String,
        role: String,
        tier: String,
        /// Canonical content hash of the governance decision payload.
        /// Carried here so executors can store it as verifiable provenance
        /// without recomputing from the receipt_id string.
        #[serde(default)]
        decision_hash: String,
        /// Decision-carried effective time (Unix seconds) used for the durable
        /// `joined_at` timestamp, so nodes replaying the same governance decision
        /// persist identical records instead of each stamping local wall-clock
        /// (issue #2286). Sourced from `ProposalAccepted.decided_at`.
        ///
        /// `Option` + `#[serde(default)]` for compatibility: effects serialized
        /// before this field decode as `None` (a legacy, non-convergent path that
        /// falls back to local time) rather than fabricating epoch-zero protocol
        /// time. New governance decisions always carry `Some(decided_at)`.
        #[serde(default)]
        effective_at: Option<u64>,
    },
    /// Remove a member
    RemoveMember {
        entity_id: String,
        member_did: String,
        reason: String,
        /// Canonical content hash of the governance decision payload.
        #[serde(default)]
        decision_hash: String,
        /// Decision-carried effective time (Unix seconds) for the durable
        /// `removed_at` timestamp. See `AddMember::effective_at` (#2286).
        #[serde(default)]
        effective_at: Option<u64>,
    },
    /// Change member role/tier
    UpdateMember {
        entity_id: String,
        member_did: String,
        new_role: Option<String>,
        new_tier: Option<String>,
    },
    /// Freeze member (suspend rights)
    FreezeMember {
        entity_id: String,
        member_did: String,
        reason: String,
        duration_secs: Option<u64>,
        /// Canonical content hash of the governance decision payload.
        #[serde(default)]
        decision_hash: String,
        /// Decision-carried effective time (Unix seconds) for the durable
        /// `frozen_at` timestamp; `freeze_expires_at = effective_at + duration_secs`.
        /// See `AddMember::effective_at` (#2286).
        #[serde(default)]
        effective_at: Option<u64>,
    },
    /// Unfreeze member (restore rights)
    UnfreezeMember {
        entity_id: String,
        member_did: String,
        /// Canonical content hash of the governance decision payload.
        #[serde(default)]
        decision_hash: String,
        /// Decision-carried effective time (Unix seconds) for the durable
        /// `unfrozen_at` timestamp. See `AddMember::effective_at` (#2286).
        #[serde(default)]
        effective_at: Option<u64>,
    },
}

// =============================================================================
// Protocol Effects
// =============================================================================

/// Protocol parameter effects
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change_type", rename_all = "snake_case")]
pub enum ProtocolEffect {
    /// Change a protocol parameter
    SetParameter {
        parameter_name: String,
        old_value_hash: String,
        new_value_json: String,
        effective_at: u64,
    },
    /// Apply protocol upgrade
    Upgrade {
        version: String,
        upgrade_hash: String,
        activation_height: u64,
    },
    /// Update scheduling policy
    SetSchedulingPolicy {
        coop_id: String,
        policy_hash: String,
        policy_json: String,
    },
    /// Update governance config
    SetGovernanceConfig {
        domain_id: String,
        config_hash: String,
        config_json: String,
    },
}

// =============================================================================
// Control Effects
// =============================================================================

/// Governance control effects
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "control_type", rename_all = "snake_case")]
pub enum ControlEffect {
    /// Veto a pending proposal
    VetoProposal {
        target_proposal_id: String,
        veto_reason: String,
    },
    /// Force close a proposal
    ForceCloseProposal {
        target_proposal_id: String,
        close_reason: String,
    },
    /// Text proposal (informational, no state change)
    TextResolution { resolution_hash: String },
}

// =============================================================================
// Federation Effects
// =============================================================================

/// Federation-related effects
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "federation_action", rename_all = "snake_case")]
pub enum FederationEffect {
    /// Join a federation
    JoinFederation {
        coop_did: String,
        federation_id: String,
    },
    /// Leave a federation
    LeaveFederation {
        coop_did: String,
        federation_id: String,
    },
    /// Establish clearing agreement
    EstablishClearing {
        coop_a_did: String,
        coop_b_did: String,
        agreement_hash: String,
        /// Settlement interval: "daily", "weekly", "monthly", or "manual".
        /// When absent, the executor uses its default (weekly).
        /// ADR 0013 Step 3a: terms propagation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        settlement_interval: Option<String>,
        /// Maximum allowed imbalance before forced settlement.
        /// When absent, the executor uses its default (10000).
        /// ADR 0013 Step 3a: terms propagation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_imbalance: Option<i64>,
        /// Reference to the direct-management agreement this governance agreement
        /// is derived from. Present only when this is a ratified re-instantiation
        /// of an existing direct-management agreement (ADR 0013 Model B).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_agreement_id: Option<String>,
    },
    /// Vouch for another cooperative
    VouchForCoop {
        voucher_did: String,
        vouchee_did: String,
        attestation_hash: String,
    },
    /// Trigger settlement for an established bilateral clearing agreement.
    /// Nets all confirmed cross-coop transfers and emits a ledger transfer
    /// entry for the net position.  The agreement_id references an agreement
    /// previously established via EstablishClearing.
    SettleClearing {
        agreement_id: String,
        currency: String,
        /// Governance provenance — empty string for legacy/backwards compat.
        #[serde(default)]
        decision_receipt_id: String,
        /// Canonical decision hash for audit trail.
        #[serde(default)]
        decision_hash: String,
    },
    /// Terminate an existing bilateral clearing agreement.
    ///
    /// Removes the agreement and all position tracking.  Initiated by one
    /// cooperative against its current clearing partner.
    TerminateClearing {
        /// The cooperative initiating termination (DID or cooperative ID).
        initiating_coop_did: String,
        /// The partner cooperative whose clearing agreement is being terminated.
        partner_coop_did: String,
        /// Human-readable reason for audit trail.
        reason: String,
        /// Canonical hash of the governance decision authorizing this
        /// termination, bound into the operation's provenance hash for audit.
        /// Empty string for legacy/backwards-compatible serialized effects.
        #[serde(default)]
        decision_hash: String,
    },
    /// Revoke a previously-issued vouch for another cooperative.
    ///
    /// Removes the trust attestation from the registry, reducing the target's
    /// federated trust score.
    RevokeVouch {
        /// The cooperative revoking its vouch (DID or cooperative ID).
        revoker_did: String,
        /// The cooperative whose vouch is being revoked.
        target_coop_did: String,
        /// Human-readable reason for audit trail.
        reason: String,
        /// Canonical hash of the governance decision authorizing this
        /// revocation, bound into the operation's provenance hash for audit.
        /// Empty string for legacy/backwards-compatible serialized effects.
        #[serde(default)]
        decision_hash: String,
    },
}

// =============================================================================
// Dispute Effects (for completeness)
// =============================================================================

/// Dispute resolution effects
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "dispute_action", rename_all = "snake_case")]
pub enum DisputeEffect {
    /// Resolve a dispute
    ResolveDispute {
        dispute_id: String,
        resolution_hash: String,
        compensations: Vec<(String, i64, String)>, // (did, amount, currency)
    },
    /// Rollback ledger entries
    RollbackLedger {
        entry_ids: Vec<String>,
        rollback_reason: String,
        authorized_by: String,
    },
}

// =============================================================================
// Resource Effects
// =============================================================================

/// Resource access effects
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "resource_action", rename_all = "snake_case")]
pub enum ResourceEffect {
    /// Grant resource access
    GrantAccess {
        grantee_did: String,
        resource_type: String,
        access_model_hash: String,
    },
    /// Revoke resource access
    RevokeAccess {
        grantee_did: String,
        resource_type: String,
    },
}

// =============================================================================
// SDIS Effects
// =============================================================================

/// SDIS (Sovereign Digital Identity System) effects
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "sdis_action", rename_all = "snake_case")]
pub enum SdisEffect {
    /// Approve steward for enrollment ceremonies
    ApproveSteward {
        steward_did: String,
        /// Domain / jurisdiction that approved the appointment (governance domain_id)
        jurisdiction_id: String,
        /// Steward term length in seconds
        term_length_seconds: i64,
        /// Bond posted by the steward candidate
        bond_amount: i64,
        /// Geographic region the steward will serve (optional)
        region: Option<String>,
        /// Proposal receipt ID for governance audit linkage
        proposal_id: String,
        capabilities_hash: String,
    },
    /// Revoke steward status
    RevokeSteward { steward_did: String, reason: String },
    /// Reconfirm an existing steward for a new term.
    ///
    /// On acceptance the steward's `term_end` is extended to `new_term_end`.
    /// This is a governance-ratified extension, not a unilateral admin action.
    ReconfirmSteward {
        steward_did: String,
        /// New term-end timestamp (Unix seconds). Must be ≥ current `term_end`.
        new_term_end: u64,
        /// Proposal receipt ID for audit linkage.
        proposal_id: String,
    },
    /// Reinstate a suspended steward.
    ///
    /// If the steward was suspended, their status is restored to active.
    /// If they were not suspended, this is a no-op (idempotent).
    ReinstateSteward {
        steward_did: String,
        /// Proposal receipt ID for audit linkage.
        proposal_id: String,
    },
    /// Suspend a steward.
    ///
    /// The steward's status is changed to `Suspended { reason }`.
    ///
    /// # Duration semantics
    ///
    /// `duration_seconds` is preserved from the governance proposal for audit
    /// context and traceability. `CommonsHandle` stores only the reason string
    /// (`StewardStatus::Suspended { reason }`) — timed auto-reinstatement is not
    /// yet enforced. Manual `ReinstateSteward` is required to restore active status.
    SuspendSteward {
        steward_did: String,
        reason: String,
        /// Advisory duration from the governance proposal (not enforced by CommonsHandle).
        duration_seconds: u64,
        /// Proposal receipt ID for audit linkage.
        proposal_id: String,
    },
    /// Slash a steward's bond as a governance-ratified sanction.
    ///
    /// Deducts `bond_slash_amount` from the steward's on-chain bond.
    /// Also suspends the steward when `suspend_reason` is non-empty.
    ///
    /// `bond_slash_amount` must be > 0. A zero-value monetary sanction is
    /// refused and classified as not executed; it never stands in for a
    /// suspension, which is expressed with [`SdisEffect::SuspendSteward`].
    SanctionSteward {
        steward_did: String,
        /// Amount to slash from bond (governance credits). Must be > 0.
        bond_slash_amount: u64,
        /// If non-empty, also suspend with this reason after slashing.
        suspend_reason: String,
        /// Human-readable penalty rationale for audit trail.
        reason: String,
        /// Proposal receipt ID for audit linkage.
        proposal_id: String,
    },
}

// =============================================================================
// Execution Result
// =============================================================================

/// Explicit outcome semantics for a kernel-dispatched effect.
///
/// Kernel-neutral: describes the **structural** result of an effect
/// (whether durable state changed, fully or partially) without referring to
/// any domain concept. Orthogonal to the boolean `success` / `not_executed`
/// flags, which were insufficient to distinguish four real-world cases:
///
/// - [`Applied`](Self::Applied): execution committed the intended durable
///   change.
/// - [`NoOp`](Self::NoOp): the target was already in the desired state and
///   the executing service intentionally made no change. `state_change_hash`
///   should be `None`.
/// - [`Partial`](Self::Partial): a multi-step effect committed some durable
///   changes but a later step failed. Attribution (`receipt_ref`,
///   `state_change_hash`) must remain populated — the change really happened.
/// - [`Failed`](Self::Failed): hard failure with no durable mutation.
///
/// Additive on the wire: legacy readers that don't know this field receive
/// `None` (see [`EffectResult::outcome`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectOutcome {
    Applied,
    NoOp,
    Partial,
    Failed,
}

impl EffectOutcome {
    /// Short lowercase label for logs / audit rows. Matches serde repr.
    #[inline]
    pub fn as_str(self) -> &'static str {
        match self {
            EffectOutcome::Applied => "applied",
            EffectOutcome::NoOp => "no_op",
            EffectOutcome::Partial => "partial",
            EffectOutcome::Failed => "failed",
        }
    }
}

/// Result of executing a kernel effect
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectResult {
    /// The effect that was executed
    pub effect_id: String,
    /// Whether execution succeeded
    pub success: bool,
    /// Human-readable outcome message
    pub message: String,
    /// Optional hash of state change (for audit)
    pub state_change_hash: Option<String>,
    /// Optional ledger entry id produced by this effect.
    ///
    /// Present for treasury effects that append a journal entry.
    #[serde(default)]
    pub ledger_entry_id: Option<String>,
    /// True when the effect was not applied by design (NoOp, deferred handoff, etc.).
    ///
    /// When set, [`success`](Self::success) is false and this is **not** a retryable
    /// execution failure at the decision level.
    #[serde(default)]
    pub not_executed: bool,
    /// Opaque downstream identifier produced by the executing service, if any.
    ///
    /// Kernel-neutral: the kernel treats this as an opaque string — a content-addressed
    /// record id, a ledger row handle, or whatever the executing service layer returned.
    /// Populated by service implementations that have a real downstream handle to
    /// expose (e.g. `SdisServiceImpl::appoint_steward` publishes the commons
    /// `StewardId::to_hex()`). Left `None` when no such identifier exists
    /// (failure paths, NoOp, effects whose services don't mint a handle).
    ///
    /// This field is what `GovernanceDispatchEvidenceSink` writes into
    /// `EffectDispatchEvidence.receipt_ref`, so a richer service layer produces
    /// a richer durable audit trail without any app-layer types crossing the
    /// kernel boundary.
    #[serde(default)]
    pub receipt_ref: Option<String>,
    /// Explicit structural outcome class — see [`EffectOutcome`].
    ///
    /// Populated by service layers that know which class applies. `None` is
    /// intentionally distinct from [`EffectOutcome::Applied`] so legacy or
    /// unclassified rows are visibly unclassified rather than silently
    /// misclassified. Complements — does not replace — `success`,
    /// `not_executed`, `state_change_hash`, and `receipt_ref`.
    #[serde(default)]
    pub outcome: Option<EffectOutcome>,
}

impl EffectResult {
    /// Retryable / hard failure at the effect row: execution did not succeed and this row is
    /// **not** classified as structurally non-executable (`not_executed`).
    #[inline]
    pub fn is_hard_failure(&self) -> bool {
        !self.success && !self.not_executed
    }

    /// Structural non-execution (NoOp, deferred treasury handoff, etc.): not a hard failure.
    #[inline]
    pub fn is_structurally_not_executed(&self) -> bool {
        self.not_executed
    }

    /// Debug-only contract: `success` and `not_executed` are mutually exclusive; `not_executed`
    /// rows must not carry attributed ledger or state-change side channels.
    #[inline]
    pub fn debug_assert_semantic_invariants(&self) {
        debug_assert!(
            !(self.success && self.not_executed),
            "EffectResult: success and not_executed are mutually exclusive (effect_id={})",
            self.effect_id
        );
        if self.not_executed {
            debug_assert!(
                self.ledger_entry_id.is_none(),
                "EffectResult: not_executed rows must not set ledger_entry_id (effect_id={})",
                self.effect_id
            );
            debug_assert!(
                self.state_change_hash.is_none(),
                "EffectResult: not_executed rows must not set state_change_hash (effect_id={})",
                self.effect_id
            );
            debug_assert!(
                self.receipt_ref.is_none(),
                "EffectResult: not_executed rows must not set receipt_ref (effect_id={})",
                self.effect_id
            );
        }
    }
}

// =============================================================================
// Dispatch Evidence Sink
// =============================================================================

/// Map a kernel effect variant to a stable lowercase subsystem label.
///
/// This is a **purely lexical** mapping over the kernel-neutral enum shape —
/// it does not interpret domain semantics, does not read storage, and does
/// not depend on any app crate. The label is the same one app-side
/// evidence writers already key on (e.g. `"sdis"`, `"treasury"`).
///
/// Used by [`DispatchEvidenceSink`] implementers that need a subsystem
/// tag without matching on every variant themselves.
pub fn kernel_effect_subsystem(effect: &KernelEffect) -> &'static str {
    match effect {
        KernelEffect::Treasury(_) => "treasury",
        KernelEffect::Membership(_) => "membership",
        KernelEffect::Protocol(_) => "protocol",
        KernelEffect::Control(_) => "control",
        KernelEffect::Federation(_) => "federation",
        KernelEffect::Dispute(_) => "dispute",
        KernelEffect::Resource(_) => "resource",
        KernelEffect::Sdis(_) => "sdis",
        KernelEffect::NoOp { .. } => "noop",
    }
}

/// Kernel-neutral sink for durable dispatch evidence.
///
/// After a `DecisionExecutor` finishes executing the effects for an
/// accepted proposal, it invokes this sink with the original effects and
/// their corresponding [`EffectResult`]s. An app-layer implementer can
/// then persist evidence linking each effect's outcome back to the
/// emitted institutional record.
///
/// The kernel does not know:
/// - how the sink persists evidence
/// - which app-layer record an effect maps to
/// - what "success" means beyond the boolean on [`EffectResult`]
///
/// The sink is invoked **best-effort** — any panic or error is the sink's
/// own responsibility to contain; the kernel does not retry.
///
/// # Ordering contract
///
/// `effects[i]` corresponds to `results[i]` by index. Implementers
/// relying on this pairing must tolerate `effects.len() != results.len()`
/// defensively (e.g. when the executor short-circuits), in which case
/// only the shorter prefix is guaranteed aligned.
pub trait DispatchEvidenceSink: Send + Sync {
    /// Record dispatch evidence for a completed batch of effects.
    ///
    /// `decision_receipt_id` is the opaque app-layer identifier for the
    /// governance decision whose acceptance produced these effects. The
    /// kernel treats it as an opaque string — the app that owns its
    /// format is also the one that parses it (e.g. to recover a proposal
    /// id for its own storage keys).
    ///
    /// `recorded_at` is the Unix-seconds timestamp the kernel observed
    /// at dispatch completion; the app layer uses it directly rather
    /// than re-reading the clock so that tests can be deterministic.
    fn record_effects(
        &self,
        decision_receipt_id: &str,
        effects: &[KernelEffect],
        results: &[EffectResult],
        recorded_at: u64,
    );
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminate_clearing_deserializes_legacy_record_without_decision_hash() {
        // Pre-fix serialized effects carry no `decision_hash`. `#[serde(default)]`
        // must let them deserialize to an empty hash (load-bearing for the
        // federated two-node pilot, which serde-round-trips FederationEffect).
        let legacy = r#"{
            "federation_action": "terminate_clearing",
            "initiating_coop_did": "coop-alpha",
            "partner_coop_did": "coop-beta",
            "reason": "persistent imbalance"
        }"#;
        let effect: FederationEffect = serde_json::from_str(legacy).unwrap();
        match effect {
            FederationEffect::TerminateClearing { decision_hash, .. } => {
                assert_eq!(
                    decision_hash, "",
                    "legacy record must default to empty hash"
                );
            }
            other => panic!("expected TerminateClearing, got {other:?}"),
        }

        // Round-trip with a populated hash preserves it.
        let populated = FederationEffect::TerminateClearing {
            initiating_coop_did: "coop-alpha".to_string(),
            partner_coop_did: "coop-beta".to_string(),
            reason: "persistent imbalance".to_string(),
            decision_hash: "sha256:decision-a".to_string(),
        };
        let json = serde_json::to_string(&populated).unwrap();
        let parsed: FederationEffect = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, populated);
    }

    #[test]
    fn revoke_vouch_deserializes_legacy_record_without_decision_hash() {
        let legacy = r#"{
            "federation_action": "revoke_vouch",
            "revoker_did": "coop-alpha",
            "target_coop_did": "coop-gamma",
            "reason": "governance misconduct"
        }"#;
        let effect: FederationEffect = serde_json::from_str(legacy).unwrap();
        match effect {
            FederationEffect::RevokeVouch { decision_hash, .. } => {
                assert_eq!(
                    decision_hash, "",
                    "legacy record must default to empty hash"
                );
            }
            other => panic!("expected RevokeVouch, got {other:?}"),
        }

        let populated = FederationEffect::RevokeVouch {
            revoker_did: "coop-alpha".to_string(),
            target_coop_did: "coop-gamma".to_string(),
            reason: "governance misconduct".to_string(),
            decision_hash: "sha256:decision-b".to_string(),
        };
        let json = serde_json::to_string(&populated).unwrap();
        let parsed: FederationEffect = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, populated);
    }

    #[test]
    fn kernel_effect_subsystem_labels_are_stable_lowercase() {
        assert_eq!(
            kernel_effect_subsystem(&KernelEffect::NoOp { reason: "x".into() }),
            "noop"
        );
        assert_eq!(
            kernel_effect_subsystem(&KernelEffect::Sdis(SdisEffect::RevokeSteward {
                steward_did: "did:icn:z".into(),
                reason: "r".into(),
            })),
            "sdis"
        );
    }

    #[test]
    fn contract_effect_result_classifier_matches_decision_executor_aggregation() {
        let hard = EffectResult {
            effect_id: "e1".into(),
            success: false,
            message: "err".into(),
            state_change_hash: None,
            ledger_entry_id: None,
            not_executed: false,
            receipt_ref: None,
            outcome: None,
        };
        assert!(hard.is_hard_failure());
        assert!(!hard.is_structurally_not_executed());

        let nx = EffectResult {
            effect_id: "e2".into(),
            success: false,
            message: "noop".into(),
            state_change_hash: None,
            ledger_entry_id: None,
            not_executed: true,
            receipt_ref: None,
            outcome: None,
        };
        assert!(!nx.is_hard_failure());
        assert!(nx.is_structurally_not_executed());

        let ok = EffectResult {
            effect_id: "e3".into(),
            success: true,
            message: "ok".into(),
            state_change_hash: Some("h".into()),
            ledger_entry_id: Some("L1".into()),
            not_executed: false,
            receipt_ref: None,
            outcome: None,
        };
        assert!(!ok.is_hard_failure());
        assert!(!ok.is_structurally_not_executed());
    }

    #[test]
    fn contract_effect_result_debug_invariants_hold_for_coherent_rows() {
        let rows = [
            EffectResult {
                effect_id: "a".into(),
                success: false,
                message: "d".into(),
                state_change_hash: None,
                ledger_entry_id: None,
                not_executed: true,
                receipt_ref: None,
                outcome: None,
            },
            EffectResult {
                effect_id: "b".into(),
                success: true,
                message: "s".into(),
                state_change_hash: Some("x".into()),
                ledger_entry_id: None,
                not_executed: false,
                receipt_ref: None,
                outcome: None,
            },
        ];
        for r in &rows {
            r.debug_assert_semantic_invariants();
        }
    }

    #[test]
    fn test_treasury_effect_serde() {
        let effect = TreasuryEffect::Spend {
            treasury_did: "did:icn:treasury123".into(),
            recipient_did: "did:icn:alice".into(),
            amount: 100,
            currency: "HOURS".into(),
            memo: "Tool purchase".into(),
            budget_id: None,
            expected_nonce: 0,
            decision_receipt_id: "receipt-456".into(),
            decision_hash: "abc123".into(),
        };

        let json = serde_json::to_string(&effect).unwrap();
        assert!(json.contains("spend"));
        assert!(json.contains("treasury_did"));

        let parsed: TreasuryEffect = serde_json::from_str(&json).unwrap();
        match parsed {
            TreasuryEffect::Spend { amount, .. } => assert_eq!(amount, 100),
            _ => panic!("Wrong variant"),
        }
    }

    #[test]
    fn test_kernel_effect_tagged_serde() {
        let effect = KernelEffect::Treasury(TreasuryEffect::Spend {
            treasury_did: "did:icn:t1".into(),
            recipient_did: "did:icn:r1".into(),
            amount: 50,
            currency: "USD".into(),
            memo: "test".into(),
            budget_id: None,
            expected_nonce: 0,
            decision_receipt_id: "r1".into(),
            decision_hash: "hash1".into(),
        });

        let json = serde_json::to_string(&effect).unwrap();
        assert!(json.contains("\"type\":\"treasury\""));
    }

    #[test]
    fn test_membership_effect_serde() {
        let effect = MembershipEffect::FreezeMember {
            entity_id: "coop-1".into(),
            member_did: "did:icn:bob".into(),
            reason: "Policy violation".into(),
            duration_secs: Some(86400),
            decision_hash: String::new(),
            effective_at: Some(1_700_000_000),
        };

        let json = serde_json::to_string(&effect).unwrap();
        assert!(json.contains("freeze_member"));
        assert!(json.contains("duration_secs"));
        assert!(json.contains("effective_at"));
    }

    /// A membership effect serialized before `effective_at` existed must still
    /// decode (as `None`), so persisted/in-flight effects survive the #2286 upgrade
    /// on the crash-recovery path. `None` is an explicit legacy marker, never a
    /// fabricated epoch-zero protocol timestamp.
    #[test]
    fn membership_effect_decodes_legacy_without_effective_at() {
        let legacy = r#"{"action":"add_member","entity_id":"coop-1","member_did":"did:icn:bob","role":"worker","tier":"standard","decision_hash":"h"}"#;
        match serde_json::from_str::<MembershipEffect>(legacy).unwrap() {
            MembershipEffect::AddMember { effective_at, .. } => {
                assert_eq!(effective_at, None, "legacy add_member must decode as None");
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let legacy_freeze = r#"{"action":"freeze_member","entity_id":"coop-1","member_did":"did:icn:bob","reason":"x","duration_secs":3600,"decision_hash":"h"}"#;
        match serde_json::from_str::<MembershipEffect>(legacy_freeze).unwrap() {
            MembershipEffect::FreezeMember { effective_at, .. } => {
                assert_eq!(
                    effective_at, None,
                    "legacy freeze_member must decode as None"
                );
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn test_no_domain_types() {
        // This test documents that effect types use only primitives.
        // All fields are: String, i64, u64, u32, bool, Option<T>, Vec<T>
        // No governance-specific types like ProposalId, TreasuryProposalOperation, etc.
        let _: TreasuryEffect = TreasuryEffect::Spend {
            treasury_did: String::new(),
            recipient_did: String::new(),
            amount: 0i64,
            currency: String::new(),
            memo: String::new(),
            budget_id: None,
            expected_nonce: 0,
            decision_receipt_id: String::new(),
            decision_hash: String::new(),
        };
    }

    // =========================================================================
    // Serialization roundtrip tests for cross-node transport (Stage 7)
    // =========================================================================
    //
    // NOTE: KernelEffect and sub-effects use internally tagged enums
    // (#[serde(tag = "...")]) which are incompatible with bincode.
    // Cross-node transport uses JSON for effects, which supports tagged enums
    // and provides human-readable wire format for debugging.

    /// Helper to test JSON roundtrip with equality assertion
    fn assert_json_roundtrip<T>(original: &T)
    where
        T: Serialize + for<'de> Deserialize<'de> + std::fmt::Debug + PartialEq,
    {
        let json = serde_json::to_string(original).expect("serialize to JSON");
        let recovered: T = serde_json::from_str(&json).expect("deserialize from JSON");
        assert_eq!(original, &recovered, "JSON roundtrip failed");
    }

    /// Helper to test bincode roundtrip with equality assertion
    /// NOTE: Only works for types without serde(tag) attributes
    fn assert_bincode_roundtrip<T>(original: &T)
    where
        T: Serialize + for<'de> Deserialize<'de> + std::fmt::Debug + PartialEq,
    {
        let bytes = bincode::serialize(original).expect("serialize to bincode");
        let recovered: T = bincode::deserialize(&bytes).expect("deserialize from bincode");
        assert_eq!(original, &recovered, "bincode roundtrip failed");
    }

    #[test]
    fn test_serialize_kernel_effect_roundtrip_json() {
        // Tests all KernelEffect variants serialize/deserialize via JSON
        let effects = vec![
            KernelEffect::Treasury(TreasuryEffect::Spend {
                treasury_did: "did:icn:treasury123".into(),
                recipient_did: "did:icn:alice".into(),
                amount: 100,
                currency: "HOURS".into(),
                memo: "Tool purchase".into(),
                budget_id: None,
                expected_nonce: 0,
                decision_receipt_id: "receipt-456".into(),
                decision_hash: "abc123".into(),
            }),
            KernelEffect::Treasury(TreasuryEffect::CreateBudget {
                treasury_did: "did:icn:treasury".into(),
                budget_id: "budget-2024".into(),
                total_amount: 50000,
                currency: "USD".into(),
                name: "Operations Q4".into(),
                validity_start: 1700000000,
                validity_end: 1710000000,
                decision_receipt_id: "r1".into(),
                decision_hash: "h1".into(),
            }),
            KernelEffect::Treasury(TreasuryEffect::DistributeSurplus {
                treasury_did: "did:icn:treasury".into(),
                total_amount: 10000,
                currency: "HOURS".into(),
                distributions: vec![
                    ("did:icn:alice".into(), 3000),
                    ("did:icn:bob".into(), 4000),
                    ("did:icn:carol".into(), 3000),
                ],
                decision_receipt_id: "receipt-surplus".into(),
                decision_hash: "hash-surplus".into(),
            }),
            KernelEffect::Membership(MembershipEffect::AddMember {
                entity_id: "coop-1".into(),
                member_did: "did:icn:bob".into(),
                role: "worker".into(),
                tier: "standard".into(),
                decision_hash: String::new(),
                effective_at: None,
            }),
            KernelEffect::Membership(MembershipEffect::UpdateMember {
                entity_id: "coop-1".into(),
                member_did: "did:icn:bob".into(),
                new_role: Some("coordinator".into()),
                new_tier: None,
            }),
            KernelEffect::Membership(MembershipEffect::FreezeMember {
                entity_id: "coop-1".into(),
                member_did: "did:icn:carol".into(),
                reason: "Policy violation".into(),
                duration_secs: Some(86400),
                decision_hash: String::new(),
                effective_at: None,
            }),
            KernelEffect::Protocol(ProtocolEffect::SetParameter {
                parameter_name: "voting_period".into(),
                old_value_hash: "oldhash".into(),
                new_value_json: r#"{"days":7}"#.into(),
                effective_at: 1700000000,
            }),
            KernelEffect::Protocol(ProtocolEffect::Upgrade {
                version: "1.2.0".into(),
                upgrade_hash: "upgradehash".into(),
                activation_height: 100000,
            }),
            KernelEffect::Control(ControlEffect::VetoProposal {
                target_proposal_id: "prop-123".into(),
                veto_reason: "Insufficient quorum".into(),
            }),
            KernelEffect::Control(ControlEffect::TextResolution {
                resolution_hash: "reshash".into(),
            }),
            KernelEffect::Federation(FederationEffect::JoinFederation {
                coop_did: "did:icn:coop1".into(),
                federation_id: "fed-regional".into(),
            }),
            KernelEffect::Federation(FederationEffect::VouchForCoop {
                voucher_did: "did:icn:coop1".into(),
                vouchee_did: "did:icn:coop2".into(),
                attestation_hash: "atthash".into(),
            }),
            KernelEffect::NoOp {
                reason: "Text proposal only".into(),
            },
        ];

        for effect in &effects {
            assert_json_roundtrip(effect);
        }
    }

    #[test]
    fn test_serialize_effect_result_roundtrip() {
        // EffectResult has no tag attribute, so bincode works
        let results = vec![
            EffectResult {
                effect_id: "eff-1".into(),
                success: true,
                message: "Budget created successfully".into(),
                state_change_hash: Some("statehash123".into()),
                ledger_entry_id: Some("entry-123".into()),
                not_executed: false,
                receipt_ref: None,
                outcome: None,
            },
            EffectResult {
                effect_id: "eff-2".into(),
                success: false,
                message: "Insufficient funds".into(),
                state_change_hash: None,
                ledger_entry_id: None,
                not_executed: false,
                receipt_ref: None,
                outcome: None,
            },
        ];

        for result in &results {
            assert_json_roundtrip(result);
            assert_bincode_roundtrip(result);
        }
    }

    #[test]
    fn test_serialize_all_treasury_variants_roundtrip() {
        // JSON-only due to serde(tag) on TreasuryEffect
        let variants = vec![
            TreasuryEffect::CreateBudget {
                treasury_did: "did:icn:t1".into(),
                budget_id: "b1".into(),
                total_amount: 1000,
                currency: "USD".into(),
                name: "Test".into(),
                validity_start: 0,
                validity_end: 1,
                decision_receipt_id: "r1".into(),
                decision_hash: "h1".into(),
            },
            TreasuryEffect::Spend {
                treasury_did: "did:icn:t1".into(),
                recipient_did: "did:icn:r1".into(),
                amount: 100,
                currency: "USD".into(),
                memo: "test".into(),
                budget_id: None,
                expected_nonce: 0,
                decision_receipt_id: "r1".into(),
                decision_hash: "h1".into(),
            },
            TreasuryEffect::Allocate {
                treasury_did: "did:icn:t1".into(),
                budget_id: "b1".into(),
                recipient_did: "did:icn:member1".into(),
                amount: 500,
                currency: "USD".into(),
                decision_hash: "h-alloc-1".into(),
            },
            TreasuryEffect::Transfer {
                from_did: "did:icn:a".into(),
                to_did: "did:icn:b".into(),
                amount: 200,
                currency: "USD".into(),
                memo: "xfer".into(),
                decision_hash: String::new(),
            },
            TreasuryEffect::DistributeSurplus {
                treasury_did: "did:icn:t1".into(),
                total_amount: 1000,
                currency: "USD".into(),
                distributions: vec![("did:icn:m1".into(), 500), ("did:icn:m2".into(), 500)],
                decision_receipt_id: "r1".into(),
                decision_hash: "h1".into(),
            },
            TreasuryEffect::RedeemShares {
                treasury_did: "did:icn:t1".into(),
                member_did: "did:icn:m1".into(),
                share_count: 10,
                payout_amount: 1000,
                currency: "USD".into(),
                decision_hash: "test-decision-hash".into(),
            },
            TreasuryEffect::IssueBond {
                treasury_did: "did:icn:t1".into(),
                bond_id: "bond-1".into(),
                principal: 10000,
                interest_rate_bps: 500,
                maturity_date: 1750000000,
                currency: "USD".into(),
                decision_hash: "test-decision-hash".into(),
            },
            TreasuryEffect::ReleaseEscrow {
                escrow_id: "esc-1".into(),
                treasury_did: "did:icn:t1".into(),
                beneficiary_did: "did:icn:alice".into(),
                amount: 5000,
                currency: "HOURS".into(),
                decision_receipt_id: "r1".into(),
                decision_hash: "h1".into(),
            },
        ];

        for variant in &variants {
            assert_json_roundtrip(variant);
        }
    }

    #[test]
    fn test_serialize_all_membership_variants_roundtrip() {
        // JSON-only due to serde(tag) on MembershipEffect
        let variants = vec![
            MembershipEffect::AddMember {
                entity_id: "e1".into(),
                member_did: "did:icn:m1".into(),
                role: "worker".into(),
                tier: "standard".into(),
                decision_hash: String::new(),
                effective_at: Some(1_700_000_000),
            },
            MembershipEffect::RemoveMember {
                entity_id: "e1".into(),
                member_did: "did:icn:m1".into(),
                reason: "Voluntary exit".into(),
                decision_hash: String::new(),
                effective_at: Some(1_700_000_001),
            },
            MembershipEffect::UpdateMember {
                entity_id: "e1".into(),
                member_did: "did:icn:m1".into(),
                new_role: Some("lead".into()),
                new_tier: Some("premium".into()),
            },
            MembershipEffect::FreezeMember {
                entity_id: "e1".into(),
                member_did: "did:icn:m1".into(),
                reason: "Investigation".into(),
                duration_secs: Some(3600),
                decision_hash: String::new(),
                effective_at: Some(1_700_000_002),
            },
            MembershipEffect::UnfreezeMember {
                entity_id: "e1".into(),
                member_did: "did:icn:m1".into(),
                decision_hash: String::new(),
                effective_at: Some(1_700_000_003),
            },
        ];

        for variant in &variants {
            assert_json_roundtrip(variant);
        }
    }

    #[test]
    fn test_serialize_decision_receipt_id_roundtrip() {
        use crate::governance::DecisionReceiptId;

        let id = DecisionReceiptId::new("gov:proposal:2024-pilot:receipt:test-001");
        assert_json_roundtrip(&id);
        assert_bincode_roundtrip(&id);
    }

    /// Backward compatibility: pre-existing persisted `TreasuryEffect::Allocate` JSON
    /// that lacks `recipient_did` must deserialize correctly (defaulting to empty string).
    /// This guards against breaking the Sled-persisted execution store on upgrade.
    #[test]
    fn test_allocate_deserializes_without_recipient_did() {
        // TreasuryEffect uses #[serde(tag = "operation", rename_all = "snake_case")]
        let legacy_json = r#"{
            "operation": "allocate",
            "treasury_did": "did:icn:treasury",
            "budget_id": "budget-legacy-001",
            "amount": 250,
            "currency": "HOURS"
        }"#;

        let effect: TreasuryEffect = serde_json::from_str(legacy_json)
            .expect("legacy Allocate without recipient_did must deserialize");

        match effect {
            TreasuryEffect::Allocate {
                budget_id,
                recipient_did,
                amount,
                ..
            } => {
                assert_eq!(budget_id, "budget-legacy-001");
                assert_eq!(
                    recipient_did, "",
                    "missing field should default to empty string"
                );
                assert_eq!(amount, 250);
            }
            other => panic!("Expected Allocate, got {:?}", other),
        }
    }

    /// Verify that `recipient_did` is carried in the TreasuryOperation memo,
    /// not as the ledger routing key, when non-empty.
    #[test]
    fn test_allocate_to_operation_uses_budget_id_as_recipient_key() {
        use crate::governance::treasury_effect_to_operation;
        let effect = TreasuryEffect::Allocate {
            treasury_did: "did:icn:treasury".into(),
            budget_id: "budget-q1".into(),
            recipient_did: "did:icn:alice".into(),
            amount: 100,
            currency: "HOURS".into(),
            decision_hash: "hash-q1-alloc".into(),
        };
        let op = treasury_effect_to_operation(&effect);
        assert_eq!(
            op.recipient.as_deref(),
            Some("budget-q1"),
            "Allocate must route by budget_id to preserve budget_liability_did accounting"
        );
        assert!(
            op.memo.contains("did:icn:alice"),
            "recipient_did should appear in memo for audit provenance"
        );
        assert_eq!(
            op.decision_hash,
            Some("hash-q1-alloc".to_string()),
            "non-empty decision_hash must propagate to TreasuryOperation.decision_hash as Some(...)"
        );
        // Verify empty decision_hash maps to None (preserves Deferred for legacy effects)
        let legacy_effect = TreasuryEffect::Allocate {
            treasury_did: "did:icn:treasury".into(),
            budget_id: "budget-q1".into(),
            recipient_did: String::new(),
            amount: 100,
            currency: "HOURS".into(),
            decision_hash: String::new(),
        };
        let legacy_op = treasury_effect_to_operation(&legacy_effect);
        assert_eq!(
            legacy_op.decision_hash, None,
            "empty decision_hash must map to None to preserve Deferred behavior for legacy effects"
        );
    }
}
