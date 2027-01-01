//! R-136 N5-A — device-signed Subject ballot actions over a frozen process.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use ed25519_dalek::SigningKey;
use icn_governance::member_vote_action::{
    sign_member_vote_action, verify_member_vote_action, MemberVoteActionError, MemberVoteActionV1,
    MAX_MEMBER_VOTE_COMMENT_BYTES,
};
use icn_governance::subject_membership::{
    AdmissionBasisHash, SubjectAdmissionPolicy, SubjectAdmissionV1,
};
use icn_governance::subject_recognition::{RecognitionHash, SubjectRecognitionV1};
use icn_governance::voting_process::{
    DecisionRuleRefV1, SubjectElectorateEntryV1, VotingProcessSnapshotV1,
};
use icn_governance::{GovernanceDomainId, ProposalId, VoteChoice};
use icn_identity::authority_log::{
    AuthorityBody, AuthorityStore, ContinuityRoot, DeviceCapability, PrincipalKey,
    SignedAuthorityEvent, SubjectId,
};
use icn_identity::device_authority::MAX_DEVICE_ACT_PAYLOAD;
use icn_identity::device_authority::{sign_device_act, DeviceActV1, DeviceActVerifyError};
use icn_identity::subject_context::{
    incept_subject_context_v1, verify_subject_context_genesis_v1, ContextSalt,
    SubjectContextDescriptor, SubjectContextGenesisV1, SubjectContextKind,
};

const DOMAIN: &str = "alpha.subject.vote";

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

struct Fixture {
    device_key: SigningKey,
    store: AuthorityStore,
    process: VotingProcessSnapshotV1,
}

