#[cfg(all(test, feature = "post-quantum"))]
mod sdis_reopen_probe {
    use super::*;

    #[test]
    fn verify_each_sdis_stage() -> Result<()> {
        for _ in 0..8 {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("synthetic.age");
            let pass = b"disposable-test-only";
            let mut writer = AgeKeyStore::init(&path, pass)?;
            let original = writer.get_keypair()?;
            writer.init_sdis(Anchor::genesis("compat"), pass)?;
            anyhow::ensure!(writer.has_sdis(), "writer missing anchor");
            let encrypted = std::fs::read(&path)?;
            writer.lock();
            drop(writer);
            let mut reader = AgeKeyStore::open(&path)?;
            let unlocked = reader.unlock(pass);
            anyhow::ensure!(std::fs::read(&path)? == encrypted, "ciphertext changed");
            let data = AgeKeyStore::decrypt_record(&path, pass)?;
            let fields: std::collections::BTreeMap<&str, &serde_json::value::RawValue> =
                serde_json::from_slice(&data)?;
            anyhow::ensure!(fields.get("version").map(|v| v.get()) == Some("4"), "wrong format");
            anyhow::ensure!(fields.get("anchor").is_some_and(|v| v.get() != "null"), "anchor absent on disk");
            let decoded = serde_json::from_slice::<StoredKeyV4>(&data);
            if decoded.is_err() && unlocked.is_ok() {
                anyhow::bail!("V4 decode failed but unlock succeeded");
            }
            let stored = decoded.map_err(|_| anyhow::anyhow!("typed V4 decode failed"))?;
            anyhow::ensure!(stored.anchor.is_some(), "typed record missing anchor");
            anyhow::ensure!(stored.keybundles.len() == 1, "bundle count on disk");
            anyhow::ensure!(unlocked.is_ok(), "unlock failed after valid V4 decode");
            anyhow::ensure!(reader.has_sdis(), "reader missing anchor after valid V4 decode");
            anyhow::ensure!(reader.get_current_keybundle_version() == 1, "reader bundle version");
            anyhow::ensure!(reader.get_keypair()?.did() == original.did(), "DID changed");
        }
        Ok(())
    }
}
