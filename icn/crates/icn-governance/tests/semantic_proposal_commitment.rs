//! R-136 — canonical commitment to the one bounded Alpha resource action.

#![allow(clippy::unwrap_used)]

use ed25519_dalek::SigningKey;
use icn_governance::subject_vote_set::SUBJECT_VOTE_SET_TAG;
use icn_governance::voting_process::VOTING_PROCESS_SNAPSHOT_TAG;
use icn_governance::{
    ProposalPayload, SemanticProposalCommitmentV1, TreasuryProposalOperation,
    SEMANTIC_EFFECT_COMMITMENT_TAG, SEMANTIC_PROPOSAL_COMMITMENT_TAG,
};
use icn_identity::Did;
use icn_kernel_api::canonical::tags_are_prefix_free;

fn did(seed: u8) -> Did {
    Did::from_public_key(&SigningKey::from_bytes(&[seed; 32]).verifying_key())
}

fn spend(
    treasury_did: Did,
    recipient: Did,
    amount: i64,
    currency: &str,
    memo: &str,
    nonce: u64,
) -> ProposalPayload {
    ProposalPayload::Treasury {
        operation: TreasuryProposalOperation::Spend {
            treasury_did,
            amount,
            currency: currency.into(),
            recipient,
            memo: memo.into(),
            nonce,
        },
    }
}

#[test]
fn commitment_binds_every_effect_relevant_spend_field() {
    let treasury = did(0x11);
    let recipient = did(0x22);
    let base = SemanticProposalCommitmentV1::from_payload(&spend(
        treasury.clone(),
        recipient.clone(),
        10,
        "compute-hours",
        "alpha allocation",
        7,
    ))
    .unwrap();

    let mutations = [
        spend(
            did(0x12),
            recipient.clone(),
            10,
            "compute-hours",
            "alpha allocation",
            7,
        ),
        spend(
            treasury.clone(),
            did(0x23),
            10,
            "compute-hours",
            "alpha allocation",
            7,
        ),
        spend(
            treasury.clone(),
            recipient.clone(),
            11,
            "compute-hours",
            "alpha allocation",
            7,
        ),
        spend(
            treasury.clone(),
            recipient.clone(),
            -10,
            "compute-hours",
            "alpha allocation",
            7,
        ),
        spend(
            treasury.clone(),
            recipient.clone(),
            10,
            "credits",
            "alpha allocation",
            7,
        ),
        spend(
            treasury.clone(),
            recipient.clone(),
            10,
            "compute-hours",
            "changed",
            7,
        ),
        spend(
            treasury,
            recipient,
            10,
            "compute-hours",
            "alpha allocation",
            8,
        ),
    ];

    for changed in mutations {
        let changed = SemanticProposalCommitmentV1::from_payload(&changed).unwrap();
        assert_ne!(base.proposal_hash(), changed.proposal_hash());
        assert_ne!(
            base.ordered_effect_hashes(),
            changed.ordered_effect_hashes()
        );
    }
}

#[test]
fn commitment_uses_principal_bytes_not_did_spelling() {
    let treasury = did(0x11);
    let bytes = treasury.identifier_bytes().unwrap();
    let alias = Did::from_str(&format!("did:icn:f{}", hex::encode(bytes))).unwrap();
    assert_ne!(treasury.as_str(), alias.as_str());

    let canonical = SemanticProposalCommitmentV1::from_payload(&spend(
        treasury,
        did(0x22),
        10,
        "compute-hours",
        "alpha allocation",
        7,
    ))
    .unwrap();
    let alternate = SemanticProposalCommitmentV1::from_payload(&spend(
        alias,
        did(0x22),
        10,
        "compute-hours",
        "alpha allocation",
        7,
    ))
    .unwrap();

    assert_eq!(canonical, alternate);
}

#[test]
fn unsupported_payloads_fail_closed() {
    let text = ProposalPayload::Text { body: "no".into() };
    let budget = ProposalPayload::Budget {
        amount: 10,
        currency: "compute-hours".into(),
        recipient: did(0x22),
        purpose: "not the bounded direct-spend shape".into(),
    };
    let withdraw = ProposalPayload::Treasury {
        operation: TreasuryProposalOperation::Withdraw {
            treasury_did: did(0x11),
            recipient: did(0x22),
            amount: 10,
            currency: "compute-hours".into(),
            purpose: "not the bounded direct-spend shape".into(),
            budget_id: None,
            nonce: 7,
        },
    };

    assert!(SemanticProposalCommitmentV1::from_payload(&text).is_err());
    assert!(SemanticProposalCommitmentV1::from_payload(&budget).is_err());
    assert!(SemanticProposalCommitmentV1::from_payload(&withdraw).is_err());
}

#[test]
fn commitment_tags_are_prefix_free_from_the_process_tag() {
    assert!(tags_are_prefix_free(&[
        SEMANTIC_PROPOSAL_COMMITMENT_TAG,
        SEMANTIC_EFFECT_COMMITMENT_TAG,
        VOTING_PROCESS_SNAPSHOT_TAG,
        SUBJECT_VOTE_SET_TAG,
    ]));
}

#[test]
fn direct_spend_commitment_has_a_stable_golden_vector() {
    let commitment = SemanticProposalCommitmentV1::from_payload(&spend(
        did(0x11),
        did(0x22),
        10,
        "compute-hours",
        "alpha allocation",
        7,
    ))
    .unwrap();
    assert_eq!(commitment.ordered_effect_hashes().len(), 1);

    assert_eq!(
        (
            hex::encode(commitment.proposal_hash()),
            hex::encode(commitment.ordered_effect_hashes()[0]),
        ),
        (
            "9ed1bab1be1e7c6b00075080d476ff45f499c2d46fede611091f754370c99a6c".to_string(),
            "db0c2f9f5760de273a7f9d4449ab1e968608e374aa7aa5276533dd606d6f9262".to_string(),
        )
    );
}