fn fixture() -> Fixture {
    let descriptor =
        SubjectContextDescriptor::governance_domain_v1(DOMAIN, ContextSalt::from_bytes(seq(0x81)))
            .unwrap();
    let root = ContinuityRoot::new(seq(0x80), descriptor.context_nonce(), 3);
    let device_key = SigningKey::from_bytes(&seq(0x40));
    let device = PrincipalKey::try_from_verifying_key(device_key.verifying_key()).unwrap();
    let genesis = incept_subject_context_v1(&descriptor, &root, device).unwrap();
    let verified =
        verify_subject_context_genesis_v1(&genesis, SubjectContextKind::GovernanceDomainV1, DOMAIN)
            .unwrap();
    let mut store = store_from_genesis(&genesis);
    let recognition = SubjectRecognitionV1::recognize_bootstrap_rehearsal(
        &GovernanceDomainId::new(DOMAIN),
        &genesis,
    )
    .unwrap();
    let admission = SubjectAdmissionV1::admit(
        &recognition,
        AdmissionBasisHash::from_bytes(seq(0x51)),
        &Permit(seq(0x51)),
    )
    .unwrap();
    let entry = SubjectElectorateEntryV1::new(&admission, 1).unwrap();
    let process = VotingProcessSnapshotV1::new(
        GovernanceDomainId::new(DOMAIN),
        ProposalId("alpha-member-vote".into()),
        seq(0x20),
        DecisionRuleRefV1::new(1, seq(0x60)).unwrap(),
        vec![entry],
        vec![seq(0x70)],
    )
    .unwrap();
    assert_eq!(verified.subject, *process.electorate()[0].subject());

    // Keep the store mutable in this setup so later refusal cases can append
    // authority facts without rebuilding an unrelated process fixture.
    store.join_in_place(&AuthorityStore::new());
    Fixture {
        device_key,
        store,
        process,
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

#[test]
fn verified_member_vote_binds_the_frozen_subject_process_and_n4_position() {
    let f = fixture();
    let entry = &f.process.electorate()[0];
    let signed = sign_member_vote_action(
        &f.process,
        *entry.subject(),
        PrincipalKey::try_from_verifying_key(f.device_key.verifying_key()).unwrap(),
        &f.device_key,
        VoteChoice::For,
        Some("approve the bounded alpha spend".into()),
    )
    .unwrap();

    let verified = verify_member_vote_action(&signed, &f.process, &f.store).unwrap();

    assert_eq!(verified.subject(), entry.subject());
    assert_eq!(verified.process_hash(), f.process.process_hash());
    assert_eq!(verified.recognition_hash(), entry.recognition_hash());
    assert_eq!(verified.evaluation_position(), entry.evaluation_position());
    assert_eq!(verified.choice(), VoteChoice::For);
    assert_eq!(verified.comment(), Some("approve the bounded alpha spend"));
    assert_eq!(verified.action_id(), signed.act.act_id());
}

#[test]
fn vote_from_one_frozen_process_cannot_be_replayed_into_another() {
    let f = fixture();
    let entry = &f.process.electorate()[0];
    let signed = sign_member_vote_action(
        &f.process,
        *entry.subject(),
        PrincipalKey::try_from_verifying_key(f.device_key.verifying_key()).unwrap(),
        &f.device_key,
        VoteChoice::For,
        None,
    )
    .unwrap();
    let other = VotingProcessSnapshotV1::new(
        f.process.domain_id().clone(),
        ProposalId("other-proposal".into()),
        *f.process.proposal_commitment_hash(),
        *f.process.decision_rule(),
        f.process.electorate().to_vec(),
        f.process.ordered_effect_hashes().to_vec(),
    )
    .unwrap();

    assert!(matches!(
        verify_member_vote_action(&signed, &other, &f.store),
        Err(MemberVoteActionError::ProcessMismatch)
    ));
}

#[test]
fn unauthenticated_payload_is_refused_before_governance_semantics_are_parsed() {
    let f = fixture();
    let entry = &f.process.electorate()[0];
    let mut signed = sign_member_vote_action(
        &f.process,
        *entry.subject(),
        PrincipalKey::try_from_verifying_key(f.device_key.verifying_key()).unwrap(),
        &f.device_key,
        VoteChoice::For,
        None,
    )
    .unwrap();
    signed.act.payload = vec![0xff];

    assert!(matches!(
        verify_member_vote_action(&signed, &f.process, &f.store),
        Err(MemberVoteActionError::DeviceActVerify(
            DeviceActVerifyError::BadSignature
        ))
    ));
}

#[test]
fn canonical_payload_has_a_stable_golden_vector_and_round_trips_strictly() {
    let action = MemberVoteActionV1::new(
        GovernanceDomainId::new("d"),
        ProposalId("p".into()),
        [0x11; 32],
        RecognitionHash::from_bytes([0x22; 32]),
        VoteChoice::Against,
        Some("ok".into()),
    )
    .unwrap();
    let expected = hex::decode(concat!(
        "0000001969636e2e6e352e6d656d6265722d766f74652d616374696f6e",
        "0001",
        "0000000164",
        "0000000170",
        "1111111111111111111111111111111111111111111111111111111111111111",
        "2222222222222222222222222222222222222222222222222222222222222222",
        "02",
        "01",
        "000000026f6b"
    ))
    .unwrap();

    assert_eq!(action.canonical_bytes(), expected);
    assert_eq!(MemberVoteActionV1::decode(&expected).unwrap(), action);

    let mut trailing = expected;
    trailing.push(0);
    assert!(matches!(
        MemberVoteActionV1::decode(&trailing),
        Err(MemberVoteActionError::TrailingBytes(1))
    ));
}

#[test]
fn every_governance_field_changes_the_canonical_payload() {
    let base = MemberVoteActionV1::new(
        GovernanceDomainId::new("d"),
        ProposalId("p".into()),
        [1; 32],
        RecognitionHash::from_bytes([2; 32]),
        VoteChoice::For,
        None,
    )
    .unwrap()
    .canonical_bytes();
    let cases = [
        MemberVoteActionV1::new(
            GovernanceDomainId::new("other"),
            ProposalId("p".into()),
            [1; 32],
            RecognitionHash::from_bytes([2; 32]),
            VoteChoice::For,
            None,
        )
        .unwrap(),
        MemberVoteActionV1::new(
            GovernanceDomainId::new("d"),
            ProposalId("other".into()),
            [1; 32],
            RecognitionHash::from_bytes([2; 32]),
            VoteChoice::For,
            None,
        )
        .unwrap(),
        MemberVoteActionV1::new(
            GovernanceDomainId::new("d"),
            ProposalId("p".into()),
            [3; 32],
            RecognitionHash::from_bytes([2; 32]),
            VoteChoice::For,
            None,
        )
        .unwrap(),
        MemberVoteActionV1::new(
            GovernanceDomainId::new("d"),
            ProposalId("p".into()),
            [1; 32],
            RecognitionHash::from_bytes([4; 32]),
            VoteChoice::For,
            None,
        )
        .unwrap(),
        MemberVoteActionV1::new(
            GovernanceDomainId::new("d"),
            ProposalId("p".into()),
            [1; 32],
            RecognitionHash::from_bytes([2; 32]),
            VoteChoice::Against,
            None,
        )
        .unwrap(),
        MemberVoteActionV1::new(
            GovernanceDomainId::new("d"),
            ProposalId("p".into()),
            [1; 32],
            RecognitionHash::from_bytes([2; 32]),
            VoteChoice::For,
            Some(String::new()),
        )
        .unwrap(),
    ];

    for changed in cases {
        assert_ne!(changed.canonical_bytes(), base);
    }
}

#[test]
fn decoder_refuses_unknown_version_choice_presence_and_oversized_comment() {
    let action = MemberVoteActionV1::new(
        GovernanceDomainId::new("d"),
        ProposalId("p".into()),
        [1; 32],
        RecognitionHash::from_bytes([2; 32]),
        VoteChoice::For,
        None,
    )
    .unwrap();
    let bytes = action.canonical_bytes();

    let mut version = bytes.clone();
    version[30] = 2;
    assert!(matches!(
        MemberVoteActionV1::decode(&version),
        Err(MemberVoteActionError::UnsupportedVersion(2))
    ));

    let choice_index = bytes.len() - 2;
    let mut choice = bytes.clone();
    choice[choice_index] = 0xff;
    assert!(matches!(
        MemberVoteActionV1::decode(&choice),
        Err(MemberVoteActionError::InvalidChoice(0xff))
    ));

    let mut presence = bytes;
    let last = presence.len() - 1;
    presence[last] = 0xff;
    assert!(matches!(
        MemberVoteActionV1::decode(&presence),
        Err(MemberVoteActionError::InvalidCommentPresence(0xff))
    ));

    assert!(matches!(
        MemberVoteActionV1::new(
            GovernanceDomainId::new("d"),
            ProposalId("p".into()),
            [1; 32],
            RecognitionHash::from_bytes([2; 32]),
            VoteChoice::For,
            Some("x".repeat(MAX_MEMBER_VOTE_COMMENT_BYTES + 1)),
        ),
        Err(MemberVoteActionError::CommentTooLong(_))
    ));
}

#[test]
fn constructor_refuses_a_payload_that_cannot_fit_in_an_n4_device_act() {
    assert!(matches!(
        MemberVoteActionV1::new(
            GovernanceDomainId::new("d".repeat(MAX_DEVICE_ACT_PAYLOAD)),
            ProposalId("p".into()),
            [1; 32],
            RecognitionHash::from_bytes([2; 32]),
            VoteChoice::For,
            None,
        ),
        Err(MemberVoteActionError::PayloadTooLarge(_))
    ));
}

#[test]
fn verifier_requires_sign_capability_and_the_process_selected_position() {
    let f = fixture();
    let entry = &f.process.electorate()[0];
    let valid = sign_member_vote_action(
        &f.process,
        *entry.subject(),
        PrincipalKey::try_from_verifying_key(f.device_key.verifying_key()).unwrap(),
        &f.device_key,
        VoteChoice::For,
        None,
    )
    .unwrap();

    let present = DeviceActV1::new(
        valid.act.subject,
        valid.act.device,
        DeviceCapability::Present,
        valid.act.evaluation_position,
        valid.act.payload.clone(),
    )
    .and_then(|act| sign_device_act(&act, &f.device_key))
    .unwrap();
    assert!(matches!(
        verify_member_vote_action(&present, &f.process, &f.store),
        Err(MemberVoteActionError::WrongCapability)
    ));

    let wrong_position = DeviceActV1::new(
        valid.act.subject,
        valid.act.device,
        DeviceCapability::Sign,
        2,
        valid.act.payload,
    )
    .and_then(|act| sign_device_act(&act, &f.device_key))
    .unwrap();
    assert!(matches!(
        verify_member_vote_action(&wrong_position, &f.process, &f.store),
        Err(MemberVoteActionError::EvaluationPositionMismatch { act: 2, process: 1 })
    ));
}

#[test]
fn valid_signature_without_retained_subject_authority_is_not_a_ballot() {
    let f = fixture();
    let entry = &f.process.electorate()[0];
    let signed = sign_member_vote_action(
        &f.process,
        *entry.subject(),
        PrincipalKey::try_from_verifying_key(f.device_key.verifying_key()).unwrap(),
        &f.device_key,
        VoteChoice::For,
        None,
    )
    .unwrap();

    assert!(matches!(
        verify_member_vote_action(&signed, &f.process, &AuthorityStore::new()),
        Err(MemberVoteActionError::DeviceActVerify(
            DeviceActVerifyError::Refused(_)
        ))
    ));
}

#[test]
fn signed_payload_with_another_recognition_is_refused() {
    let f = fixture();
    let entry = &f.process.electorate()[0];
    let payload = MemberVoteActionV1::new(
        f.process.domain_id().clone(),
        f.process.proposal_id().clone(),
        *f.process.process_hash(),
        RecognitionHash::from_bytes([0x99; 32]),
        VoteChoice::For,
        None,
    )
    .unwrap()
    .canonical_bytes();
    let signed = DeviceActV1::new(
        *entry.subject(),
        PrincipalKey::try_from_verifying_key(f.device_key.verifying_key()).unwrap(),
        DeviceCapability::Sign,
        entry.evaluation_position(),
        payload,
    )
    .and_then(|act| sign_device_act(&act, &f.device_key))
    .unwrap();

    assert!(matches!(
        verify_member_vote_action(&signed, &f.process, &f.store),
        Err(MemberVoteActionError::RecognitionMismatch)
    ));
}

#[test]
fn a_device_signature_cannot_create_an_electorate_slot_for_another_subject() {
    let f = fixture();
    let entry = &f.process.electorate()[0];
    let valid = sign_member_vote_action(
        &f.process,
        *entry.subject(),
        PrincipalKey::try_from_verifying_key(f.device_key.verifying_key()).unwrap(),
        &f.device_key,
        VoteChoice::For,
        None,
    )
    .unwrap();
    let signed = DeviceActV1::new(
        SubjectId::from_bytes([0x77; 32]),
        valid.act.device,
        DeviceCapability::Sign,
        valid.act.evaluation_position,
        valid.act.payload,
    )
    .and_then(|act| sign_device_act(&act, &f.device_key))
    .unwrap();

    assert!(matches!(
        verify_member_vote_action(&signed, &f.process, &f.store),
        Err(MemberVoteActionError::SubjectNotInElectorate)
    ));
}

#[test]
fn changing_the_choice_after_signing_breaks_authorship() {
    let f = fixture();
    let entry = &f.process.electorate()[0];
    let mut signed = sign_member_vote_action(
        &f.process,
        *entry.subject(),
        PrincipalKey::try_from_verifying_key(f.device_key.verifying_key()).unwrap(),
        &f.device_key,
        VoteChoice::For,
        None,
    )
    .unwrap();
    let mut payload = MemberVoteActionV1::decode(&signed.act.payload).unwrap();
    payload = MemberVoteActionV1::new(
        payload.domain_id().clone(),
        payload.proposal_id().clone(),
        *payload.process_hash(),
        *payload.recognition_hash(),
        VoteChoice::Against,
        payload.comment().map(str::to_owned),
    )
    .unwrap();
    signed.act.payload = payload.canonical_bytes();

    assert!(matches!(
        verify_member_vote_action(&signed, &f.process, &f.store),
        Err(MemberVoteActionError::DeviceActVerify(
            DeviceActVerifyError::BadSignature
        ))
    ));
}
