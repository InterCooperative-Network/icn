//! R-136 — Subject-process prerequisites through the serialized actor boundary.
//!
//! These tests deliberately avoid HTTP and RPC. Recognition and admission do
//! not become public issuer endpoints merely because the governance actor can
//! persist policy-authorized facts supplied by an in-process alpha harness.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::sync::Arc;

use ed25519_dalek::SigningKey;
use icn_gossip::{AccessControl, GossipActor, Topic};
use icn_governance::member_vote_action::sign_member_vote_action;
use icn_governance::subject_membership::{
    AdmissionBasisHash, SubjectAdmissionPolicy, SubjectAdmissionV1,
};
use icn_governance::subject_recognition::SubjectRecognitionV1;
use icn_governance::voting_process::{DecisionRuleRefV1, SubjectElectorateEntryV1};
use icn_governance::{
    GovernanceConfig, GovernanceDomain, GovernanceDomainId, HumanActorModel, MembershipConfig,
    Proposal, ProposalId, ProposalPayload, TreasuryProposalOperation, VoteChoice,
};
use icn_governance_actor::actor::{GovernanceActor, GovernanceHandle};
use icn_governance_actor::state_store::{GovernanceStateStore, SledGovernanceStateStore};
use icn_identity::authority_log::{ContinuityRoot, PrincipalKey};
use icn_identity::subject_context::{
    incept_subject_context_v1, ContextSalt, SubjectContextDescriptor, SubjectContextGenesisV1,
};
use icn_identity::{Did, IdentityBundle};
use icn_store::SledStore;

const DOMAIN: &str = "alpha.subject.actor";

fn seq(start: u8) -> [u8; 32] {
    let mut bytes = [0_u8; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = start.wrapping_add(i as u8);
    }
    bytes
}

