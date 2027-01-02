//! S46 Phase A3: a holder's or steward's primary record and its indexes are written together or
//! not at all. A failed index write must not leave a primary row behind (a torn write that wedges
//! later steward writes, or makes a "failed" holder change take effect after restart).
//!
//! The fault backend wraps a real `SledCommonsStore` and fails any write that touches a poisoned
//! key prefix, through BOTH write primitives (`put` and `write_atomic`), so the fault is coupled to
//! whichever primitive the store uses. Durable state is checked by reopening the sled directory.

// Test-only: assertions and fixture setup panic on failure by design.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use anyhow::{bail, Result};
use ed25519_dalek::SigningKey;
use icn_commons::store::{
    CommonsStore, CommonsStoreBackend, SledCommonsStore, HOLDER_BY_ANCHOR_PREFIX,
    HOLDER_BY_DID_PREFIX, HOLDER_PREFIX, STEWARD_BY_DID_PREFIX, STEWARD_PREFIX,
};
use icn_governance::StewardRecord;
use icn_identity::{CommonsHolderRecord, Did, POPLevel};

fn principal(seed: u8) -> Did {
    Did::from_public_key(&SigningKey::from_bytes(&[seed; 32]).verifying_key())
}

/// Fails every write touching a key under `poisoned`, via either write primitive.
struct IndexFaultBackend {
    inner: SledCommonsStore,
    poisoned: Vec<u8>,
    attempts: AtomicUsize,
}

impl IndexFaultBackend {
    fn hit(&self, key: &[u8]) -> bool {
        !self.poisoned.is_empty() && key.starts_with(&self.poisoned)
    }
}

impl CommonsStoreBackend for IndexFaultBackend {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.inner.get(key)
    }
    fn put(&self, key: &[u8], value: &[u8]) -> Result<()> {
        if self.hit(key) {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            bail!("injected index write failure");
        }
        self.inner.put(key, value)
    }
    fn delete(&self, key: &[u8]) -> Result<()> {
        if self.hit(key) {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            bail!("injected index delete failure");
        }
        self.inner.delete(key)
    }
    fn scan(&self, prefix: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        self.inner.scan(prefix)
    }
    fn flush(&self) -> Result<()> {
        self.inner.flush()
    }
    // BEGIN write_atomic
    fn write_atomic(&self, writes: &[icn_commons::store::CommonsWrite<'_>]) -> Result<()> {
        if writes.iter().any(|w| self.hit(w.key())) {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            bail!("injected index write failure (atomic batch)");
        }
        self.inner.write_atomic(writes)
    }
    // END write_atomic
}

struct Fixture {
    backend: Arc<IndexFaultBackend>,
    store: CommonsStore<Arc<dyn CommonsStoreBackend>>,
}

fn open(dir: &Path, poisoned: &[u8]) -> Fixture {
    let backend = Arc::new(IndexFaultBackend {
        inner: SledCommonsStore::open(dir).unwrap(),
        poisoned: poisoned.to_vec(),
        attempts: AtomicUsize::new(0),
    });
    let erased: Arc<dyn CommonsStoreBackend> = backend.clone();
    Fixture {
        backend,
        store: CommonsStore::new(erased),
    }
}

/// Every durable row under `prefix` (index sub-prefixes included), after a clean reopen.
fn durable_rows(dir: &Path, prefix: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    SledCommonsStore::open(dir).unwrap().scan(prefix).unwrap()
}

fn holder(seed: u8) -> CommonsHolderRecord {
    CommonsHolderRecord::new([seed; 32], principal(seed), POPLevel::Strong)
}

fn steward(steward_seed: u8, holder_seed: u8) -> StewardRecord {
    StewardRecord::new(
        principal(steward_seed),
        principal(holder_seed),
        1_000,
        1_000 + 365 * 86_400,
        1_000,
        "governance-proposal".to_string(),
    )
}

/// T1/T2: a new holder whose DID or anchor index write fails leaves NO holder rows durable.
#[test]
fn a_new_holder_whose_index_write_fails_leaves_no_rows() {
    for poisoned in [HOLDER_BY_DID_PREFIX, HOLDER_BY_ANCHOR_PREFIX] {
        let dir = tempfile::tempdir().unwrap();
        {
            let f = open(dir.path(), poisoned);
            assert!(f.store.put_holder(&holder(1)).is_err());
            assert!(
                f.backend.attempts.load(Ordering::SeqCst) >= 1,
                "fault reached"
            );
        }
        assert!(
            durable_rows(dir.path(), HOLDER_PREFIX).is_empty(),
            "a failed holder write must leave no primary or index row (poisoned {:?})",
            String::from_utf8_lossy(poisoned)
        );
    }
}

