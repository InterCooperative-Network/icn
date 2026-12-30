//! Compatibility at the *existing* ICN byte boundaries. Public ACVP examples
//! only. These are expanded encodings, not ICN recovery seeds or PKCS#8.
use icn_crypto_pq::{MlDsaKeypair, MlDsaSignature, MlKemCiphertext, MlKemKeypair};
use ml_dsa::{Keypair, MlDsa65, Seed, Signature, Signer, SigningKey, Verifier};
use serde_json::Value;

const VECTORS: &str = include_str!("fixtures/legacy_pq_acvp.json");

fn field(case: &Value, name: &str, size: usize) -> anyhow::Result<Vec<u8>> {
    let hex = case[name]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("missing ACVP field {name}"))?;
    let bytes = hex::decode(hex)?;
    assert_eq!(bytes.len(), size, "ACVP field {name}");
    Ok(bytes)
}

#[test]
fn legacy_ml_dsa_65_expanded_read_and_two_way_signatures() -> anyhow::Result<()> {
    let vectors: Value = serde_json::from_str(VECTORS)?;
    let case = &vectors["dsa"];
    assert_eq!(case["tcId"], 26);
    let sk = field(case, "sk", 4032)?;
    let pk = field(case, "pk", 1952)?;
    let legacy = MlDsaKeypair::from_bytes(&sk, &pk)?;
    assert!(legacy.secret_key_bytes() == sk.as_slice());
    assert_eq!(legacy.public_key().as_bytes(), pk.as_slice());

    // NIST supplies the direct FIPS seed. ICN's from_seed applies its own
    // domain separation, so using it here would exercise a different input.
    let seed: [u8; 32] = field(case, "seed", 32)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("wrong seed length"))?;
    let reference = SigningKey::<MlDsa65>::from_seed(&Seed::from(seed));
    let verifier = reference.verifying_key();
    assert_eq!(verifier.encode().as_slice(), pk.as_slice());

    let message = b"ICN public compatibility fixture";
    let outgoing = legacy.sign(message)?;
    assert_eq!(outgoing.as_bytes().len(), 3309);
    let decoded = Signature::<MlDsa65>::try_from(outgoing.as_bytes())
        .map_err(|_| anyhow::anyhow!("RustCrypto could not decode the ICN signature"))?;
    assert!(verifier.verify(message, &decoded).is_ok());

    let incoming: Signature<MlDsa65> = reference.sign(message);
    let decoded = MlDsaSignature::from_bytes(incoming.encode().as_slice())?;
    assert!(MlDsaKeypair::verify(legacy.public_key(), message, &decoded));
    assert!(MlDsaKeypair::from_bytes(&sk[..4031], &pk).is_err());
    assert!(MlDsaKeypair::from_bytes(&seed, &pk).is_err());
    Ok(())
}

#[test]
fn legacy_ml_kem_768_expanded_read_and_public_decapsulation_vector() -> anyhow::Result<()> {
    let vectors: Value = serde_json::from_str(VECTORS)?;
    let case = &vectors["kem"];
    assert_eq!(case["tcId"], 86);
    let dk = field(case, "dk", 2400)?;
    let ek = field(case, "ek", 1184)?;
    let legacy = MlKemKeypair::from_bytes(&dk, &ek)?;
    assert!(legacy.secret_key_bytes() == dk.as_slice());
    assert_eq!(legacy.public_key().as_bytes(), ek.as_slice());
    let encoded = field(case, "c", 1088)?;
    let ciphertext = MlKemCiphertext::from_bytes(&encoded)?;
    assert_eq!(ciphertext.as_bytes(), encoded.as_slice());
    let expected = field(case, "k", 32)?;
    assert!(legacy.decapsulate(&ciphertext)?.as_slice() == expected.as_slice());
    assert!(MlKemKeypair::from_bytes(&dk[..2399], &ek).is_err());
    assert!(MlKemKeypair::from_bytes(&[0; 64], &ek).is_err());
    Ok(())
}

// The proposed verification boundary only gets the published key, message
// and signature. It cannot depend on the original signing seed being present.
fn verify_with_rustcrypto(pk: &[u8], message: &[u8], signature: &[u8]) -> bool {
    use ml_dsa::{KeyInit, VerifyingKey};

    let Ok(key) = VerifyingKey::<MlDsa65>::new_from_slice(pk) else {
        return false;
    };
    let Ok(signature) = Signature::<MlDsa65>::try_from(signature) else {
        return false;
    };
    key.verify(message, &signature).is_ok()
}

#[test]
fn stored_ml_dsa_65_verifier_parity() -> anyhow::Result<()> {
    use icn_crypto_pq::MlDsaPublicKey;

    let vectors: Value = serde_json::from_str(VECTORS)?;
    let case = &vectors["dsa"];
    assert_eq!(case["tcId"], 26);
    let sk = field(case, "sk", 4032)?;
    let pk = field(case, "pk", 1952)?;
    let legacy = MlDsaKeypair::from_bytes(&sk, &pk)?;

    // Exercise ICN's domain-separated path as well as the public ACVP pair.
    // Reopen both through the existing expanded-key API before signing.
    let derived = MlDsaKeypair::from_seed(&[42; 32])?;
    let encoded = derived.secret_key_bytes();
    let restored = MlDsaKeypair::from_bytes(encoded, derived.public_key().as_bytes())?;
    let legacy_pk = legacy.public_key().as_bytes();
    assert_ne!(legacy_pk, restored.public_key().as_bytes());

    for (signer, other) in [(&legacy, &restored), (&restored, &legacy)] {
        let public_bytes = serde_json::to_vec(signer.public_key())?;
        let key: MlDsaPublicKey = serde_json::from_slice(&public_bytes)?;
        assert_eq!(key.as_bytes(), signer.public_key().as_bytes());

        let messages: [&[u8]; 3] = [b"", b"ICN public verifier fixture", b"\x00\xff\x00"];
        for message in messages {
            let signed = signer.sign(message)?;
            let sig: MlDsaSignature = serde_json::from_slice(&serde_json::to_vec(&signed)?)?;
            assert_eq!(sig.as_bytes(), signed.as_bytes());
            assert_eq!(sig.as_bytes().len(), 3309);

            for (public, payload, expected) in [
                (&key, message, true),
                (&key, b"other payload".as_slice(), false),
                (other.public_key(), message, false),
            ] {
                let current = MlDsaKeypair::verify(public, payload, &sig);
                let pk = public.as_bytes();
                let candidate = verify_with_rustcrypto(pk, payload, sig.as_bytes());
                assert_eq!(current, expected, "existing provider");
                assert_eq!(candidate, expected, "candidate verifier");
            }
        }
    }
    Ok(())
}
