//! Close-time serialization of every proposal payload is total.
//!
//! When a proposal closes as accepted, the governance actor turns the
//! proposal's [`ProposalPayload`] into a `serde_json::Value` (and then into a
//! canonical JSON string for the payload hash) before emitting the downstream
//! acceptance event. That code has a failure arm for a serialization error,
//! which records a downstream failure and keeps the write-ahead journal entry.
//!
//! Today that failure arm is unreachable: the payload's type closure contains
//! no construct for which `serde_json::to_value` can fail (no maps, no
//! `u128`/`i128`, no internally tagged newtype variants, no hand-written
//! `Serialize`). This file pins that closure so the argument stays true:
//!
//! - every `ProposalPayload` variant, and every variant of each nested enum in
//!   its closure, is constructed with realistic sample data and serialized
//!   through `ProposalPayload` exactly as the close path does;
//! - each enum has an exhaustive `ordinal_*` match (no wildcard arm), so adding
//!   a variant fails to compile here until this file is extended, and a
//!   runtime coverage check fails if the new ordinal has no sample.
//!
//! If a change makes one of these tests fail, the close-time failure arm has
//! become reachable and needs its own behavioural test before the change lands.
//!
//! Plain structs and opaque newtypes (`Did`, `EntityId`, `Version`, `ShareId`,
//! `ScheduledPayout`, `SurplusAllocation`, `BondOffering`, `FederationTerms`,
//! `InstitutionalAuthority`, `ProtocolChangeProposal`, `AllocationOption`)
//! have no variants to enumerate; they are covered by being populated with
//! every optional field both set and unset somewhere in the samples.

use std::collections::BTreeSet;

use icn_entity::EntityId;
use icn_federation::SettlementInterval;
use icn_governance::{
    AllocationOption, AttestationType, DataSharingLevel, DisputeResolutionMethod,
    DisputeResolutionOutcome, FederationProposal, FederationTerms, ForcedOutcome,
    InstitutionalAuthority, JurisdictionTier, MembershipAction, ParameterScope, ParameterValue,
    ProposalPayload, ProtocolChangeProposal, ResourceAccessAction, RevocationTarget, SdisProposal,
    StewardPenalty, ThresholdOp, ThresholdType, TreasuryApprovalType, TreasuryProposalOperation,
    Version,
};
use icn_identity::Did;
use icn_ledger::{
    AccessModel, BondId, BondOffering, Collateral, PaymentSchedule, ScheduledPayout, ShareId,
    StewardshipDuty, SurplusAllocation,
};

// ============================================================================
// Shared helpers
// ============================================================================

fn did(n: u8) -> Did {
    Did::from_anchor_id(&[n; 32])
}

/// Serialize a payload exactly as the close path does: `to_value`, then the
/// canonical string used for the payload hash. Both must succeed.
fn close_time_serialize(payload: &ProposalPayload) -> serde_json::Value {
    let value = serde_json::to_value(payload).unwrap_or_else(|e| {
        panic!(
            "serde_json::to_value failed for {} payload: {e}; payload = {payload:?}",
            payload.type_name()
        )
    });
    serde_json::to_string(&value).unwrap_or_else(|e| {
        panic!(
            "serde_json::to_string(Value) failed for {} payload: {e}",
            payload.type_name()
        )
    });
    value
}

/// Every ordinal in `0..count` must be produced by at least one sample, and no
/// sample may produce an ordinal outside that range.
fn assert_covers<T>(label: &str, samples: &[T], ordinal: fn(&T) -> usize, count: usize) {
    let seen: BTreeSet<usize> = samples.iter().map(ordinal).collect();
    let expected: BTreeSet<usize> = (0..count).collect();
    assert_eq!(
        seen, expected,
        "{label}: samples must cover every variant exactly by ordinal (expected 0..{count})"
    );
}

// ============================================================================
// Exhaustive ordinal matches (no wildcard arms: a new variant fails to compile)
// ============================================================================

const PROPOSAL_PAYLOAD_VARIANTS: usize = 22;
fn ordinal_payload(p: &ProposalPayload) -> usize {
    match p {
        ProposalPayload::Text { .. } => 0,
        ProposalPayload::Budget { .. } => 1,
        ProposalPayload::Allocation { .. } => 2,
        ProposalPayload::Membership { .. } => 3,
        ProposalPayload::ConfigChange { .. } => 4,
        ProposalPayload::SchedulingPolicy { .. } => 5,
        ProposalPayload::FreezeMember { .. } => 6,
        ProposalPayload::UnfreezeMember { .. } => 7,
        ProposalPayload::VetoProposal { .. } => 8,
        ProposalPayload::ForceCloseProposal { .. } => 9,
        ProposalPayload::RollbackLedger { .. } => 10,
        ProposalPayload::DisputeResolution { .. } => 11,
        ProposalPayload::Sdis { .. } => 12,
        ProposalPayload::ProtocolUpgrade { .. } => 13,
        ProposalPayload::ProtocolChange { .. } => 14,
        ProposalPayload::Treasury { .. } => 15,
        ProposalPayload::SurplusAllocation { .. } => 16,
        ProposalPayload::ShareRedemption { .. } => 17,
        ProposalPayload::BondIssuance { .. } => 18,
        ProposalPayload::Federation(_) => 19,
        ProposalPayload::ResourceAccess { .. } => 20,
        ProposalPayload::Charter { .. } => 21,
    }
}

const MEMBERSHIP_ACTION_VARIANTS: usize = 2;
fn ordinal_membership_action(a: &MembershipAction) -> usize {
    match a {
        MembershipAction::Add => 0,
        MembershipAction::Remove => 1,
    }
}

