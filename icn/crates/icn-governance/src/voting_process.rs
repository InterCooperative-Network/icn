//! Immutable Subject-mode voting-process snapshots.
//!
//! A snapshot freezes *references* to the proposal commitment, rule body, admitted Subject
//! electorate, relying-party authority positions and ordered effects. It does not evaluate votes
//! and does not enable Subject voting or closure.
//! Process ids use BLAKE3 through [`CanonicalHasher`].

use icn_identity::authority_log::{SubjectId, MAX_POSITION};
use icn_kernel_api::canonical::{CanonicalHasher, DomainTag};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::domain::GovernanceDomainId;
use crate::proposal::ProposalId;
use crate::subject_membership::{AdmissionHash, SubjectAdmissionV1};
use crate::subject_recognition::RecognitionHash;

/// Domain-separation tag for the process hash.
pub const VOTING_PROCESS_SNAPSHOT_TAG: DomainTag =
    DomainTag::new(b"icn:gov:voting-process-snapshot:v1");

/// Immutable reference to a separately content-addressed decision-rule body.
///
/// The referenced body will later define quorum, approval, abstention, tie and closure semantics.
/// This slice freezes the exact version and digest but deliberately does not choose or evaluate
/// those institution-policy semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "DecisionRuleRefWire")]
pub struct DecisionRuleRefV1 {
    version: u64,
    rule_hash: [u8; 32],
}

#[derive(Debug, Clone, Copy, Deserialize)]
struct DecisionRuleRefWire {
    version: u64,
    rule_hash: [u8; 32],
}

impl DecisionRuleRefV1 {
    /// Create a non-zero versioned rule reference.
    pub fn new(version: u64, rule_hash: [u8; 32]) -> Result<Self, VotingProcessSnapshotError> {
        if version == 0 {
            return Err(VotingProcessSnapshotError::RuleVersionZero);
        }
        Ok(Self { version, rule_hash })
    }

    /// Version frozen for this process.
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Content hash of the frozen rule body.
    pub const fn rule_hash(&self) -> &[u8; 32] {
        &self.rule_hash
    }
}

impl TryFrom<DecisionRuleRefWire> for DecisionRuleRefV1 {
    type Error = VotingProcessSnapshotError;

    fn try_from(value: DecisionRuleRefWire) -> Result<Self, Self::Error> {
        Self::new(value.version, value.rule_hash)
    }
}

/// One admitted Subject's frozen electorate slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    try_from = "SubjectElectorateEntryWire",
    into = "SubjectElectorateEntryWire"
)]
pub struct SubjectElectorateEntryV1 {
    subject: SubjectId,
    admission_hash: AdmissionHash,
    recognition_hash: RecognitionHash,
    evaluation_position: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SubjectElectorateEntryWire {
    subject: [u8; 32],
    admission_hash: [u8; 32],
    recognition_hash: [u8; 32],
    evaluation_position: u64,
}

impl SubjectElectorateEntryV1 {
    /// Freeze one admission and the authority-log position selected by the relying process.
    pub fn new(
        admission: &SubjectAdmissionV1,
        evaluation_position: u64,
    ) -> Result<Self, VotingProcessSnapshotError> {
        check_position(evaluation_position)?;
        Ok(Self {
            subject: *admission.subject(),
            admission_hash: *admission.admission_hash(),
            recognition_hash: *admission.recognition_hash(),
            evaluation_position,
        })
    }

    /// Subject occupying this one-person slot.
    pub fn subject(&self) -> &SubjectId {
        &self.subject
    }

    /// Admission fact frozen for this slot.
    pub fn admission_hash(&self) -> &AdmissionHash {
        &self.admission_hash
    }

    /// Recognition fact referenced by that admission.
    pub fn recognition_hash(&self) -> &RecognitionHash {
        &self.recognition_hash
    }

