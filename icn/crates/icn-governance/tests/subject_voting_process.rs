//! R-136 first boundary: explicit Subject admission and an immutable voting-process snapshot.
//!
//! These tests deliberately stop before Subject ballots, tally or closure. Recognition is a
//! verifiable identity fact, admission is an institution-policy decision, and a process snapshot
//! only commits the inputs that a later evaluator must use.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use ed25519_dalek::SigningKey;
use icn_governance::subject_membership::{
    AdmissionBasisHash, SubjectAdmissionPolicy, SubjectAdmissionV1,
};
use icn_governance::subject_recognition::SubjectRecognitionV1;
use icn_governance::voting_process::{
    DecisionRuleRefV1, SubjectElectorateEntryV1, VotingProcessSnapshotError,
    VotingProcessSnapshotV1,
};
use icn_governance::{GovernanceDomainId, ProposalId};
use icn_identity::authority_log::{ContinuityRoot, PrincipalKey};
use icn_identity::subject_context::{
    incept_subject_context_v1, ContextSalt, SubjectContextDescriptor, SubjectContextGenesisV1,
};

const DOMAIN: &str = "coop.example.governance";

fn seq(start: u8) -> [u8; 32] {
    let mut bytes = [0u8; 32];
    for (i, slot) in bytes.iter_mut().enumerate() {
        *slot = start.wrapping_add(i as u8);
    }
    bytes
}

fn device_for(seed: u8) -> PrincipalKey {
    PrincipalKey::try_from_verifying_key(SigningKey::from_bytes(&seq(seed)).verifying_key())
        .unwrap()
}

fn bundle(secret: u8, device: u8) -> SubjectContextGenesisV1 {
    let descriptor = SubjectContextDescriptor::governance_domain_v1(
        DOMAIN,
        ContextSalt::from_bytes(seq(secret.wrapping_add(1))),
    )
    .unwrap();
    let root = ContinuityRoot::new(seq(secret), descriptor.context_nonce(), 4);
    incept_subject_context_v1(&descriptor, &root, device_for(device)).unwrap()
}

fn recognition(secret: u8, device: u8) -> SubjectRecognitionV1 {
    SubjectRecognitionV1::recognize_bootstrap_rehearsal(
        &GovernanceDomainId::new(DOMAIN),
        &bundle(secret, device),
    )
    .unwrap()
}

struct DenyAll;

impl SubjectAdmissionPolicy for DenyAll {
    fn permits(&self, _recognition: &SubjectRecognitionV1, _basis: &AdmissionBasisHash) -> bool {
        false
    }
}

struct PermitExact([u8; 32]);

impl SubjectAdmissionPolicy for PermitExact {
    fn permits(&self, _recognition: &SubjectRecognitionV1, basis: &AdmissionBasisHash) -> bool {
        basis.as_bytes() == &self.0
    }
}

fn admission(secret: u8, device: u8, basis: u8) -> SubjectAdmissionV1 {
    let recognition = recognition(secret, device);
    let basis_bytes = [basis; 32];
    SubjectAdmissionV1::admit(
        &recognition,
        AdmissionBasisHash::from_bytes(basis_bytes),
        &PermitExact(basis_bytes),
    )
    .unwrap()
}

fn snapshot(
    entries: Vec<SubjectElectorateEntryV1>,
    rule_version: u64,
    effects: Vec<[u8; 32]>,
) -> VotingProcessSnapshotV1 {
    VotingProcessSnapshotV1::new(
        GovernanceDomainId::new(DOMAIN),
        ProposalId::new("proposal-r136"),
        [0x31; 32],
        DecisionRuleRefV1::new(rule_version, [0x41; 32]).unwrap(),
        entries,
        effects,
    )
    .unwrap()
}

#[test]
fn recognition_alone_cannot_create_an_admission() {
    let recognition = recognition(0x80, 0x40);
    let err = SubjectAdmissionV1::admit(
        &recognition,
        AdmissionBasisHash::from_bytes([0x51; 32]),
        &DenyAll,
    )
    .unwrap_err();

    assert!(err.to_string().contains("admission policy refused"));
}

#[test]
fn admission_commits_to_subject_recognition_domain_and_external_basis() {
    let a = admission(0x80, 0x40, 0x51);
    let repeat = admission(0x80, 0x40, 0x51);
    let other_subject = admission(0x90, 0x50, 0x51);
    let other_basis = admission(0x80, 0x40, 0x52);

    assert_eq!(a, repeat);
    assert_ne!(a.admission_hash(), other_subject.admission_hash());
    assert_ne!(a.admission_hash(), other_basis.admission_hash());
    assert_eq!(a.domain_id(), &GovernanceDomainId::new(DOMAIN));
    assert_eq!(a.subject(), recognition(0x80, 0x40).subject());
}

