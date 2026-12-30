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
    Proposal, ProposalId, ProposalPayload,
};
use icn_governance_actor::{GovernanceStateStore, SledGovernanceStateStore};
use icn_identity::authority_log::{ContinuityRoot, PrincipalKey};
use icn_identity::subject_context::{
    incept_subject_context_v1, ContextSalt, SubjectContextDescriptor,
};
use icn_identity::KeyPair;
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

fn recognition() -> SubjectRecognitionV1 {
    let descriptor =
        SubjectContextDescriptor::governance_domain_v1(DOMAIN, ContextSalt::from_bytes(seq(0x81)))
            .unwrap();
    let root = ContinuityRoot::new(seq(0x80), descriptor.context_nonce(), 4);
    let device =
        PrincipalKey::try_from_verifying_key(SigningKey::from_bytes(&seq(0x40)).verifying_key())
            .unwrap();
    let genesis = incept_subject_context_v1(&descriptor, &root, device).unwrap();
    SubjectRecognitionV1::recognize_bootstrap_rehearsal(&GovernanceDomainId::new(DOMAIN), &genesis)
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

fn proposal() -> Proposal {
    let proposer = KeyPair::generate().unwrap().did().clone();
    let mut proposal = Proposal::new(
        GovernanceDomainId::new(DOMAIN),
        proposer,
        "Bounded allocation".into(),
        "R-136 storage boundary".into(),
        ProposalPayload::Text {
            body: "commitment supplied separately".into(),
        },
    );
    proposal.id = ProposalId::new(PROPOSAL);
    proposal
}

fn snapshot(admission: &SubjectAdmissionV1, rule_version: u64) -> VotingProcessSnapshotV1 {
    VotingProcessSnapshotV1::new(
        GovernanceDomainId::new(DOMAIN),
        ProposalId::new(PROPOSAL),
        [0x31; 32],
        DecisionRuleRefV1::new(rule_version, [0x41; 32]).unwrap(),
        vec![SubjectElectorateEntryV1::new(admission, 7).unwrap()],
        vec![[0x61; 32], [0x62; 32]],
    )
    .unwrap()
}

fn seed(state: &SledGovernanceStateStore) {
    state.save_domain(&subject_domain()).unwrap();
    state.create_proposal(&proposal()).unwrap();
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
    let admitted = admission(0x51);
    state.create_subject_admission(&admitted).unwrap();
    assert!(state
        .create_voting_process_snapshot(&snapshot(&admitted, 1))
        .unwrap_err()
        .to_string()
        .contains("not snapshot domain"));
}
