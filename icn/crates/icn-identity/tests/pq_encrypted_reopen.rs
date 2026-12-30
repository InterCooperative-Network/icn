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

#[test]
fn fresh_document_update_keeps_keys() -> Result<()> {
    check_document_update(false)
}

#[test]
fn sdis_document_update_keeps_keys() -> Result<()> {
    check_document_update(true)
}

fn check_document_update(sdis: bool) -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("synthetic.age");
    let passphrase = b"disposable-only";
    let mut store = AgeKeyStore::init(&path, passphrase)?;
    if sdis {
        store.init_sdis(Anchor::genesis("rewrite"), passphrase)?;
    }
    let before = store.get_keypair()?;
    let signing = before.pq_public_key().context("missing initial ML-DSA")?;
    let kem = store
        .get_identity_bundle()?
        .kem_pq_public_bytes()
        .context("missing initial ML-KEM")?
        .to_vec();
    let version = store.get_did_document()?.version;
    let bundle_version = store.get_current_keybundle_version();
    store.update_did_document(
        |doc| {
            doc.version += 1;
            Ok(())
        },
        None,
        passphrase,
    )?;
    store.lock();
    drop(store);

    let mut reader = AgeKeyStore::open(&path)?;
    reader.unlock(passphrase)?;
    ensure!(reader.get_did_document()?.version == version + 1);
    let after = reader.get_keypair()?;
    ensure!(after.did() == before.did());
    ensure!(reader.has_sdis() == sdis, "SDIS status changed");
    ensure!(reader.get_current_keybundle_version() == bundle_version);
    let restored = after.pq_public_key().context("ML-DSA lost after update")?;
    ensure!(restored.as_bytes() == signing.as_bytes());
    ensure!(
        reader.get_identity_bundle()?.kem_pq_public_bytes() == Some(kem.as_slice()),
        "ML-KEM lost or changed after update"
    );
    Ok(())
}

#[test]
fn rejected_document_edits_leave_state_intact() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("synthetic.age");
    let passphrase = b"disposable-only";
    let mut store = AgeKeyStore::init(&path, passphrase)?;
    let original = store.get_did_document()?.clone();
    let encrypted = fs::read(&path)?;
    let other = icn_identity::KeyPair::generate()?;
    let result = store.update_did_document(
        |doc| {
            doc.id = other.did().clone();
            Ok(())
        },
        None,
        passphrase,
    );
    ensure!(result.is_err());
    ensure!(store.get_did_document()?.id == original.id);
    ensure!(fs::read(&path)? == encrypted);

    let edit = |doc: &mut icn_identity::DidDocument| {
        doc.version += 1;
        Ok(())
    };
    let wrong = store.update_did_document(edit, None, b"wrong");
    ensure!(wrong.is_err());
    ensure!(store.get_did_document()?.version == original.version);
    ensure!(fs::read(&path)? == encrypted);

    let mut writer = AgeKeyStore::open(&path)?;
    writer.unlock(passphrase)?;
    writer.update_did_document(edit, None, passphrase)?;
    let committed = fs::read(&path)?;
    ensure!(committed != encrypted);
    let stale = store.update_did_document(edit, None, passphrase);
    ensure!(stale.is_err());
    ensure!(store.get_did_document()?.version == original.version);
    ensure!(fs::read(&path)? == committed);
    store.lock();
    store.unlock(passphrase)?;
    ensure!(store.get_did_document()?.id == original.id);
    ensure!(store.get_did_document()?.version == original.version + 1);
    Ok(())
}
