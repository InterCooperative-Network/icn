//! Integration tests for the enrollment flow, through the public API
#![allow(clippy::unwrap_used, clippy::expect_used)]

use icn_crypto_pq::{Committee, SharedKey, StewardKeys};
use icn_identity::KeyPair;
use icn_steward::ceremony::enrollment::ShareContribution;
use icn_steward::gossip::{EnrollmentMessage, StewardMessage, VuiSyncMessage};
use icn_steward::vui_registry::VuiRegistry;
use icn_steward::{EnrollmentClient, EnrollmentConfig, EnrollmentRequest, EnrollmentService};

/// Create a test DID
fn test_did() -> icn_identity::Did {
    let keypair = KeyPair::generate().unwrap();
    keypair.did().clone()
}

/// Give every steward of a committee its shared keys
fn deal(committee: Committee) -> Vec<StewardKeys> {
    let keys: Vec<_> = committee
        .key_ids()
        .map(|id| (id, SharedKey::generate()))
        .collect();
    (1..=committee.stewards())
        .map(|s| {
            let own = keys.iter().filter(|(id, _)| id.is_held_by(s)).cloned();
            StewardKeys::new(committee, s, own).unwrap()
        })
        .collect()
}

#[test]
fn test_one_person_gets_one_vui_whichever_stewards_answer() {
    let committee = Committee::new(3, 5).unwrap();
    let keys = deal(committee);
    let person = [42u8; 32];
    let compute = |mask: u32| {
        let mut client = EnrollmentClient::new(person);
        for k in &keys {
            if mask & (1 << (k.steward() - 1)) != 0 {
                client.add_answer(k.answer(&person));
            }
        }
        client.compute_vui(committee)
    };

    let expected = compute(0b11111).unwrap().value;
    for mask in 0u32..32 {
        match compute(mask) {
            Ok(vui) => {
                assert!(mask.count_ones() >= 3, "{mask:05b}");
                assert_eq!(vui.value, expected, "{mask:05b}");
            }
            Err(_) => assert!(mask.count_ones() < 3, "{mask:05b}"),
        }
    }
}

#[test]
fn test_multi_steward_enrollment() {
    // One service per steward; gossip delivery is simulated
    let config = EnrollmentConfig::default();
    let committee = config.committee().unwrap();
    let keys = deal(committee);
    let signing: Vec<_> = (0..5).map(|_| KeyPair::generate().unwrap()).collect();
    let roster: Vec<_> = signing.iter().map(|k| k.did().clone()).collect();
    let service = |i: usize| {
        let mut service = EnrollmentService::new(roster[i].clone(), config.clone());
        service.set_roster(roster.clone()).unwrap();
        service.set_steward_keys(keys[i].clone()).unwrap();
        service.set_signing_key(signing[i].clone()).unwrap();
        service
    };
    let mut coordinator = service(0);

    let person = [42u8; 32];
    let mut client = EnrollmentClient::new(person);
    let request = client.create_request([1u8; 8]).clone();
    let started = coordinator.start_ceremony(&request).unwrap();
    let ceremony_id = started.ceremony_id;

    let salt = &request.commitment_salt;
    let mut answers = vec![coordinator
        .compute_answer(&ceremony_id, &person, salt)
        .unwrap()];
    for i in [2, 4] {
        let mut participant = service(i);
        let joined = participant
            .join_ceremony(
                &roster[0],
                request.vui_commitment,
                request.pathway_hash,
                started.started_at,
            )
            .unwrap();
        assert_eq!(joined, ceremony_id);
        answers.push(participant.compute_answer(&joined, &person, salt).unwrap());
    }
    for signed in &answers {
        let index = usize::from(signed.answer.steward) - 1;
        client.add_answer(signed.answer.clone());
        let contribution = ShareContribution {
            steward_did: roster[index].clone(),
            encrypted_share: vec![signed.answer.steward],
            share_commitment: keys[index].commitment(),
            signature: vec![],
        };
        coordinator
            .add_contribution(&ceremony_id, contribution)
            .unwrap();
    }
    assert!(client.has_enough_answers(3));

    // Two answers are refused and leave the ceremony usable
    assert!(coordinator
        .complete_vui_computation(&ceremony_id, &answers[..2])
        .is_err());
    let server_vui = coordinator
        .complete_vui_computation(&ceremony_id, &answers)
        .unwrap();
    assert_eq!(client.compute_vui(committee).unwrap(), server_vui);

    assert!(coordinator.verify_uniqueness(&ceremony_id).unwrap());
    let result = coordinator.issue_token(&ceremony_id).unwrap();
    assert_eq!(result.vui_hash, server_vui.value);
    result.token.verify(result.token.issued_at).unwrap();
}

