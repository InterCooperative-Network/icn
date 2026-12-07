//! S46 Phase A4: an accepted institutional decision handed to the kernel must
//! never disappear without an observable outcome between the close hand-off,
//! the dispatch and the startup recovery pass.
//!
//! Observed through the executor's in-memory `ProducerAccounting`, cross-checked
//! against the real sled-backed execution store and a recording ledger service
//! (the effect actually applied). In-memory only: these tests prove
//! observability within one process, not durability across a crash (#2993 / K6).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use icn_core::supervisor::decision_executor::{
    create_decision_executor_callback, DecisionExecutor,
};
use icn_core::supervisor::effect_dispatcher::EffectDispatcher;
use icn_core::supervisor::execution_store::SledExecutionStore;
use icn_core::supervisor::producer_accounting::{
    ProducerAccounting, ProducerAccountingSnapshot, ProducerKind, ProducerOutcome,
};
use icn_core::supervisor::KernelGovernanceExecutor;
use icn_kernel_api::effects::{KernelEffect, TreasuryEffect};
use icn_kernel_api::execution::{ExecutionRecord, ExecutionStatus, ExecutionStore};
use icn_kernel_api::protocol_params::StubParamStore;
use icn_kernel_api::services::{LedgerEvent, TreasuryEntryRequest, TreasuryEntryResult};
use icn_kernel_api::{AllowAllOracle, Did, LedgerService, PolicyOracle};
use icn_store::SledStore;

const TREASURY: &str = "did:icn:zAKnL4NNf3DGWZJS6cPknBuEGnVsV4A4m5tgebLHaRSZ9";
const RECIPIENT: &str = "did:icn:zGyGKxMyg1p9SsHfm15MkNUu1u9TN2JtTspcdmrtGUdse";
const RECEIPT: &str = "receipt-s46-a4";
const PROPOSAL: &str = "proposal-s46-a4";
const HASH: &str = "sha256:s46-a4-decision";

fn spend(hash: &str, receipt: &str, amount: i64) -> Vec<KernelEffect> {
    vec![KernelEffect::Treasury(TreasuryEffect::Spend {
        treasury_did: TREASURY.to_string(),
        recipient_did: RECIPIENT.to_string(),
        amount,
        currency: "HOURS".to_string(),
        memo: "s46-a4".to_string(),
        budget_id: None,
        expected_nonce: 0,
        decision_receipt_id: receipt.to_string(),
        decision_hash: hash.to_string(),
    })]
}

/// Records every treasury entry the kernel submits; optionally refuses them all.
struct RecordingLedger {
    oracle: Arc<dyn PolicyOracle>,
    fail: bool,
    entries: Mutex<Vec<(String, i64)>>,
}

impl LedgerService for RecordingLedger {
    fn oracle(&self) -> Arc<dyn PolicyOracle> {
        self.oracle.clone()
    }
    fn balance(&self, _: &Did, _: &str) -> i64 {
        0
    }
    fn credit_limit(&self, _: &Did, _: &str) -> i64 {
        0
    }
    fn record_event(&self, _: LedgerEvent) {}
    fn submit_treasury_entry(
        &self,
        entry: TreasuryEntryRequest,
    ) -> Result<TreasuryEntryResult, String> {
        if self.fail {
            return Err("s46-a4: ledger refuses".to_string());
        }
        self.entries
            .lock()
            .unwrap()
            .push((entry.decision_hash.clone(), entry.amount));
        Ok(TreasuryEntryResult {
            entry_hash: "0000000000000000000000000000000000000000000000000000000000000001"
                .to_string(),
            decision_receipt_id: entry.decision_receipt_id,
            decision_hash: entry.decision_hash,
        })
    }
    fn get_treasury_nonce(&self, _: &str) -> Result<u64, String> {
        Ok(0)
    }
}

struct Node {
    store: Arc<SledExecutionStore<SledStore>>,
    executor: Arc<DecisionExecutor>,
    ledger: Arc<RecordingLedger>,
}

fn node_with(dir: &std::path::Path, fail: bool) -> Node {
    let sled = Arc::new(SledStore::open(dir).unwrap());
    let store = Arc::new(SledExecutionStore::new(sled));
    let ledger = Arc::new(RecordingLedger {
        oracle: Arc::new(AllowAllOracle::wildcard()),
        fail,
        entries: Mutex::new(Vec::new()),
    });
    let kernel = KernelGovernanceExecutor::new(Arc::new(StubParamStore))
        .with_ledger_service(ledger.clone() as Arc<dyn LedgerService>);
    let dispatcher = Arc::new(EffectDispatcher::new(Arc::new(kernel)));
    let executor = Arc::new(DecisionExecutor::new(dispatcher, store.clone()));
    Node {
        store,
        executor,
        ledger,
    }
}

