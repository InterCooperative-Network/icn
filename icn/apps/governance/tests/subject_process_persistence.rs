//! Durable create-once storage for the first R-136 Subject-governance boundary.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Barrier};

use ed25519_dalek::SigningKey;
use icn_governance::member_vote_action::sign_member_vote_action;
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
    VoteChoice,
};
use icn_governance_actor::{GovernanceStateStore, SledGovernanceStateStore};
use icn_identity::authority_log::{ContinuityRoot, PrincipalKey};
use icn_identity::subject_context::{
    incept_subject_context_v1, ContextSalt, SubjectContextDescriptor, SubjectContextGenesisV1,
};
use icn_identity::Did;
use icn_store::{SledStore, Store};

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

fn ballot_snapshot(admission: &SubjectAdmissionV1) -> VotingProcessSnapshotV1 {
    let commitment = SemanticProposalCommitmentV1::from_payload(&proposal().payload).unwrap();
    VotingProcessSnapshotV1::new(
        GovernanceDomainId::new(DOMAIN),
        ProposalId::new(PROPOSAL),
        *commitment.proposal_hash(),
        DecisionRuleRefV1::new(1, [0x41; 32]).unwrap(),
        vec![SubjectElectorateEntryV1::new(admission, 1).unwrap()],
        commitment.ordered_effect_hashes().to_vec(),
    )
    .unwrap()
}

fn seeded_ballot_state() -> (
    SledGovernanceStateStore,
    SubjectAdmissionV1,
    VotingProcessSnapshotV1,
) {
    let state = SledGovernanceStateStore::new(Arc::new(SledStore::temporary().unwrap()));
    seed(&state);
    let admitted = admission(0x51);
    state.create_subject_admission(&admitted).unwrap();
    let frozen = ballot_snapshot(&admitted);
    state.create_voting_process_snapshot(&frozen).unwrap();
    (state, admitted, frozen)
}

fn signed_ballot(
    frozen: &VotingProcessSnapshotV1,
    admitted: &SubjectAdmissionV1,
    choice: VoteChoice,
    comment: &str,
) -> icn_identity::device_authority::SignedDeviceAct {
    let device_key = SigningKey::from_bytes(&seq(0x40));
    let device = PrincipalKey::try_from_verifying_key(device_key.verifying_key()).unwrap();
    sign_member_vote_action(
        frozen,
        *admitted.subject(),
        device,
        &device_key,
        choice,
        Some(comment.into()),
    )
    .unwrap()
}

#[test]
fn first_verified_subject_ballot_is_persisted_and_reloaded() {
    let (state, admitted, frozen) = seeded_ballot_state();
    let signed = signed_ballot(&frozen, &admitted, VoteChoice::For, "bounded alpha ballot");

    let created = state
        .create_subject_ballot(&ProposalId::new(PROPOSAL), &signed)
        .unwrap();
    let reloaded = state
        .get_subject_ballot(&ProposalId::new(PROPOSAL), admitted.subject())
        .unwrap()
        .unwrap();

    assert_eq!(created.action_id(), reloaded.action_id());
    assert_eq!(reloaded.subject(), admitted.subject());
    assert_eq!(reloaded.process_hash(), frozen.process_hash());
    assert_eq!(reloaded.choice(), VoteChoice::For);
    assert_eq!(reloaded.comment(), Some("bounded alpha ballot"));
}

#[test]
fn exact_subject_ballot_replay_is_idempotent() {
    let (state, admitted, frozen) = seeded_ballot_state();
    let signed = signed_ballot(&frozen, &admitted, VoteChoice::For, "same action");

    let first = state
        .create_subject_ballot(&ProposalId::new(PROPOSAL), &signed)
        .unwrap();
    let replay = state
        .create_subject_ballot(&ProposalId::new(PROPOSAL), &signed)
        .unwrap();

    assert_eq!(replay.action_id(), first.action_id());
    assert_eq!(replay.choice(), VoteChoice::For);
    assert_eq!(replay.comment(), Some("same action"));
}

#[test]
fn distinct_second_subject_ballot_conflicts_without_mutation() {
    let (state, admitted, frozen) = seeded_ballot_state();
    let first = signed_ballot(&frozen, &admitted, VoteChoice::For, "first ballot");
    let second = signed_ballot(
        &frozen,
        &admitted,
        VoteChoice::Against,
        "replacement attempt",
    );
    let first_verified = state
        .create_subject_ballot(&ProposalId::new(PROPOSAL), &first)
        .unwrap();

    let err = state
        .create_subject_ballot(&ProposalId::new(PROPOSAL), &second)
        .unwrap_err();
    assert!(err
        .to_string()
        .contains("different subject ballot already exists"));

    let retained = state
        .get_subject_ballot(&ProposalId::new(PROPOSAL), admitted.subject())
        .unwrap()
        .unwrap();
    assert_eq!(retained.action_id(), first_verified.action_id());
    assert_eq!(retained.choice(), VoteChoice::For);
    assert_eq!(retained.comment(), Some("first ballot"));
}