#[test]
fn test_enrollment_without_shared_keys_fails() {
    let mut service = EnrollmentService::new(test_did(), EnrollmentConfig::default());
    let person = [42u8; 32];
    let request = EnrollmentRequest::new(&person, [1u8; 8]);
    let response = service.start_ceremony(&request).unwrap();
    assert!(service
        .compute_answer(&response.ceremony_id, &person, &request.commitment_salt)
        .is_err());
}

#[test]
fn test_vui_commitment_verification() {
    let id_data_hash = [42u8; 32];
    let pathway_hash = [1u8; 8];

    let request1 = EnrollmentRequest::new(&id_data_hash, pathway_hash);
    let request2 = EnrollmentRequest::new(&id_data_hash, pathway_hash);

    // Same id_data_hash produces different commitments due to random salt
    assert_ne!(request1.vui_commitment, request2.vui_commitment);

    // But both verify correctly
    assert!(request1.verify_commitment(&id_data_hash));
    assert!(request2.verify_commitment(&id_data_hash));

    // Wrong data fails
    assert!(!request1.verify_commitment(&[0u8; 32]));
}

#[test]
fn test_enrollment_gossip_message_serialization() {
    let steward_did = test_did();

    // ParticipationRequest
    let msg = EnrollmentMessage::ParticipationRequest {
        ceremony_id: [1u8; 32],
        steward_did: steward_did.clone(),
        vui_commitment: [2u8; 32],
        pathway_hash: [3u8; 8],
        threshold: 3,
        timestamp: 12345,
        signature: vec![4, 5, 6],
    };

    let serialized = serde_json::to_string(&msg).unwrap();
    let deserialized: EnrollmentMessage = serde_json::from_str(&serialized).unwrap();

    if let EnrollmentMessage::ParticipationRequest {
        ceremony_id,
        threshold,
        ..
    } = deserialized
    {
        assert_eq!(ceremony_id, [1u8; 32]);
        assert_eq!(threshold, 3);
    } else {
        panic!("Wrong variant");
    }
}

#[test]
fn test_vui_sync_message_serialization() {
    let did = test_did();

    let msg = VuiSyncMessage::NewVui {
        from_did: did,
        vui_hash: [42u8; 32],
        timestamp: 12345,
        signature: vec![1, 2, 3],
    };

    let wrapped = StewardMessage::VuiSync(msg.clone());
    let serialized = serde_json::to_string(&wrapped).unwrap();
    let deserialized: StewardMessage = serde_json::from_str(&serialized).unwrap();

    if let StewardMessage::VuiSync(VuiSyncMessage::NewVui { vui_hash, .. }) = deserialized {
        assert_eq!(vui_hash, [42u8; 32]);
    } else {
        panic!("Wrong variant");
    }
}

#[test]
fn test_vui_registry_basic_operations() {
    let mut registry = VuiRegistry::with_defaults();
    let steward_did = test_did();

    let vui_hash = [42u8; 32];

    // Initially not registered
    let check = registry.check_local(&vui_hash);
    assert!(matches!(
        check,
        icn_steward::vui_registry::LocalCheckResult::NotRegistered
    ));

    // Register
    let result = registry.register(vui_hash, steward_did.clone(), steward_did.clone());
    assert!(result.is_ok());

    // Now registered
    let check = registry.check_local(&vui_hash);
    assert!(matches!(
        check,
        icn_steward::vui_registry::LocalCheckResult::Registered(_)
    ));
}
