//! S46 Phase A4: an accepted institutional decision handed to the kernel must
//! never disappear without an observable outcome between the close hand-off,
//! the dispatch and the startup recovery pass.
//!
//! Observed through the executor's in-memory `ProducerAccounting`, cross-checked
//! against the real sled-backed execution store and a recording ledger service
//! (the effect actually applied). In-memory only: these tests prove
//! observability within one process, not durability across a crash (#2993 / K6).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use icn_core::supervisor::decision_executor::{
    create_decision_executor_callback, DecisionExecutor, RecoveryOptions,
};
use icn_core::supervisor::effect_dispatcher::EffectDispatcher;
use icn_core::supervisor::execution_store::SledExecutionStore;
use icn_core::supervisor::producer_accounting::{
    ProducerAccounting, ProducerAccountingSnapshot, ProducerKind, ProducerOutcome,
};
use icn_core::supervisor::KernelGovernanceExecutor;
use icn_kernel_api::effects::{ControlEffect, KernelEffect, TreasuryEffect};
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

// ---------------------------------------------------------------------------
// S46 A4 corrective (P10 + review FU5): exhaustion consistency and the four
// previously uncovered paths.
// ---------------------------------------------------------------------------

/// A ledger that parks every treasury entry until released, so a decision can be
/// observed mid-dispatch. Bounded: a parked entry proceeds after 20 s regardless.
struct GatedLedger {
    oracle: Arc<dyn PolicyOracle>,
    open: Mutex<bool>,
    cv: Condvar,
    arrived: Mutex<usize>,
    entries: Mutex<Vec<String>>,
}

impl GatedLedger {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            oracle: Arc::new(AllowAllOracle::wildcard()),
            open: Mutex::new(false),
            cv: Condvar::new(),
            arrived: Mutex::new(0),
            entries: Mutex::new(Vec::new()),
        })
    }
    fn arrived(&self) -> usize {
        *self.arrived.lock().unwrap()
    }
    fn release(&self) {
        *self.open.lock().unwrap() = true;
        self.cv.notify_all();
    }
    /// Wait (bounded, 10 s) until `n` entries are parked in the ledger.
    async fn await_arrivals(&self, n: usize) {
        for _ in 0..1000 {
            if self.arrived() >= n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "only {} of {n} dispatches reached the ledger",
            self.arrived()
        );
    }
}

impl LedgerService for GatedLedger {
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
        *self.arrived.lock().unwrap() += 1;
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut open = self.open.lock().unwrap();
        while !*open && std::time::Instant::now() < deadline {
            open = self
                .cv
                .wait_timeout(open, Duration::from_millis(100))
                .unwrap()
                .0;
        }
        drop(open);
        self.entries
            .lock()
            .unwrap()
            .push(entry.decision_hash.clone());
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

/// An execution store that delegates to sled but fails chosen operations.
struct FaultyStore {
    inner: Arc<SledExecutionStore<SledStore>>,
    fail_list: Option<ExecutionStatus>,
    fail_put_key: Option<String>,
}

impl ExecutionStore for FaultyStore {
    fn get(&self, decision_hash: &str) -> anyhow::Result<Option<ExecutionRecord>> {
        self.inner.get(decision_hash)
    }
    fn put(&self, record: &ExecutionRecord) -> anyhow::Result<()> {
        if self.fail_put_key.as_deref() == Some(record.decision_hash.as_str()) {
            anyhow::bail!("s46-a4: injected put failure");
        }
        self.inner.put(record)
    }
    fn delete(&self, decision_hash: &str) -> anyhow::Result<()> {
        self.inner.delete(decision_hash)
    }
    fn list_by_status(&self, status: ExecutionStatus) -> anyhow::Result<Vec<ExecutionRecord>> {
        if self.fail_list == Some(status) {
            anyhow::bail!("s46-a4: injected list failure");
        }
        self.inner.list_by_status(status)
    }
    fn count_by_status(&self) -> anyhow::Result<std::collections::HashMap<ExecutionStatus, usize>> {
        self.inner.count_by_status()
    }
}

fn executor_over(
    store: Arc<dyn ExecutionStore>,
    ledger: Arc<dyn LedgerService>,
) -> Arc<DecisionExecutor> {
    let kernel =
        KernelGovernanceExecutor::new(Arc::new(StubParamStore)).with_ledger_service(ledger);
    let dispatcher = Arc::new(EffectDispatcher::new(Arc::new(kernel)));
    Arc::new(DecisionExecutor::new(dispatcher, store))
}

fn sled_store(dir: &std::path::Path) -> Arc<SledExecutionStore<SledStore>> {
    Arc::new(SledExecutionStore::new(Arc::new(
        SledStore::open(dir).unwrap(),
    )))
}

fn recording_ledger() -> Arc<RecordingLedger> {
    Arc::new(RecordingLedger {
        oracle: Arc::new(AllowAllOracle::wildcard()),
        fail: false,
        entries: Mutex::new(Vec::new()),
    })
}

/// A Failed row that has used every retry.
fn exhausted_row(key: &str) -> ExecutionRecord {
    let mut rec = ExecutionRecord::new_pending(key, PROPOSAL, RECEIPT, spend(key, RECEIPT, 7));
    rec.status = ExecutionStatus::Failed;
    rec.retries = 3;
    rec
}

/// P10 (callback path): exhaustion discovered inside the executor, with the
/// PermanentlyFailed record persisted and nothing dispatched, settles Exhausted
/// — the same outcome recovery records for the same fact — not NoDispatch.
#[tokio::test(flavor = "multi_thread")]
async fn exhaustion_inside_the_executor_settles_exhausted_like_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    n.store.put(&exhausted_row(HASH)).unwrap();
    let callback = create_decision_executor_callback(n.executor.clone());

