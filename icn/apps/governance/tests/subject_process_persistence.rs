//! Durable create-once storage for the first R-136 Subject-governance boundary.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use ed25519_dalek::SigningKey;
use icn_governance::subject_membership::{
    AdmissionBasisHash, SubjectAdmissionPolicy, SubjectAdmissionV1,
};
use icn_governance::subject_recognition::SubjectRecognitionV1;
use icn_governance::voting_process::{
    DecisionRuleRefV1, SubjectElectorateEntryV1, VotingProcessSnapshotV1,
};
use icn_governance::{
    GovernanceConfig, GovernanceDomain, GovernanceDomainId, HumanActorModel, MembershipConfig,
    Proposal, ProposalId, ProposalPayload, SemanticProposalCommitmentV1, TreasuryProposalOperation,
};
use icn_governance_actor::{GovernanceStateStore, SledGovernanceStateStore};
use icn_identity::authority_log::{ContinuityRoot, PrincipalKey};
use icn_identity::subject_context::{
    incept_subject_context_v1, ContextSalt, SubjectContextDescriptor, SubjectContextGenesisV1,
};
use icn_identity::Did;
use icn_store::SledStore;

const DOMAIN: &str = "coop.example.governance";
const PROPOSAL: &str = "proposal-r136";

fn seq(start: u8) -> [u8; 32] {
    let mut bytes = [0u8; 32];
    for (i, slot) in bytes.iter_mut().enumerate() {
        *slot = start.wrapping_add(i as u8);
    }
    bytes
}

fn genesis() -> SubjectContextGenesisV1 {
    let descriptor =
        SubjectContextDescriptor::governance_domain_v1(DOMAIN, ContextSalt::from_bytes(seq(0x81)))
            .unwrap();
    let root = ContinuityRoot::new(seq(0x80), descriptor.context_nonce(), 4);
    let device =
        PrincipalKey::try_from_verifying_key(SigningKey::from_bytes(&seq(0x40)).verifying_key())
            .unwrap();
    incept_subject_context_v1(&descriptor, &root, device).unwrap()
}

fn recognition() -> SubjectRecognitionV1 {
    SubjectRecognitionV1::recognize_bootstrap_rehearsal(
        &GovernanceDomainId::new(DOMAIN),
        &genesis(),
    )
    .unwrap()
}

struct Permit([u8; 32]);

impl SubjectAdmissionPolicy for Permit {
    fn permits(&self, _recognition: &SubjectRecognitionV1, basis: &AdmissionBasisHash) -> bool {
        basis.as_bytes() == &self.0
    }
}

fn admission(basis: u8) -> SubjectAdmissionV1 {
    let bytes = [basis; 32];
    SubjectAdmissionV1::admit(
        &recognition(),
        AdmissionBasisHash::from_bytes(bytes),
        &Permit(bytes),
    )
    .unwrap()
}

fn subject_domain() -> GovernanceDomain {
    let mut config = GovernanceConfig::cooperative_default();
    config.membership = MembershipConfig::static_list(vec![]);
    GovernanceDomain::with_id(
        GovernanceDomainId::new(DOMAIN),
        "R-136 assembly".into(),
        config,
    )
    .with_human_actor_model(HumanActorModel::ContextSubjectV1)
    .unwrap()
}

fn did(seed: u8) -> Did {
    Did::from_public_key(&SigningKey::from_bytes(&[seed; 32]).verifying_key())
}

fn proposal() -> Proposal {
    let mut proposal = Proposal::new(
        GovernanceDomainId::new(DOMAIN),
        did(0x33),
        "Bounded allocation".into(),
        "R-136 storage boundary".into(),
        ProposalPayload::Treasury {
            operation: TreasuryProposalOperation::Spend {
                treasury_did: did(0x11),
                amount: 10,
                currency: "compute-hours".into(),
                recipient: did(0x22),
                memo: "R-136 bounded direct spend".into(),
                nonce: 7,
            },
        },
    );
    proposal.id = ProposalId::new(PROPOSAL);
    proposal
}

fn snapshot(admission: &SubjectAdmissionV1, rule_version: u64) -> VotingProcessSnapshotV1 {
    let commitment = SemanticProposalCommitmentV1::from_payload(&proposal().payload).unwrap();
    VotingProcessSnapshotV1::new(
        GovernanceDomainId::new(DOMAIN),
        ProposalId::new(PROPOSAL),
        *commitment.proposal_hash(),
        DecisionRuleRefV1::new(rule_version, [0x41; 32]).unwrap(),
        vec![SubjectElectorateEntryV1::new(admission, 7).unwrap()],
        commitment.ordered_effect_hashes().to_vec(),
    )
    .unwrap()
}

