//! S46 CO-1a (gap G1): a weak-holder mint must not read a torn holder record
//! as proven absence.
//!
//! `classify_holder_mint` proved absence from the holder-by-DID namespace
//! alone. A creation whose index writes did not land — every pre-A3 split
//! write, and a non-latching `write_atomic` error that left a prefix of the
//! batch — leaves a holder primary with no row pointing at it. Every point
//! lookup reads that "ghost" as absence, the classifier answered
//! `ProvenAbsent`, and `update_display_name` then wrote a fresh record straight
//! over the ghost's primary key (the weak id is `SHA-256` of the spelling, so
//! the ghost of an earlier mint for this spelling sits exactly where the new
//! record goes). Nothing observed that a historical record had been replaced.
//!
//! Every torn shape here is built directly through the backend — the writer
//! never produces them in-process since A3 — and every refusal must leave the
//! namespace byte-for-byte as it found it: CO-1 refuses and reports, it never
//! repairs.

// Test-only: assertions and fixture setup panic on failure by design.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use ed25519_dalek::SigningKey;
use icn_commons::store::{
    CommonsStore, CommonsStoreBackend, HolderMintClassification, InMemoryCommonsStore,
    SledCommonsStore, HOLDER_BY_ANCHOR_PREFIX, HOLDER_BY_DID_PREFIX, HOLDER_PREFIX,
};
use icn_commons::CommonsInner;
use icn_identity::{CommonsHolderRecord, Did, POPLevel};
use sha2::{Digest, Sha256};

fn principal(seed: u8) -> Did {
    let signing_key = SigningKey::from_bytes(&[seed; 32]);
    Did::from_public_key(&signing_key.verifying_key())
}

/// The base16 spelling of the principal `did` names (see
/// `weak_holder_alias_mint.rs`).
fn alternate_spelling(did: &Did) -> Did {
    let bytes = did.identifier_bytes().unwrap();
    let alias = Did::from_str(&format!("did:icn:f{}", hex::encode(bytes))).unwrap();
    assert_ne!(did.as_str(), alias.as_str());
    assert_eq!(did, &alias);
    alias
}

/// The id a weak mint for this exact spelling writes (unchanged since M3).
fn weak_id(did: &Did) -> [u8; 32] {
    Sha256::digest(did.to_string().as_bytes()).into()
}

fn key(prefix: &[u8], suffix: &str) -> Vec<u8> {
    let mut key = prefix.to_vec();
    key.extend_from_slice(suffix.as_bytes());
    key
}

fn backend() -> Arc<dyn CommonsStoreBackend> {
    Arc::new(InMemoryCommonsStore::new())
}

/// The exact bytes the production writer files `record`'s primary under,
/// produced by `put_holder` on a scratch store so the fixture never re-derives
/// the encoding.
fn primary_bytes(record: &CommonsHolderRecord) -> Vec<u8> {
    let scratch = backend();
    CommonsStore::new(scratch.clone())
        .put_holder(record)
        .expect("scratch write");
    scratch
        .get(&key(HOLDER_PREFIX, &hex::encode(record.id())))
        .unwrap()
        .expect("scratch primary")
}

/// Seed a holder primary with no index rows: the torn creation shape.
fn seed_ghost(store: &Arc<dyn CommonsStoreBackend>, record: &CommonsHolderRecord) -> Vec<u8> {
    let bytes = primary_bytes(record);
    store
        .put(&key(HOLDER_PREFIX, &hex::encode(record.id())), &bytes)
        .expect("fixture row is storable");
    bytes
}

/// Every physical `commons/holders/` row, index rows included.
fn all_holder_rows(store: &Arc<dyn CommonsStoreBackend>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut rows = store.scan(HOLDER_PREFIX).expect("namespace readable");
    rows.sort();
    rows
}

/// The refusal names a short class and nothing identifying. The leak values are
/// named, not interpolated, so a failure message cannot print them.
fn assert_payload_free(reason: &str, leaks: &[(&str, &str)]) {
    assert!(reason.len() <= 64, "reason class stays short");
    for (what, leak) in leaks.iter().chain(
        [
            ("the DID scheme", "did:icn:"),
            ("the key prefix", "commons/holders"),
        ]
        .iter(),
    ) {
        assert!(
            !reason.contains(leak),
            "the diagnostic must not carry {what}"
        );
    }
}

