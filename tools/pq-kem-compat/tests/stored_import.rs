//! Isolated import adapter. Only the public ACVP fixture enters this target.
//! The two JSON fields mirror V4. No store, key generation or provider switch.
use icn_crypto_pq::{CryptoError, MlKemCiphertext, MlKemKeypair, MlKemPublicKey};
use libcrux_ml_kem::mlkem768::{
    self, portable, portable::unpacked, MlKem768Ciphertext, MlKem768PrivateKey, MlKem768PublicKey,
};
use serde_json::{json, Value};
use std::error::Error;

type TestResult<T> = Result<T, Box<dyn Error>>;

struct Imported {
    private: MlKem768PrivateKey,
    public: MlKemPublicKey,
}

impl Imported {
    // Match the ICN stored-key API. Use only provider APIs for the expanded
    // encoding. Keep the original bytes even after checking the embedded key.
    fn from_bytes(secret_key: &[u8], public_key: &[u8]) -> icn_crypto_pq::Result<Self> {
        let private = MlKem768PrivateKey::try_from(secret_key)
            .map_err(|_| CryptoError::InvalidKey("expected expanded ML-KEM-768".into()))?;
        let public = MlKem768PublicKey::try_from(public_key)
            .map_err(|_| CryptoError::InvalidKey("wrong public key size".into()))?;
        if !portable::validate_private_key_only(&private) || !mlkem768::validate_public_key(&public)
        {
            return Err(CryptoError::InvalidKey("provider validation failed".into()));
        }

        let mut pair = unpacked::init_key_pair();
        unpacked::key_pair_from_private_mut(&private, &mut pair);
        if unpacked::key_pair_serialized_public_key(&pair).as_ref() != public_key {
            return Err(CryptoError::InvalidKey("different stored public key".into()));
        }
        Ok(Self {
            private,
            public: MlKemPublicKey::from_bytes(public_key)?,
        })
    }

    fn public_key(&self) -> &MlKemPublicKey {
        &self.public
    }

    fn secret_key_bytes(&self) -> &[u8] {
        self.private.as_ref()
    }

    fn decapsulate(&self, ciphertext: &MlKemCiphertext) -> icn_crypto_pq::Result<[u8; 32]> {
        let wire = MlKem768Ciphertext::try_from(ciphertext.as_bytes())
            .map_err(|_| CryptoError::InvalidKey("wrong ciphertext size".into()))?;
        Ok(mlkem768::decapsulate(&self.private, &wire))
    }
}

// Project just the two optional fields onto the adapter. Missing both means
// no KEM material. A partial record must never trigger generation or fallback.
fn import_fields(fields: &Value) -> TestResult<Option<Imported>> {
    let fields = fields.as_object().ok_or("expected a field map")?;
    match (fields.get("kem_pq_secret"), fields.get("kem_pq_public")) {
        (None, None) => Ok(None),
        (Some(sk), Some(pk)) => {
            let secret: Vec<u8> = serde_json::from_value(sk.clone())?;
            let public: Vec<u8> = serde_json::from_value(pk.clone())?;
            Ok(Some(Imported::from_bytes(&secret, &public)?))
        }
        _ => Err("incomplete KEM fields".into()),
    }
}

fn case_86() -> TestResult<Value> {
    let doc: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../icn/crates/icn-crypto-pq/tests/fixtures/legacy_pq_acvp.json"
    )))?;
    let case = &doc["kem"];
    assert_eq!(case["tgId"], 5);
    assert_eq!(case["tcId"], 86);
    Ok(case.clone())
}

fn field(case: &Value, name: &str) -> TestResult<Vec<u8>> {
    let encoded = case[name].as_str().ok_or("missing ACVP field")?;
    Ok(hex::decode(encoded)?)
}

#[test]
fn expanded_import_preserves_v4_fields_and_legacy_reopen() -> TestResult<()> {
    let case = case_86()?;
    let secret = field(&case, "dk")?;
    let public = field(&case, "ek")?;
    assert_eq!(secret.len(), 2400);
    assert_eq!(public.len(), 1184);
    let wire = MlKemCiphertext::from_bytes(&field(&case, "c")?)?;
    let expected = field(&case, "k")?;
    let stored = json!({"kem_pq_secret": secret, "kem_pq_public": public});
    let imported = import_fields(&stored)?.ok_or("missing import")?;
    assert!(imported.secret_key_bytes() == secret.as_slice());
    assert!(imported.public_key().as_bytes() == public.as_slice());
    assert!(imported.decapsulate(&wire)?.as_slice() == expected.as_slice());

    let exported = json!({
        "kem_pq_secret": imported.secret_key_bytes(),
        "kem_pq_public": imported.public_key().as_bytes(),
    });
    assert!(exported == stored);
    drop(imported);
    let reopened = import_fields(&exported)?.ok_or("missing reimport")?;
    let legacy =
        MlKemKeypair::from_bytes(reopened.secret_key_bytes(), reopened.public_key().as_bytes())?;
    assert!(legacy.secret_key_bytes() == secret.as_slice());
    assert!(legacy.public_key().as_bytes() == public.as_slice());
    assert!(legacy.decapsulate(&wire)?.as_slice() == expected.as_slice());
    let (shared, outgoing) = MlKemKeypair::encapsulate(reopened.public_key())?;
    assert!(reopened.decapsulate(&outgoing)? == shared);
    Ok(())
}

#[test]
fn expanded_import_distinguishes_absent_partial_and_mismatched_fields() -> TestResult<()> {
    let case = case_86()?;
    let secret = field(&case, "dk")?;
    let public = field(&case, "ek")?;
    assert!(import_fields(&json!({}))?.is_none());
    assert!(import_fields(&json!({"kem_pq_secret": secret})).is_err());
    assert!(import_fields(&json!({"kem_pq_public": public})).is_err());
    for size in [
        64,
        MlKemKeypair::SECRET_KEY_SIZE - 1,
        MlKemKeypair::SECRET_KEY_SIZE + 1,
    ] {
        let mut wrong = secret.clone();
        wrong.resize(size, 0);
        assert!(Imported::from_bytes(&wrong, &public).is_err());
    }
    assert!(Imported::from_bytes(&secret, &public[..public.len() - 1]).is_err());
    // A second, same-length public encoding must pass standalone validation
    // so the assertion exercises the binding to the expanded key.
    let mut other = public.clone();
    *other.last_mut().ok_or("empty public key")? ^= 1;
    let candidate = MlKem768PublicKey::try_from(other.as_slice())?;
    assert!(mlkem768::validate_public_key(&candidate));
    assert!(matches!(
        Imported::from_bytes(&secret, &other),
        Err(CryptoError::InvalidKey(reason)) if reason == "different stored public key"
    ));
    Ok(())
}
