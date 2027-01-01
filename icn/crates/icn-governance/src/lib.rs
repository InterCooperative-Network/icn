//! ICN Governance - Substrate for community decision-making
#![allow(missing_docs)]
#![deny(clippy::unwrap_used, clippy::expect_used)]
// Allow unwrap/expect in test code - panics are acceptable for tests
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
//!
//! This crate provides governance primitives for decentralized decision-making
//! in cooperative networks. It is designed as a substrate: democratic by default,
//! configurable by communities, and extensible via contracts.
//!
//! # Core Concepts
//!
//! - **GovernanceDomain**: A decision space (organization, coop, etc.)
//! - **Proposal**: A decision to be made with title, description, and payload
//! - **Vote**: A member's choice on a proposal (for/against/abstain)
//! - **GovernanceProfile**: Rules for evaluating votes and determining outcomes
//! - **MembershipConfig**: Who is eligible to vote
//!
//! # Example
//!
//! ```rust
//! use icn_governance::*;
//!
//! // Create a cooperative governance domain
//! let domain = GovernanceDomain::new(
//!     "tech-coop".to_string(),
//!     GovernanceConfig::cooperative_default(),
//! );
//! ```

pub mod actor_model;
#[allow(missing_docs)]
pub mod amendment;
#[allow(missing_docs)]
pub mod appeal;
#[allow(missing_docs)]
pub mod charter;
#[allow(missing_docs)]
pub mod charter_store;
pub mod config;
#[allow(missing_docs)]
pub mod delegation;
#[allow(missing_docs)]
pub mod discussion;
pub mod domain;
#[allow(missing_docs)]
pub mod effect_manifest;
#[allow(missing_docs)]
pub mod error;
pub mod gate;
pub mod handle;
pub mod institutional_domain;
#[allow(missing_docs)]
pub mod invariant_gate;
pub mod member_vote_action;
pub mod membership;
#[allow(missing_docs)]
pub mod message;
#[allow(missing_docs)]
pub mod power_diff;
pub mod profile;
pub mod proof;
#[allow(missing_docs)]
pub mod proposal;
#[allow(missing_docs)]
pub mod protocol;
#[allow(missing_docs)]
pub mod protocol_defaults;
#[allow(missing_docs)]
pub mod protocol_store;
#[allow(missing_docs)]
pub mod protocol_validation;
pub mod replication;
#[allow(missing_docs)]
pub mod resolver;
#[allow(missing_docs)]
pub mod sdis;
pub mod semantic_proposal;
#[allow(missing_docs)]
pub mod steward;
#[allow(missing_docs)]
pub mod steward_store;
pub mod store;
pub mod subject_membership;
pub mod subject_recognition;
pub mod subject_vote_set;
pub mod suspension;
pub mod tally;
pub mod verify;
pub mod vote;
pub mod vote_principal;
pub mod voting_process;

// Action items for meeting/task tracking
pub mod action_item;
pub mod bootstrap;

// Institutional structure + event model (Tranche 2)
pub mod activity;
pub mod meeting;
pub mod parent;
pub mod program;
pub mod structure;

// Orphan cleanup (Phase 21)
pub mod orphan_cleanup;

// Proposal cleanup and archival
pub mod proposal_cleanup;

// Constitutional object model (ADR-0014): types-first, behavior-neutral.
// Authority: AuthorityClass, AuthorityGrant, TypedScope + compatibility bridge.
// Mandate: the constitutional mediation layer between decision and execution.
pub mod authority;
pub mod mandate;

