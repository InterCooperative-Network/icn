//! S46 Phase A2: Commons listings distinguish a successful empty result from unavailable or
//! unreadable authoritative state.
//!
//! - A failed scan is `CommonsListingError::Unavailable`, never "no members" (F2, S2).
//! - A primary row that does not decode is `Invalid { primary_row_undecodable }`, never an
//!   omitted row (F3, S3).
//! - A key under the record prefix that is not an index row and not a hex record id is
//!   `Invalid { primary_key_unclassifiable }` (F4, S4).
//! - Valid data — including the by-DID/by-anchor index rows the writers file beside each
//!   primary — lists exactly as the retired lossy `list_holders`/`list_stewards` did (F5, S5),
//!   and the roster's status filter is unchanged (F6).
//!
//! The fault backend wraps a real `InMemoryCommonsStore` and implements every
//! `CommonsStoreBackend` method explicitly (including A3's `write_atomic`); its scan fault is
//! coupled to the read primitive the listings use (`scan`) and counts the attempts, so every
//! fault test also proves the fault was reached. Fixture records mirror
//! `holder_steward_write_atomicity.rs` (A3).

// Test-only: assertions and fixture setup panic on failure by design.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Result};
use ed25519_dalek::SigningKey;
use icn_commons::store::{
    CommonsStore, CommonsStoreBackend, CommonsWrite, InMemoryCommonsStore, HOLDER_BY_ANCHOR_PREFIX,
    HOLDER_BY_DID_PREFIX, HOLDER_PREFIX, STEWARD_BY_DID_PREFIX, STEWARD_PREFIX,
};
use icn_commons::{CommonsInner, CommonsListingError};
use icn_governance::StewardRecord;
use icn_identity::{
    Affiliation, CommonsHolderRecord, Did, JurisdictionId, MembershipStatus, POPLevel,
};

const UNDECODABLE: &str = "primary_row_undecodable";
const UNCLASSIFIABLE: &str = "primary_key_unclassifiable";

// ============================================================================
// Fault backend
// ============================================================================

/// Delegates to an in-memory store; once armed, fails every `scan` whose prefix lies under
/// `scan_poison`.
struct ScanFaultBackend {
    inner: InMemoryCommonsStore,
    scan_poison: Vec<u8>,
    armed: AtomicBool,
    scan_faults: AtomicUsize,
}

impl ScanFaultBackend {
    fn new(scan_poison: &[u8]) -> Self {
        Self {
            inner: InMemoryCommonsStore::new(),
            scan_poison: scan_poison.to_vec(),
            armed: AtomicBool::new(false),
            scan_faults: AtomicUsize::new(0),
        }
    }

    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    fn faults(&self) -> usize {
        self.scan_faults.load(Ordering::SeqCst)
    }
}

impl CommonsStoreBackend for ScanFaultBackend {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.inner.get(key)
    }
    fn put(&self, key: &[u8], value: &[u8]) -> Result<()> {
        self.inner.put(key, value)
    }
    fn delete(&self, key: &[u8]) -> Result<()> {
        self.inner.delete(key)
    }
    fn scan(&self, prefix: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        if self.armed.load(Ordering::SeqCst)
            && !self.scan_poison.is_empty()
            && prefix.starts_with(&self.scan_poison)
        {
            self.scan_faults.fetch_add(1, Ordering::SeqCst);
            bail!("injected scan failure");
        }
        self.inner.scan(prefix)
    }
    fn exists(&self, key: &[u8]) -> Result<bool> {
        self.inner.exists(key)
    }
    fn flush(&self) -> Result<()> {
        self.inner.flush()
    }
    fn write_atomic(&self, writes: &[CommonsWrite<'_>]) -> Result<()> {
        self.inner.write_atomic(writes)
    }
}

// ============================================================================
// Fixture
// ============================================================================

struct Fixture {
    backend: Arc<ScanFaultBackend>,
    /// Seeds records through the real writers (`put_holder`/`put_steward` file the indexes).
    store: CommonsStore<Arc<dyn CommonsStoreBackend>>,
    /// The layer the roster and steward endpoints call, over the same backend.
    inner: CommonsInner,
}