fn node(dir: &std::path::Path) -> Node {
    node_with(dir, false)
}

fn snap(n: &Node) -> ProducerAccountingSnapshot {
    n.executor.producer_accounting().snapshot()
}

/// Wait (bounded, 5 s) until no hand-off is in flight, then return the snapshot.
async fn drained(acc: &ProducerAccounting) -> ProducerAccountingSnapshot {
    for _ in 0..500 {
        if acc.in_flight() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let s = acc.snapshot();
    assert_eq!(
        s.in_flight(),
        0,
        "hand-offs still in flight after 5s: {s:?}"
    );
    assert_eq!(s.in_flight_receipts(), 0, "a settled receipt left an entry");
    s
}

/// A decision admitted and persisted under `key`, whose attempt crashed mid-execution.
fn admit_and_crash(store: &SledExecutionStore<SledStore>, key: &str, effects: Vec<KernelEffect>) {
    let mut record = ExecutionRecord::new_pending(key, PROPOSAL, RECEIPT, effects);
    record.mark_executing();
    store.put(&record).unwrap();
}

/// T1 (L1): a decision handed off by the close callback but not yet picked up by
/// its task is visible as in flight, keyed by receipt, before any outcome.
/// Current-thread runtime: the spawned task cannot run until the test yields.
#[tokio::test]
async fn a_queued_callback_handoff_is_observable_before_its_task_runs() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    let callback = create_decision_executor_callback(n.executor.clone());

    callback(spend(HASH, RECEIPT, 7), RECEIPT.to_string());

    let s = snap(&n);
    assert_eq!(s.handed_off(ProducerKind::EffectCallback), 1);
    assert_eq!(s.settled_total(), 0, "nothing has run yet");
    assert_eq!(s.in_flight(), 1);
    assert_eq!(n.executor.producer_accounting().in_flight_for(RECEIPT), 1);
    assert_eq!(
        n.executor.producer_accounting().in_flight_for(HASH),
        0,
        "accounting is keyed on the receipt (the claim key), not the decision hash"
    );
    assert!(s.is_balanced());

    let s = drained(n.executor.producer_accounting()).await;
    assert_eq!(s.settled(ProducerOutcome::Confirmed), 1);
    assert_eq!(s.settled(ProducerOutcome::Abandoned), 0);
    assert!(s.is_balanced());
    assert_eq!(n.ledger.entries.lock().unwrap().len(), 1);
    assert_eq!(
        n.store.get(HASH).unwrap().unwrap().status,
        ExecutionStatus::Confirmed
    );
}

/// T2 (L2): a queued hand-off whose task is dropped (runtime shutdown before the
/// task ran) settles as Abandoned instead of vanishing.
#[test]
fn a_handoff_dropped_at_runtime_shutdown_is_counted_abandoned() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    // Constructed inside the runtime, so the callback captures its handle.
    let callback = rt.block_on(async { create_decision_executor_callback(n.executor.clone()) });

    callback(spend(HASH, RECEIPT, 7), RECEIPT.to_string());
    assert_eq!(snap(&n).in_flight(), 1);

    drop(rt);

    let s = snap(&n);
    assert_eq!(s.in_flight(), 0);
    assert_eq!(s.settled(ProducerOutcome::Abandoned), 1);
    assert_eq!(s.settled_total(), 1);
    assert!(s.is_balanced());
    assert!(
        n.ledger.entries.lock().unwrap().is_empty(),
        "never dispatched"
    );
}

/// T3: a dispatched decision whose effect hard-fails settles Failed, matching the
/// persisted record status (the outcome is not optimistic).
#[tokio::test(flavor = "multi_thread")]
async fn a_hard_failure_settles_failed_consistent_with_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let n = node_with(dir.path(), true);
    let callback = create_decision_executor_callback(n.executor.clone());

    callback(spend(HASH, RECEIPT, 7), RECEIPT.to_string());

    let s = drained(n.executor.producer_accounting()).await;
    assert_eq!(s.settled(ProducerOutcome::Failed), 1);
    assert_eq!(s.settled(ProducerOutcome::Confirmed), 0);
    assert!(s.is_balanced());
    assert_eq!(
        n.store.get(HASH).unwrap().unwrap().status,
        ExecutionStatus::Failed
    );
}