/// T3: an update of an existing holder whose index write fails leaves the old bytes durable and
/// the in-process view unchanged.
#[test]
fn a_failed_holder_update_leaves_the_previous_record() {
    let dir = tempfile::tempdir().unwrap();
    let original = holder(2);
    let id = hex::encode(original.id());
    {
        let f = open(dir.path(), b"");
        f.store.put_holder(&original).unwrap();
    }
    let before = durable_rows(dir.path(), HOLDER_PREFIX);
    {
        let f = open(dir.path(), HOLDER_BY_DID_PREFIX);
        let updated = original.clone().with_display_name("renamed");
        assert!(f.store.put_holder(&updated).is_err());
        assert!(f.backend.attempts.load(Ordering::SeqCst) >= 1);
        let seen = f
            .store
            .get_holder(&id)
            .unwrap()
            .expect("holder still present");
        assert_eq!(
            serde_json::to_value(&seen).unwrap(),
            serde_json::to_value(&original).unwrap(),
            "the in-process view must still be the previous record"
        );
    }
    assert_eq!(durable_rows(dir.path(), HOLDER_PREFIX), before);
}

/// T4: a steward registration whose index write fails leaves no steward rows, so a later
/// registration (index healthy) succeeds instead of being refused as `steward_primary_unindexed`.
#[test]
fn a_failed_steward_registration_leaves_no_rows_and_can_be_retried() {
    let dir = tempfile::tempdir().unwrap();
    {
        let f = open(dir.path(), b"");
        f.store.put_holder(&holder(3)).unwrap();
    }
    let record = steward(4, 3);
    {
        let f = open(dir.path(), STEWARD_BY_DID_PREFIX);
        assert!(f.store.put_steward(&record).is_err());
        assert!(f.backend.attempts.load(Ordering::SeqCst) >= 1);
    }
    assert!(
        durable_rows(dir.path(), STEWARD_PREFIX).is_empty(),
        "a failed steward registration must leave no primary row"
    );
    let f = open(dir.path(), b"");
    f.store.put_steward(&record).unwrap();
    let rows = durable_rows_from(&f, STEWARD_PREFIX);
    assert_eq!(rows.len(), 2, "primary and by-DID index: {rows:?}");
}

fn durable_rows_from(f: &Fixture, prefix: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    f.backend.inner.scan(prefix).unwrap()
}

/// Positive control: without a fault every primary and index row is written, the index values
/// name the primary id, and an unrelated poisoned prefix does not affect holder writes.
#[test]
fn healthy_writes_store_every_primary_and_index_row() {
    let dir = tempfile::tempdir().unwrap();
    let h = holder(5);
    let id = hex::encode(h.id());
    {
        let f = open(dir.path(), b"commons/charters/");
        f.store.put_holder(&h).unwrap();
        assert_eq!(f.backend.attempts.load(Ordering::SeqCst), 0);
    }
    let rows = durable_rows(dir.path(), HOLDER_PREFIX);
    assert_eq!(rows.len(), 3, "{rows:?}");
    for (key, value) in rows {
        if key.starts_with(HOLDER_BY_DID_PREFIX) || key.starts_with(HOLDER_BY_ANCHOR_PREFIX) {
            assert_eq!(value, id.as_bytes());
        }
    }
}

/// Deleting a holder removes the primary and both indexes together: a failed index delete leaves
/// every row in place.
#[test]
fn a_failed_holder_delete_leaves_every_row() {
    let dir = tempfile::tempdir().unwrap();
    let h = holder(6);
    let id = hex::encode(h.id());
    {
        let f = open(dir.path(), b"");
        f.store.put_holder(&h).unwrap();
    }
    let before = durable_rows(dir.path(), HOLDER_PREFIX);
    assert_eq!(before.len(), 3);
    {
        let f = open(dir.path(), HOLDER_BY_ANCHOR_PREFIX);
        assert!(f.store.delete_holder(&id).is_err());
        assert!(f.backend.attempts.load(Ordering::SeqCst) >= 1);
    }
    assert_eq!(durable_rows(dir.path(), HOLDER_PREFIX), before);
    // And a healthy delete removes all three rows.
    {
        let f = open(dir.path(), b"");
        assert!(f.store.delete_holder(&id).unwrap());
    }
    assert!(durable_rows(dir.path(), HOLDER_PREFIX).is_empty());
}

/// A backend whose atomic batch is APPLIED and then reported as failed: the outcome is unknown to
/// the store, which must not keep serving a stale cached record that disagrees with storage.
struct AppliedThenErr(SledCommonsStore);