fn fixture(scan_poison: &[u8]) -> Fixture {
    let backend = Arc::new(ScanFaultBackend::new(scan_poison));
    let erased: Arc<dyn CommonsStoreBackend> = backend.clone();
    Fixture {
        backend,
        store: CommonsStore::new(erased.clone()),
        inner: CommonsInner::new(erased),
    }
}

fn principal(seed: u8) -> Did {
    Did::from_public_key(&SigningKey::from_bytes(&[seed; 32]).verifying_key())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn jurisdiction() -> JurisdictionId {
    JurisdictionId::new("coop:a2-listing")
}

fn holder(seed: u8) -> CommonsHolderRecord {
    CommonsHolderRecord::new([seed; 32], principal(seed), POPLevel::Strong)
}

fn holder_in(
    seed: u8,
    jurisdiction: JurisdictionId,
    status: MembershipStatus,
) -> CommonsHolderRecord {
    let mut record = holder(seed);
    let mut affiliation = Affiliation::as_member(jurisdiction);
    affiliation.membership_status = status;
    record.add_affiliation(affiliation);
    record
}

/// An active steward whose term covers "now", so it is also an attester.
fn steward(steward_seed: u8, holder_seed: u8) -> StewardRecord {
    let start = now();
    StewardRecord::new(
        principal(steward_seed),
        principal(holder_seed),
        start,
        start + 365 * 86_400,
        1_000,
        "governance-proposal".to_string(),
    )
}

fn key(prefix: &[u8], suffix: &str) -> Vec<u8> {
    let mut key = prefix.to_vec();
    key.extend_from_slice(suffix.as_bytes());
    key
}

/// A primary key of the right shape (64 lowercase hex digits) that no writer produced.
fn planted_primary(prefix: &[u8]) -> Vec<u8> {
    key(prefix, &hex::encode([0xee; 32]))
}

fn as_json<T: serde::Serialize>(records: &[T]) -> Vec<serde_json::Value> {
    records
        .iter()
        .map(|r| serde_json::to_value(r).unwrap())
        .collect()
}

/// The retired lossy `CommonsStore::list_holders`, verbatim in behaviour (store.rs at
/// f7494974b): substring index skip, undecodable rows silently dropped. The positive controls
/// prove the strict reader agrees with it on valid data.
fn legacy_list_holders(backend: &dyn CommonsStoreBackend) -> Vec<CommonsHolderRecord> {
    let mut holders = Vec::new();
    for (key, value) in backend.scan(HOLDER_PREFIX).unwrap() {
        let key_str = String::from_utf8_lossy(&key);
        if !key_str.contains("/by_did/") && !key_str.contains("/by_anchor/") {
            if let Ok(holder) = serde_json::from_slice::<CommonsHolderRecord>(&value) {
                holders.push(holder);
            }
        }
    }
    holders
}

/// The retired lossy `CommonsStore::list_stewards`, verbatim in behaviour.
fn legacy_list_stewards(backend: &dyn CommonsStoreBackend) -> Vec<StewardRecord> {
    let mut stewards = Vec::new();
    for (key, value) in backend.scan(STEWARD_PREFIX).unwrap() {
        let key_str = String::from_utf8_lossy(&key);
        if !key_str.contains("/by_did/") {
            if let Ok(steward) = serde_json::from_slice::<StewardRecord>(&value) {
                stewards.push(steward);
            }
        }
    }
    stewards
}

fn assert_invalid(error: &CommonsListingError, keyspace: &str, rows: usize, reason: &str) {
    assert!(
        matches!(error, CommonsListingError::Invalid { .. }),
        "expected Invalid, got {error:?}"
    );
    assert_eq!(error.keyspace(), keyspace);
    assert_eq!(error.unreadable_rows(), rows);
    assert_eq!(error.reason_class(), reason);
}

fn assert_unavailable(error: &CommonsListingError, keyspace: &str) {
    assert!(
        matches!(error, CommonsListingError::Unavailable { .. }),
        "expected Unavailable, got {error:?}"
    );
    assert_eq!(error.keyspace(), keyspace);
    assert_eq!(error.reason_class(), "listing_unavailable");
}

/// The steward chain keeps `anyhow::Result`; the typed error must survive the wrap.
fn listing_error(error: &anyhow::Error) -> &CommonsListingError {
    error
        .downcast_ref::<CommonsListingError>()
        .expect("steward listing error carries CommonsListingError")
}

/// Diagnostics carry classes and counts, never identities.
fn assert_payload_free(error: &CommonsListingError, dids: &[Did]) {
    let text = error.to_string();
    for did in dids {
        assert!(
            !text.contains(did.as_str()),
            "listing diagnostic must not carry a DID"
        );
    }
}

// ============================================================================
// Holders / member roster
// ============================================================================

/// F1 (positive control): an empty keyspace is a successful empty answer at every layer.
#[tokio::test]
async fn f1_empty_holder_keyspace_lists_ok_empty() {
    let f = fixture(HOLDER_PREFIX);
    assert!(f.store.read_holders().unwrap().is_empty());
    let roster = f
        .inner
        .list_members_by_status(&jurisdiction(), None)
        .await
        .unwrap();
    assert!(roster.is_empty());
}

/// F2: a failed holder scan is Unavailable — not an empty roster.
#[tokio::test]
async fn f2_holder_scan_failure_is_unavailable_not_empty() {
    let f = fixture(HOLDER_PREFIX);
    f.store
        .put_holder(&holder_in(1, jurisdiction(), MembershipStatus::Member))
        .unwrap();
    f.backend.arm();

    let error = f.store.read_holders().unwrap_err();
    assert_unavailable(&error, "commons/holders");
    assert!(
        std::error::Error::source(&error).is_some(),
        "the backend error is kept as the source"
    );

    let roster = f.inner.list_members_by_status(&jurisdiction(), None).await;
    assert_unavailable(&roster.unwrap_err(), "commons/holders");
    assert!(f.backend.faults() >= 2, "the scan fault was reached");
}

/// F3: an undecodable holder primary is Invalid — not silently omitted.
#[tokio::test]
async fn f3_undecodable_holder_primary_is_invalid_not_omitted() {
    let f = fixture(b"");
    let valid = holder_in(1, jurisdiction(), MembershipStatus::Member);
    f.store.put_holder(&valid).unwrap();
    f.backend
        .put(&planted_primary(HOLDER_PREFIX), b"not json")
        .unwrap();
    // Non-vacuity: the lossy reader this replaces would have answered with the one valid row.
    assert_eq!(legacy_list_holders(f.backend.as_ref()).len(), 1);

    let error = f.store.read_holders().unwrap_err();
    assert_invalid(&error, "commons/holders", 1, UNDECODABLE);
    assert_payload_free(&error, std::slice::from_ref(&valid.holder_did));

    let roster = f.inner.list_members_by_status(&jurisdiction(), None).await;
    assert_invalid(&roster.unwrap_err(), "commons/holders", 1, UNDECODABLE);
}

/// F4: keys under the holder prefix that are neither an index row (exact prefix) nor a hex
/// holder id are unclassifiable — including one the old substring skip would have hidden.
#[tokio::test]
async fn f4_unclassifiable_holder_key_is_invalid() {
    let junk_keys: [Vec<u8>; 4] = [
        key(HOLDER_PREFIX, "not-a-holder-id"),
        // Contains "/by_did/" but is not under the exact by_did prefix.
        key(HOLDER_PREFIX, "junk/by_did/x"),
        // Uppercase hex: never what `hex::encode` writes.
        key(HOLDER_PREFIX, &hex::encode_upper([0xab; 32])),
        // Too short.
        key(HOLDER_PREFIX, &hex::encode([0xab; 31])),
    ];
    for junk in junk_keys {
        let f = fixture(b"");
        f.store
            .put_holder(&holder_in(1, jurisdiction(), MembershipStatus::Member))
            .unwrap();
        let value = serde_json::to_vec(&holder(9)).unwrap();
        f.backend.put(&junk, &value).unwrap();

        let error = f.store.read_holders().unwrap_err();
        assert_invalid(&error, "commons/holders", 1, UNCLASSIFIABLE);
        let roster = f.inner.list_members_by_status(&jurisdiction(), None).await;
        assert_invalid(&roster.unwrap_err(), "commons/holders", 1, UNCLASSIFIABLE);
    }
}

/// F5 (positive control): valid holders plus the by_did/by_anchor index rows their writer
/// files list Ok, equal (content and order) to the retired lossy listing. Index rows are not
/// counted as invalid.
#[tokio::test]
async fn f5_valid_holders_with_index_rows_list_like_legacy() {
    let f = fixture(b"");
    for seed in [3u8, 1, 2] {
        f.store
            .put_holder(&holder_in(seed, jurisdiction(), MembershipStatus::Member))
            .unwrap();
    }
    // Non-vacuity: the index rows really are inside the scanned keyspace.
    assert_eq!(f.backend.scan(HOLDER_BY_DID_PREFIX).unwrap().len(), 3);
    assert_eq!(f.backend.scan(HOLDER_BY_ANCHOR_PREFIX).unwrap().len(), 3);

    let strict = f.store.read_holders().unwrap();
    assert_eq!(strict.len(), 3);
    assert_eq!(
        as_json(&strict),
        as_json(&legacy_list_holders(f.backend.as_ref()))
    );

    let roster = f
        .inner
        .list_members_by_status(&jurisdiction(), None)
        .await
        .unwrap();
    let ids: Vec<String> = roster.into_iter().map(|(id, _)| id).collect();
    let expected: Vec<String> = [1u8, 2, 3].iter().map(|s| hex::encode([*s; 32])).collect();
    assert_eq!(ids, expected, "key order, as before");
}

/// F6: the roster's jurisdiction and status filters are unchanged on valid data, including the
/// Suspended/Banned restriction states.
#[tokio::test]
async fn f6_roster_status_filter_unchanged() {
    let f = fixture(b"");
    let j = jurisdiction();
    f.store
        .put_holder(&holder_in(1, j.clone(), MembershipStatus::Member))
        .unwrap();
    f.store
        .put_holder(&holder_in(2, j.clone(), MembershipStatus::Suspended))
        .unwrap();
    f.store
        .put_holder(&holder_in(3, j.clone(), MembershipStatus::Banned))
        .unwrap();
    f.store
        .put_holder(&holder_in(
            4,
            JurisdictionId::new("coop:elsewhere"),
            MembershipStatus::Member,
        ))
        .unwrap();
    let id = |s: u8| hex::encode([s; 32]);

    let mut seen = Vec::new();
    for status in [
        None,
        Some(MembershipStatus::Member),
        Some(MembershipStatus::Suspended),
        Some(MembershipStatus::Banned),
        Some(MembershipStatus::Exited),
    ] {
        let listed: Vec<(String, MembershipStatus)> = f
            .inner
            .list_members_by_status(&j, status)
            .await
            .unwrap()
            .into_iter()
            .map(|(holder_id, affiliation)| (holder_id, affiliation.membership_status))
            .collect();
        seen.push(listed);
    }

    assert_eq!(
        seen,
        vec![
            vec![
                (id(1), MembershipStatus::Member),
                (id(2), MembershipStatus::Suspended),
                (id(3), MembershipStatus::Banned),
            ],
            vec![(id(1), MembershipStatus::Member)],
            vec![(id(2), MembershipStatus::Suspended)],
            vec![(id(3), MembershipStatus::Banned)],
            vec![],
        ]
    );
}

// ============================================================================
// Stewards / attesters
// ============================================================================

/// S1 (positive control): an empty steward keyspace lists Ok-empty at every layer.
#[tokio::test]
async fn s1_empty_steward_keyspace_lists_ok_empty() {
    let f = fixture(STEWARD_PREFIX);
    assert!(f.store.read_stewards().unwrap().is_empty());
    assert!(f.inner.list_stewards(false, None).await.unwrap().is_empty());
    assert!(f.inner.list_attesters().await.unwrap().is_empty());
}

/// S2: a failed steward scan is Unavailable through `list_stewards` and `list_attesters`.
#[tokio::test]
async fn s2_steward_scan_failure_is_unavailable() {
    let f = fixture(STEWARD_PREFIX);
    f.store.put_steward(&steward(10, 1)).unwrap();
    f.backend.arm();

    assert_unavailable(&f.store.read_stewards().unwrap_err(), "commons/stewards");
    let listed = f.inner.list_stewards(false, None).await.unwrap_err();
    assert_unavailable(listing_error(&listed), "commons/stewards");
    let attesters = f.inner.list_attesters().await.unwrap_err();
    assert_unavailable(listing_error(&attesters), "commons/stewards");
    assert!(f.backend.faults() >= 3, "the scan fault was reached");
}

/// S3: an undecodable steward primary is Invalid — not a silently shortened list.
#[tokio::test]
async fn s3_undecodable_steward_primary_is_invalid_not_omitted() {
    let f = fixture(b"");
    let valid = steward(10, 1);
    f.store.put_steward(&valid).unwrap();
    f.backend
        .put(&planted_primary(STEWARD_PREFIX), b"not json")
        .unwrap();
    assert_eq!(legacy_list_stewards(f.backend.as_ref()).len(), 1);

    let error = f.store.read_stewards().unwrap_err();
    assert_invalid(&error, "commons/stewards", 1, UNDECODABLE);
    assert_payload_free(
        &error,
        &[valid.steward_did.clone(), valid.holder_did.clone()],
    );

    let listed = f.inner.list_stewards(false, None).await.unwrap_err();
    assert_invalid(listing_error(&listed), "commons/stewards", 1, UNDECODABLE);
    let attesters = f.inner.list_attesters().await.unwrap_err();
    assert_invalid(
        listing_error(&attesters),
        "commons/stewards",
        1,
        UNDECODABLE,
    );
}

/// S4: a steward key that is neither the exact by_did index nor a hex steward id is
/// unclassifiable (e.g. a jurisdiction index nobody writes).
#[tokio::test]
async fn s4_unclassifiable_steward_key_is_invalid() {
    let f = fixture(b"");
    f.store.put_steward(&steward(10, 1)).unwrap();
    let value = serde_json::to_vec(&steward(11, 2)).unwrap();
    f.backend
        .put(&key(STEWARD_PREFIX, "by_jurisdiction/coop:x"), &value)
        .unwrap();

    assert_invalid(
        &f.store.read_stewards().unwrap_err(),
        "commons/stewards",
        1,
        UNCLASSIFIABLE,
    );
    let listed = f.inner.list_stewards(true, None).await.unwrap_err();
    assert_invalid(
        listing_error(&listed),
        "commons/stewards",
        1,
        UNCLASSIFIABLE,
    );
}

/// S5 (positive control): valid stewards plus their by_did index rows list Ok, equal to the
/// retired lossy listing; the steward and attester filters still apply.
#[tokio::test]
async fn s5_valid_stewards_with_index_rows_list_like_legacy() {
    let f = fixture(b"");
    for (steward_seed, holder_seed) in [(10u8, 1u8), (11, 2), (12, 3)] {
        f.store
            .put_steward(&steward(steward_seed, holder_seed))
            .unwrap();
    }
    assert_eq!(f.backend.scan(STEWARD_BY_DID_PREFIX).unwrap().len(), 3);

    let strict = f.store.read_stewards().unwrap();
    assert_eq!(strict.len(), 3);
    assert_eq!(
        as_json(&strict),
        as_json(&legacy_list_stewards(f.backend.as_ref()))
    );
    assert_eq!(f.inner.list_stewards(false, None).await.unwrap().len(), 3);
    assert_eq!(f.inner.list_stewards(true, None).await.unwrap().len(), 3);
    assert_eq!(f.inner.list_attesters().await.unwrap().len(), 3);
}