// ============================================================================
// Fail-first: the ghost of an earlier mint sits at the new mint's key
// ============================================================================

/// RED on the base: `classify_holder_mint` returns `ProvenAbsent`, and
/// `update_display_name` overwrites the ghost's primary with a fresh record.
#[tokio::test]
async fn a_torn_primary_at_the_mint_target_is_refused_not_overwritten() {
    let store = backend();
    let inner = CommonsInner::new(store.clone());
    let a = principal(1);

    let mut ghost = CommonsHolderRecord::new(weak_id(&a), a.clone(), POPLevel::Weak);
    ghost.set_display_name("Original");
    let ghost_bytes = seed_ghost(&store, &ghost);
    let primary_key = key(HOLDER_PREFIX, &hex::encode(weak_id(&a)));

    assert!(
        inner.get_holder_by_did(&a).await.unwrap().is_none(),
        "precondition: the ordinary lookup reads the ghost as absence"
    );
    let before = all_holder_rows(&store);

    let err = inner
        .update_display_name(&a, "Replacement".to_string())
        .await
        .expect_err("a primary without its index is not proof of absence");

    let reason = err.to_string();
    assert_eq!(reason, "holder_primary_unindexed");
    assert_eq!(
        store.get(&primary_key).unwrap().as_deref(),
        Some(ghost_bytes.as_slice()),
        "the historical primary is byte-for-byte unchanged"
    );
    assert_eq!(
        all_holder_rows(&store),
        before,
        "no index row was written: CO-1 never re-indexes a ghost"
    );
    assert_payload_free(
        &reason,
        &[
            ("the spelling", a.as_str()),
            ("the holder id", hex::encode(weak_id(&a)).as_str()),
            ("the stored display name", "Original"),
            ("the requested display name", "Replacement"),
        ],
    );
}

/// The same torn shape, durable on sled across a reopen, refused after a
/// reopen, and still byte-identical after a second reopen.
#[tokio::test]
async fn a_torn_primary_on_sled_survives_reopen_and_is_still_refused() {
    let dir = tempfile::tempdir().unwrap();
    let a = principal(2);
    let mut ghost = CommonsHolderRecord::new(weak_id(&a), a.clone(), POPLevel::Weak);
    ghost.set_display_name("Original");
    let primary_key = key(HOLDER_PREFIX, &hex::encode(weak_id(&a)));

    let ghost_bytes = {
        let store: Arc<dyn CommonsStoreBackend> =
            Arc::new(SledCommonsStore::open(dir.path()).unwrap());
        let bytes = seed_ghost(&store, &ghost);
        store.flush().unwrap();
        bytes
    };

    let before = {
        let store: Arc<dyn CommonsStoreBackend> =
            Arc::new(SledCommonsStore::open(dir.path()).unwrap());
        let before = all_holder_rows(&store);
        let inner = CommonsInner::new(store.clone());
        let err = inner
            .update_display_name(&a, "Replacement".to_string())
            .await
            .expect_err("a reopened ghost is still not absence");
        assert_eq!(err.to_string(), "holder_primary_unindexed");
        store.flush().unwrap();
        before
    };

    let store: Arc<dyn CommonsStoreBackend> = Arc::new(SledCommonsStore::open(dir.path()).unwrap());
    assert_eq!(
        store.get(&primary_key).unwrap().as_deref(),
        Some(ghost_bytes.as_slice()),
        "the durable primary is unchanged after the refusal and a reopen"
    );
    assert_eq!(all_holder_rows(&store), before, "nothing was written");
}