pub use actor_model::{ActorModelError, HumanActorModel, LegacyRailOp};
pub use amendment::{
    Amendment, AmendmentChange, AmendmentId, AmendmentScope, AmendmentStatus, AmendmentType,
    ChangeTarget, ChangeType, Ratification, RatificationRequirements, RatificationResult,
    RatifierType,
};
pub use appeal::{
    Appeal, AppealDeadlines, AppealEvidence, AppealGrounds, AppealId, AppealOutcome, AppealRemedy,
    AppealResponse, AppealScope, AppealStatus, AppealType, EvidenceType, ResponseType,
};
pub use charter::{
    AmendmentRef, ArbitratorSelection, Charter, CharterId, CharterStatus, ContributionRouting,
    DisputePolicy, EconomicPolicy, FeePeriod, FounderSignature, MembershipFee, MembershipPolicy,
    OrgType,
};
pub use charter_store::{CharterStore, CharterStoreBackend, InMemoryCharterStore};
pub use config::{
    default_max_execution_delay, DecisionMode, EmergencyThresholds, GovernanceConfig,
    GovernanceParams, ProposalThresholds,
};
pub use delegation::{
    scopes_overlap, Delegation, DelegationError, DelegationId, DelegationManager, DelegationScope,
    ProposalDomainLookup, DEFAULT_MAX_DELEGATION_DEPTH,
};
pub use discussion::{
    Comment, CommentId, Discussion, DiscussionError, DiscussionStore, InMemoryDiscussionStore,
};
pub use domain::{GovernanceDomain, GovernanceDomainId};
pub use error::{GovernanceError, Result};
pub use gate::{check_execution_gate, GateError};
pub use handle::GovernanceOps;
pub use institutional_domain::{
    DomainPolicy, DomainPolicyId, DomainPolicyRef, InstitutionalDomain, InstitutionalDomainError,
};
pub use membership::{MembershipConfig, MembershipSource};
pub use message::{GovernanceMessage, ProposalOutcome, TallySnapshot};
pub use profile::{DecisionOutcome, GovernanceProfile, GovernanceProfileId, GovernanceRule};
pub use proof::{
    ActionItemCompletionReceipt, ActionItemCompletionReceiptV2, ActionItemCompletionReceiptV2Error,
    ActionItemTransition, ActivationCrossedReceipt, DecisionRecordedReceipt, DeliberationEntryKind,
    DeliberationEntryRecordedReceipt, EvidencePacketExportPreparedReceipt,
    EvidencePacketMadeAvailableReceipt, EvidencePacketProducedReceipt,
    EvidencePacketReceiptSetError, EvidencePacketSourceRef, GovernanceDecisionAttestation,
    GovernanceDecisionReceipt, GovernanceDecisionReceiptV2, GovernanceDecisionReceiptV2Error,
    GovernanceDecisionReceiptV3, GovernanceDecisionReceiptV3Error, GovernanceProof,
    GovernanceProofV2, MandateGrantRef, MandateGrantRefError, MandateGrantRefTarget,
    MeetingAttendanceReceipt, MeetingAttendanceReceiptV2, MeetingAttendanceReceiptV2Error,
    MeetingAttendanceTransition, MutationAppliedReceipt, MutationPlanRecordedReceipt,
    NoMandateReason, ProcessGateKind, ProcessGateResult, ProcessGateResultReceipt,
    ProcessSessionOpenedReceipt, ProofOutcome, ReceiptMandateAttestation,
};
pub use proposal::{
    AllocationOption, DataSharingLevel, DisputeResolutionMethod, DisputeResolutionOutcome,
    ExecutionClosureClass, FederationProposal, FederationTerms, ForcedOutcome, MembershipAction,
    Proposal, ProposalId, ProposalPayload, ProposalScope, ProposalState, ResourceAccessAction,
    TreasuryApprovalType, TreasuryProposalOperation, Version, MAX_REPRESENTABLE_DEADLINE_SECS,
};
pub use resolver::{MembershipResolver, StaticMembershipResolver, TrustServiceMembershipResolver};
pub use sdis::{
    AttestationType, InstitutionalAuthority, JurisdictionTier, RevocationTarget, SdisProposal,
    SdisVotingRequirements, StewardPenalty, StewardStats, ThresholdOp, ThresholdType,
};
pub use semantic_proposal::{
    SemanticProposalCommitmentError, SemanticProposalCommitmentV1, SEMANTIC_EFFECT_COMMITMENT_TAG,
    SEMANTIC_PROPOSAL_COMMITMENT_TAG,
};
pub use steward::{
    AttestationType as StewardAttestationType, ContactMethod, DisputeOutcome, StewardAttestation,
    StewardContact, StewardId, StewardRecord, StewardStatus,
};
pub use steward_store::{InMemoryStewardStore, StewardStore, StewardStoreBackend};
pub use store::{GovernanceStore, InMemoryGovernanceStore, PaginatedResult};
pub use subject_membership::{
    AdmissionBasisHash, AdmissionHash, SubjectAdmissionError, SubjectAdmissionPolicy,
    SubjectAdmissionV1,
};
pub use suspension::{StandingRefusal, SuspensionStanding};
pub use tally::{
    compute_detailed_tally_with_delegations, compute_tally_with_delegations, DelegatedTallyResult,
    VoteTally,
};
pub use vote::{Vote, VoteChoice};
pub use vote_principal::{
    acts_for, distinct_principals, effective_votes, ensure_has_not_voted, prior_act_for,
    DelegationResolution, DelegationStep, VotingPrincipal,
};
pub use voting_process::{
    DecisionRuleRefV1, SubjectElectorateEntryV1, VotingProcessSnapshotError,
    VotingProcessSnapshotV1,
};

