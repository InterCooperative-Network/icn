//! Run only in the isolated two-checkout CI job with an ephemeral working directory.
use anyhow::{ensure, Result};
use icn_identity::{AgeKeyStore, KeyStore};
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires the two-build keystore compatibility job"]
fn synthetic_cross_version_reopen() -> Result<()> {
    let dir = PathBuf::from(env::var("ICN_SYNTHETIC_STORE_DIR")?);
    let path = dir.join("synthetic.age");
    let evidence = dir.join("public.bin");
    let passphrase = b"disposable-ci-fixture";
    let mut store = match env::var("ICN_STORE_PHASE")?.as_str() {
        "write" => {
            ensure!(!path.exists() && !evidence.exists());
            AgeKeyStore::init(&path, passphrase)?
        }
        "read" => {
            let mut reader = AgeKeyStore::open(&path)?;
            ensure!(reader.is_locked());
            reader.unlock(passphrase)?;
            reader
        }
        _ => anyhow::bail!("unknown compatibility phase"),
    };
    let key = store.get_keypair()?;
    let mut public = key.did().as_str().as_bytes().to_vec();
    public.extend_from_slice(key.verifying_key().as_bytes());
    public.extend_from_slice(store.get_identity_bundle()?.x25519_public_bytes());
    public.extend_from_slice(&key.sign(b"cross-version identity").to_bytes());
    store.lock();
    drop(store);
    if env::var("ICN_STORE_PHASE")? == "write" {
        fs::write(evidence, public)?;
    } else {
        ensure!(fs::read(evidence)? == public, "public identity changed");
    }
    Ok(())
}
