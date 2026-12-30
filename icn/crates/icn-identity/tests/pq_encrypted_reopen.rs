//! Require identities made with post-quantum support to survive an encrypted reopen.
#![cfg(feature = "post-quantum")]

use anyhow::{ensure, Context, Result};
use icn_identity::{AgeKeyStore, Anchor, KeyStore};
use std::fs;
use tempfile::tempdir;

#[test]
fn fresh_identity_keeps_pq_keys() -> Result<()> {
    check_reopen(false)
}

#[test]
fn sdis_identity_keeps_pq_keys() -> Result<()> {
    check_reopen(true)
}

fn check_reopen(sdis: bool) -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("synthetic.age");
    let passphrase = b"disposable-test-only";
    let mut writer = AgeKeyStore::init(&path, passphrase)?;
    let original = writer.get_keypair()?;
    let signing = original.pq_public_key().context("missing initial ML-DSA")?;
    let kem = writer
        .get_identity_bundle()?
        .kem_pq_public_bytes()
        .map(|bytes| bytes.to_vec());
    if sdis {
        writer.init_sdis(Anchor::genesis("compat"), passphrase)?;
    }
    let encrypted = fs::read(&path)?;
    writer.lock();
    drop(writer);

    let mut reader = AgeKeyStore::open(&path)?;
    ensure!(reader.is_locked());
    reader.unlock(passphrase)?;
    ensure!(fs::read(&path)? == encrypted, "unlock rewrote the store");
    ensure!(reader.has_sdis() == sdis);
    let restored = reader.get_keypair()?;
    ensure!(restored.did() == original.did(), "DID changed");
    let after = restored.pq_public_key().context("ML-DSA lost on reopen")?;
    ensure!(after.as_bytes() == signing.as_bytes(), "ML-DSA changed");
    ensure!(
        reader.get_identity_bundle()?.kem_pq_public_bytes() == kem.as_deref(),
        "ML-KEM presence or public bytes changed"
    );
    Ok(())
}