#[test]
fn subject_ballot_survives_restart_and_is_reverified() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("governance");
    let admitted = admission(0x51);
    let frozen = ballot_snapshot(&admitted);
    let signed = signed_ballot(&frozen, &admitted, VoteChoice::Abstain, "restart proof");
    let expected_action_id;

    {
        let state = SledGovernanceStateStore::new(Arc::new(SledStore::open(&path).unwrap()));
        seed(&state);
        state.create_subject_admission(&admitted).unwrap();
        state.create_voting_process_snapshot(&frozen).unwrap();
        expected_action_id = state
            .create_subject_ballot(&ProposalId::new(PROPOSAL), &signed)
            .unwrap()
            .action_id();
    }

    let reopened = SledGovernanceStateStore::new(Arc::new(SledStore::open(&path).unwrap()));
    let loaded = reopened
        .get_subject_ballot(&ProposalId::new(PROPOSAL), admitted.subject())
        .unwrap()
        .unwrap();
    assert_eq!(loaded.action_id(), expected_action_id);
    assert_eq!(loaded.choice(), VoteChoice::Abstain);
    assert_eq!(loaded.comment(), Some("restart proof"));
}

#[test]
fn corrupt_subject_ballot_evidence_fails_closed_on_read() {
    let raw = Arc::new(SledStore::temporary().unwrap());
    let state = SledGovernanceStateStore::new(raw.clone());
    seed(&state);
    let admitted = admission(0x51);
    state.create_subject_admission(&admitted).unwrap();
    let frozen = ballot_snapshot(&admitted);
    state.create_voting_process_snapshot(&frozen).unwrap();
    let signed = signed_ballot(&frozen, &admitted, VoteChoice::For, "tamper target");
    state
        .create_subject_ballot(&ProposalId::new(PROPOSAL), &signed)
        .unwrap();

    let mut key = b"gov:subject-ballot:v1:".to_vec();
    key.extend_from_slice(frozen.process_hash());
    key.extend_from_slice(admitted.subject().as_bytes());
    let mut bytes = raw.get(&key).unwrap().unwrap();
    let last = bytes.last_mut().unwrap();
    *last ^= 0x01;
    raw.put(&key, &bytes).unwrap();

    assert!(state
        .get_subject_ballot(&ProposalId::new(PROPOSAL), admitted.subject())
        .is_err());
}

#[test]
fn ballot_read_refuses_a_snapshot_detached_from_the_stored_proposal() {
    let raw = Arc::new(SledStore::temporary().unwrap());
    let state = SledGovernanceStateStore::new(raw.clone());
    seed(&state);
    let admitted = admission(0x51);
    state.create_subject_admission(&admitted).unwrap();
    let frozen = ballot_snapshot(&admitted);
    state.create_voting_process_snapshot(&frozen).unwrap();
    let signed = signed_ballot(&frozen, &admitted, VoteChoice::For, "bound proposal");
    state
        .create_subject_ballot(&ProposalId::new(PROPOSAL), &signed)
        .unwrap();

    let mut changed = proposal();
    if let ProposalPayload::Treasury {
        operation: TreasuryProposalOperation::Spend { amount, .. },
    } = &mut changed.payload
    {
        *amount = 999;
    } else {
        unreachable!("fixture is a treasury spend");
    }
    raw.put(
        format!("gov:proposal:{PROPOSAL}").as_bytes(),
        &serde_json::to_vec(&changed).unwrap(),
    )
    .unwrap();

    let err = state
        .get_subject_ballot(&ProposalId::new(PROPOSAL), admitted.subject())
        .unwrap_err();
    assert!(err
        .to_string()
        .contains("does not match the stored proposal"));
}

#[test]
fn concurrent_distinct_subject_ballots_have_exactly_one_winner() {
    let (state, admitted, frozen) = seeded_ballot_state();
    let state = Arc::new(state);
    let barrier = Arc::new(Barrier::new(3));
    let first = signed_ballot(&frozen, &admitted, VoteChoice::For, "concurrent first");
    let second = signed_ballot(&frozen, &admitted, VoteChoice::Against, "concurrent second");
    let proposal_id = ProposalId::new(PROPOSAL);

    let run = |signed| {
        let state = state.clone();
        let barrier = barrier.clone();
        let proposal_id = proposal_id.clone();
        std::thread::spawn(move || {
            barrier.wait();
            state
                .create_subject_ballot(&proposal_id, &signed)
                .map(|verified| verified.action_id())
        })
    };
    let first_thread = run(first);
    let second_thread = run(second);
    barrier.wait();
    let first_result = first_thread.join().unwrap();
    let second_result = second_thread.join().unwrap();

    assert_ne!(first_result.is_ok(), second_result.is_ok());
    let winner = first_result.or(second_result).unwrap();
    let retained = state
        .get_subject_ballot(&proposal_id, admitted.subject())
        .unwrap()
        .unwrap();
    assert_eq!(retained.action_id(), winner);
}

#[test]
fn stored_subject_ballots_derive_a_verified_vote_set() {
    let (state, admitted, frozen) = seeded_ballot_state();
    let signed = signed_ballot(&frozen, &admitted, VoteChoice::Against, "count me");
    let ballot = state
        .create_subject_ballot(&ProposalId::new(PROPOSAL), &signed)
        .unwrap();

    let vote_set = state
        .get_subject_vote_set(&ProposalId::new(PROPOSAL))
        .unwrap();

    assert_eq!(vote_set.process_hash(), frozen.process_hash());
    assert_eq!(vote_set.for_votes(), 0);
    assert_eq!(vote_set.against_votes(), 1);
    assert_eq!(vote_set.abstain_votes(), 0);
    assert_eq!(vote_set.ballots()[0].action_id(), &ballot.action_id());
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