const FORCED_OUTCOME_VARIANTS: usize = 3;
fn ordinal_forced_outcome(o: &ForcedOutcome) -> usize {
    match o {
        ForcedOutcome::Accept => 0,
        ForcedOutcome::Reject => 1,
        ForcedOutcome::Cancel => 2,
    }
}

const DISPUTE_OUTCOME_VARIANTS: usize = 4;
fn ordinal_dispute_outcome(o: &DisputeResolutionOutcome) -> usize {
    match o {
        DisputeResolutionOutcome::Uphold => 0,
        DisputeResolutionOutcome::Reject => 1,
        DisputeResolutionOutcome::Partial { .. } => 2,
        DisputeResolutionOutcome::VoidTransaction => 3,
    }
}

const SDIS_PROPOSAL_VARIANTS: usize = 12;
fn ordinal_sdis(p: &SdisProposal) -> usize {
    match p {
        SdisProposal::AppointSteward { .. } => 0,
        SdisProposal::RemoveSteward { .. } => 1,
        SdisProposal::SanctionSteward { .. } => 2,
        SdisProposal::ReconfirmSteward { .. } => 3,
        SdisProposal::ModifyThreshold { .. } => 4,
        SdisProposal::ApproveAuthority { .. } => 5,
        SdisProposal::RevokeAuthority { .. } => 6,
        SdisProposal::RevocationAppeal { .. } => 7,
        SdisProposal::SuspendSteward { .. } => 8,
        SdisProposal::ReinstateSteward { .. } => 9,
        SdisProposal::UpdateJurisdictionTier { .. } => 10,
        SdisProposal::ForceKeyRotation { .. } => 11,
    }
}

const STEWARD_PENALTY_VARIANTS: usize = 6;
fn ordinal_steward_penalty(p: &StewardPenalty) -> usize {
    match p {
        StewardPenalty::Warning => 0,
        StewardPenalty::Suspension { .. } => 1,
        StewardPenalty::BondSlash { .. } => 2,
        StewardPenalty::TierDemotion { .. } => 3,
        StewardPenalty::Removal { .. } => 4,
        StewardPenalty::Probation { .. } => 5,
    }
}

const THRESHOLD_TYPE_VARIANTS: usize = 5;
fn ordinal_threshold_type(t: &ThresholdType) -> usize {
    match t {
        ThresholdType::PopCeremony => 0,
        ThresholdType::Recovery => 1,
        ThresholdType::VuiCheck => 2,
        ThresholdType::StewardApproval => 3,
        ThresholdType::Emergency => 4,
    }
}

const THRESHOLD_OP_VARIANTS: usize = 3;
fn ordinal_threshold_op(o: &ThresholdOp) -> usize {
    match o {
        ThresholdOp::SetTo => 0,
        ThresholdOp::IncreaseBy => 1,
        ThresholdOp::DecreaseBy => 2,
    }
}

const ATTESTATION_TYPE_VARIANTS: usize = 8;
fn ordinal_attestation_type(a: &AttestationType) -> usize {
    match a {
        AttestationType::Age => 0,
        AttestationType::Citizenship => 1,
        AttestationType::Residency => 2,
        AttestationType::ProfessionalLicense { .. } => 3,
        AttestationType::Education { .. } => 4,
        AttestationType::Employment => 5,
        AttestationType::GovernmentId => 6,
        AttestationType::Custom { .. } => 7,
    }
}

const REVOCATION_TARGET_VARIANTS: usize = 4;
fn ordinal_revocation_target(t: &RevocationTarget) -> usize {
    match t {
        RevocationTarget::Anchor { .. } => 0,
        RevocationTarget::KeyBundle { .. } => 1,
        RevocationTarget::Attestation { .. } => 2,
        RevocationTarget::StewardStatus { .. } => 3,
    }
}

const JURISDICTION_TIER_VARIANTS: usize = 3;
fn ordinal_jurisdiction_tier(t: &JurisdictionTier) -> usize {
    match t {
        JurisdictionTier::Tier1 => 0,
        JurisdictionTier::Tier2 => 1,
        JurisdictionTier::Tier3 => 2,
    }
}

const PARAMETER_VALUE_VARIANTS: usize = 7;
fn ordinal_parameter_value(v: &ParameterValue) -> usize {
    match v {
        ParameterValue::Integer(_) => 0,
        ParameterValue::Float(_) => 1,
        ParameterValue::String(_) => 2,
        ParameterValue::Boolean(_) => 3,
        ParameterValue::Duration(_) => 4,
        ParameterValue::Bytes(_) => 5,
        ParameterValue::Percentage(_) => 6,
    }
}

const PARAMETER_SCOPE_VARIANTS: usize = 3;
fn ordinal_parameter_scope(s: &ParameterScope) -> usize {
    match s {
        ParameterScope::Global => 0,
        ParameterScope::Federation { .. } => 1,
        ParameterScope::Cooperative { .. } => 2,
    }
}

const TREASURY_OPERATION_VARIANTS: usize = 7;
fn ordinal_treasury_operation(o: &TreasuryProposalOperation) -> usize {
    match o {
        TreasuryProposalOperation::CreateBudget { .. } => 0,
        TreasuryProposalOperation::ModifySpendingRule { .. } => 1,
        TreasuryProposalOperation::Withdraw { .. } => 2,
        TreasuryProposalOperation::TransferBetweenBudgets { .. } => 3,
        TreasuryProposalOperation::CancelBudget { .. } => 4,
        TreasuryProposalOperation::ReclaimBudget { .. } => 5,
        TreasuryProposalOperation::Spend { .. } => 6,
    }
}

const TREASURY_APPROVAL_VARIANTS: usize = 5;
fn ordinal_treasury_approval(a: &TreasuryApprovalType) -> usize {
    match a {
        TreasuryApprovalType::None => 0,
        TreasuryApprovalType::SimpleMajority => 1,
        TreasuryApprovalType::SuperMajority => 2,
        TreasuryApprovalType::BoardOnly => 3,
        TreasuryApprovalType::Emergency => 4,
    }
}

