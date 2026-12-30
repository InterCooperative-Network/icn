//! Unit-test child of the pinned stored_import adapter in a disposable CI copy.
//! Only public identity fields survive the writer's lifetime. The encrypted
//! file lives on a private tmpfs and is compared in memory, never exported.
use super::Imported;
use crate::{AgeKeyStore, Anchor, KeyStore};
use anyhow::{ensure, Context, Result};
use std::fs;

#[test]
fn fresh_encrypted_store_imports_expanded_kem() -> Result<()> {
    check(false)
}

#[test]
fn sdis_encrypted_store_imports_expanded_kem() -> Result<()> {
    check(true)
}

fn check(sdis: bool) -> Result<()> {
    let root = std::env::temp_dir();
    ensure!(root.starts_with("/dev/shm"), "private tmpfs required");
    let dir = tempfile::tempdir_in(root)?;
    let path = dir.path().join("synthetic.age");
    let passphrase = b"disposable-test-only";

    let (did, signing, public) = {
        let mut writer = AgeKeyStore::init(&path, passphrase)?;
        let keys = writer.get_keypair()?;
        let did = keys.did().clone();
        let signing = keys.pq_public_key().context("missing initial ML-DSA")?;
        let public = writer
            .get_identity_bundle()?
            .kem_pq_public_bytes()
            .context("missing initial ML-KEM")?
            .to_vec();
        ensure!(public.len() == 1184, "unexpected public encoding");
        drop(keys);
        if sdis {
            writer.init_sdis(Anchor::genesis("synthetic"), passphrase)?;
        }
        writer.lock();
        (did, signing, public)
    };

    let encrypted = fs::read(&path)?;
    ensure!(!encrypted.is_empty(), "empty store");
    {
        let mut reader = AgeKeyStore::open(&path)?;
        ensure!(reader.is_locked(), "expected locked reopen");
        reader.unlock(passphrase)?;
        ensure!(reader.has_sdis() == sdis, "unexpected SDIS state");
        let keys = reader.get_keypair()?;
        ensure!(keys.did() == &did, "DID changed");
        let after = keys.pq_public_key().context("missing reopened ML-DSA")?;
        ensure!(after.as_bytes() == signing.as_bytes(), "ML-DSA changed");
        drop(keys);

        // Only this crate-internal test can borrow the synthetic input. No
        // secret serialization, private-byte comparison or shared-secret check.
        {
            let bundle = reader.get_identity_bundle()?;
            let reopened = bundle.kem_pq_public_bytes().context("missing ML-KEM")?;
            ensure!(reopened == public.as_slice(), "ML-KEM public key changed");
            let imported = Imported::from_bytes(
                bundle.kem_pq_secret_bytes().context("missing KEM input")?,
                reopened,
            )
            .context("expanded import failed")?;
            ensure!(
                imported.public_key().as_bytes() == public.as_slice(),
                "import changed ML-KEM public key"
            );
        }
        reader.lock();
    }
    ensure!(
        fs::read(&path)? == encrypted,
        "reopen or import rewrote store"
    );
    dir.close()?;
    Ok(())
}