    /// Relying-party-selected N1 authority-log position.
    pub const fn evaluation_position(&self) -> u64 {
        self.evaluation_position
    }
}

/// Why a process snapshot was refused or could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VotingProcessSnapshotError {
    /// Domain identifiers are never empty.
    #[error("voting-process domain id must not be empty")]
    EmptyDomain,
    /// Proposal identifiers are never empty.
    #[error("voting-process proposal id must not be empty")]
    EmptyProposal,
    /// A Subject process needs at least one admitted Subject.
    #[error("voting-process electorate must not be empty")]
    EmptyElectorate,
    /// One Subject appeared more than once; sibling devices never create more slots.
    #[error("subject {subject} appears more than once in the frozen electorate")]
    DuplicateSubject { subject: String },
    /// N1 position zero is inception and positions above the protocol bound are invalid.
    #[error("authority evaluation position {0} is outside 1..=MAX_POSITION")]
    PositionOutOfRange(u64),
    /// Rule version zero is reserved for absence.
    #[error("decision-rule version must be non-zero")]
    RuleVersionZero,
    /// Persisted fields do not reproduce the stored process hash.
    #[error("voting-process hash does not match its committed fields")]
    HashMismatch,
}

/// Immutable content-addressed inputs to one Subject-mode voting process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    try_from = "VotingProcessSnapshotWire",
    into = "VotingProcessSnapshotWire"
)]
pub struct VotingProcessSnapshotV1 {
    domain_id: GovernanceDomainId,
    proposal_id: ProposalId,
    proposal_commitment_hash: [u8; 32],
    decision_rule: DecisionRuleRefV1,
    electorate: Vec<SubjectElectorateEntryV1>,
    ordered_effect_hashes: Vec<[u8; 32]>,
    process_hash: [u8; 32],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VotingProcessSnapshotWire {
    domain_id: GovernanceDomainId,
    proposal_id: ProposalId,
    proposal_commitment_hash: [u8; 32],
    decision_rule: DecisionRuleRefV1,
    electorate: Vec<SubjectElectorateEntryV1>,
    ordered_effect_hashes: Vec<[u8; 32]>,
    process_hash: [u8; 32],
}

impl VotingProcessSnapshotV1 {
    /// Construct a snapshot, sorting the electorate by raw Subject bytes and refusing duplicates.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        domain_id: GovernanceDomainId,
        proposal_id: ProposalId,
        proposal_commitment_hash: [u8; 32],
        decision_rule: DecisionRuleRefV1,
        mut electorate: Vec<SubjectElectorateEntryV1>,
        ordered_effect_hashes: Vec<[u8; 32]>,
    ) -> Result<Self, VotingProcessSnapshotError> {
        if domain_id.0.is_empty() {
            return Err(VotingProcessSnapshotError::EmptyDomain);
        }
        if proposal_id.0.is_empty() {
            return Err(VotingProcessSnapshotError::EmptyProposal);
        }
        if electorate.is_empty() {
            return Err(VotingProcessSnapshotError::EmptyElectorate);
        }
        for entry in &electorate {
            check_position(entry.evaluation_position)?;
        }
        electorate.sort_by_key(|entry| *entry.subject.as_bytes());
        for pair in electorate.windows(2) {
            if pair[0].subject == pair[1].subject {
                return Err(VotingProcessSnapshotError::DuplicateSubject {
                    subject: pair[0].subject.to_string(),
                });
            }
        }
        let process_hash = compute_process_hash(
            &domain_id,
            &proposal_id,
            &proposal_commitment_hash,
            decision_rule,
            &electorate,
            &ordered_effect_hashes,
        );
        Ok(Self {
            domain_id,
            proposal_id,
            proposal_commitment_hash,
            decision_rule,
            electorate,
            ordered_effect_hashes,
            process_hash,
        })
    }

    /// Governance domain frozen by the process.
    pub fn domain_id(&self) -> &GovernanceDomainId {
        &self.domain_id
    }

    /// Proposal frozen by the process.
    pub fn proposal_id(&self) -> &ProposalId {
        &self.proposal_id
    }

    /// Commitment to the exact proposal/effect payload.
    pub const fn proposal_commitment_hash(&self) -> &[u8; 32] {
        &self.proposal_commitment_hash
    }

    /// Frozen decision-rule reference.
    pub const fn decision_rule(&self) -> &DecisionRuleRefV1 {
        &self.decision_rule
    }