const PAYMENT_SCHEDULE_VARIANTS: usize = 3;
fn ordinal_payment_schedule(s: &PaymentSchedule) -> usize {
    match s {
        PaymentSchedule::Bullet => 0,
        PaymentSchedule::InterestOnly { .. } => 1,
        PaymentSchedule::Amortizing { .. } => 2,
    }
}

const COLLATERAL_VARIANTS: usize = 4;
fn ordinal_collateral(c: &Collateral) -> usize {
    match c {
        Collateral::LaborShares { .. } => 0,
        Collateral::Bonds { .. } => 1,
        Collateral::CoopGuarantee { .. } => 2,
        Collateral::Equipment { .. } => 3,
    }
}

const FEDERATION_PROPOSAL_VARIANTS: usize = 7;
fn ordinal_federation(p: &FederationProposal) -> usize {
    match p {
        FederationProposal::JoinFederation { .. } => 0,
        FederationProposal::LeaveFederation { .. } => 1,
        FederationProposal::EstablishClearing { .. } => 2,
        FederationProposal::TerminateClearing { .. } => 3,
        FederationProposal::VouchForCooperative { .. } => 4,
        FederationProposal::RevokeVouch { .. } => 5,
        FederationProposal::UpdateFederationPolicy { .. } => 6,
    }
}

const DATA_SHARING_VARIANTS: usize = 3;
fn ordinal_data_sharing(l: &DataSharingLevel) -> usize {
    match l {
        DataSharingLevel::None => 0,
        DataSharingLevel::MetadataOnly => 1,
        DataSharingLevel::Full => 2,
    }
}

const DISPUTE_METHOD_VARIANTS: usize = 3;
fn ordinal_dispute_method(m: &DisputeResolutionMethod) -> usize {
    match m {
        DisputeResolutionMethod::FederationMediation => 0,
        DisputeResolutionMethod::ArbitratorCooperative { .. } => 1,
        DisputeResolutionMethod::FederationVote => 2,
    }
}

const SETTLEMENT_INTERVAL_VARIANTS: usize = 4;
fn ordinal_settlement_interval(i: &SettlementInterval) -> usize {
    match i {
        SettlementInterval::Daily => 0,
        SettlementInterval::Weekly => 1,
        SettlementInterval::Monthly => 2,
        SettlementInterval::Manual => 3,
    }
}

const RESOURCE_ACCESS_ACTION_VARIANTS: usize = 2;
fn ordinal_resource_access_action(a: &ResourceAccessAction) -> usize {
    match a {
        ResourceAccessAction::Grant { .. } => 0,
        ResourceAccessAction::Revoke => 1,
    }
}

const ACCESS_MODEL_VARIANTS: usize = 2;
fn ordinal_access_model(m: &AccessModel) -> usize {
    match m {
        AccessModel::UseAccess { .. } => 0,
        AccessModel::Stewardship { .. } => 1,
    }
}

const STEWARDSHIP_DUTY_VARIANTS: usize = 4;
fn ordinal_stewardship_duty(d: &StewardshipDuty) -> usize {
    match d {
        StewardshipDuty::Maintenance { .. } => 0,
        StewardshipDuty::UsageReporting { .. } => 1,
        StewardshipDuty::CommunityBenefit { .. } => 2,
        StewardshipDuty::HandoffProcedure { .. } => 3,
    }
}

// ============================================================================
// Sample data for nested enums
// ============================================================================

fn membership_actions() -> Vec<MembershipAction> {
    vec![MembershipAction::Add, MembershipAction::Remove]
}

fn forced_outcomes() -> Vec<ForcedOutcome> {
    vec![
        ForcedOutcome::Accept,
        ForcedOutcome::Reject,
        ForcedOutcome::Cancel,
    ]
}

fn dispute_outcomes() -> Vec<DisputeResolutionOutcome> {
    vec![
        DisputeResolutionOutcome::Uphold,
        DisputeResolutionOutcome::Reject,
        DisputeResolutionOutcome::Partial {
            adjustment: -250,
            currency: "hours".to_string(),
        },
        DisputeResolutionOutcome::VoidTransaction,
    ]
}

fn jurisdiction_tiers() -> Vec<JurisdictionTier> {
    vec![
        JurisdictionTier::Tier1,
        JurisdictionTier::Tier2,
        JurisdictionTier::Tier3,
    ]
}

fn steward_penalties() -> Vec<StewardPenalty> {
    vec![
        StewardPenalty::Warning,
        StewardPenalty::Suspension {
            duration: 7 * 24 * 3600,
        },
        StewardPenalty::BondSlash { amount: 500 },
        StewardPenalty::TierDemotion {
            new_tier: JurisdictionTier::Tier1,
        },
        StewardPenalty::Removal { return_bond: false },
        StewardPenalty::Probation {
            duration: 30 * 24 * 3600,
            conditions: vec![
                "co-sign every ceremony".to_string(),
                "weekly report to council".to_string(),
            ],
        },
    ]
}

fn threshold_types() -> Vec<ThresholdType> {
    vec![
        ThresholdType::PopCeremony,
        ThresholdType::Recovery,
        ThresholdType::VuiCheck,
        ThresholdType::StewardApproval,
        ThresholdType::Emergency,
    ]
}

fn threshold_ops() -> Vec<ThresholdOp> {
    vec![
        ThresholdOp::SetTo,
        ThresholdOp::IncreaseBy,
        ThresholdOp::DecreaseBy,
    ]
}

