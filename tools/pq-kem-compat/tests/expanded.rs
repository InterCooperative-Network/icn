//! Test-only ML-KEM-768 compatibility. All stored bytes come from the
//! public NIST ACVP projection in the upstream ICN integration fixture.
use icn_crypto_pq::{MlKemCiphertext, MlKemKeypair};
use libcrux_ml_kem::mlkem768::{self, MlKem768Ciphertext, MlKem768PrivateKey, MlKem768PublicKey};
use serde_json::Value;
use std::error::Error;

const VECTORS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../icn/crates/icn-crypto-pq/tests/fixtures/legacy_pq_acvp.json"
));

// Public encapsulation input m from tgId 2, tcId 26 in the same ACVP
// revision's ML-KEM-encapDecap-FIPS203/prompt.json. Used as test coins
// with case 86's public key, so this direction is an interop test only.
const PUBLIC_M: &str = "E6FDBF2BFA64BEEAC0FC8B546BDF79004A222E0AA372258F1F403246603258DE";

fn field(case: &Value, name: &str, len: usize) -> Result<Vec<u8>, Box<dyn Error>> {
    let data = hex::decode(case[name].as_str().ok_or("missing ACVP field")?)?;
    assert_eq!(data.len(), len, "wrong size for {name}");
    Ok(data)
}

#[test]
fn expanded_768_known_answer_and_both_directions() -> Result<(), Box<dyn Error>> {
    let document: Value = serde_json::from_str(VECTORS)?;
    let case = &document["kem"];
    assert_eq!(case["tgId"], 5);
    assert_eq!(case["tcId"], 86);
    let dk = field(case, "dk", 2400)?;
    let ek = field(case, "ek", 1184)?;
    let c = field(case, "c", 1088)?;
    let expected = field(case, "k", 32)?;

    let legacy = MlKemKeypair::from_bytes(&dk, &ek)?;
    let private = MlKem768PrivateKey::try_from(legacy.secret_key_bytes())?;
    let public = MlKem768PublicKey::try_from(legacy.public_key().as_bytes())?;
    let ciphertext = MlKem768Ciphertext::try_from(c.as_slice())?;
    assert!(private.as_ref() == dk.as_slice());
    assert!(public.as_ref() == ek.as_slice());
    assert!(ciphertext.as_ref() == c.as_slice());
    assert!(mlkem768::validate_public_key(&public));
    assert!(mlkem768::validate_private_key(&private, &ciphertext));

    // Both providers must independently match the pinned shared value.
    let reopened = MlKemKeypair::from_bytes(private.as_ref(), public.as_ref())?;
    let wire = MlKemCiphertext::from_bytes(ciphertext.as_ref())?;
    assert!(reopened.decapsulate(&wire)?.as_slice() == expected.as_slice());
    assert!(mlkem768::decapsulate(&private, &ciphertext).as_slice() == expected.as_slice());

    // No equality assumption between independently generated ciphertexts.
    let (secret, outgoing) = MlKemKeypair::encapsulate(reopened.public_key())?;
    let incoming = MlKem768Ciphertext::try_from(outgoing.as_bytes())?;
    assert!(mlkem768::decapsulate(&private, &incoming) == secret);

    let mut coins = [0; 32];
    hex::decode_to_slice(PUBLIC_M, &mut coins)?;
    let (outgoing, secret) = mlkem768::encapsulate(&public, coins);
    let incoming = MlKemCiphertext::from_bytes(outgoing.as_ref())?;
    assert!(reopened.decapsulate(&incoming)? == secret);

    // A seed or a truncated encoding cannot stand in for an expanded key.
    for wrong in [&dk[..64], &dk[..2399]] {
        assert!(MlKem768PrivateKey::try_from(wrong).is_err());
        assert!(MlKemKeypair::from_bytes(wrong, &ek).is_err());
    }
    assert!(MlKem768PublicKey::try_from(&ek[..1183]).is_err());
    assert!(MlKemKeypair::from_bytes(&dk, &ek[..1183]).is_err());
    assert!(MlKem768Ciphertext::try_from(&c[..1087]).is_err());
    assert!(MlKemCiphertext::from_bytes(&c[..1087]).is_err());
    Ok(())
}