impl CommonsStoreBackend for AppliedThenErr {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.0.get(key)
    }
    fn put(&self, key: &[u8], value: &[u8]) -> Result<()> {
        self.0.put(key, value)
    }
    fn delete(&self, key: &[u8]) -> Result<()> {
        self.0.delete(key)
    }
    fn scan(&self, prefix: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        self.0.scan(prefix)
    }
    fn write_atomic(&self, writes: &[icn_commons::store::CommonsWrite<'_>]) -> Result<()> {
        self.0.write_atomic(writes)?;
        bail!("injected post-commit uncertainty")
    }
}

#[test]
fn an_uncertain_holder_write_does_not_leave_a_stale_cached_record() {
    let dir = tempfile::tempdir().unwrap();
    let original = holder(7);
    let id = hex::encode(original.id());
    let erased: Arc<dyn CommonsStoreBackend> =
        Arc::new(AppliedThenErr(SledCommonsStore::open(dir.path()).unwrap()));
    let store = CommonsStore::new(erased.clone());
    // First write: applied, then reported as failed (outcome unknown to the store).
    let _ = store.put_holder(&original);
    // Prime the cache with the stored record.
    assert!(store.get_holder(&id).unwrap().is_some());
    let renamed = original.clone().with_display_name("renamed");
    assert!(store.put_holder(&renamed).is_err(), "reported failure");
    let seen = store.get_holder(&id).unwrap().expect("present");
    // Storage holds `renamed` (the batch was applied); the in-process view must agree with it.
    assert_eq!(
        serde_json::to_value(&seen).unwrap(),
        serde_json::to_value(&renamed).unwrap(),
        "after an uncertain write the store must re-read storage, not serve a stale cache"
    );
}

/// Positive control for the in-memory backend: the batch applies every put and delete.
#[test]
fn the_in_memory_backend_applies_a_whole_batch() {
    use icn_commons::store::{CommonsWrite, InMemoryCommonsStore};
    let backend = InMemoryCommonsStore::new();
    backend.put(b"x/old", b"1").unwrap();
    backend
        .write_atomic(&[
            CommonsWrite::Put {
                key: b"x/a",
                value: b"A",
            },
            CommonsWrite::Put {
                key: b"x/b",
                value: b"B",
            },
            CommonsWrite::Delete { key: b"x/old" },
        ])
        .unwrap();
    assert_eq!(
        backend.scan(b"x/").unwrap(),
        vec![
            (b"x/a".to_vec(), b"A".to_vec()),
            (b"x/b".to_vec(), b"B".to_vec())
        ]
    );
}

/// A steward write whose batch is applied and then reported as failed must not leave a stale
/// cached steward record.
#[test]
fn an_uncertain_steward_write_does_not_leave_a_stale_cached_record() {
    let dir = tempfile::tempdir().unwrap();
    let erased: Arc<dyn CommonsStoreBackend> =
        Arc::new(AppliedThenErr(SledCommonsStore::open(dir.path()).unwrap()));
    let store = CommonsStore::new(erased);
    let _ = store.put_holder(&holder(8));
    let first = steward(9, 8);
    let id = first.id().to_hex();
    let _ = store.put_steward(&first); // applied, reported failed
    assert!(
        store.get_steward(&id).unwrap().is_some(),
        "cache primed from storage"
    );
    let mut extended = first.clone();
    extended.term_end += 86_400;
    assert!(store.put_steward(&extended).is_err(), "reported failure");
    let seen = store.get_steward(&id).unwrap().expect("present");
    assert_eq!(
        serde_json::to_value(&seen).unwrap(),
        serde_json::to_value(&extended).unwrap(),
        "after an uncertain write the store must re-read storage, not serve a stale cache"
    );
}

/// A holder delete whose batch is applied and then reported as failed must not keep serving the
/// deleted holder from cache.
#[test]
fn an_uncertain_holder_delete_does_not_leave_a_stale_cached_record() {
    let dir = tempfile::tempdir().unwrap();
    let erased: Arc<dyn CommonsStoreBackend> =
        Arc::new(AppliedThenErr(SledCommonsStore::open(dir.path()).unwrap()));
    let store = CommonsStore::new(erased);
    let h = holder(10);
    let id = hex::encode(h.id());
    let _ = store.put_holder(&h);
    assert!(
        store.get_holder(&id).unwrap().is_some(),
        "cache primed from storage"
    );
    assert!(store.delete_holder(&id).is_err(), "reported failure");
    assert!(
        store.get_holder(&id).unwrap().is_none(),
        "the delete was applied; the store must not serve the deleted holder from cache"
    );
}