fn attestation_types() -> Vec<AttestationType> {
    vec![
        AttestationType::Age,
        AttestationType::Citizenship,
        AttestationType::Residency,
        AttestationType::ProfessionalLicense {
            category: "electrician".to_string(),
        },
        AttestationType::Education {
            level: "secondary".to_string(),
        },
        AttestationType::Employment,
        AttestationType::GovernmentId,
        AttestationType::Custom {
            type_id: "coop:housing-tenure".to_string(),
        },
    ]
}

fn revocation_targets() -> Vec<RevocationTarget> {
    vec![
        RevocationTarget::Anchor {
            anchor_id: [0xA1; 32],
        },
        RevocationTarget::KeyBundle {
            anchor_id: [0xB2; 32],
            version: 3,
        },
        RevocationTarget::Attestation {
            attestation_hash: [0xC3; 32],
        },
        RevocationTarget::StewardStatus {
            steward_did: did(40),
        },
    ]
}

fn institutional_authority(verification_url: Option<String>) -> InstitutionalAuthority {
    InstitutionalAuthority {
        did: did(41),
        name: "Regional Housing Registry".to_string(),
        attestation_types: attestation_types(),
        jurisdiction: "region-north".to_string(),
        validity_period: 365 * 24 * 3600,
        contact: "registry-desk".to_string(),
        verification_url,
    }
}

fn sdis_proposals() -> Vec<SdisProposal> {
    let mut out = vec![
        SdisProposal::AppointSteward {
            candidate: did(10),
            sponsors: vec![did(11), did(12)],
            region: "region-north".to_string(),
            bond_amount: 1_000,
            term_length: 180 * 24 * 3600,
        },
        SdisProposal::RemoveSteward {
            steward: did(13),
            reason: "missed three consecutive ceremonies".to_string(),
            return_bond: true,
        },
        SdisProposal::ReconfirmSteward {
            steward: did(14),
            new_term_end: 1_900_000_000,
            performance_notes: Some("consistent uptime".to_string()),
        },
        SdisProposal::ReconfirmSteward {
            steward: did(14),
            new_term_end: 1_900_000_000,
            performance_notes: None,
        },
        SdisProposal::ApproveAuthority {
            authority: institutional_authority(Some("https://registry.example/verify".to_string())),
        },
        SdisProposal::ApproveAuthority {
            authority: institutional_authority(None),
        },
        SdisProposal::RevokeAuthority {
            authority_did: did(15),
            reason: "charter lapsed".to_string(),
            effective_at: Some(1_800_000_000),
        },
        SdisProposal::RevokeAuthority {
            authority_did: did(15),
            reason: "charter lapsed".to_string(),
            effective_at: None,
        },
        SdisProposal::SuspendSteward {
            steward: did(16),
            reason: "investigation pending".to_string(),
            duration: 14 * 24 * 3600,
        },
        SdisProposal::ReinstateSteward {
            steward: did(16),
            reason: "investigation closed".to_string(),
        },
        SdisProposal::ForceKeyRotation {
            steward: did(17),
            reason: "device reported lost".to_string(),
        },
    ];
    out.extend(
        steward_penalties()
            .into_iter()
            .map(|penalty| SdisProposal::SanctionSteward {
                steward: did(18),
                penalty,
                reason: "ceremony protocol breach".to_string(),
                evidence: vec!["bafy-evidence-1".to_string()],
            }),
    );
    for threshold_type in threshold_types() {
        for operation in threshold_ops() {
            out.push(SdisProposal::ModifyThreshold {
                threshold_type: threshold_type.clone(),
                operation,
                new_value: 3,
            });
        }
    }
    out.extend(
        revocation_targets()
            .into_iter()
            .map(|target| SdisProposal::RevocationAppeal {
                target,
                revoked_at: 1_750_000_000,
                reason: "revocation based on stale evidence".to_string(),
                evidence: vec![],
            }),
    );
    out.extend(jurisdiction_tiers().into_iter().map(|new_tier| {
        SdisProposal::UpdateJurisdictionTier {
            steward: did(19),
            new_tier,
            reason: "regional risk reassessment".to_string(),
        }
    }));
    out
}

fn parameter_values() -> Vec<ParameterValue> {
    vec![
        ParameterValue::Integer(-42),
        ParameterValue::Float(0.75),
        ParameterValue::String("strict".to_string()),
        ParameterValue::Boolean(true),
        ParameterValue::Duration(3_600),
        ParameterValue::Bytes(1_048_576),
        ParameterValue::Percentage(66.6),
    ]
}

fn parameter_scopes() -> Vec<ParameterScope> {
    vec![
        ParameterScope::Global,
        ParameterScope::Federation {
            id: "fed-northeast".to_string(),
        },
        ParameterScope::Cooperative {
            id: "coop-bakery".to_string(),
        },
    ]
}

fn protocol_change_proposals() -> Vec<ProtocolChangeProposal> {
    let mut out = Vec::new();
    for new_value in parameter_values() {
        out.push(ProtocolChangeProposal {
            parameter_id: "governance.quorum".to_string(),
            new_value: new_value.clone(),
            rationale: "align with charter".to_string(),
            effective_at: None,
            scope: None,
        });
        for scope in parameter_scopes() {
            out.push(ProtocolChangeProposal {
                parameter_id: "governance.quorum".to_string(),
                new_value: new_value.clone(),
                rationale: "scoped override".to_string(),
                effective_at: Some(1_800_000_000),
                scope: Some(scope),
            });
        }
    }
    out
}

fn treasury_approvals() -> Vec<TreasuryApprovalType> {
    vec![
        TreasuryApprovalType::None,
        TreasuryApprovalType::SimpleMajority,
        TreasuryApprovalType::SuperMajority,
        TreasuryApprovalType::BoardOnly,
        TreasuryApprovalType::Emergency,
    ]
}