/// The classifier itself answers `Unreadable(PrimaryUnindexed)` — not
/// `ProvenAbsent` — and reading it writes nothing.
#[test]
fn the_classifier_reports_a_torn_primary_as_unreadable() {
    let store = backend();
    let a = principal(3);
    seed_ghost(
        &store,
        &CommonsHolderRecord::new(weak_id(&a), a.clone(), POPLevel::Weak),
    );
    let before = all_holder_rows(&store);

    let class = CommonsStore::new(store.clone())
        .classify_holder_mint(&a)
        .unwrap();
    // Matched through the reason class rather than the variant so this file
    // compiles on the unpatched base and the fail-first run is one command.
    match class {
        HolderMintClassification::Unreadable(defect) => {
            assert_eq!(defect.reason_class(), "holder_primary_unindexed")
        }
        other => panic!("a torn primary must not classify as {other:?}"),
    }
    assert_eq!(
        all_holder_rows(&store),
        before,
        "classification is read-only"
    );
}

// ============================================================================
// Other torn shapes the mint must not read as absence
// ============================================================================

/// A ghost under a different id (an anchor-created holder whose index writes
/// were lost) still names this principal: minting would create a second
/// durable holder for one member.
#[tokio::test]
async fn a_torn_primary_under_another_id_naming_the_principal_is_refused() {
    let store = backend();
    let inner = CommonsInner::new(store.clone());
    let a = principal(4);
    seed_ghost(
        &store,
        &CommonsHolderRecord::new([7u8; 32], a.clone(), POPLevel::Strong),
    );
    let before = all_holder_rows(&store);

    let err = inner
        .update_display_name(&a, "New".to_string())
        .await
        .expect_err("a ghost naming this principal is not absence");
    assert_eq!(err.to_string(), "holder_primary_unindexed");
    assert_eq!(all_holder_rows(&store), before);
    assert!(
        store
            .get(&key(HOLDER_PREFIX, &hex::encode(weak_id(&a))))
            .unwrap()
            .is_none(),
        "no second primary was minted"
    );
}

/// A primary occupying the mint's id but carrying another principal (a crossed
/// or foreign write) is not absence either: the principal scan alone would
/// miss it, and the mint would overwrite another member's record.
#[tokio::test]
async fn a_foreign_primary_at_the_mint_target_is_refused() {
    let store = backend();
    let inner = CommonsInner::new(store.clone());
    let a = principal(12);
    let x = principal(13);
    let foreign_bytes = seed_ghost(
        &store,
        &CommonsHolderRecord::new(weak_id(&a), x.clone(), POPLevel::Weak),
    );
    let before = all_holder_rows(&store);

    let err = inner
        .update_display_name(&a, "New".to_string())
        .await
        .expect_err("an occupied mint target is not absence");
    assert_eq!(err.to_string(), "holder_primary_unindexed");
    assert_eq!(
        store
            .get(&key(HOLDER_PREFIX, &hex::encode(weak_id(&a))))
            .unwrap()
            .as_deref(),
        Some(foreign_bytes.as_slice())
    );
    assert_eq!(all_holder_rows(&store), before);
}

/// A ghost filed under another spelling of the same principal is found by
/// principal equality, not spelling equality.
#[tokio::test]
async fn a_torn_primary_carrying_an_alias_spelling_is_refused() {
    let store = backend();
    let inner = CommonsInner::new(store.clone());
    let a = principal(5);
    let b = alternate_spelling(&a);
    seed_ghost(
        &store,
        &CommonsHolderRecord::new(weak_id(&b), b.clone(), POPLevel::Weak),
    );
    let before = all_holder_rows(&store);

    let err = inner
        .update_display_name(&a, "New".to_string())
        .await
        .expect_err("an alias-spelled ghost is still this principal's holder");
    assert_eq!(err.to_string(), "holder_primary_unindexed");
    assert_eq!(all_holder_rows(&store), before);
}

/// An anchor-index row at the mint's id with no primary (an interrupted
/// delete) is not absence; the mint would write over it.
#[tokio::test]
async fn an_orphaned_anchor_index_at_the_mint_target_is_refused() {
    let store = backend();
    let inner = CommonsInner::new(store.clone());
    let a = principal(6);
    let target = hex::encode(weak_id(&a));
    store
        .put(&key(HOLDER_BY_ANCHOR_PREFIX, &target), target.as_bytes())
        .unwrap();
    let before = all_holder_rows(&store);

    let err = inner
        .update_display_name(&a, "New".to_string())
        .await
        .expect_err("an orphaned anchor index is not absence");
    let reason = err.to_string();
    assert_eq!(reason, "holder_anchor_index_occupied");
    assert_eq!(all_holder_rows(&store), before);
    assert_payload_free(
        &reason,
        &[
            ("the spelling", a.as_str()),
            ("the holder id", target.as_str()),
        ],
    );
}

