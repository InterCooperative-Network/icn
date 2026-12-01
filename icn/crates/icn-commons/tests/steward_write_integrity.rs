//! One principal, one steward index row — decided at write time (N2-A).
//!
//! `commons/stewards/by_did/<holder spelling>` is registered with the N2-A
//! startup gate (inventory row #64): two spellings of one principal refuse
//! the start, whatever their values. Before this tranche nothing refused that
//! state at *write* time, so the store accepted a write the next restart then
//! refused to open. Two defects made that reachable:
//!
//! 1. `CommonsStore::put_steward` — the only writer of the index — checked
//!    nothing: not that the record's id is the one its `steward_did` derives,
//!    not that the index row it overwrites names the same steward, not that
//!    another spelling of the holder already holds a row, and not that an
//!    update leaves the record's identity fields where they were filed.
//! 2. Registration's "already a steward" check looked up `steward_did` while
//!    the index is keyed by `holder_did`, so a holder registering a second
//!    steward under a different steward DID silently re-pointed its row and
//!    orphaned the first steward record.
//!
//! These fixtures pin the writer (`CommonsStore::put_steward`) and the
//! registration seam (`CommonsInner::register_steward`, reached by
//! `POST /v1/steward` and governed appointment) under principal equality —
//! `Did` equality, which decodes, the same relation the collision scan groups by.

// Test-only: assertions and fixture setup panic on failure by design.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use ed25519_dalek::SigningKey;
use icn_commons::store::{
    CommonsStore, CommonsStoreBackend, InMemoryCommonsStore, STEWARD_BY_DID_PREFIX, STEWARD_PREFIX,
};
use icn_commons::CommonsInner;
use icn_governance::{StewardId, StewardRecord};
use icn_identity::{CommonsHolderRecord, Did, POPLevel};

/// A principal, spelled the way `Did::from_public_key` spells it (base58btc).
fn principal(seed: u8) -> Did {
    Did::from_public_key(&SigningKey::from_bytes(&[seed; 32]).verifying_key())
}

/// A second, equally valid spelling of the principal `did` names (base16).
fn alternate_spelling(did: &Did) -> Did {
    let bytes = did.identifier_bytes().unwrap();
    let alias: Did = format!("did:icn:f{}", hex::encode(bytes)).parse().unwrap();
    assert_ne!(
        did.as_str(),
        alias.as_str(),
        "the two spellings must differ, or the test proves nothing"
    );
    assert_eq!(did, &alias, "the two spellings must name one principal");
    alias
}

fn backend() -> Arc<dyn CommonsStoreBackend> {
    Arc::new(InMemoryCommonsStore::new())
}

fn record(steward_did: &Did, holder_did: &Did) -> StewardRecord {
    StewardRecord::new(
        steward_did.clone(),
        holder_did.clone(),
        1_000,
        1_000 + 365 * 86_400,
        1_000,
        "governance-proposal".to_string(),
    )
}

/// Every physical `commons/stewards/by_did/` row, as (suffix, value).
fn index_rows(store: &Arc<dyn CommonsStoreBackend>) -> Vec<(String, String)> {
    store
        .scan(STEWARD_BY_DID_PREFIX)
        .unwrap()
        .into_iter()
        .map(|(k, v)| {
            (
                String::from_utf8(k[STEWARD_BY_DID_PREFIX.len()..].to_vec()).unwrap(),
                String::from_utf8(v).unwrap(),
            )
        })
        .collect()
}

/// Every primary `commons/stewards/<hex id>` row, as (key, value).
fn primary_rows(store: &Arc<dyn CommonsStoreBackend>) -> Vec<(Vec<u8>, Vec<u8>)> {
    store
        .scan(STEWARD_PREFIX)
        .unwrap()
        .into_iter()
        .filter(|(k, _)| !k.starts_with(STEWARD_BY_DID_PREFIX))
        .collect()
}

/// A Strong, active holder filed directly under `did`'s exact spelling.
fn plant_strong_holder(store: &Arc<dyn CommonsStoreBackend>, did: &Did, anchor_seed: u8) {
    CommonsStore::new(store.clone())
        .put_holder(&CommonsHolderRecord::new(
            [anchor_seed; 32],
            did.clone(),
            POPLevel::Strong,
        ))
        .unwrap();
}

fn assert_no_did_in(reason: &str, dids: &[&Did]) {
    for did in dids {
        assert!(
            !reason.contains(did.as_str()),
            "no textual DID may reach a diagnostic, got: {reason}"
        );
    }
}

// ─── Defect 1: the writer ─────────────────────────────────────────────────────

