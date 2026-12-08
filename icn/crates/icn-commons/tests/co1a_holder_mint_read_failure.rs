//! S46 CO-1 S1 follow-up: a backend read failure on the weak-mint miss path is
//! an error, never proven absence.
//!
//! `classify_holder_mint` proves absence with five reads on the miss path: the
//! exact-spelling holder-by-DID point read, the holder-by-DID scan, `exists`
//! on the mint target's primary key, `exists` on its holder-by-anchor key, and
//! the holder primaries listing scan. Each read is failed in turn here. Every
//! failure must reach the caller of `update_display_name` as `Err` carrying
//! the backend error, must write nothing, and must leave one `commons_audit`
//! refusal line (`holder_namespace_read_failed`) that carries the reason class
//! only, never the backend error text.
//!
//! The fault backend follows `fallible_listing.rs` (A2): it wraps a real
//! `InMemoryCommonsStore`, implements every `CommonsStoreBackend` method
//! explicitly, and counts the faults it injects, so every test also proves its
//! fault was reached. Faults here match one exact key or one exact scan prefix
//! (`HOLDER_PREFIX` is itself a prefix of both index prefixes).

// Test-only: assertions and fixture setup panic on failure by design.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{bail, Result};
use ed25519_dalek::SigningKey;
use icn_commons::store::{
    CommonsStore, CommonsStoreBackend, CommonsWrite, InMemoryCommonsStore, HOLDER_BY_ANCHOR_PREFIX,
    HOLDER_BY_DID_PREFIX, HOLDER_PREFIX,
};
use icn_commons::CommonsInner;
use icn_identity::{CommonsHolderRecord, Did, POPLevel};
use sha2::{Digest, Sha256};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

const INJECTED: &str = "injected read failure";

// ============================================================================
// Fault backend
// ============================================================================

#[derive(Clone, Debug)]
enum Fault {
    /// Fail `get` of exactly this key.
    Get(Vec<u8>),
    /// Fail every point read of exactly this key: `exists` and `get`. The
    /// store reaches `exists` through `Arc<dyn CommonsStoreBackend>`, whose
    /// impl does not forward it and so falls back to the trait default (a
    /// `get`); faulting both keeps the test independent of that plumbing.
    Probe(Vec<u8>),
    /// Fail `scan` of exactly this prefix.
    Scan(Vec<u8>),
}

struct ReadFaultBackend {
    inner: InMemoryCommonsStore,
    fault: Mutex<Option<Fault>>,
    faults: AtomicUsize,
}

impl ReadFaultBackend {
    fn new() -> Self {
        Self {
            inner: InMemoryCommonsStore::new(),
            fault: Mutex::new(None),
            faults: AtomicUsize::new(0),
        }
    }

    fn arm(&self, fault: Fault) {
        *self.fault.lock().unwrap() = Some(fault);
    }

    fn faults(&self) -> usize {
        self.faults.load(Ordering::SeqCst)
    }

    fn inject(&self, hit: impl Fn(&Fault) -> bool) -> Result<()> {
        if self.fault.lock().unwrap().as_ref().is_some_and(hit) {
            self.faults.fetch_add(1, Ordering::SeqCst);
            bail!(INJECTED);
        }
        Ok(())
    }
}

impl CommonsStoreBackend for ReadFaultBackend {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.inject(|f| matches!(f, Fault::Get(k) | Fault::Probe(k) if k == key))?;
        self.inner.get(key)
    }
    fn put(&self, key: &[u8], value: &[u8]) -> Result<()> {
        self.inner.put(key, value)
    }
    fn delete(&self, key: &[u8]) -> Result<()> {
        self.inner.delete(key)
    }
    fn scan(&self, prefix: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        self.inject(|f| matches!(f, Fault::Scan(p) if p == prefix))?;
        self.inner.scan(prefix)
    }
    fn exists(&self, key: &[u8]) -> Result<bool> {
        self.inject(|f| matches!(f, Fault::Probe(k) if k == key))?;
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
// Audit capture
// ============================================================================

/// One event, by target and recorded fields.
#[derive(Debug)]
struct Captured {
    target: String,
    fields: BTreeMap<String, String>,
}

/// A thread-local subscriber (installed with `set_default`) that records every
/// event. `#[tokio::test]` runs on a current-thread runtime, so the code under
/// test emits on the installing thread.
#[derive(Clone, Default)]
struct AuditCapture(Arc<Mutex<Vec<Captured>>>);

struct FieldMap(BTreeMap<String, String>);

impl Visit for FieldMap {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.insert(field.name().to_string(), value.to_string());
    }
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        self.0
            .insert(field.name().to_string(), format!("{value:?}"));
    }
}

impl Subscriber for AuditCapture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut fields = FieldMap(BTreeMap::new());
        event.record(&mut fields);
        self.0.lock().unwrap().push(Captured {
            target: event.metadata().target().to_string(),
            fields: fields.0,
        });
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

impl AuditCapture {
    fn audit_events(&self) -> Vec<BTreeMap<String, String>> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.target == "commons_audit")
            .map(|e| e.fields.clone())
            .collect()
    }
}

// ============================================================================
// Fixture
// ============================================================================