/// T4 (L4/L5): every record the recovery pass touches is handed off and settled
/// with a distinct outcome; the accounting agrees with the RecoveryReport.
#[tokio::test(flavor = "multi_thread")]
async fn every_recovery_record_settles_with_an_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());

    // Recoverable: admitted, crashed mid-execution.
    admit_and_crash(&n.store, HASH, spend(HASH, RECEIPT, 7));
    // Effect-less non-terminal row: skipped.
    let mut empty =
        ExecutionRecord::new_pending("sha256:s46-a4-empty", PROPOSAL, "r-empty", vec![]);
    empty.mark_executing();
    n.store.put(&empty).unwrap();
    // Exhausted Failed row: marked permanently failed.
    let mut exhausted = ExecutionRecord::new_pending(
        "sha256:s46-a4-exhausted",
        PROPOSAL,
        "r-exhausted",
        spend("sha256:s46-a4-exhausted", "r-exhausted", 1),
    );
    exhausted.status = ExecutionStatus::Failed;
    exhausted.retries = 3;
    n.store.put(&exhausted).unwrap();

    let report = n.executor.recover_in_flight().await.unwrap();

    let s = snap(&n);
    assert_eq!(s.handed_off(ProducerKind::InFlightRecovery), 3);
    assert_eq!(
        s.handed_off(ProducerKind::InFlightRecovery) as usize,
        report.total()
    );
    assert_eq!(s.settled(ProducerOutcome::Confirmed), 1);
    assert_eq!(s.settled(ProducerOutcome::SkippedNoEffects), 1);
    assert_eq!(s.settled(ProducerOutcome::Exhausted), 1);
    assert_eq!(s.settled(ProducerOutcome::Abandoned), 0);
    assert_eq!(s.in_flight(), 0);
    assert!(s.is_balanced());
}

/// T5 (D1): the same decision handed off by the close callback and by recovery is
/// counted twice, dispatched once; the second hand-off settles NoDispatch.
#[tokio::test]
async fn a_double_handoff_is_counted_twice_and_dispatched_once() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    admit_and_crash(&n.store, HASH, spend(HASH, RECEIPT, 7));
    let callback = create_decision_executor_callback(n.executor.clone());

    // Queued, not yet run (current-thread runtime).
    callback(spend(HASH, RECEIPT, 7), RECEIPT.to_string());
    assert_eq!(n.executor.producer_accounting().in_flight_for(RECEIPT), 1);

    // Recovery lists the Executing row before the queued task can run.
    n.executor.recover_in_flight().await.unwrap();

    let s = drained(n.executor.producer_accounting()).await;
    assert_eq!(s.handed_off(ProducerKind::EffectCallback), 1);
    assert_eq!(s.handed_off(ProducerKind::InFlightRecovery), 1);
    assert_eq!(s.settled(ProducerOutcome::Confirmed), 1);
    assert_eq!(s.settled(ProducerOutcome::NoDispatch), 1);
    assert!(s.is_balanced());
    assert_eq!(n.ledger.entries.lock().unwrap().len(), 1, "dispatched once");
}

/// T6 (D4): a legacy receipt-keyed row and a hash-keyed live hand-off of the same
/// decision share one in-flight entry (the receipt), and settle once.
#[tokio::test]
async fn a_legacy_receipt_keyed_decision_is_accounted_under_its_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    admit_and_crash(&n.store, RECEIPT, spend(HASH, RECEIPT, 7));
    let callback = create_decision_executor_callback(n.executor.clone());

    callback(spend(HASH, RECEIPT, 7), RECEIPT.to_string());
    let acc = n.executor.producer_accounting();
    assert_eq!(acc.in_flight_for(RECEIPT), 1);
    assert_eq!(acc.in_flight_for(HASH), 0);
    assert_eq!(acc.snapshot().in_flight_receipts(), 1);

    let s = drained(acc).await;
    assert_eq!(s.settled(ProducerOutcome::Confirmed), 1);
    assert!(s.is_balanced());
}

/// T7: accounting is per executor instance, never process-global.
#[tokio::test]
async fn accounting_is_per_executor() {
    let a_dir = tempfile::tempdir().unwrap();
    let b_dir = tempfile::tempdir().unwrap();
    let a = node(a_dir.path());
    let b = node(b_dir.path());
    let callback = create_decision_executor_callback(a.executor.clone());

    callback(spend(HASH, RECEIPT, 7), RECEIPT.to_string());

    assert_eq!(snap(&a).handed_off_total(), 1);
    assert_eq!(snap(&b).handed_off_total(), 0);
    assert_eq!(snap(&b).in_flight(), 0);
    drained(a.executor.producer_accounting()).await;
}
