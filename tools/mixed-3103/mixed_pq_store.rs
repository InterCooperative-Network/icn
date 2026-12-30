//! Same harness compiled with and without icn-identity/post-quantum.
//! Only encrypted synthetic stores and a nonsecret outcome marker cross phases.
use anyhow::{ensure, Context, Result};
use icn_identity::{AgeKeyStore, KeyStore};
use std::{env, fs, path::Path};

const PASS: &[u8] = b"disposable-ci-only";

fn reopen(path: &Path) -> Result<AgeKeyStore> {
    let before = fs::read(path)?;
    let mut store = AgeKeyStore::open(path)?;
    ensure!(store.is_locked());
    store.unlock(PASS)?;
    ensure!(fs::read(path)? == before, "unlock rewrote ciphertext");
    Ok(store)
}

#[cfg(feature = "post-quantum")]
fn write(dir: &Path, sdis: bool) -> Result<()> {
    let path = dir.join("edit.age");
    fs::create_dir(dir)?;
    let mut store = AgeKeyStore::init(&path, PASS)?;
    if sdis {
        store.init_sdis(icn_identity::Anchor::genesis("mixed-ci"), PASS)?;
    }
    ensure!(store.has_sdis() == sdis);
    ensure!(store.get_keypair()?.pq_public_key().is_some());
    ensure!(store.get_identity_bundle()?.has_hybrid_kem());
    store.lock();
    drop(store);
    ensure!(fs::copy(&path, dir.join("original.age"))? > 0);
    Ok(())
}

#[cfg(not(feature = "post-quantum"))]
fn edit(dir: &Path) -> Result<()> {
    let path = dir.join("edit.age");
    let before = fs::read(dir.join("original.age"))?;
    ensure!(fs::read(&path)? == before);
    let mut store = reopen(&path)?;
    let result = store.update_did_document(
        |doc| {
            doc.version = doc.version.checked_add(1).context("version overflow")?;
            Ok(())
        },
        None,
        PASS,
    );
    store.lock();
    drop(store);
    // Every pin must acknowledge a real edit, even the known-loss control.
    ensure!(result.is_ok(), "document edit failed");
    ensure!(fs::read(&path)? != before, "acknowledged update wrote nothing");
    fs::write(dir.join("outcome"), "updated")?;
    Ok(())
}

// Use only the pre-edit control for verification and encapsulation.
// Only the reopened, edited store may sign or decapsulate.
#[cfg(feature = "post-quantum")]
fn operations(before: &AgeKeyStore, after: &AgeKeyStore, sdis: bool) -> Result<()> {
    use icn_crypto_pq::{HybridKemKeypair, HybridPublicKey};
    use icn_identity::HybridSignatureOrClassical;
    use zeroize::Zeroizing;

    let message: &[u8] = if sdis {
        b"mixed-ci/sdis/sign"
    } else {
        b"mixed-ci/fresh/sign"
    };
    let original = before.get_keypair()?;
    let public = HybridPublicKey::new(
        *original.verifying_key(),
        original.pq_public_key().context("missing original ML-DSA")?,
    );
    let signature = matches!(
        after.get_keypair()?.sign_hybrid(message),
        Ok(HybridSignatureOrClassical::Hybrid(sig)) if sig.verify(message, &public)
    );

    let recipient = before
        .get_identity_bundle()?
        .hybrid_kem_public_key()?
        .context("missing original hybrid recipient")?;
    let context = b"mixed-ci/kem";
    let (sent, ciphertext) = HybridKemKeypair::encapsulate(&recipient, context)?;
    let sent = Zeroizing::new(sent);
    let agreement = match after.get_identity_bundle()?.hybrid_kem_keypair()? {
        Some(reopened) => reopened
            .decapsulate(&ciphertext, context)
            .is_ok_and(|value| *Zeroizing::new(value) == *sent),
        None => false,
    };

    let bundle = if sdis {
        let control = before.get_current_keybundle()?.public_bundle();
        let challenge = b"mixed-ci/sdis/bundle";
        let ok = after
            .get_current_keybundle()
            .is_ok_and(|current| control.verify(challenge, &current.sign(challenge)));
        if ok {
            "pass"
        } else {
            "fail"
        }
    } else {
        "na"
    };
    println!("OPERATIONS sdis={sdis} signature={signature} agreement={agreement} bundle={bundle}");
    ensure!(signature && agreement && bundle != "fail", "operation failed");
    Ok(())
}