    callback(spend(HASH, RECEIPT, 7), RECEIPT.to_string());

    let s = drained(n.executor.producer_accounting()).await;
    assert_eq!(
        n.store.get(HASH).unwrap().unwrap().status,
        ExecutionStatus::PermanentlyFailed,
        "the exhausted record was persisted"
    );
    assert!(
        n.ledger.entries.lock().unwrap().is_empty(),
        "nothing dispatched"
    );
    assert_eq!(s.settled(ProducerOutcome::Exhausted), 1);
    assert_eq!(s.settled(ProducerOutcome::NoDispatch), 0);
    assert_eq!(s.settled_total(), 1);
    assert!(s.is_balanced());
}

/// P10 (callback path): when the PermanentlyFailed write fails, the executor
/// errors; the hand-off settles Errored, not Exhausted.
#[tokio::test(flavor = "multi_thread")]
async fn exhaustion_inside_the_executor_with_a_failed_write_settles_errored() {
    let dir = tempfile::tempdir().unwrap();
    let sled = sled_store(dir.path());
    sled.put(&exhausted_row(HASH)).unwrap();
    let store = Arc::new(FaultyStore {
        inner: sled.clone(),
        fail_list: None,
        fail_put_key: Some(HASH.to_string()),
    });
    let ledger = recording_ledger();
    let executor = executor_over(store, ledger.clone());
    let callback = create_decision_executor_callback(executor.clone());

    callback(spend(HASH, RECEIPT, 7), RECEIPT.to_string());

    let s = drained(executor.producer_accounting()).await;
    assert_eq!(
        sled.get(HASH).unwrap().unwrap().status,
        ExecutionStatus::Failed,
        "the exhausted record was NOT persisted"
    );
    assert!(ledger.entries.lock().unwrap().is_empty());
    assert_eq!(s.settled(ProducerOutcome::Errored), 1);
    assert_eq!(s.settled(ProducerOutcome::Exhausted), 0);
    assert!(s.is_balanced());
}