/// An undecodable primary, or a key under the primary namespace that is not a
/// hex holder id, may be this principal's holder: it cannot be ruled out.
#[tokio::test]
async fn unreadable_primary_evidence_cannot_be_read_as_absence() {
    let cases: [(&str, Vec<u8>, &[u8]); 2] = [
        (
            "undecodable row",
            key(HOLDER_PREFIX, &hex::encode([9u8; 32])),
            b"not a holder",
        ),
        (
            "unclassifiable key",
            key(HOLDER_PREFIX, "NOT-A-HEX-HOLDER-ID"),
            b"{}",
        ),
    ];
    for (what, row_key, value) in cases {
        let store = backend();
        let inner = CommonsInner::new(store.clone());
        let a = principal(7);
        store.put(&row_key, value).unwrap();
        let before = all_holder_rows(&store);

        let err = inner
            .update_display_name(&a, "New".to_string())
            .await
            .expect_err("unreadable evidence is not absence");
        assert_eq!(err.to_string(), "holder_primary_unreadable", "case: {what}");
        assert_eq!(all_holder_rows(&store), before, "case: {what}");
    }
}

// ============================================================================
// Positive controls: genuine absence still mints
// ============================================================================

/// Genuinely absent: an empty namespace mints exactly the M3 record, with its
/// primary and both index rows.
#[tokio::test]
async fn a_genuinely_absent_principal_still_mints() {
    let store = backend();
    let inner = CommonsInner::new(store.clone());
    let a = principal(8);
    assert!(matches!(
        CommonsStore::new(store.clone())
            .classify_holder_mint(&a)
            .unwrap(),
        HolderMintClassification::ProvenAbsent
    ));

    inner
        .update_display_name(&a, "A".to_string())
        .await
        .expect("genuine absence mints");

    let target = hex::encode(weak_id(&a));
    assert!(store.get(&key(HOLDER_PREFIX, &target)).unwrap().is_some());
    assert_eq!(
        store
            .get(&key(HOLDER_BY_DID_PREFIX, &a.to_string()))
            .unwrap()
            .as_deref(),
        Some(target.as_bytes())
    );
    assert_eq!(
        store
            .get(&key(HOLDER_BY_ANCHOR_PREFIX, &target))
            .unwrap()
            .as_deref(),
        Some(target.as_bytes())
    );
    let holder = inner.get_holder_by_did(&a).await.unwrap().unwrap();
    assert_eq!(holder.id(), &weak_id(&a));
    assert_eq!(holder.display_name.as_deref(), Some("A"));
}

/// Containment is per principal: consistent holders for other principals do
/// not block a genuinely absent one, and are left untouched.
#[tokio::test]
async fn consistent_holders_for_other_principals_do_not_block_a_mint() {
    let store = backend();
    let inner = CommonsInner::new(store.clone());
    let other = principal(9);
    inner
        .update_display_name(&other, "Other".to_string())
        .await
        .unwrap();
    // A strong, anchor-created holder for a third principal, fully indexed.
    CommonsStore::new(store.clone())
        .put_holder(&CommonsHolderRecord::new(
            [3u8; 32],
            principal(10),
            POPLevel::Strong,
        ))
        .unwrap();
    let others_before = all_holder_rows(&store);

    let a = principal(11);
    inner
        .update_display_name(&a, "A".to_string())
        .await
        .expect("an absent principal mints beside consistent holders");

    let after = all_holder_rows(&store);
    for row in &others_before {
        assert!(after.contains(row), "existing rows are untouched");
    }
    assert_eq!(
        after.len(),
        others_before.len() + 3,
        "P + D + A for one mint"
    );
}
