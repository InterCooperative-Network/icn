//! FX atomic-commit regression tests for recovery and manager ownership.
//!
//! An FX append must commit its journal row and derived projections as one
//! storage operation. Ambiguous exact replays fail closed, while distinct
//! managers sharing one store must not lose each other's committed state.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use icn_identity::{Did, KeyPair};
use icn_ledger::entry::JournalEntryBuilder;
use icn_ledger::oracle::{CurrencyPair, ExchangeRate};
use icn_ledger::types::ProvenanceRef;
use icn_ledger::{FxConfig, Ledger, PreparedFxTransfer};
use icn_store::{
    CompareAndWrite, ContentHash, Expectation, Mutation, ReplicaMetadata, SledStore, Store,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const CRASH_CHILD_DIR: &str = "ICN_WS12_FX_CRASH_CHILD_DIR";

fn did(_label: u8) -> Did {
    KeyPair::generate().expect("fixture key").did().clone()
}

fn rate() -> ExchangeRate {
    ExchangeRate {
        pair: CurrencyPair::new("hours", "USD"),
        rate: 25.0,
        observations: vec![],
        aggregated_at: icn_time::current_timestamp_secs(),
        ttl_secs: 3_600,
        is_stale: false,
    }
}

fn prepare(ledger: &Ledger, sender: &Did, recipient: &Did, amount: i64) -> PreparedFxTransfer {
    ledger
        .prepare_cross_currency_transfer_with_rate(
            sender,
            recipient,
            amount,
            "hours",
            "USD",
            None,
            &rate(),
        )
        .expect("the deterministic FX fixture must prepare")
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

#[test]
fn fresh_fx_transfer_commits_one_consistent_entry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store: Arc<dyn Store> = Arc::new(SledStore::open(dir.path()).expect("store"));
    let sender = did(1);
    let recipient = did(2);
    let clearing = did(3);

    let mut first = Ledger::new(store.clone()).expect("first ledger");
    first.set_fx_config(FxConfig::new(clearing.clone()).allow_stale());
    let prepared = prepare(&first, &sender, &recipient, 10);
    runtime()
        .block_on(first.execute_cross_currency_transfer(prepared))
        .expect("first execution");

    assert_eq!(first.count_entries().expect("entry count"), 1);
    assert_eq!(first.get_balance(&sender, "hours"), -10);
    assert_eq!(first.journal_version(), 1);
    assert!(first.verify_integrity().is_ok());
}

#[test]
fn exact_local_fx_replay_is_refused_without_reapplying_projections() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store: Arc<dyn Store> = Arc::new(SledStore::open(dir.path()).expect("store"));
    let sender = did(1);
    let recipient = did(2);
    let clearing = did(3);

    let mut first = Ledger::new(store.clone()).expect("first ledger");
    first.set_fx_config(FxConfig::new(clearing.clone()).allow_stale());
    let prepared = prepare(&first, &sender, &recipient, 10);
    runtime()
        .block_on(first.execute_cross_currency_transfer(prepared.clone()))
        .expect("first execution");

    let mut retry = Ledger::new(store.clone()).expect("retry ledger");
    retry.set_fx_config(FxConfig::new(clearing).allow_stale());
    let result = runtime().block_on(retry.execute_cross_currency_transfer(prepared));

    assert!(
        result.is_err(),
        "an ambiguous exact replay must fail closed"
    );
    assert_eq!(retry.count_entries().expect("entry count"), 1);
    assert_eq!(retry.get_balance(&sender, "hours"), -10);
    assert_eq!(retry.journal_version(), 1);
    assert!(retry.verify_integrity().is_ok());
}