/// P10 (recovery path): recovery that finds an exhausted record but cannot persist
/// PermanentlyFailed settles Errored — consistent with the executor path — rather
/// than claiming Exhausted for a record that was never marked.
#[tokio::test(flavor = "multi_thread")]
async fn recovery_exhaustion_with_a_failed_write_settles_errored() {
    let dir = tempfile::tempdir().unwrap();
    let sled = sled_store(dir.path());
    sled.put(&exhausted_row(HASH)).unwrap();
    let store = Arc::new(FaultyStore {
        inner: sled.clone(),
        fail_list: None,
        fail_put_key: Some(HASH.to_string()),
    });
    let ledger = recording_ledger();
    let executor = executor_over(store, ledger.clone());

    let report = executor.recover_in_flight().await.unwrap();

    assert_eq!(
        report.skipped_max_retries, 1,
        "execution behaviour unchanged"
    );
    assert_eq!(
        sled.get(HASH).unwrap().unwrap().status,
        ExecutionStatus::Failed
    );
    let s = executor.producer_accounting().snapshot();
    assert_eq!(s.handed_off(ProducerKind::InFlightRecovery), 1);
    assert_eq!(s.settled(ProducerOutcome::Errored), 1);
    assert_eq!(s.settled(ProducerOutcome::Exhausted), 0);
    assert!(s.is_balanced());
    assert!(ledger.entries.lock().unwrap().is_empty());
}

/// Gap (a): the callback counts its hand-off before waiting for an execution slot.
/// With every slot held by a decision parked mid-dispatch, a further hand-off is in
/// flight while its task waits on the semaphore.
#[tokio::test(flavor = "multi_thread", worker_threads = 20)]
async fn a_callback_handoff_is_counted_while_waiting_for_an_execution_slot() {
    // DecisionExecutor's MAX_CONCURRENT_EXECUTIONS.
    const SLOTS: usize = 16;
    let dir = tempfile::tempdir().unwrap();
    let ledger = GatedLedger::new();
    let executor = executor_over(sled_store(dir.path()), ledger.clone());
    let acc = executor.producer_accounting().clone();
    let callback = create_decision_executor_callback(executor.clone());

    for i in 0..SLOTS {
        let h = format!("sha256:s46-a4-slot-{i}");
        let r = format!("r-slot-{i}");
        callback(spend(&h, &r, 1), r.clone());
    }
    ledger.await_arrivals(SLOTS).await;

    callback(spend(HASH, RECEIPT, 7), RECEIPT.to_string());
    // Give the waiting task time to run up to the semaphore.
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert_eq!(
        ledger.arrived(),
        SLOTS,
        "every slot is held; the last waits"
    );
    assert_eq!(acc.in_flight_for(RECEIPT), 1, "waiting hand-off is counted");
    let s = acc.snapshot();
    assert_eq!(s.in_flight(), SLOTS as u64 + 1);
    assert_eq!(s.settled_total(), 0);
    assert!(s.is_balanced());

    ledger.release();
    let s = drained(&acc).await;
    assert_eq!(s.settled(ProducerOutcome::Confirmed), SLOTS as u64 + 1);
    assert!(s.is_balanced());
}

/// Gap (d): the callback settles only after execution completes. While the
/// decision is parked mid-dispatch it is in flight and unsettled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_callback_handoff_is_not_settled_before_execution_completes() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = GatedLedger::new();
    let executor = executor_over(sled_store(dir.path()), ledger.clone());
    let acc = executor.producer_accounting().clone();
    let callback = create_decision_executor_callback(executor.clone());

    callback(spend(HASH, RECEIPT, 7), RECEIPT.to_string());
    ledger.await_arrivals(1).await;

    let s = acc.snapshot();
    assert_eq!(s.settled_total(), 0, "settled before execution completed");
    assert_eq!(acc.in_flight_for(RECEIPT), 1);
    assert!(s.is_balanced());

    ledger.release();
    let s = drained(&acc).await;
    assert_eq!(s.settled(ProducerOutcome::Confirmed), 1);
    assert!(s.is_balanced());
}