    /// Canonically sorted Subject electorate.
    pub fn electorate(&self) -> &[SubjectElectorateEntryV1] {
        &self.electorate
    }

    /// Ordered effect commitments; order is part of the process hash.
    pub fn ordered_effect_hashes(&self) -> &[[u8; 32]] {
        &self.ordered_effect_hashes
    }

    /// Content hash identifying this exact frozen process.
    pub const fn process_hash(&self) -> &[u8; 32] {
        &self.process_hash
    }
}

/// Compute the process hash from validated, canonically ordered inputs.
pub fn compute_process_hash(
    domain_id: &GovernanceDomainId,
    proposal_id: &ProposalId,
    proposal_commitment_hash: &[u8; 32],
    decision_rule: DecisionRuleRefV1,
    electorate: &[SubjectElectorateEntryV1],
    ordered_effect_hashes: &[[u8; 32]],
) -> [u8; 32] {
    let mut hasher = CanonicalHasher::new(VOTING_PROCESS_SNAPSHOT_TAG);
    hasher
        .str(&domain_id.0)
        .str(&proposal_id.0)
        .digest(proposal_commitment_hash)
        .u64(decision_rule.version())
        .digest(decision_rule.rule_hash())
        .u64(electorate.len() as u64);
    for entry in electorate {
        hasher
            .digest(entry.subject.as_bytes())
            .digest(entry.admission_hash.as_bytes())
            .digest(entry.recognition_hash.as_bytes())
            .u64(entry.evaluation_position);
    }
    hasher.u64(ordered_effect_hashes.len() as u64);
    for (index, effect_hash) in (1u64..).zip(ordered_effect_hashes) {
        hasher.u64(index).digest(effect_hash);
    }
    hasher.finish()
}

fn check_position(position: u64) -> Result<(), VotingProcessSnapshotError> {
    if position == 0 || position > MAX_POSITION {
        return Err(VotingProcessSnapshotError::PositionOutOfRange(position));
    }
    Ok(())
}

impl From<SubjectElectorateEntryV1> for SubjectElectorateEntryWire {
    fn from(value: SubjectElectorateEntryV1) -> Self {
        Self {
            subject: *value.subject.as_bytes(),
            admission_hash: *value.admission_hash.as_bytes(),
            recognition_hash: *value.recognition_hash.as_bytes(),
            evaluation_position: value.evaluation_position,
        }
    }
}

impl TryFrom<SubjectElectorateEntryWire> for SubjectElectorateEntryV1 {
    type Error = VotingProcessSnapshotError;

    fn try_from(value: SubjectElectorateEntryWire) -> Result<Self, Self::Error> {
        check_position(value.evaluation_position)?;
        Ok(Self {
            subject: SubjectId::from_bytes(value.subject),
            admission_hash: AdmissionHash::from_bytes(value.admission_hash),
            recognition_hash: RecognitionHash::from_bytes(value.recognition_hash),
            evaluation_position: value.evaluation_position,
        })
    }
}

impl From<VotingProcessSnapshotV1> for VotingProcessSnapshotWire {
    fn from(value: VotingProcessSnapshotV1) -> Self {
        Self {
            domain_id: value.domain_id,
            proposal_id: value.proposal_id,
            proposal_commitment_hash: value.proposal_commitment_hash,
            decision_rule: value.decision_rule,
            electorate: value.electorate,
            ordered_effect_hashes: value.ordered_effect_hashes,
            process_hash: value.process_hash,
        }
    }
}

impl TryFrom<VotingProcessSnapshotWire> for VotingProcessSnapshotV1 {
    type Error = VotingProcessSnapshotError;

    fn try_from(value: VotingProcessSnapshotWire) -> Result<Self, Self::Error> {
        let expected = Self::new(
            value.domain_id,
            value.proposal_id,
            value.proposal_commitment_hash,
            value.decision_rule,
            value.electorate,
            value.ordered_effect_hashes,
        )?;
        if expected.process_hash != value.process_hash {
            return Err(VotingProcessSnapshotError::HashMismatch);
        }
        Ok(expected)
    }
}