fn genesis() -> SubjectContextGenesisV1 {
    let descriptor =
        SubjectContextDescriptor::governance_domain_v1(DOMAIN, ContextSalt::from_bytes(seq(0x81)))
            .unwrap();
    let root = ContinuityRoot::new(seq(0x80), descriptor.context_nonce(), 3);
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

struct Deny;

impl SubjectAdmissionPolicy for Deny {
    fn permits(&self, _recognition: &SubjectRecognitionV1, _basis: &AdmissionBasisHash) -> bool {
        false
    }
}

fn admission() -> SubjectAdmissionV1 {
    SubjectAdmissionV1::admit(
        &recognition(),
        AdmissionBasisHash::from_bytes(seq(0x51)),
        &Permit(seq(0x51)),
    )
    .unwrap()
}

fn domain() -> GovernanceDomain {
    let mut config = GovernanceConfig::cooperative_default();
    config.membership = MembershipConfig::static_list(vec![]);
    GovernanceDomain::with_id(
        GovernanceDomainId::new(DOMAIN),
        "Actor-boundary alpha".into(),
        config,
    )
    .with_human_actor_model(HumanActorModel::ContextSubjectV1)
    .unwrap()
}

fn proposal(node: &Did) -> Proposal {
    let mut proposal = Proposal::new(
        GovernanceDomainId::new(DOMAIN),
        node.clone(),
        "Bound Subject process".into(),
        "Alpha-only actor boundary".into(),
        ProposalPayload::Treasury {
            operation: TreasuryProposalOperation::Spend {
                treasury_did: node.clone(),
                amount: 10,
                currency: "compute-hours".into(),
                recipient: Did::from_public_key(
                    &SigningKey::from_bytes(&seq(0x30)).verifying_key(),
                ),
                memo: "R-136 bounded direct spend".into(),
                nonce: 7,
            },
        },
    );
    proposal.id = ProposalId("alpha-subject-actor-proposal".into());
    proposal
}

async fn spawn(node: &Did, store: Arc<SledStore>) -> GovernanceHandle {
    let gossip = GossipActor::spawn(node.clone(), None);
    gossip.write().await.create_topic(Topic::new(
        "governance:proposal".into(),
        AccessControl::Public,
    ));
    GovernanceActor::spawn(
        node.clone(),
        store,
        gossip,
        Arc::new(icn_governance::StaticMembershipResolver::new()),
        None,
        None,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn actor_boundary_verifies_and_persists_one_subject_ballot() {
    let tmp = tempfile::tempdir().unwrap();
    let node = IdentityBundle::generate().unwrap().did().clone();
    let store = Arc::new(SledStore::open(tmp.path()).unwrap());
    seed(store.clone(), &node);
    let handle = spawn(&node, store).await;
    let recognized = recognition();
    handle
        .create_subject_recognition(recognized.clone(), genesis())
        .await
        .unwrap();
    let admitted = handle
        .admit_subject(
            &recognized,
            AdmissionBasisHash::from_bytes(seq(0x51)),
            &Permit(seq(0x51)),
        )
        .await
        .unwrap();
    let frozen = handle
        .freeze_subject_process(
            &ProposalId("alpha-subject-actor-proposal".into()),
            DecisionRuleRefV1::new(1, seq(0x61)).unwrap(),
            vec![SubjectElectorateEntryV1::new(&admitted, 1).unwrap()],
        )
        .await
        .unwrap();
    let device_key = SigningKey::from_bytes(&seq(0x40));
    let device = PrincipalKey::try_from_verifying_key(device_key.verifying_key()).unwrap();
    let signed = sign_member_vote_action(
        &frozen,
        *admitted.subject(),
        device,
        &device_key,
        VoteChoice::For,
        Some("actor-bound ballot".into()),
    )
    .unwrap();

    let cast = handle
        .cast_subject_ballot(frozen.proposal_id(), &signed)
        .await
        .unwrap();
    let loaded = handle
        .get_subject_ballot(frozen.proposal_id(), admitted.subject())
        .await
        .unwrap()
        .unwrap();
    let vote_set = handle
        .get_subject_vote_set(frozen.proposal_id())
        .await
        .unwrap();

    assert_eq!(cast.action_id(), loaded.action_id());
    assert_eq!(loaded.choice(), VoteChoice::For);
    assert_eq!(loaded.comment(), Some("actor-bound ballot"));
    assert_eq!(vote_set.for_votes(), 1);
    assert_eq!(vote_set.total_votes(), 1);
    assert_eq!(vote_set.ballots()[0].action_id(), &cast.action_id());
    handle.shutdown().await;
}

fn seed(store: Arc<SledStore>, node: &Did) {
    let state = SledGovernanceStateStore::new(store);
    state.save_domain(&domain()).unwrap();
    state.create_proposal(&proposal(node)).unwrap();
}

#[tokio::test]
async fn actor_boundary_refuses_admission_before_recognition() {
    let tmp = tempfile::tempdir().unwrap();
    let node = IdentityBundle::generate().unwrap().did().clone();
    let store = Arc::new(SledStore::open(tmp.path()).unwrap());
    seed(store.clone(), &node);
    let handle = spawn(&node, store).await;
    let admitted = admission();

    let err = handle
        .admit_subject(
            &recognition(),
            AdmissionBasisHash::from_bytes(seq(0x51)),
            &Permit(seq(0x51)),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("missing subject recognition"));
    assert!(handle
        .get_subject_admission(admitted.domain_id(), admitted.subject())
        .await
        .unwrap()
        .is_none());
    handle.shutdown().await;
}

#[tokio::test]
async fn actor_boundary_runs_the_institution_policy_before_admission() {
    let tmp = tempfile::tempdir().unwrap();
    let node = IdentityBundle::generate().unwrap().did().clone();
    let store = Arc::new(SledStore::open(tmp.path()).unwrap());
    seed(store.clone(), &node);
    let handle = spawn(&node, store).await;
    let recognized = recognition();
    handle
        .create_subject_recognition(recognized.clone(), genesis())
        .await
        .unwrap();

    let err = handle
        .admit_subject(
            &recognized,
            AdmissionBasisHash::from_bytes(seq(0x51)),
            &Deny,
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("policy refused"));
    assert!(handle
        .get_subject_admission(recognized.domain_id(), recognized.subject())
        .await
        .unwrap()
        .is_none());
    handle.shutdown().await;
}

#[tokio::test]
async fn actor_boundary_refuses_an_unsupported_proposal_before_freezing() {
    let tmp = tempfile::tempdir().unwrap();
    let node = IdentityBundle::generate().unwrap().did().clone();
    let store = Arc::new(SledStore::open(tmp.path()).unwrap());
    let state = SledGovernanceStateStore::new(store.clone());
    state.save_domain(&domain()).unwrap();
    let mut unsupported = Proposal::new(
        GovernanceDomainId::new(DOMAIN),
        node.clone(),
        "Unsupported Subject process".into(),
        "Text has no bounded resource effect".into(),
        ProposalPayload::Text { body: "no".into() },
    );
    unsupported.id = ProposalId("unsupported-subject-process".into());
    state.create_proposal(&unsupported).unwrap();
    let handle = spawn(&node, store).await;

    let err = handle
        .freeze_subject_process(
            &unsupported.id,
            DecisionRuleRefV1::new(1, seq(0x61)).unwrap(),
            vec![],
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("bounded Treasury Spend"));
    assert!(handle
        .get_voting_process_snapshot(&unsupported.id)
        .await
        .unwrap()
        .is_none());
    handle.shutdown().await;
}

#[tokio::test]
async fn actor_boundary_recovers_subject_prerequisites_after_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("governance");
    let node = IdentityBundle::generate().unwrap().did().clone();
    let recognized = recognition();
    let admitted = admission();
    let frozen = {
        let store = Arc::new(SledStore::open(&path).unwrap());
        seed(store.clone(), &node);
        let handle = spawn(&node, store).await;
        handle
            .create_subject_recognition(recognized.clone(), genesis())
            .await
            .unwrap();
        handle
            .admit_subject(
                &recognized,
                AdmissionBasisHash::from_bytes(seq(0x51)),
                &Permit(seq(0x51)),
            )
            .await
            .map(|created| assert_eq!(created, admitted))
            .unwrap();
        let frozen = handle
            .freeze_subject_process(
                &ProposalId("alpha-subject-actor-proposal".into()),
                DecisionRuleRefV1::new(1, seq(0x61)).unwrap(),
                vec![SubjectElectorateEntryV1::new(&admitted, 7).unwrap()],
            )
            .await
            .unwrap();
        handle.shutdown().await;
        frozen
    };

    let reopened_store = Arc::new(SledStore::open(&path).unwrap());
    let reopened = spawn(&node, reopened_store).await;
    assert_eq!(
        reopened
            .get_subject_recognition(recognized.domain_id(), recognized.subject())
            .await
            .unwrap(),
        Some(recognized)
    );
    assert_eq!(
        reopened
            .get_subject_admission(admitted.domain_id(), admitted.subject())
            .await
            .unwrap(),
        Some(admitted)
    );
    assert_eq!(
        reopened
            .get_voting_process_snapshot(frozen.proposal_id())
            .await
            .unwrap(),
        Some(frozen)
    );
    reopened.shutdown().await;
}
