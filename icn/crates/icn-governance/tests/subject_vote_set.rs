//! R-136 semantic close prerequisite — deterministic verified Subject vote sets.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use ed25519_dalek::SigningKey;
use icn_governance::member_vote_action::{sign_member_vote_action, verify_member_vote_action};
use icn_governance::subject_membership::{
    AdmissionBasisHash, SubjectAdmissionPolicy, SubjectAdmissionV1,
};
use icn_governance::subject_recognition::SubjectRecognitionV1;
use icn_governance::subject_vote_set::{
    SubjectVoteSetError, SubjectVoteSetV1, SUBJECT_VOTE_SET_TAG,
};
use icn_governance::voting_process::{
    DecisionRuleRefV1, SubjectElectorateEntryV1, VotingProcessSnapshotV1,
};
use icn_governance::{GovernanceDomainId, ProposalId, VoteChoice};
use icn_identity::authority_log::{
    AuthorityBody, AuthorityStore, ContinuityRoot, PrincipalKey, SignedAuthorityEvent,
};
use icn_identity::subject_context::{
    incept_subject_context_v1, ContextSalt, SubjectContextDescriptor, SubjectContextGenesisV1,
};

const DOMAIN: &str = "alpha.subject.vote-set";

fn seq(start: u8) -> [u8; 32] {
    let mut bytes = [0_u8; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = start.wrapping_add(i as u8);
    }
    bytes
}

struct Permit([u8; 32]);

impl SubjectAdmissionPolicy for Permit {
    fn permits(&self, _recognition: &SubjectRecognitionV1, basis: &AdmissionBasisHash) -> bool {
        basis.as_bytes() == &self.0
    }
}

struct MemberFixture {
    key: SigningKey,
    store: AuthorityStore,
    admission: SubjectAdmissionV1,
}

struct Scenario {
    first: MemberFixture,
    second: MemberFixture,
    process: VotingProcessSnapshotV1,
}

impl Scenario {
    fn verified(
        &self,
        member: &MemberFixture,
        choice: VoteChoice,
    ) -> icn_governance::member_vote_action::VerifiedMemberVoteActionV1 {
        let signed = sign_member_vote_action(
            &self.process,
            *member.admission.subject(),
            PrincipalKey::try_from_verifying_key(member.key.verifying_key()).unwrap(),
            &member.key,
            choice,
            None,
        )
        .unwrap();
        verify_member_vote_action(&signed, &self.process, &member.store).unwrap()
    }
}

fn member(salt: u8, root: u8, device: u8, basis: u8) -> MemberFixture {
    let descriptor =
        SubjectContextDescriptor::governance_domain_v1(DOMAIN, ContextSalt::from_bytes(seq(salt)))
            .unwrap();
    let root = ContinuityRoot::new(seq(root), descriptor.context_nonce(), 3);
    let key = SigningKey::from_bytes(&seq(device));
    let principal = PrincipalKey::try_from_verifying_key(key.verifying_key()).unwrap();
    let genesis = incept_subject_context_v1(&descriptor, &root, principal).unwrap();
    let recognition = SubjectRecognitionV1::recognize_bootstrap_rehearsal(
        &GovernanceDomainId::new(DOMAIN),
        &genesis,
    )
    .unwrap();
    let basis = AdmissionBasisHash::from_bytes(seq(basis));
    let admission =
        SubjectAdmissionV1::admit(&recognition, basis, &Permit(*basis.as_bytes())).unwrap();
    MemberFixture {
        key,
        store: store_from_genesis(&genesis),
        admission,
    }
}

fn store_from_genesis(genesis: &SubjectContextGenesisV1) -> AuthorityStore {
    let inception = AuthorityBody::decode(&genesis.inception_body_bytes).unwrap();
    let authorize = AuthorityBody::decode(&genesis.authorize_body_bytes).unwrap();
    let mut store = AuthorityStore::new();
    store
        .ingest(&SignedAuthorityEvent::new(
            inception,
            genesis.inception_witness,
        ))
        .unwrap();
    store
        .ingest(&SignedAuthorityEvent::new(
            authorize,
            genesis.authorize_witness,
        ))
        .unwrap();
    store
}

fn scenario() -> Scenario {
    let first = member(0x81, 0x80, 0x40, 0x51);
    let second = member(0x91, 0x90, 0x50, 0x61);
    let process = VotingProcessSnapshotV1::new(
        GovernanceDomainId::new(DOMAIN),
        ProposalId("alpha-subject-vote-set".into()),
        seq(0x20),
        DecisionRuleRefV1::new(1, seq(0x60)).unwrap(),
        vec![
            SubjectElectorateEntryV1::new(&second.admission, 1).unwrap(),
            SubjectElectorateEntryV1::new(&first.admission, 1).unwrap(),
        ],
        vec![seq(0x70)],
    )
    .unwrap();
    Scenario {
        first,
        second,
        process,
    }
}