fn seed(state: &SledGovernanceStateStore) {
    state.save_domain(&subject_domain()).unwrap();
    state.create_proposal(&proposal()).unwrap();
    state
        .create_subject_recognition(&recognition(), &genesis())
        .unwrap();
}

#[test]
fn snapshot_refuses_a_caller_chosen_proposal_commitment() {
    let state = SledGovernanceStateStore::new(Arc::new(SledStore::temporary().unwrap()));
    seed(&state);
    let admitted = admission(0x51);
    state.create_subject_admission(&admitted).unwrap();

    let caller_chosen = VotingProcessSnapshotV1::new(
        GovernanceDomainId::new(DOMAIN),
        ProposalId::new(PROPOSAL),
        [0x31; 32],
        DecisionRuleRefV1::new(1, [0x41; 32]).unwrap(),
        vec![SubjectElectorateEntryV1::new(&admitted, 7).unwrap()],
        vec![[0x61; 32]],
    )
    .unwrap();
    let err = state
        .create_voting_process_snapshot(&caller_chosen)
        .unwrap_err();
    assert!(err
        .to_string()
        .contains("does not match the stored proposal"));
    assert!(state
        .get_voting_process_snapshot(&ProposalId::new(PROPOSAL))
        .unwrap()
        .is_none());
}

#[test]
fn recognition_evidence_is_idempotent_and_survives_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("governance");
    let recognized = recognition();
    let genesis = genesis();

    {
        let state = SledGovernanceStateStore::new(Arc::new(SledStore::open(&path).unwrap()));
        state.save_domain(&subject_domain()).unwrap();
        state
            .create_subject_recognition(&recognized, &genesis)
            .unwrap();
        state
            .create_subject_recognition(&recognized, &genesis)
            .unwrap();
    }

    let reopened = SledGovernanceStateStore::new(Arc::new(SledStore::open(&path).unwrap()));
    assert_eq!(
        reopened
            .get_subject_recognition(&GovernanceDomainId::new(DOMAIN), recognized.subject())
            .unwrap()
            .unwrap(),
        recognized
    );
}

#[test]
fn admission_refuses_when_matching_recognition_evidence_is_missing() {
    let state = SledGovernanceStateStore::new(Arc::new(SledStore::temporary().unwrap()));
    state.save_domain(&subject_domain()).unwrap();
    let admitted = admission(0x51);

    assert!(state
        .create_subject_admission(&admitted)
        .unwrap_err()
        .to_string()
        .contains("missing subject recognition"));
    assert!(state
        .get_subject_admission(&GovernanceDomainId::new(DOMAIN), admitted.subject())
        .unwrap()
        .is_none());
}

#[test]
fn recognition_evidence_refuses_a_mismatched_genesis() {
    let state = SledGovernanceStateStore::new(Arc::new(SledStore::temporary().unwrap()));
    state.save_domain(&subject_domain()).unwrap();
    let recognized = recognition();

    let descriptor =
        SubjectContextDescriptor::governance_domain_v1(DOMAIN, ContextSalt::from_bytes(seq(0x91)))
            .unwrap();
    let root = ContinuityRoot::new(seq(0x90), descriptor.context_nonce(), 4);
    let device =
        PrincipalKey::try_from_verifying_key(SigningKey::from_bytes(&seq(0x50)).verifying_key())
            .unwrap();
    let other_genesis = incept_subject_context_v1(&descriptor, &root, device).unwrap();

    assert!(state
        .create_subject_recognition(&recognized, &other_genesis)
        .unwrap_err()
        .to_string()
        .contains("does not match the supplied genesis"));
    assert!(state
        .get_subject_recognition(&GovernanceDomainId::new(DOMAIN), recognized.subject())
        .unwrap()
        .is_none());
}

