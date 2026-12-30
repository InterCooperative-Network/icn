//! CI-only child of #3100's adapter, using #3109's disposable encrypted
//! fixtures. Only the post-edit reader supplies signing or decapsulation keys.
use super::Imported;
use crate::{AgeKeyStore, HybridSignatureOrClassical, KeyStore};
use anyhow::{ensure, Context, Result};
use icn_crypto_pq::{
    HybridPublicKey, HybridSignature, MlKemCiphertext, MlKemKeypair, MlKemPublicKey,
};
use libcrux_ml_dsa::ml_dsa_65::{
    self, MLDSA65Signature, MLDSA65SigningKey, MLDSA65VerificationKey,
};
use libcrux_ml_kem::mlkem768::{self, MlKem768PublicKey};
use rand_core::{OsRng, RngCore};
use std::{env, fs, path::Path};
use zeroize::{Zeroize, Zeroizing};

fn randomness() -> Result<[u8; 32]> {
    let mut bytes = [0; 32];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| anyhow::anyhow!("test randomness unavailable"))?;
    Ok(bytes)
}

fn kem(original: &AgeKeyStore, edited: &AgeKeyStore) -> Result<()> {
    let public = original
        .get_identity_bundle()?
        .kem_pq_public_bytes()
        .context("missing original recipient")?;
    let bundle = edited.get_identity_bundle()?;
    let reopened = bundle.kem_pq_public_bytes().context("missing recipient")?;
    let expanded = bundle.kem_pq_secret_bytes().context("missing expanded KEM")?;
    ensure!(public.len() == 1184 && expanded.len() == 2400 && public == reopened);
    let candidate = Imported::from_bytes(expanded, reopened)?;
    ensure!(candidate.public_key().as_bytes() == public);

    // ICN to libcrux, then libcrux to ICN. Each uses the original recipient.
    let (sent, wire) = MlKemKeypair::encapsulate(&MlKemPublicKey::from_bytes(public)?)?;
    let sent = Zeroizing::new(sent);
    let received = Zeroizing::new(candidate.decapsulate(&wire)?);
    ensure!(*sent == *received, "candidate decapsulation failed");

    let recipient = MlKem768PublicKey::try_from(public)
        .map_err(|_| anyhow::anyhow!("candidate recipient import failed"))?;
    let (wire, sent) = mlkem768::encapsulate(&recipient, randomness()?);
    let sent = Zeroizing::new(sent);
    let legacy = MlKemKeypair::from_bytes(expanded, reopened)?;
    let wire = MlKemCiphertext::from_bytes(wire.as_ref())?;
    let received = Zeroizing::new(legacy.decapsulate(&wire)?);
    ensure!(*sent == *received, "ICN decapsulation failed");
    Ok(())
}

fn signatures(
    original: &HybridPublicKey,
    expanded: &[u8],
    message: &[u8],
    current: HybridSignature,
) -> Result<()> {
    ensure!(expanded.len() == 4032 && original.pq.as_bytes().len() == 1952);
    ensure!(current.pq.len() == 3309 && current.verify(message, original));
    let verifier = MLDSA65VerificationKey::new(original.pq.as_bytes().try_into()?);
    let incoming = MLDSA65Signature::new(current.pq.as_slice().try_into()?);
    ensure!(ml_dsa_65::verify(&verifier, message, b"", &incoming).is_ok());
    ensure!(ml_dsa_65::verify(&verifier, b"different", b"", &incoming).is_err());

    // Borrow only this synthetic expanded field. Do not reconstruct a seed.
    let coins = randomness()?;
    let mut key = MLDSA65SigningKey::zero();
    key.as_mut_slice().copy_from_slice(expanded);
    let signed = ml_dsa_65::sign(&key, message, b"", coins);
    key.as_mut_slice().zeroize();
    let signed = signed.map_err(|_| anyhow::anyhow!("candidate signing failed"))?;
    ensure!(signed.as_slice().len() == 3309);
    // Exercise ICN's existing hybrid constructor and verifier with the original
    // classical signature on this same message and the candidate PQ signature.
    let outgoing = HybridSignature::from_bytes(&current.classical, signed.as_slice())?;
    ensure!(outgoing.verify(message, original), "ICN hybrid verification failed");
    ensure!(!outgoing.verify_pq(b"different", &original.pq));
    Ok(())
}

fn dsa(original: &AgeKeyStore, edited: &AgeKeyStore) -> Result<()> {
    let keys = original.get_keypair()?;
    let public = HybridPublicKey::new(
        *keys.verifying_key(),
        keys.pq_public_key().context("missing original signer")?,
    );
    let bundle = edited.get_identity_bundle()?;
    ensure!(bundle.pq_signing_public_bytes() == Some(public.pq.as_bytes()));
    let message = b"provider-compatibility/identity";
    let HybridSignatureOrClassical::Hybrid(signature) =
        edited.get_keypair()?.sign_hybrid(message)?
    else {
        anyhow::bail!("classical fallback");
    };
    signatures(
        &public,
        bundle.pq_signing_secret_bytes().context("missing expanded signer")?,
        message,
        signature,
    )?;
    if original.has_sdis() {
        let control = original.get_current_keybundle()?.hybrid_public();
        let active = edited.get_current_keybundle()?;
        ensure!(control.pq.as_bytes() != public.pq.as_bytes());
        ensure!(active.pq_public_bytes().as_slice() == control.pq.as_bytes());
        let message = b"provider-compatibility/sdis";
        signatures(&control, active.pq_secret_bytes(), message, active.sign(message))?;
    }
    Ok(())
}

fn check(sdis: bool) -> Result<()> {
    let root = fs::canonicalize(env::var("MIXED_DIR")?)?;
    ensure!(root.parent() == Some(Path::new("/dev/shm")));
    ensure!(root.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("mixed-3103.")));
    let dir = root.join(if sdis { "sdis" } else { "fresh" });
    ensure!(fs::read_to_string(dir.join("outcome"))? == "updated");
    let first = dir.join("original.age");
    let last = dir.join("edit.age");
    let before = fs::read(&first)?;
    let after = fs::read(&last)?;
    ensure!(before != after);
    let mut a = AgeKeyStore::open(&first)?;
    let mut b = AgeKeyStore::open(&last)?;
    ensure!(a.is_locked() && b.is_locked());
    a.unlock(b"disposable-ci-only")?;
    b.unlock(b"disposable-ci-only")?;
    ensure!(a.has_sdis() == sdis && b.has_sdis() == sdis);
    ensure!(a.get_keypair()?.did() == b.get_keypair()?.did());
    ensure!(a.get_anchor() == b.get_anchor());
    let mut expected = a.get_did_document()?.clone();
    expected.version = expected.version.checked_add(1).context("version overflow")?;
    ensure!(b.get_did_document()? == &expected);
    kem(&a, &b)?;
    dsa(&a, &b)?;
    a.lock();
    b.lock();
    ensure!(fs::read(first)? == before && fs::read(last)? == after);
    Ok(())
}

#[test]
fn fresh_mixed_expanded_kem_and_dsa_interoperate() -> Result<()> {
    check(false)
}

#[test]
fn sdis_mixed_expanded_kem_and_dsa_interoperate() -> Result<()> {
    check(true)
}