#[test]
fn electorate_order_is_canonical_but_effect_order_is_committed() {
    let a = SubjectElectorateEntryV1::new(&admission(0x80, 0x40, 0x51), 7).unwrap();
    let b = SubjectElectorateEntryV1::new(&admission(0x90, 0x50, 0x52), 9).unwrap();

    let forward = snapshot(vec![a.clone(), b.clone()], 1, vec![[0x61; 32], [0x62; 32]]);
    let reversed_roster = snapshot(vec![b, a], 1, vec![[0x61; 32], [0x62; 32]]);
    let reversed_effects = snapshot(
        forward.electorate().to_vec(),
        1,
        vec![[0x62; 32], [0x61; 32]],
    );

    assert_eq!(forward.process_hash(), reversed_roster.process_hash());
    assert_ne!(forward.process_hash(), reversed_effects.process_hash());
    assert!(forward
        .electorate()
        .windows(2)
        .all(|pair| pair[0].subject().as_bytes() < pair[1].subject().as_bytes()));
}

#[test]
fn process_hash_binds_rule_admission_recognition_and_evaluation_position() {
    let admitted = admission(0x80, 0x40, 0x51);
    let entry = SubjectElectorateEntryV1::new(&admitted, 7).unwrap();
    let base = snapshot(vec![entry.clone()], 1, vec![[0x61; 32]]);
    let changed_rule = snapshot(vec![entry.clone()], 2, vec![[0x61; 32]]);
    let changed_position = snapshot(
        vec![SubjectElectorateEntryV1::new(&admitted, 8).unwrap()],
        1,
        vec![[0x61; 32]],
    );
    let changed_admission = snapshot(
        vec![SubjectElectorateEntryV1::new(&admission(0x80, 0x40, 0x52), 7).unwrap()],
        1,
        vec![[0x61; 32]],
    );
    let changed_recognition = snapshot(
        vec![SubjectElectorateEntryV1::new(&admission(0x90, 0x50, 0x51), 7).unwrap()],
        1,
        vec![[0x61; 32]],
    );

    for changed in [
        changed_rule,
        changed_position,
        changed_admission,
        changed_recognition,
    ] {
        assert_ne!(base.process_hash(), changed.process_hash());
    }
}

#[test]
fn duplicate_subjects_and_signer_chosen_zero_positions_are_refused() {
    let admitted = admission(0x80, 0x40, 0x51);
    assert!(SubjectElectorateEntryV1::new(&admitted, 0).is_err());

    let entry = SubjectElectorateEntryV1::new(&admitted, 7).unwrap();
    let err = VotingProcessSnapshotV1::new(
        GovernanceDomainId::new(DOMAIN),
        ProposalId::new("proposal-r136"),
        [0x31; 32],
        DecisionRuleRefV1::new(1, [0x41; 32]).unwrap(),
        vec![entry.clone(), entry],
        vec![[0x61; 32]],
    )
    .unwrap_err();

    assert!(matches!(
        err,
        VotingProcessSnapshotError::DuplicateSubject { .. }
    ));
}

#[test]
fn deserialization_revalidates_rule_versions_and_content_hashes() {
    let mut rule = serde_json::to_value(DecisionRuleRefV1::new(1, [0x41; 32]).unwrap()).unwrap();
    rule["version"] = serde_json::json!(0);
    assert!(serde_json::from_value::<DecisionRuleRefV1>(rule).is_err());

    let admitted = admission(0x80, 0x40, 0x51);
    let mut admission_wire = serde_json::to_value(&admitted).unwrap();
    admission_wire["admission_hash"][0] = serde_json::json!(0xff);
    assert!(serde_json::from_value::<SubjectAdmissionV1>(admission_wire).is_err());

    let frozen = snapshot(
        vec![SubjectElectorateEntryV1::new(&admitted, 7).unwrap()],
        1,
        vec![[0x61; 32]],
    );
    let mut snapshot_wire = serde_json::to_value(&frozen).unwrap();
    snapshot_wire["process_hash"][0] = serde_json::json!(0xff);
    assert!(serde_json::from_value::<VotingProcessSnapshotV1>(snapshot_wire).is_err());
}