// Protocol governance types (Phase 20)
pub use protocol::{
    ParameterChange, ParameterConstraints, ParameterScope, ParameterValidationError,
    ParameterValue, PendingChangeId, PendingChangeStatus, PendingParameterChange,
    ProtocolChangeProposal, ProtocolParameter,
};
pub use protocol_defaults::{default_parameters, get_default_parameter, ParameterCategory};
pub use protocol_store::{
    InMemoryParameterStore, ParameterStoreError, ProtocolParameterStore, SledParameterStore,
};
pub use protocol_validation::{
    validate_parameter_update, validate_parameter_value, validate_scope_override, validate_version,
};

// Orphan cleanup types (Phase 21)
pub use orphan_cleanup::{
    cleanup_orphan_parameters, cleanup_orphan_parameters_sync, count_orphan_parameters,
    OrphanCleanupConfig, OrphanCleanupResult, OrphanDetail,
};

// Proposal cleanup and archival types
pub use proposal_cleanup::{CleanupStats, ProposalArchive, ProposalCleanupTask, ProposalRetention};

// Action item types
pub use action_item::{
    ActionItem, ActionItemFilter, ActionItemId, ActionItemNote, ActionItemPriority, ActionItemSpec,
    ActionItemStatus, ActionItemStore, ActionItemStoreBackend, DerivedItemCreate,
    InMemoryActionItemStore,
};
pub use activity::{
    Activity, ActivityId, ActivityKind, ActivityStatus, ActivityStoreBackend, InMemoryActivityStore,
};
pub use bootstrap::{
    ActivityProgramSeedManifest, BootstrapActivityRecord, BootstrapCharterRef,
    BootstrapEntityRecord, BootstrapEntityType, BootstrapGovernanceDomainRecord,
    BootstrapMilestoneRecord, BootstrapOperation, BootstrapPersonDirectoryEntry, BootstrapPlan,
    BootstrapProgramKindName, BootstrapProgramKindSpec, BootstrapProgramRecord,
    BootstrapRoleAssignmentRecord, BootstrapSeedKind, BootstrapSeedManifest, BootstrapSeedRef,
    BootstrapStructureRecord, EntitySeedManifest, GovernanceDomainSeedManifest,
    InstitutionBootstrapManifest, MilestoneTemplateSeedManifest, PersonDirectorySeedManifest,
    RoleAssignmentSeedManifest, StructureSeedManifest,
};
pub use meeting::{
    AgendaItem, AgendaItemId, AttendanceStatus, InMemoryMeetingStore, Meeting, MeetingAttendee,
    MeetingId, MeetingRole, MeetingStatus, MeetingStoreBackend,
};
pub use parent::InstitutionalParent;
pub use program::{
    InMemoryMilestoneStore, InMemoryProgramStore, Milestone, MilestoneId, MilestoneStatus,
    MilestoneStoreBackend, Program, ProgramId, ProgramKind, ProgramStatus, ProgramStoreBackend,
};
pub use structure::{
    InMemoryStructureStore, RoleAssignment, RoleAssignmentId, Structure, StructureId,
    StructureKind, StructureStatus, StructureStoreBackend,
};

// Constitutional object model (ADR-0014) re-exports
pub use authority::{
    parse_authority_scope_strings, AmountCeiling, AmountUnit, AuthorityClass, AuthorityGrant,
    AuthorityGrantId, DecisionProvenance, Grantee, GrantorEntityId, TimeWindow, TypedScope,
};
pub use mandate::{Mandate, MandateError, MandateId, MandateStatus};

/// Unix timestamp in seconds
pub type Timestamp = u64;