#[test]
fn vote_set_hash_and_tally_are_independent_of_arrival_order() {
    let scenario = scenario();
    let for_vote = scenario.verified(&scenario.first, VoteChoice::For);
    let abstain_vote = scenario.verified(&scenario.second, VoteChoice::Abstain);
    let mut expected_facts = vec![
        (*for_vote.subject().as_bytes(), for_vote.action_id()),
        (*abstain_vote.subject().as_bytes(), abstain_vote.action_id()),
    ];
    expected_facts.sort_by_key(|(subject, _)| *subject);

    let forward = SubjectVoteSetV1::from_verified(
        &scenario.process,
        vec![for_vote.clone(), abstain_vote.clone()],
    )
    .unwrap();
    let reverse =
        SubjectVoteSetV1::from_verified(&scenario.process, vec![abstain_vote, for_vote]).unwrap();

    assert_eq!(forward.vote_set_hash(), reverse.vote_set_hash());
    assert_eq!(forward.for_votes(), 1);
    assert_eq!(forward.against_votes(), 0);
    assert_eq!(forward.abstain_votes(), 1);
    assert_eq!(forward.total_votes(), 2);
    assert!(forward.ballots()[0].subject().as_bytes() < forward.ballots()[1].subject().as_bytes());

    let mut expected_preimage = SUBJECT_VOTE_SET_TAG.as_bytes().to_vec();
    expected_preimage.extend_from_slice(scenario.process.process_hash());
    expected_preimage.extend_from_slice(&2_u64.to_le_bytes());
    for (subject, action_id) in expected_facts {
        expected_preimage.extend_from_slice(&subject);
        expected_preimage.extend_from_slice(&action_id);
    }
    assert_eq!(
        forward.vote_set_hash(),
        blake3::hash(&expected_preimage).as_bytes()
    );
}

#[test]
fn empty_verified_vote_set_has_a_process_bound_zero_tally() {
    let scenario = scenario();
    let vote_set = SubjectVoteSetV1::from_verified(&scenario.process, vec![]).unwrap();

    assert_eq!(vote_set.process_hash(), scenario.process.process_hash());
    assert!(vote_set.ballots().is_empty());
    assert_eq!(vote_set.total_votes(), 0);
    let mut preimage = SUBJECT_VOTE_SET_TAG.as_bytes().to_vec();
    preimage.extend_from_slice(scenario.process.process_hash());
    preimage.extend_from_slice(&0_u64.to_le_bytes());
    assert_eq!(vote_set.vote_set_hash(), blake3::hash(&preimage).as_bytes());
}

#[test]
fn two_verified_actions_for_one_subject_are_refused() {
    let scenario = scenario();
    let first = scenario.verified(&scenario.first, VoteChoice::For);
    let replacement = scenario.verified(&scenario.first, VoteChoice::Against);

    assert!(matches!(
        SubjectVoteSetV1::from_verified(&scenario.process, vec![first, replacement]),
        Err(SubjectVoteSetError::DuplicateSubject { .. })
    ));
}

#[test]
fn verified_action_from_another_process_is_refused() {
    let scenario = scenario();
    let other = VotingProcessSnapshotV1::new(
        scenario.process.domain_id().clone(),
        ProposalId("another-subject-vote-set".into()),
        *scenario.process.proposal_commitment_hash(),
        *scenario.process.decision_rule(),
        scenario.process.electorate().to_vec(),
        scenario.process.ordered_effect_hashes().to_vec(),
    )
    .unwrap();
    let signed = sign_member_vote_action(
        &other,
        *scenario.first.admission.subject(),
        PrincipalKey::try_from_verifying_key(scenario.first.key.verifying_key()).unwrap(),
        &scenario.first.key,
        VoteChoice::For,
        None,
    )
    .unwrap();
    let verified = verify_member_vote_action(&signed, &other, &scenario.first.store).unwrap();

    assert_eq!(
        SubjectVoteSetV1::from_verified(&scenario.process, vec![verified]),
        Err(SubjectVoteSetError::ProcessMismatch)
    );
}

#[test]
fn changing_the_verified_action_changes_the_vote_set_hash() {
    let scenario = scenario();
    let for_vote = scenario.verified(&scenario.first, VoteChoice::For);
    let against_vote = scenario.verified(&scenario.first, VoteChoice::Against);

    let for_set = SubjectVoteSetV1::from_verified(&scenario.process, vec![for_vote]).unwrap();
    let against_set =
        SubjectVoteSetV1::from_verified(&scenario.process, vec![against_vote]).unwrap();

    assert_ne!(for_set.vote_set_hash(), against_set.vote_set_hash());
}