#[test]
fn exact_replays_are_idempotent_and_records_survive_restart_byte_identically() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("governance");
    let admitted = admission(0x51);
    let frozen = snapshot(&admitted, 1);
    let admission_bytes = serde_json::to_vec(&admitted).unwrap();
    let snapshot_bytes = serde_json::to_vec(&frozen).unwrap();

    {
        let state = SledGovernanceStateStore::new(Arc::new(SledStore::open(&path).unwrap()));
        seed(&state);
        state.create_subject_admission(&admitted).unwrap();
        state.create_subject_admission(&admitted).unwrap();
        state.create_voting_process_snapshot(&frozen).unwrap();
        state.create_voting_process_snapshot(&frozen).unwrap();
    }

    let reopened = SledGovernanceStateStore::new(Arc::new(SledStore::open(&path).unwrap()));
    let loaded_admission = reopened
        .get_subject_admission(&GovernanceDomainId::new(DOMAIN), admitted.subject())
        .unwrap()
        .unwrap();
    let loaded_snapshot = reopened
        .get_voting_process_snapshot(&ProposalId::new(PROPOSAL))
        .unwrap()
        .unwrap();

    assert_eq!(
        serde_json::to_vec(&loaded_admission).unwrap(),
        admission_bytes
    );
    assert_eq!(
        serde_json::to_vec(&loaded_snapshot).unwrap(),
        snapshot_bytes
    );
}

#[test]
fn different_second_records_conflict_without_replacing_the_first() {
    let state = SledGovernanceStateStore::new(Arc::new(SledStore::temporary().unwrap()));
    seed(&state);
    let first = admission(0x51);
    let different_admission = admission(0x52);
    state.create_subject_admission(&first).unwrap();
    assert!(state
        .create_subject_admission(&different_admission)
        .unwrap_err()
        .to_string()
        .contains("different subject admission"));

    let frozen = snapshot(&first, 1);
    state.create_voting_process_snapshot(&frozen).unwrap();
    assert!(state
        .create_voting_process_snapshot(&snapshot(&first, 2))
        .unwrap_err()
        .to_string()
        .contains("different voting-process snapshot"));

    assert_eq!(
        state
            .get_subject_admission(&GovernanceDomainId::new(DOMAIN), first.subject())
            .unwrap()
            .unwrap(),
        first
    );
    assert_eq!(
        state
            .get_voting_process_snapshot(&ProposalId::new(PROPOSAL))
            .unwrap()
            .unwrap(),
        frozen
    );
}

#[test]
fn snapshot_refuses_missing_or_mismatched_admission_evidence() {
    let state = SledGovernanceStateStore::new(Arc::new(SledStore::temporary().unwrap()));
    seed(&state);
    let admitted = admission(0x51);
    let frozen = snapshot(&admitted, 1);

    assert!(state
        .create_voting_process_snapshot(&frozen)
        .unwrap_err()
        .to_string()
        .contains("missing subject admission"));

    state.create_subject_admission(&admitted).unwrap();
    let mismatched = snapshot(&admission(0x52), 1);
    assert!(state
        .create_voting_process_snapshot(&mismatched)
        .unwrap_err()
        .to_string()
        .contains("does not match the frozen electorate"));
    assert!(state
        .get_voting_process_snapshot(&ProposalId::new(PROPOSAL))
        .unwrap()
        .is_none());
}

#[test]
fn subject_records_refuse_legacy_domains_and_cross_domain_proposals() {
    let legacy = SledGovernanceStateStore::new(Arc::new(SledStore::temporary().unwrap()));
    let mut legacy_config = GovernanceConfig::cooperative_default();
    legacy_config.membership = MembershipConfig::static_list(vec![]);
    legacy
        .save_domain(&GovernanceDomain::with_id(
            GovernanceDomainId::new(DOMAIN),
            "legacy DID voters".into(),
            legacy_config,
        ))
        .unwrap();
    assert!(legacy
        .create_subject_admission(&admission(0x51))
        .unwrap_err()
        .to_string()
        .contains("not ContextSubjectV1"));

    let state = SledGovernanceStateStore::new(Arc::new(SledStore::temporary().unwrap()));
    state.save_domain(&subject_domain()).unwrap();
    let mut foreign_proposal = proposal();
    foreign_proposal.domain_id = GovernanceDomainId::new("other.example.governance");
    state.create_proposal(&foreign_proposal).unwrap();
    state
        .create_subject_recognition(&recognition(), &genesis())
        .unwrap();
    let admitted = admission(0x51);
    state.create_subject_admission(&admitted).unwrap();
    assert!(state
        .create_voting_process_snapshot(&snapshot(&admitted, 1))
        .unwrap_err()
        .to_string()
        .contains("not snapshot domain"));
}
