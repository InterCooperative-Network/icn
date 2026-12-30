//! Run only in the isolated two-checkout CI job with an ephemeral working directory.
use anyhow::{ensure, Result};
use icn_identity::{AgeKeyStore, Anchor, KeyStore};
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires the two-build keystore compatibility job"]
fn synthetic_cross_version_reopen() -> Result<()> {
    let dir = PathBuf::from(env::var("ICN_SYNTHETIC_STORE_DIR")?);
    let write = match env::var("ICN_STORE_PHASE")?.as_str() {
        "write" => true,
        "read" => false,
        _ => anyhow::bail!("unknown compatibility phase"),
    };
    check_store(&dir, write, false)?;
    check_store(&dir, write, true)
}

fn check_store(dir: &std::path::Path, write: bool, sdis: bool) -> Result<()> {
    let name = if sdis { "sdis" } else { "synthetic" };
    let path = dir.join(format!("{name}.age"));
    let evidence = dir.join(format!("{name}.bin"));
    let passphrase = b"disposable-ci-fixture";
    let original = if write {
        None
    } else {
        Some(fs::read(&path)?)
    };
    let mut store = if write {
        ensure!(!path.exists() && !evidence.exists());
        let mut writer = AgeKeyStore::init(&path, passphrase)?;
        if sdis {
            writer.init_sdis(Anchor::genesis("compat"), passphrase)?;
        }
        writer
    } else {
        let mut reader = AgeKeyStore::open(&path)?;
        ensure!(reader.is_locked());
        reader.unlock(passphrase)?;
        reader
    };
    ensure!(store.has_sdis() == sdis);
    let key = store.get_keypair()?;
    let mut public = key.did().as_str().as_bytes().to_vec();
    public.extend_from_slice(key.verifying_key().as_bytes());
    public.extend_from_slice(store.get_identity_bundle()?.x25519_public_bytes());
    public.extend_from_slice(&key.sign(b"cross-version identity").to_bytes());
    if sdis {
        ensure!(store.get_current_keybundle_version() == 1);
        let bundle = store.get_current_keybundle()?;
        public.extend_from_slice(&bundle.classical_public_bytes());
        public.extend_from_slice(&bundle.x25519_public());
        public.extend_from_slice(&bundle.pq_public_bytes());
    }
    store.lock();
    drop(store);
    if let Some(before) = original {
        ensure!(fs::read(path)? == before, "reader rewrote ciphertext");
        ensure!(fs::read(evidence)? == public, "public identity changed");
    } else {
        fs::write(evidence, public)?;
    }
    Ok(())
}