#[cfg(feature = "post-quantum")]
fn verify(dir: &Path, sdis: bool) -> Result<()> {
    let first = dir.join("original.age");
    let last = dir.join("edit.age");
    let original = fs::read(&first)?;
    let edited = fs::read(&last)?;
    ensure!(fs::read_to_string(dir.join("outcome"))? == "updated");
    ensure!(original != edited);
    let mut before = reopen(&first)?;
    let mut after = reopen(&last)?;
    let mut expected = before.get_did_document()?.clone();
    expected.version = expected.version.checked_add(1).context("version overflow")?;
    let a = before.get_keypair()?;
    let b = after.get_keypair()?;
    let ka = before.get_identity_bundle()?;
    let kb = after.get_identity_bundle()?;
    let signing = a.pq_public_key().context("control missing ML-DSA")?;
    let kem = ka.kem_pq_public_bytes().context("control missing ML-KEM")?;
    ensure!(ka.has_hybrid_kem() && kem.len() == 1184);
    ensure!(before.has_sdis() == sdis && before.get_anchor().is_some() == sdis);
    ensure!(before.get_keybundles().len() == usize::from(sdis));
    ensure!(before.get_current_keybundle_version() == u32::from(sdis));

    // Evaluate every public assertion, even if several fields were lost.
    let document = after.get_did_document()? == &expected;
    let identity = a.did() == b.did()
        && a.verifying_key() == b.verifying_key()
        && ka.x25519_public_bytes() == kb.x25519_public_bytes()
        && before.get_device_id()? == after.get_device_id()?;
    let dsa = b.pq_public_key().is_some_and(|pk| pk.as_bytes() == signing.as_bytes());
    let mlkem = kb.has_hybrid_kem() && kb.kem_pq_public_bytes() == Some(kem);
    let anchor = after.has_sdis() == sdis && after.get_anchor() == before.get_anchor();
    let bundles = before.get_current_keybundle_version() == after.get_current_keybundle_version()
        && before.get_keybundles().len() == after.get_keybundles().len()
        && before.get_keybundles().iter().zip(after.get_keybundles()).all(|(x, y)| {
            x.version == y.version
                && x.classical_public_bytes() == y.classical_public_bytes()
                && x.x25519_public() == y.x25519_public()
                && x.pq_public_bytes() == y.pq_public_bytes()
        });
    let lane = env::var("MIXED_LANE")?;
    // Inequality alone could be key substitution. Require actual absence
    // through the public APIs, including the empty SDIS state at version 0.
    let absent = !b.has_pq_keys()
        && b.pq_public_key().is_none()
        && !kb.has_pq_signing_keys()
        && !kb.has_hybrid_kem()
        && kb.kem_pq_public_bytes().is_none()
        && !after.has_sdis()
        && after.get_anchor().is_none()
        && after.get_keybundles().is_empty()
        && after.get_current_keybundle_version() == 0;
    match lane.as_str() {
        "baseline" | "repair" => {}
        "combined" | "version-check" => operations(&before, &after, sdis)?,
        _ => anyhow::bail!("unknown lane"),
    }
    before.lock();
    after.lock();
    ensure!(fs::read(first)? == original && fs::read(last)? == edited);
    println!("MIXED sdis={sdis} updated=true document={document} identity={identity} dsa={dsa} kem={mlkem} anchor={anchor} bundles={bundles}");
    ensure!(document && identity, "document or classical identity changed");
    if lane == "baseline" {
        ensure!(
            absent && !dsa && !mlkem && anchor == !sdis && bundles == !sdis,
            "expected exactly the pinned baseline loss"
        );
    } else {
        ensure!(dsa && mlkem && anchor && bundles, "identity changed");
    }
    Ok(())
}

fn run(sdis: bool) -> Result<()> {
    let root = fs::canonicalize(env::var("MIXED_DIR")?)?;
    ensure!(root.parent() == Some(Path::new("/dev/shm")));
    ensure!(root.file_name().and_then(|s| s.to_str()).is_some_and(|s| s.starts_with("mixed-3103.")));
    let dir = root.join(if sdis { "sdis" } else { "fresh" });
    match env::var("MIXED_PHASE")?.as_str() {
        #[cfg(feature = "post-quantum")]
        "write" => write(&dir, sdis),
        #[cfg(not(feature = "post-quantum"))]
        "edit" => edit(&dir),
        #[cfg(feature = "post-quantum")]
        "verify" => verify(&dir, sdis),
        _ => anyhow::bail!("wrong feature mode for phase"),
    }
}

#[test]
#[ignore = "requires isolated mixed-build workflow"]
fn mixed_fresh() -> Result<()> {
    run(false)
}

#[test]
#[ignore = "requires isolated mixed-build workflow"]
fn mixed_sdis() -> Result<()> {
    run(true)
}