fn treasury_operations() -> Vec<TreasuryProposalOperation> {
    let mut out = vec![
        TreasuryProposalOperation::CreateBudget {
            treasury_did: did(20),
            purpose: "roof repair".to_string(),
            amount: 12_000,
            currency: "hours".to_string(),
            period_end: Some(1_800_000_000),
        },
        TreasuryProposalOperation::CreateBudget {
            treasury_did: did(20),
            purpose: "open-ended maintenance".to_string(),
            amount: 500,
            currency: "hours".to_string(),
            period_end: None,
        },
        TreasuryProposalOperation::Withdraw {
            treasury_did: did(20),
            recipient: did(21),
            amount: 300,
            currency: "hours".to_string(),
            purpose: "tool purchase".to_string(),
            budget_id: Some("budget-roof".to_string()),
            nonce: 7,
        },
        TreasuryProposalOperation::Withdraw {
            treasury_did: did(20),
            recipient: did(21),
            amount: 300,
            currency: "hours".to_string(),
            purpose: "tool purchase".to_string(),
            budget_id: None,
            nonce: 0,
        },
        TreasuryProposalOperation::TransferBetweenBudgets {
            treasury_did: did(20),
            from_budget: "budget-roof".to_string(),
            to_budget: "budget-garden".to_string(),
            amount: 200,
            currency: "hours".to_string(),
            reason: "roof came in under estimate".to_string(),
        },
        TreasuryProposalOperation::CancelBudget {
            budget_id: "budget-garden".to_string(),
            reason: "season ended".to_string(),
            return_to_treasury: true,
        },
        TreasuryProposalOperation::ReclaimBudget {
            budget_id: "budget-roof".to_string(),
            amount: 150,
            currency: "hours".to_string(),
            reason: "unspent remainder".to_string(),
        },
        TreasuryProposalOperation::Spend {
            treasury_did: did(20),
            amount: 75,
            currency: "hours".to_string(),
            recipient: did(22),
            memo: "shared kitchen supplies".to_string(),
            nonce: 1,
        },
    ];
    out.extend(
        treasury_approvals()
            .into_iter()
            .enumerate()
            .map(
                |(i, approval_type)| TreasuryProposalOperation::ModifySpendingRule {
                    treasury_did: did(20),
                    rule_id: if i % 2 == 0 {
                        Some(format!("rule-{i}"))
                    } else {
                        None
                    },
                    name: "large spend review".to_string(),
                    threshold_amount: 1_000,
                    currency: "hours".to_string(),
                    approval_type,
                    is_active: i % 2 == 0,
                },
            ),
    );
    out
}

fn payment_schedules() -> Vec<PaymentSchedule> {
    vec![
        PaymentSchedule::Bullet,
        PaymentSchedule::InterestOnly { interval_days: 90 },
        PaymentSchedule::Amortizing { interval_days: 30 },
    ]
}

fn collaterals() -> Vec<Collateral> {
    vec![
        Collateral::LaborShares {
            share_ids: vec![ShareId::new("share-1"), ShareId::new("share-2")],
            value: 4_000,
        },
        Collateral::Bonds {
            bond_ids: vec![BondId::new("bond-7")],
            value: 2_500,
        },
        Collateral::CoopGuarantee {
            guarantor: "coop-credit-union".to_string(),
            amount: 10_000,
        },
        Collateral::Equipment {
            description: "commercial oven".to_string(),
            value: 8_000,
        },
    ]
}

fn bond_offerings() -> Vec<BondOffering> {
    payment_schedules()
        .into_iter()
        .map(|payment_schedule| BondOffering {
            issuer_id: "coop-bakery".to_string(),
            principal_requested: 50_000,
            interest_rate_bps: 250,
            term_days: 730,
            purpose: "second production line".to_string(),
            payment_schedule,
            currency: "hours".to_string(),
            collateral: collaterals(),
        })
        .collect()
}

fn data_sharing_levels() -> Vec<DataSharingLevel> {
    vec![
        DataSharingLevel::None,
        DataSharingLevel::MetadataOnly,
        DataSharingLevel::Full,
    ]
}

fn dispute_methods() -> Vec<DisputeResolutionMethod> {
    vec![
        DisputeResolutionMethod::FederationMediation,
        DisputeResolutionMethod::ArbitratorCooperative {
            arbitrator_id: "coop-arbiters".to_string(),
        },
        DisputeResolutionMethod::FederationVote,
    ]
}

fn settlement_intervals() -> Vec<SettlementInterval> {
    vec![
        SettlementInterval::Daily,
        SettlementInterval::Weekly,
        SettlementInterval::Monthly,
        SettlementInterval::Manual,
    ]
}