/// Gap (b, abort): a recovery pass aborted by a later `?` in the collection pass
/// settles the records it had already collected as Abandoned.
#[tokio::test(flavor = "multi_thread")]
async fn an_aborted_recovery_pass_settles_collected_records_abandoned() {
    let dir = tempfile::tempdir().unwrap();
    let sled = sled_store(dir.path());
    // Collected from the Executing listing, before the Pending listing fails.
    admit_and_crash(&sled, HASH, spend(HASH, RECEIPT, 7));
    let store = Arc::new(FaultyStore {
        inner: sled.clone(),
        fail_list: Some(ExecutionStatus::Pending),
        fail_put_key: None,
    });
    let ledger = recording_ledger();
    let executor = executor_over(store, ledger.clone());

    assert!(executor.recover_in_flight().await.is_err());

    let s = executor.producer_accounting().snapshot();
    assert_eq!(s.handed_off(ProducerKind::InFlightRecovery), 1);
    assert_eq!(s.settled(ProducerOutcome::Abandoned), 1);
    assert_eq!(s.in_flight(), 0);
    assert!(s.is_balanced());
    assert!(
        ledger.entries.lock().unwrap().is_empty(),
        "never dispatched"
    );
    assert_eq!(
        sled.get(HASH).unwrap().unwrap().status,
        ExecutionStatus::Executing
    );
}

/// Gap (b, cancellation): a recovery future dropped mid-pass settles every
/// collected record it had not yet executed as Abandoned. Both records' claims are
/// held by live callbacks parked mid-dispatch, so recovery blocks on the first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_recovery_pass_settles_remaining_records_abandoned() {
    const HASH_B: &str = "sha256:s46-a4-decision-b";
    const RECEIPT_B: &str = "receipt-s46-a4-b";
    let dir = tempfile::tempdir().unwrap();
    let sled = sled_store(dir.path());
    admit_and_crash(&sled, HASH, spend(HASH, RECEIPT, 7));
    let mut b =
        ExecutionRecord::new_pending(HASH_B, PROPOSAL, RECEIPT_B, spend(HASH_B, RECEIPT_B, 3));
    b.mark_executing();
    sled.put(&b).unwrap();
    let ledger = GatedLedger::new();
    let executor = executor_over(sled.clone(), ledger.clone());
    let acc = executor.producer_accounting().clone();
    let callback = create_decision_executor_callback(executor.clone());

    callback(spend(HASH, RECEIPT, 7), RECEIPT.to_string());
    callback(spend(HASH_B, RECEIPT_B, 3), RECEIPT_B.to_string());
    ledger.await_arrivals(2).await;

    let cancelled =
        tokio::time::timeout(Duration::from_millis(300), executor.recover_in_flight()).await;
    assert!(cancelled.is_err(), "recovery blocked on a held claim");

    let s = acc.snapshot();
    assert_eq!(s.handed_off(ProducerKind::InFlightRecovery), 2);
    assert_eq!(s.settled(ProducerOutcome::Abandoned), 2);
    assert_eq!(s.in_flight(), 2, "only the two parked callbacks remain");
    assert!(s.is_balanced());

    ledger.release();
    let s = drained(&acc).await;
    assert_eq!(s.settled(ProducerOutcome::Confirmed), 2);
    assert!(s.is_balanced());
    assert_eq!(
        ledger.entries.lock().unwrap().len(),
        2,
        "each dispatched once"
    );
}

/// Gap (c): recovery that defers an actor-control decision hands it off and
/// settles it Deferred, leaving the record untouched.
#[tokio::test(flavor = "multi_thread")]
async fn a_deferred_actor_control_record_settles_deferred() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    let veto = vec![KernelEffect::Control(ControlEffect::VetoProposal {
        target_proposal_id: "prop-s46-a4".to_string(),
        veto_reason: "s46-a4".to_string(),
    })];
    admit_and_crash(&n.store, HASH, veto);

    let report = n
        .executor
        .recover_in_flight_with(RecoveryOptions {
            defer_actor_control: true,
            sink: None,
        })
        .await
        .unwrap();

    assert_eq!(report.deferred_actor_control, 1);
    let s = snap(&n);
    assert_eq!(s.handed_off(ProducerKind::InFlightRecovery), 1);
    assert_eq!(s.settled(ProducerOutcome::Deferred), 1);
    assert_eq!(s.settled_total(), 1);
    assert!(s.is_balanced());
    assert_eq!(
        n.store.get(HASH).unwrap().unwrap().status,
        ExecutionStatus::Executing,
        "deferred record left untouched"
    );
}
