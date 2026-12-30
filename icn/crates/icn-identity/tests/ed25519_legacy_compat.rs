//! Compatibility regression for the Ed25519 dependency family.
//!
//! Every input here is synthetic. The key pair, message and signature are the
//! published RFC 8032 section 7.1 "TEST 1" vector, and the key store is created
//! in a temporary directory. A dependency update must leave all of it unchanged:
//! the DID text derived from a public key, the signature bytes produced for a
//! stored secret, verification through the DID, and the identity read back from
//! a store after it is closed and opened again.

use anyhow::{anyhow, ensure, Result};
use ed25519_dalek::{Signature, Verifier};
use icn_identity::{AgeKeyStore, Did, KeyPair, KeyStore};
use tempfile::tempdir;

const SECRET_HEX: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
const PUBLIC_HEX: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
const SIGNATURE_R_HEX: &str = "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155";
const SIGNATURE_S_HEX: &str = "5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b";
/// A different valid public key (RFC 8032 "TEST 2"), used only as a mismatch.
const OTHER_PUBLIC_HEX: &str = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";
/// `did:icn:` followed by the base58btc multibase form of `PUBLIC_HEX`.
const LEGACY_DID: &str = "did:icn:zFVen3X669xLzsi6N2V91DoiyzHzg1uAgqiT8jZ9nS96Z";
const MESSAGE: &[u8] = b"";

fn bytes32(text: &str) -> Result<[u8; 32]> {
    let bytes = hex::decode(text)?;
    <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| anyhow!("fixture is not 32 bytes"))
}

fn fixture_signature() -> Result<[u8; 64]> {
    let mut bytes = [0u8; 64];
    bytes[..32].copy_from_slice(&bytes32(SIGNATURE_R_HEX)?);
    bytes[32..].copy_from_slice(&bytes32(SIGNATURE_S_HEX)?);
    Ok(bytes)
}

fn fixture_keypair() -> Result<KeyPair> {
    KeyPair::from_bytes(&bytes32(SECRET_HEX)?, &bytes32(PUBLIC_HEX)?)
}

#[test]
fn legacy_key_bytes_keep_the_same_did() -> Result<()> {
    let public = bytes32(PUBLIC_HEX)?;
    let keypair = fixture_keypair()?;

    assert_eq!(keypair.did().as_str(), LEGACY_DID);
    assert_eq!(keypair.verifying_key().to_bytes(), public);
    assert_eq!(keypair.to_signing_key_bytes(), bytes32(SECRET_HEX)?);

    let parsed = Did::from_str(LEGACY_DID)?;
    assert_eq!(parsed.as_str(), LEGACY_DID);
    assert_eq!(parsed.to_verifying_key()?.to_bytes(), public);
    Ok(())
}

#[test]
fn legacy_key_bytes_reject_a_public_key_that_is_not_theirs() -> Result<()> {
    let secret = bytes32(SECRET_HEX)?;
    let other = bytes32(OTHER_PUBLIC_HEX)?;
    ensure!(
        KeyPair::from_bytes(&secret, &other).is_err(),
        "a mismatched public key was accepted"
    );
    Ok(())
}

#[test]
fn legacy_key_produces_and_verifies_the_published_signature() -> Result<()> {
    let expected = fixture_signature()?;
    let keypair = fixture_keypair()?;

    assert_eq!(keypair.sign(MESSAGE).to_bytes(), expected);

    let key = Did::from_str(LEGACY_DID)?.to_verifying_key()?;
    let signature = Signature::from_bytes(&expected);
    ensure!(
        key.verify(MESSAGE, &signature).is_ok(),
        "the published signature did not verify"
    );
    ensure!(
        key.verify_strict(MESSAGE, &signature).is_ok(),
        "the published signature did not verify strictly"
    );
    ensure!(
        key.verify(b"changed", &signature).is_err(),
        "a signature verified for a different message"
    );

    let mut altered = expected;
    altered[0] ^= 0x01;
    ensure!(
        key.verify(MESSAGE, &Signature::from_bytes(&altered))
            .is_err(),
        "an altered signature verified"
    );
    Ok(())
}

#[test]
fn stored_identity_is_unchanged_after_reopen() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("identity.age");
    let passphrase = b"synthetic-compat-fixture";
    let message = b"icn dalek compatibility";

    let mut store = AgeKeyStore::init(&path, passphrase)?;
    let first = store.get_keypair()?;
    let did = first.did().as_str().to_owned();
    let public = first.verifying_key().to_bytes();
    let signature = first.sign(message).to_bytes();
    store.lock();
    drop(store);

    let mut reopened = AgeKeyStore::open(&path)?;
    ensure!(
        reopened.is_locked(),
        "a reopened store was not locked"
    );
    reopened.unlock(passphrase)?;
    let again = reopened.get_keypair()?;

    assert_eq!(again.did().as_str(), did);
    assert_eq!(again.verifying_key().to_bytes(), public);
    // Ed25519 signing is deterministic, so the same stored secret must give the same bytes.
    assert_eq!(again.sign(message).to_bytes(), signature);

    let key = Did::from_str(&did)?.to_verifying_key()?;
    ensure!(
        key.verify(message, &Signature::from_bytes(&signature))
            .is_ok(),
        "the signature made before reopening did not verify through the DID"
    );
    Ok(())
}