fn federation_proposals() -> Vec<FederationProposal> {
    let mut out = Vec::new();
    for data_sharing_level in data_sharing_levels() {
        for dispute_resolution in dispute_methods() {
            out.push(FederationProposal::JoinFederation {
                federation_id: "fed-northeast".to_string(),
                terms: FederationTerms {
                    min_trust_threshold: 0.6,
                    governance_binding: true,
                    data_sharing_level: data_sharing_level.clone(),
                    dispute_resolution,
                },
                sponsor_coop_id: Some("coop-sponsor".to_string()),
            });
        }
    }
    out.push(FederationProposal::JoinFederation {
        federation_id: "fed-northeast".to_string(),
        terms: FederationTerms::default(),
        sponsor_coop_id: None,
    });
    out.push(FederationProposal::LeaveFederation {
        federation_id: "fed-northeast".to_string(),
        reason: "membership consolidated elsewhere".to_string(),
        grace_period_days: 30,
    });
    for (i, settlement_interval) in settlement_intervals().into_iter().enumerate() {
        out.push(FederationProposal::EstablishClearing {
            partner_coop_id: "coop-mill".to_string(),
            partner_coop_did: did(30),
            max_imbalance: 5_000,
            settlement_interval,
            currency: "hours".to_string(),
            source_agreement_id: if i % 2 == 0 {
                Some(format!("agreement-{i}"))
            } else {
                None
            },
        });
    }
    out.push(FederationProposal::TerminateClearing {
        partner_coop_id: "coop-mill".to_string(),
        reason: "partner dissolved".to_string(),
    });
    out.push(FederationProposal::VouchForCooperative {
        target_coop_id: "coop-new".to_string(),
        target_coop_did: did(31),
        trust_score: 0.8,
        context: "two years of shared deliveries".to_string(),
        evidence: Some("bafy-vouch-evidence".to_string()),
    });
    out.push(FederationProposal::VouchForCooperative {
        target_coop_id: "coop-new".to_string(),
        target_coop_did: did(31),
        trust_score: 0.8,
        context: "two years of shared deliveries".to_string(),
        evidence: None,
    });
    out.push(FederationProposal::RevokeVouch {
        target_coop_id: "coop-new".to_string(),
        reason: "repeated settlement defaults".to_string(),
    });
    out.push(FederationProposal::UpdateFederationPolicy {
        auto_accept_vouch_threshold: Some(0.9),
        trust_decay_factor: Some(0.05),
        max_attestations_per_minute: Some(60),
    });
    out.push(FederationProposal::UpdateFederationPolicy {
        auto_accept_vouch_threshold: None,
        trust_decay_factor: None,
        max_attestations_per_minute: None,
    });
    out
}

fn stewardship_duties() -> Vec<StewardshipDuty> {
    vec![
        StewardshipDuty::Maintenance {
            description: "monthly safety inspection".to_string(),
            frequency_seconds: 30 * 24 * 3600,
        },
        StewardshipDuty::UsageReporting {
            min_reports: 4,
            period_seconds: 90 * 24 * 3600,
        },
        StewardshipDuty::CommunityBenefit {
            description: "open workshop hours".to_string(),
            due_by: 1_800_000_000,
        },
        StewardshipDuty::HandoffProcedure {
            steps: vec!["inventory".to_string(), "key transfer".to_string()],
            witnesses: Some(vec!["council-member".to_string()]),
            min_witness_signatures: Some(1),
        },
        StewardshipDuty::HandoffProcedure {
            steps: vec![],
            witnesses: None,
            min_witness_signatures: None,
        },
    ]
}

fn access_models() -> Vec<AccessModel> {
    vec![
        AccessModel::UseAccess {
            duration_seconds: 7 * 24 * 3600,
            renewable: true,
            max_accumulated: 2,
        },
        AccessModel::Stewardship {
            duties: stewardship_duties(),
            review_period_seconds: 180 * 24 * 3600,
        },
    ]
}

fn resource_access_actions() -> Vec<ResourceAccessAction> {
    let mut out: Vec<ResourceAccessAction> = access_models()
        .into_iter()
        .map(|model| ResourceAccessAction::Grant { model })
        .collect();
    out.push(ResourceAccessAction::Revoke);
    out
}

fn surplus_allocation(member_payments: Vec<(Did, i64)>) -> SurplusAllocation {
    SurplusAllocation {
        id: "surplus-2026-q3".to_string(),
        cooperative_id: "coop-bakery".to_string(),
        total_surplus: 9_000,
        period: "2026-Q3".to_string(),
        share_unit_value: 1.25,
        total_labor_days: 7_200,
        allocations: vec![
            (ShareId::new("share-1"), 4_500),
            (ShareId::new("share-2"), 4_500),
        ],
        member_payments,
        proposal_id: "proposal-surplus-q3".to_string(),
        allocated_at: 1_790_000_000,
        currency: "hours".to_string(),
    }
}

// ============================================================================
// Full payload sample set
// ============================================================================