#[test]
fn prepared_fx_transfer_refuses_non_fx_provenance_without_writing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store: Arc<dyn Store> = Arc::new(SledStore::open(dir.path()).expect("store"));
    let sender = did(4);
    let recipient = did(5);
    let mut ledger = Ledger::new(store).expect("ledger");
    ledger.set_fx_config(FxConfig::new(did(6)).allow_stale());
    let mut prepared = prepare(&ledger, &sender, &recipient, 10);
    prepared.entry.provenance = ProvenanceRef::Governance {
        receipt_id: "not-an-fx-receipt".to_string(),
        decision_hash: "not-an-fx-decision".to_string(),
    };

    let result = runtime().block_on(ledger.execute_cross_currency_transfer(prepared));

    assert!(result.is_err(), "the FX path owns only FX provenance");
    assert_eq!(ledger.count_entries().expect("entry count"), 0);
    assert!(ledger.get_all_balances().is_empty());
    assert_eq!(ledger.journal_version(), 0);
}

#[test]
fn independent_ledgers_over_one_store_preserve_both_projection_updates() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store: Arc<dyn Store> = Arc::new(SledStore::open(dir.path()).expect("store"));
    let sender = did(10);
    let recipient_a = did(11);
    let recipient_b = did(12);
    let clearing = did(13);

    let mut manager_a = Ledger::new(store.clone()).expect("manager A");
    let mut manager_b = Ledger::new(store.clone()).expect("manager B");
    manager_a.set_fx_config(FxConfig::new(clearing.clone()).allow_stale());
    manager_b.set_fx_config(FxConfig::new(clearing).allow_stale());
    let transfer_a = prepare(&manager_a, &sender, &recipient_a, 10);
    let transfer_b = prepare(&manager_b, &sender, &recipient_b, 20);

    runtime()
        .block_on(manager_a.execute_cross_currency_transfer(transfer_a))
        .expect("manager A append");
    runtime()
        .block_on(manager_b.execute_cross_currency_transfer(transfer_b))
        .expect("manager B append");

    let reopened = Ledger::new(store).expect("reopened ledger");
    assert_eq!(reopened.count_entries().expect("entry count"), 2);
    assert_eq!(reopened.get_balance(&sender, "hours"), -30);
    assert_eq!(reopened.journal_version(), 2);
    assert!(reopened.verify_integrity().is_ok());
}

#[test]
fn fx_and_plain_writers_over_one_store_preserve_both_projection_updates() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store: Arc<dyn Store> = Arc::new(SledStore::open(dir.path()).expect("store"));
    let sender = did(30);
    let fx_recipient = did(31);
    let plain_recipient = did(32);

    let mut fx_manager = Ledger::new(store.clone()).expect("FX manager");
    let mut plain_manager = Ledger::new(store.clone()).expect("plain manager");
    fx_manager.set_fx_config(FxConfig::new(did(33)).allow_stale());
    let fx_transfer = prepare(&fx_manager, &sender, &fx_recipient, 10);
    let plain_entry = JournalEntryBuilder::new(sender.clone())
        .credit(sender.clone(), "hours".to_string(), 5)
        .debit(plain_recipient, "hours".to_string(), 5)
        .with_system_provenance("ws12-mixed-writer")
        .build()
        .expect("plain entry");

    runtime()
        .block_on(fx_manager.execute_cross_currency_transfer(fx_transfer))
        .expect("FX append");
    runtime()
        .block_on(plain_manager.append_entry(plain_entry))
        .expect("plain append");

    let reopened = Ledger::new(store).expect("reopened ledger");
    assert_eq!(reopened.count_entries().expect("entry count"), 2);
    assert_eq!(reopened.get_balance(&sender, "hours"), -15);
    assert_eq!(reopened.journal_version(), 2);
    assert!(reopened.verify_integrity().is_ok());
}

struct CrashAfterJournalStore {
    inner: Arc<SledStore>,
    armed: AtomicBool,
}

impl CrashAfterJournalStore {
    fn new(inner: Arc<SledStore>) -> Self {
        Self {
            inner,
            armed: AtomicBool::new(false),
        }
    }

    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }
}