/// INVARIANT (one principal, one steward index row): a second spelling of a
/// principal that already holds a steward row is refused by the writer, before
/// any byte is written — not discovered at the next restart.
#[test]
fn an_alternate_spelling_of_a_steward_holder_is_refused_at_write() {
    let store = backend();
    let stewards = CommonsStore::new(store.clone());

    let a = principal(1);
    let b = alternate_spelling(&a);

    stewards
        .put_steward(&record(&a, &a))
        .expect("the first spelling registers");
    let index_before = index_rows(&store);
    let primaries_before = primary_rows(&store);
    assert_eq!(index_before.len(), 1);

    let err = stewards
        .put_steward(&record(&b, &b))
        .expect_err("INVARIANT one-principal-one-steward-row: an alias spelling must refuse");

    assert_eq!(
        index_rows(&store),
        index_before,
        "INVARIANT refusal-writes-nothing: the index is byte-for-byte unchanged"
    );
    assert_eq!(
        primary_rows(&store),
        primaries_before,
        "INVARIANT refusal-writes-nothing: no second primary record was filed"
    );
    let reason = err.to_string();
    assert!(
        reason.contains("steward_principal_already_indexed"),
        "the refusal names its reason class, got: {reason}"
    );
    assert_no_did_in(&reason, &[&a, &b]);
}

/// INVARIANT (record identity is derived): a record whose `steward_id` is not
/// the id its own `steward_did` derives is refused — the primary key and the
/// index value would name a steward the body does not.
#[test]
fn a_record_whose_id_is_not_derived_from_its_steward_did_is_refused() {
    let store = backend();
    let stewards = CommonsStore::new(store.clone());

    let a = principal(2);
    let mut forged = record(&a, &a);
    forged.steward_id = StewardId::from_did(&principal(3));

    let err = stewards
        .put_steward(&forged)
        .expect_err("INVARIANT steward-id-derived-from-steward-did: a forged id must refuse");
    assert!(index_rows(&store).is_empty(), "nothing written");
    assert!(primary_rows(&store).is_empty(), "nothing written");
    assert!(
        err.to_string().contains("steward_record_identity_mismatch"),
        "got: {err}"
    );
}

/// INVARIANT (key/record agreement): the row under a holder's spelling names
/// one steward. Writing a *different* steward record for the same holder would
/// re-point the row and orphan the first record; the writer refuses instead.
#[test]
fn a_second_steward_for_the_same_holder_spelling_is_refused_at_write() {
    let store = backend();
    let stewards = CommonsStore::new(store.clone());

    let holder = principal(4);
    let first_steward = principal(5);
    let second_steward = principal(6);

    stewards
        .put_steward(&record(&first_steward, &holder))
        .unwrap();
    let index_before = index_rows(&store);

    let err = stewards
        .put_steward(&record(&second_steward, &holder))
        .expect_err("INVARIANT key-record-agreement: a second steward for one holder must refuse");

    assert_eq!(
        index_rows(&store),
        index_before,
        "INVARIANT refusal-writes-nothing: the holder's row still names the first steward"
    );
    assert_eq!(
        primary_rows(&store).len(),
        1,
        "INVARIANT refusal-writes-nothing: no orphan primary was filed"
    );
    assert!(
        err.to_string()
            .contains("steward_principal_held_by_other_steward"),
        "got: {err}"
    );
}

/// INVARIANT (identity fields are immutable once filed): an update that moves a
/// stored steward to another holder would leave the old holder's row pointing
/// at a record that no longer names it. The writer refuses.
#[test]
fn an_update_that_moves_a_steward_to_another_holder_is_refused() {
    let store = backend();
    let stewards = CommonsStore::new(store.clone());

    let holder = principal(7);
    let other_holder = principal(8);
    let steward_did = principal(9);

    let original = record(&steward_did, &holder);
    stewards.put_steward(&original).unwrap();
    let index_before = index_rows(&store);
    let primaries_before = primary_rows(&store);

    let mut moved = original.clone();
    moved.holder_did = other_holder.clone();
    let err = stewards.put_steward(&moved).expect_err(
        "INVARIANT identity-fields-immutable: re-filing under another holder must refuse",
    );

    assert_eq!(index_rows(&store), index_before, "nothing re-filed");
    assert_eq!(primary_rows(&store), primaries_before, "primary unchanged");
    assert!(
        err.to_string().contains("steward_record_identity_mismatch"),
        "got: {err}"
    );
}

/// INVARIANT (absence is proven, never inferred): a row in the namespace that
/// cannot be read as a principal could be the principal being registered, so
/// a *new* registration refuses rather than guesses.
#[test]
fn an_unreadable_index_row_refuses_a_new_registration() {
    let store = backend();
    let mut junk = STEWARD_BY_DID_PREFIX.to_vec();
    junk.extend_from_slice(b"not-a-did");
    store.put(&junk, b"00").unwrap();

    let a = principal(10);
    let err = CommonsStore::new(store.clone())
        .put_steward(&record(&a, &a))
        .expect_err("INVARIANT absence-proven: unreadable evidence must refuse a new row");
    assert!(
        err.to_string().contains("steward_index_malformed"),
        "got: {err}"
    );
    assert_eq!(index_rows(&store).len(), 1, "nothing written");
}