/// Every `ProposalPayload` variant at least once, plus one payload per sample
/// of each nested enum so every nested variant reaches serialization through
/// `ProposalPayload`, as it does at close time.
fn all_payloads() -> Vec<ProposalPayload> {
    let mut out = vec![
        ProposalPayload::Text {
            body: "Adopt a four-day production week through winter.".to_string(),
        },
        ProposalPayload::Text {
            body: String::new(),
        },
        ProposalPayload::Budget {
            amount: 2_500,
            currency: "hours".to_string(),
            recipient: did(1),
            purpose: "community garden".to_string(),
        },
        ProposalPayload::Allocation {
            pool_amount: 10_000,
            unit: "compute-hours".to_string(),
            options: vec![
                AllocationOption {
                    label: "Infrastructure".to_string(),
                    description: "shared storage cluster".to_string(),
                    recipient: did(2),
                    requested_amount: 6_000,
                },
                AllocationOption {
                    label: "Education".to_string(),
                    description: "member training lab".to_string(),
                    recipient: did(3),
                    requested_amount: 7_000,
                },
            ],
            purpose: "Q4 compute pool".to_string(),
        },
        ProposalPayload::ConfigChange {
            new_config: r#"{"quorum":0.4,"threshold":0.6}"#.to_string(),
        },
        ProposalPayload::SchedulingPolicy {
            coop_id: "coop-bakery".to_string(),
            policy_json: r#"{"max_jobs":4}"#.to_string(),
        },
        ProposalPayload::FreezeMember {
            member: did(4),
            reason: "suspected key compromise".to_string(),
            duration_seconds: Some(72 * 3600),
        },
        ProposalPayload::FreezeMember {
            member: did(4),
            reason: "pending investigation".to_string(),
            duration_seconds: None,
        },
        ProposalPayload::UnfreezeMember {
            member: did(4),
            reason: "keys rotated".to_string(),
        },
        ProposalPayload::VetoProposal {
            target_proposal_id: "proposal-123".to_string(),
            reason: "conflicts with charter".to_string(),
        },
        ProposalPayload::RollbackLedger {
            target_hash: "ab".repeat(32),
            reason: "fraudulent entries detected".to_string(),
            affected_accounts: vec![did(5), did(6)],
        },
        ProposalPayload::ProtocolUpgrade {
            version: Version::new(2, 1, 0),
            breaking_changes: vec!["envelope v2 required".to_string()],
            migration_guide: Some("https://docs.example/upgrade-2.1".to_string()),
            deadline: 1_800_000_000,
            min_required_version: Some(Version::new(2, 0, 0)),
        },
        ProposalPayload::ProtocolUpgrade {
            version: Version::new(1, 9, 3),
            breaking_changes: vec![],
            migration_guide: None,
            deadline: 0,
            min_required_version: None,
        },
        ProposalPayload::SurplusAllocation {
            allocation: surplus_allocation(vec![(did(7), 100), (did(8), 200)]),
        },
        ProposalPayload::SurplusAllocation {
            allocation: surplus_allocation(vec![]),
        },
        ProposalPayload::ShareRedemption {
            member: did(9),
            share_ids: vec![ShareId::new("share-9")],
            payout_schedule: vec![
                ScheduledPayout::new(1_800_000_000, 400),
                ScheduledPayout {
                    due_date: 1_790_000_000,
                    amount: 400,
                    paid: true,
                    paid_at: Some(1_790_000_100),
                },
            ],
            reason: "retirement".to_string(),
            currency: "hours".to_string(),
        },
        ProposalPayload::Charter {
            charter_id: "coop-bakery".to_string(),
            charter_yaml: "schema_version: v0\nname: Bakery Cooperative\n".to_string(),
        },
    ];

    out.extend(
        membership_actions()
            .into_iter()
            .map(|action| ProposalPayload::Membership {
                action,
                member: did(50),
            }),
    );
    out.extend(forced_outcomes().into_iter().map(|forced_outcome| {
        ProposalPayload::ForceCloseProposal {
            target_proposal_id: "proposal-456".to_string(),
            reason: "deadline emergency".to_string(),
            forced_outcome,
        }
    }));
    out.extend(dispute_outcomes().into_iter().map(|proposed_outcome| {
        ProposalPayload::DisputeResolution {
            dispute_entry_hash: "cd".repeat(32),
            filer: did(51),
            reason: "goods not delivered".to_string(),
            escalation_reason: "mediator conflict of interest".to_string(),
            proposed_outcome,
        }
    }));
    out.extend(
        sdis_proposals()
            .into_iter()
            .map(|proposal| ProposalPayload::Sdis { proposal }),
    );
    out.extend(
        protocol_change_proposals()
            .into_iter()
            .map(|proposal| ProposalPayload::ProtocolChange { proposal }),
    );
    out.extend(
        treasury_operations()
            .into_iter()
            .map(|operation| ProposalPayload::Treasury { operation }),
    );
    out.extend(
        bond_offerings()
            .into_iter()
            .map(|bond_offering| ProposalPayload::BondIssuance { bond_offering }),
    );
    out.extend(
        federation_proposals()
            .into_iter()
            .map(ProposalPayload::Federation),
    );
    out.extend(resource_access_actions().into_iter().map(|action| {
        ProposalPayload::ResourceAccess {
            action,
            resource_id: "workshop-lathe".to_string(),
            holder: EntityId::from_did(&did(52)),
            reason: "member project".to_string(),
        }
    }));
    out
}

// ============================================================================
// Tests
// ============================================================================

#[test]
fn test_proposal_payload_serializes_when_every_variant_closes() {
    let payloads = all_payloads();

    assert_covers(
        "ProposalPayload",
        &payloads,
        ordinal_payload,
        PROPOSAL_PAYLOAD_VARIANTS,
    );
    // Independent cross-check through the production `type_name` match: the
    // samples must exercise as many distinct payload kinds as there are variants.
    let names: BTreeSet<&'static str> = payloads.iter().map(ProposalPayload::type_name).collect();
    assert_eq!(
        names.len(),
        PROPOSAL_PAYLOAD_VARIANTS,
        "distinct payload type names: {names:?}"
    );

    for payload in &payloads {
        let value = close_time_serialize(payload);
        assert!(
            value.is_object(),
            "{} payload should serialize to a JSON object, got {value}",
            payload.type_name()
        );
    }
}

