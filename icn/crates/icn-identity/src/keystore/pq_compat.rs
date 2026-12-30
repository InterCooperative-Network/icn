//! Synthetic plaintext JSON at the serde boundary used by decrypt_and_load_v4.
//! No file, passphrase, live identity, encryption, or decryption is involved.
//! Byte markers exercise storage only. They are never used for signing or KEM.
use super::StoredKeyV4;
use crate::Did;
use serde_json::{json, Value};

fn legacy_document() -> Value {
    // The same public test point used by the gossip actor fixtures.
    let mut point = [0x66; 32];
    point[0] = 0x58;
    let public = ed25519_dalek::VerifyingKey::from_bytes(&point).unwrap();
    let did = Did::from_public_key(&public);
    json!({
        "version": 4,
        "secret_bytes": vec![0_u8; 32],
        "public_bytes": point,
        "did": did.as_str(),
        "tls_cert_der": [],
        "tls_key_der": [],
        "tls_binding_sig": [],
        "created_at": 1,
        "x25519_secret": [],
        "x25519_public": vec![0_u8; 32],
        "did_document": {
            "id": did.as_str(),
            "version": 1,
            "updated_at": 1,
            "verification_method": [],
            "authentication": [],
            "recovery": null
        },
        "device_id": "fixture",
        "rotation_chain": [],
        "current_keybundle_version": 1,
        "keybundles": [{
            "version": 1,
            "classical_secret": [],
            "classical_public": point,
            "pq_secret": vec![17_u8; 4032],
            "pq_public": vec![18_u8; 1952],
            "bundle_x25519_secret": [],
            "bundle_x25519_public": vec![0_u8; 32],
            "issued_at": 1
        }]
    })
}

fn read_v4(document: &Value) -> StoredKeyV4 {
    // Start from literal legacy field names, independently of the writer.
    let data = serde_json::to_vec(document).unwrap();
    serde_json::from_slice(&data).unwrap()
}

#[test]
fn legacy_v4_bundle_reads_without_optional_identity_pq_fields() {
    let document = legacy_document();
    let stored = read_v4(&document);
    assert_eq!(stored.version, 4);
    assert_eq!(stored.current_keybundle_version, 1);
    assert_eq!(stored.keybundles.len(), 1);
    let bundle = &stored.keybundles[0];
    assert!(bundle.pq_secret.as_slice() == [17; 4032]);
    assert!(bundle.pq_public.as_slice() == [18; 1952]);
    let saved = serde_json::to_value(&stored).unwrap();
    assert!(saved["keybundles"] == document["keybundles"]);
    for name in ["pq_secret", "pq_public", "kem_pq_secret", "kem_pq_public"] {
        assert!(saved.get(name).is_none(), "unexpected {name}");
    }
}

#[cfg(feature = "post-quantum")]
#[test]
fn legacy_v4_identity_and_bundle_keep_distinct_expanded_fields() {
    let mut document = legacy_document();
    document["pq_secret"] = json!(vec![33_u8; 4032]);
    document["pq_public"] = json!(vec![34_u8; 1952]);
    document["kem_pq_secret"] = json!(vec![35_u8; 2400]);
    document["kem_pq_public"] = json!(vec![36_u8; 1184]);
    document["is_hybrid"] = json!(true);
    let stored = read_v4(&document);
    assert!(stored.is_hybrid);
    assert!(stored.pq_secret.as_ref().unwrap().as_slice() == [33; 4032]);
    assert!(stored.pq_public.as_deref().unwrap() == [34; 1952]);
    assert!(stored.kem_pq_secret.as_ref().unwrap().as_slice() == [35; 2400]);
    assert!(stored.kem_pq_public.as_deref().unwrap() == [36; 1184]);
    let saved = serde_json::to_value(&stored).unwrap();
    assert!(saved == document);
}