fn principal(seed: u8) -> Did {
    Did::from_public_key(&SigningKey::from_bytes(&[seed; 32]).verifying_key())
}

fn key(prefix: &[u8], suffix: &str) -> Vec<u8> {
    let mut key = prefix.to_vec();
    key.extend_from_slice(suffix.as_bytes());
    key
}

/// The hex id a weak mint for this exact spelling writes (unchanged since M3).
fn weak_target(did: &Did) -> String {
    let id: [u8; 32] = Sha256::digest(did.to_string().as_bytes()).into();
    hex::encode(id)
}

struct Fixture {
    backend: Arc<ReadFaultBackend>,
    inner: CommonsInner,
}

/// A namespace holding one consistent holder for another principal, so every
/// miss-path read has rows to read.
fn fixture() -> Fixture {
    let backend = Arc::new(ReadFaultBackend::new());
    let erased: Arc<dyn CommonsStoreBackend> = backend.clone();
    CommonsStore::new(erased.clone())
        .put_holder(&CommonsHolderRecord::new(
            [7; 32],
            principal(7),
            POPLevel::Strong,
        ))
        .unwrap();
    Fixture {
        backend,
        inner: CommonsInner::new(erased),
    }
}

fn all_holder_rows(backend: &ReadFaultBackend) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut rows = backend.inner.scan(HOLDER_PREFIX).unwrap();
    rows.sort();
    rows
}

/// Fail one miss-path read and assert: `Err` carrying the backend error, the
/// fault reached exactly once, nothing written, one audit refusal line.
async fn assert_read_failure_refuses(fault: impl FnOnce(&Did) -> Fault) {
    let fx = fixture();
    let did = principal(1);
    let before = all_holder_rows(&fx.backend);
    assert_eq!(before.len(), 3, "one primary + by-DID + by-anchor rows");

    fx.backend.arm(fault(&did));
    let capture = AuditCapture::default();
    let result = {
        let _guard = tracing::subscriber::set_default(capture.clone());
        fx.inner
            .update_display_name(&did, "Mallory".to_string())
            .await
    };

    let error = result.expect_err("a failed read must not be read as absence");
    assert!(
        format!("{error:#}").contains(INJECTED),
        "the backend error must be returned unchanged, got: {error:#}"
    );
    assert_eq!(fx.backend.faults(), 1, "the injected fault was not reached");
    assert_eq!(
        all_holder_rows(&fx.backend),
        before,
        "a read failure must write nothing"
    );
    assert!(
        fx.backend
            .inner
            .get(&key(HOLDER_PREFIX, &weak_target(&did)))
            .unwrap()
            .is_none(),
        "no holder minted at the weak target"
    );

    let audits = capture.audit_events();
    assert_eq!(audits.len(), 1, "exactly one audit line, got {audits:?}");
    let audit = &audits[0];
    assert_eq!(
        audit.get("action").map(String::as_str),
        Some("holder_weak_mint_refused")
    );
    assert_eq!(
        audit.get("reason").map(String::as_str),
        Some("holder_namespace_read_failed")
    );
    assert!(
        audit.values().all(|v| !v.contains(INJECTED)),
        "the audit line carries the reason class only, never the error text: {audit:?}"
    );
}

#[tokio::test]
async fn a_failed_exact_spelling_read_refuses() {
    assert_read_failure_refuses(|did| Fault::Get(key(HOLDER_BY_DID_PREFIX, &did.to_string())))
        .await;
}

#[tokio::test]
async fn a_failed_holder_by_did_scan_refuses() {
    assert_read_failure_refuses(|_| Fault::Scan(HOLDER_BY_DID_PREFIX.to_vec())).await;
}

#[tokio::test]
async fn a_failed_mint_target_primary_probe_refuses() {
    assert_read_failure_refuses(|did| Fault::Probe(key(HOLDER_PREFIX, &weak_target(did)))).await;
}

#[tokio::test]
async fn a_failed_mint_target_anchor_probe_refuses() {
    assert_read_failure_refuses(|did| {
        Fault::Probe(key(HOLDER_BY_ANCHOR_PREFIX, &weak_target(did)))
    })
    .await;
}

#[tokio::test]
async fn a_failed_primaries_listing_refuses() {
    assert_read_failure_refuses(|_| Fault::Scan(HOLDER_PREFIX.to_vec())).await;
}

/// Positive control: the same fixture, unarmed, mints at the weak target with
/// no audit refusal — so each refusal above is the fault's doing.
#[tokio::test]
async fn the_unfaulted_fixture_mints() {
    let fx = fixture();
    let did = principal(1);
    let capture = AuditCapture::default();
    {
        let _guard = tracing::subscriber::set_default(capture.clone());
        fx.inner
            .update_display_name(&did, "Alice".to_string())
            .await
            .unwrap();
    }
    assert_eq!(fx.backend.faults(), 0);
    assert!(fx
        .backend
        .inner
        .get(&key(HOLDER_PREFIX, &weak_target(&did)))
        .unwrap()
        .is_some());
    assert_eq!(all_holder_rows(&fx.backend).len(), 6);
    assert!(
        capture
            .audit_events()
            .iter()
            .all(|e| e.get("action").map(String::as_str) != Some("holder_weak_mint_refused")),
        "no refusal on the happy path"
    );
}