#[test]
fn test_nested_payload_enums_cover_every_variant_when_sampled() {
    assert_covers(
        "MembershipAction",
        &membership_actions(),
        ordinal_membership_action,
        MEMBERSHIP_ACTION_VARIANTS,
    );
    assert_covers(
        "ForcedOutcome",
        &forced_outcomes(),
        ordinal_forced_outcome,
        FORCED_OUTCOME_VARIANTS,
    );
    assert_covers(
        "DisputeResolutionOutcome",
        &dispute_outcomes(),
        ordinal_dispute_outcome,
        DISPUTE_OUTCOME_VARIANTS,
    );
    assert_covers(
        "SdisProposal",
        &sdis_proposals(),
        ordinal_sdis,
        SDIS_PROPOSAL_VARIANTS,
    );
    assert_covers(
        "StewardPenalty",
        &steward_penalties(),
        ordinal_steward_penalty,
        STEWARD_PENALTY_VARIANTS,
    );
    assert_covers(
        "ThresholdType",
        &threshold_types(),
        ordinal_threshold_type,
        THRESHOLD_TYPE_VARIANTS,
    );
    assert_covers(
        "ThresholdOp",
        &threshold_ops(),
        ordinal_threshold_op,
        THRESHOLD_OP_VARIANTS,
    );
    assert_covers(
        "AttestationType",
        &attestation_types(),
        ordinal_attestation_type,
        ATTESTATION_TYPE_VARIANTS,
    );
    assert_covers(
        "RevocationTarget",
        &revocation_targets(),
        ordinal_revocation_target,
        REVOCATION_TARGET_VARIANTS,
    );
    assert_covers(
        "JurisdictionTier",
        &jurisdiction_tiers(),
        ordinal_jurisdiction_tier,
        JURISDICTION_TIER_VARIANTS,
    );
    assert_covers(
        "ParameterValue",
        &parameter_values(),
        ordinal_parameter_value,
        PARAMETER_VALUE_VARIANTS,
    );
    assert_covers(
        "ParameterScope",
        &parameter_scopes(),
        ordinal_parameter_scope,
        PARAMETER_SCOPE_VARIANTS,
    );
    assert_covers(
        "TreasuryProposalOperation",
        &treasury_operations(),
        ordinal_treasury_operation,
        TREASURY_OPERATION_VARIANTS,
    );
    assert_covers(
        "TreasuryApprovalType",
        &treasury_approvals(),
        ordinal_treasury_approval,
        TREASURY_APPROVAL_VARIANTS,
    );
    assert_covers(
        "PaymentSchedule",
        &payment_schedules(),
        ordinal_payment_schedule,
        PAYMENT_SCHEDULE_VARIANTS,
    );
    assert_covers(
        "Collateral",
        &collaterals(),
        ordinal_collateral,
        COLLATERAL_VARIANTS,
    );
    assert_covers(
        "FederationProposal",
        &federation_proposals(),
        ordinal_federation,
        FEDERATION_PROPOSAL_VARIANTS,
    );
    assert_covers(
        "DataSharingLevel",
        &data_sharing_levels(),
        ordinal_data_sharing,
        DATA_SHARING_VARIANTS,
    );
    assert_covers(
        "DisputeResolutionMethod",
        &dispute_methods(),
        ordinal_dispute_method,
        DISPUTE_METHOD_VARIANTS,
    );
    assert_covers(
        "SettlementInterval",
        &settlement_intervals(),
        ordinal_settlement_interval,
        SETTLEMENT_INTERVAL_VARIANTS,
    );
    assert_covers(
        "ResourceAccessAction",
        &resource_access_actions(),
        ordinal_resource_access_action,
        RESOURCE_ACCESS_ACTION_VARIANTS,
    );
    assert_covers(
        "AccessModel",
        &access_models(),
        ordinal_access_model,
        ACCESS_MODEL_VARIANTS,
    );
    assert_covers(
        "StewardshipDuty",
        &stewardship_duties(),
        ordinal_stewardship_duty,
        STEWARDSHIP_DUTY_VARIANTS,
    );
}

#[test]
fn test_proposal_payload_serializes_when_values_are_at_numeric_bounds() {
    // Boundary integers are representable in serde_json without error.
    let payloads = vec![
        ProposalPayload::Budget {
            amount: i64::MIN,
            currency: String::new(),
            recipient: did(60),
            purpose: String::new(),
        },
        ProposalPayload::FreezeMember {
            member: did(61),
            reason: String::new(),
            duration_seconds: Some(u64::MAX),
        },
        ProposalPayload::ProtocolUpgrade {
            version: Version::new(u32::MAX, u32::MAX, u32::MAX),
            breaking_changes: vec![String::new()],
            migration_guide: Some(String::new()),
            deadline: u64::MAX,
            min_required_version: Some(Version::new(0, 0, 0)),
        },
        ProposalPayload::Sdis {
            proposal: SdisProposal::ModifyThreshold {
                threshold_type: ThresholdType::Emergency,
                operation: ThresholdOp::SetTo,
                new_value: usize::MAX,
            },
        },
        ProposalPayload::ProtocolChange {
            proposal: ProtocolChangeProposal::new("p", ParameterValue::Integer(i64::MAX), ""),
        },
        ProposalPayload::Allocation {
            pool_amount: 0,
            unit: String::new(),
            options: vec![],
            purpose: String::new(),
        },
    ];

    for payload in &payloads {
        close_time_serialize(payload);
    }
}

#[test]
fn test_proposal_payload_serializes_when_float_fields_are_not_finite() {
    // Float fields are not validated at construction. serde_json maps a
    // non-finite f64 to JSON null rather than failing, so these still close.
    let protocol = ProposalPayload::ProtocolChange {
        proposal: ProtocolChangeProposal::new("p", ParameterValue::Float(f64::NAN), "nan"),
    };
    let value = close_time_serialize(&protocol);
    assert!(
        value["ProtocolChange"]["proposal"]["new_value"]["value"].is_null(),
        "non-finite float should serialize as null, got {value}"
    );

    let mut allocation = surplus_allocation(vec![]);
    allocation.share_unit_value = f64::INFINITY;
    let surplus = ProposalPayload::SurplusAllocation { allocation };
    let value = close_time_serialize(&surplus);
    assert!(
        value["SurplusAllocation"]["allocation"]["share_unit_value"].is_null(),
        "non-finite float should serialize as null, got {value}"
    );

    let federation = ProposalPayload::Federation(FederationProposal::JoinFederation {
        federation_id: "fed".to_string(),
        terms: FederationTerms {
            min_trust_threshold: f64::NEG_INFINITY,
            ..FederationTerms::default()
        },
        sponsor_coop_id: None,
    });
    close_time_serialize(&federation);

    let vouch = ProposalPayload::Federation(FederationProposal::VouchForCooperative {
        target_coop_id: "coop".to_string(),
        target_coop_did: did(62),
        trust_score: f64::NAN,
        context: String::new(),
        evidence: None,
    });
    close_time_serialize(&vouch);
}