// ─── Defect 2: the registration lookup ────────────────────────────────────────

/// INVARIANT (existing registration is found by the canonical holder
/// principal): registration asks the index it will write — keyed by holder —
/// not a lookup keyed by the steward DID.
#[tokio::test]
async fn existing_registration_lookup_finds_the_canonical_holder_principal() {
    let store = backend();
    let inner = CommonsInner::new(store.clone());

    let holder = principal(11);
    plant_strong_holder(&store, &holder, 11);

    let first = inner
        .register_steward(
            &holder,
            &principal(12),
            365,
            1_000,
            "p1".to_string(),
            None,
            vec![],
        )
        .await
        .expect("first registration succeeds");

    let err = inner
        .register_steward(
            &holder,
            &principal(13),
            365,
            1_000,
            "p2".to_string(),
            None,
            vec![],
        )
        .await
        .expect_err(
            "INVARIANT registration-lookup-by-holder: a holder already a steward must refuse",
        );
    assert!(
        err.to_string().contains("Already registered as steward"),
        "got: {err}"
    );

    let found = inner.get_steward_by_did(&holder).await.unwrap().unwrap();
    assert_eq!(
        found.steward_id, first.steward_id,
        "the holder's row still names the first steward — nothing was orphaned"
    );
    assert_eq!(primary_rows(&store).len(), 1, "one primary record");
}

/// INVARIANT (one principal, one steward): an alias spelling of a holder who is
/// already a steward is refused at registration, even where a holder record is
/// filed under that alias (legacy duplicate holders exist).
#[tokio::test]
async fn alias_registration_is_refused_at_the_registration_seam() {
    let store = backend();
    let inner = CommonsInner::new(store.clone());

    let a = principal(14);
    let b = alternate_spelling(&a);
    plant_strong_holder(&store, &a, 14);
    plant_strong_holder(&store, &b, 15);

    inner
        .register_steward(&a, &a, 365, 1_000, "p".to_string(), None, vec![])
        .await
        .expect("the first spelling registers");
    let index_before = index_rows(&store);

    let err = inner
        .register_steward(&b, &b, 365, 1_000, "p".to_string(), None, vec![])
        .await
        .expect_err("INVARIANT one-principal-one-steward-row: alias registration must refuse");
    assert_eq!(index_rows(&store), index_before, "nothing written");
    let reason = err.to_string();
    assert!(
        reason.contains("steward_principal_already_indexed"),
        "got: {reason}"
    );
    assert_no_did_in(&reason, &[&a, &b]);
}

// ─── Controls: legitimate state is preserved ──────────────────────────────────

/// Control: distinct principals both register — including a holder whose
/// steward DID differs from its holder DID, the shape `POST /v1/steward`
/// writes when `steward_did` is supplied — and every lifecycle transition on a
/// healthy record still writes.
#[tokio::test]
async fn distinct_principals_register_and_transition_independently() {
    let store = backend();
    let inner = CommonsInner::new(store.clone());

    let h1 = principal(16);
    let h2 = principal(17);
    let s2 = principal(18);
    plant_strong_holder(&store, &h1, 16);
    plant_strong_holder(&store, &h2, 17);

    let r1 = inner
        .register_steward(&h1, &h1, 365, 1_000, "p1".to_string(), None, vec![])
        .await
        .expect("INVARIANT distinct-principals-independent: first principal registers");
    let r2 = inner
        .register_steward(&h2, &s2, 365, 1_000, "p2".to_string(), None, vec![])
        .await
        .expect("INVARIANT distinct-principals-independent: second principal registers");

    let id1 = r1.steward_id.to_hex();
    let id2 = r2.steward_id.to_hex();
    inner
        .suspend_steward(&id1, "review".to_string())
        .await
        .unwrap();
    inner.reinstate_steward(&id1).await.unwrap();
    inner.record_steward_attestation(&id2).await.unwrap();
    inner.add_steward_bond(&id2, 50).await.unwrap();
    inner
        .extend_steward_term(&id1, r1.term_end + 10)
        .await
        .unwrap();
    inner
        .revoke_steward(&id2, "cause".to_string(), vec![])
        .await
        .unwrap();

    let mut rows = index_rows(&store);
    rows.sort();
    let mut expected = vec![(h1.to_string(), id1.clone()), (h2.to_string(), id2.clone())];
    expected.sort();
    assert_eq!(
        rows, expected,
        "one row per principal, each naming its steward"
    );
    assert_eq!(primary_rows(&store).len(), 2);
    assert_eq!(
        inner
            .get_steward_by_did(&h2)
            .await
            .unwrap()
            .unwrap()
            .steward_did,
        s2,
        "a holder/steward DID split is preserved, not normalized"
    );
}