impl Store for CrashAfterJournalStore {
    fn get(&self, key: &[u8]) -> anyhow::Result<Option<Vec<u8>>> {
        self.inner.get(key)
    }

    fn put(&self, key: &[u8], value: &[u8]) -> anyhow::Result<()> {
        self.inner.put(key, value)
    }

    fn compare_and_write(
        &self,
        expect: &[Expectation<'_>],
        writes: &[Mutation<'_>],
    ) -> anyhow::Result<CompareAndWrite> {
        let result = self.inner.compare_and_write(expect, writes)?;
        if self.armed.load(Ordering::SeqCst)
            && result == CompareAndWrite::Applied
            && writes
                .iter()
                .any(|write| write.key.starts_with(b"ledger:journal:"))
        {
            self.inner.flush()?;
            std::process::abort();
        }
        Ok(result)
    }

    fn delete(&self, key: &[u8]) -> anyhow::Result<()> {
        self.inner.delete(key)
    }

    fn delete_atomic(&self, keys: &[Vec<u8>]) -> anyhow::Result<()> {
        self.inner.delete_atomic(keys)
    }

    fn scan(&self, prefix: &[u8]) -> anyhow::Result<Vec<(Vec<u8>, Vec<u8>)>> {
        self.inner.scan(prefix)
    }

    fn get_replica_metadata(&self, hash: &ContentHash) -> anyhow::Result<Option<ReplicaMetadata>> {
        self.inner.get_replica_metadata(hash)
    }

    fn put_replica_metadata(&self, metadata: &ReplicaMetadata) -> anyhow::Result<()> {
        self.inner.put_replica_metadata(metadata)
    }

    fn list_replica_hashes(&self) -> anyhow::Result<Vec<ContentHash>> {
        self.inner.list_replica_hashes()
    }

    fn flush(&self) -> anyhow::Result<()> {
        self.inner.flush().map(|_| ())
    }
}

#[test]
fn fx_crash_child_aborts_after_durable_journal() {
    let Ok(path) = std::env::var(CRASH_CHILD_DIR) else {
        return;
    };
    let sled = Arc::new(SledStore::open(path).expect("child store"));
    let crash_store = Arc::new(CrashAfterJournalStore::new(sled));
    let mut ledger = Ledger::new(crash_store.clone()).expect("child ledger");
    let sender = did(21);
    let recipient = did(22);
    ledger.set_fx_config(FxConfig::new(did(23)).allow_stale());
    let prepared = prepare(&ledger, &sender, &recipient, 10);
    crash_store.arm();
    let _ = runtime().block_on(ledger.execute_cross_currency_transfer(prepared));
    panic!("the injected crash boundary was not reached");
}

#[test]
fn durable_atomic_fx_commit_reopens_with_complete_projections() {
    use std::os::unix::process::ExitStatusExt as _;

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("ledger");
    let status = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "fx_crash_child_aborts_after_durable_journal",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CRASH_CHILD_DIR, &path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("crash child must start");
    assert_eq!(status.signal(), Some(6), "child must stop at SIGABRT");

    let store: Arc<dyn Store> = Arc::new(SledStore::open(&path).expect("reopen after crash"));
    let reopened = Ledger::new(store).expect("ledger reopens after committed FX transfer");
    assert_eq!(reopened.count_entries().expect("entry count"), 1);
    assert_eq!(reopened.journal_version(), 1);
    assert!(!reopened.get_all_balances().is_empty());
    assert!(reopened.verify_integrity().is_ok());

    let entries = reopened.get_all_entries().expect("journal readback");
    for currency in ["hours", "USD"] {
        let net: i64 = entries[0]
            .accounts
            .iter()
            .filter(|delta| delta.currency == currency)
            .map(|delta| delta.debit.unwrap_or(0) - delta.credit.unwrap_or(0))
            .sum();
        assert_eq!(net, 0, "the durable journal entry itself remains balanced");
    }
}
