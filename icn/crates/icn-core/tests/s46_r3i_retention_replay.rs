#![allow(clippy::unwrap_used, clippy::expect_used)]
//! S46 R3-i: execution-record retention must not reopen decision replay.
//!
//! ADR-0094 step 7 (E8) used to delete terminal execution records older than
//! `MAX_CONFIRMED_AGE_SECS` and beyond `MAX_CONFIRMED_COUNT`. The terminal
//! record is the executor's only general proof that a decision was already
//! applied or refused (`DecisionExecutor::execute` skips a decision exactly
//! when its terminal record exists). A close-journal entry whose durable
//! obligations keep failing is re-emitted as `ProposalAccepted` at every boot
//! (E6), so once step 7 has deleted the record, the next boot dispatches the
//! decision again.
//!
//! These tests use ONLY API that exists before the R3-i change
//! (`cleanup_old_records()`, its report unused), so this file compiles
//! against the unpatched tree and is the fail-first evidence:
//! - unpatched: the multi-boot test double-dispatches (ledger submits == 2),
//!   the refusal test dispatches a once-refused decision, and the survival
//!   test loses rows;
//! - patched: one dispatch, refusal kept, every row byte-identical.
//!
//! Fidelity: the real sled execution store is reopened between "boots" in a
//! temp dir. The E6 re-emit is modelled by calling `execute` with the key the
//! effect callback derives (`decision_hash` from the effect, `proposal_id` =
//! receipt id, see `create_decision_executor_callback_with_sink`). The
//! governance actor's journal itself is not run here. "Thirty days later" is
//! modelled by back-dating the stored record's timestamps: step 7 compares
//! those timestamps with the wall clock, so back-dating the record is
//! equivalent to advancing the clock and needs no clock seam.
//!
//! The counting ledger stub stands in for an effect family with NO domain-level
//! replay guard: it isolates the executor's own guard (the terminal record).
//! The production treasury path has a second, receipt-keyed claim
//! (`LedgerServiceImpl::submit_treasury_entry` ->
//! `claim_or_get_existing_entry_hash`) that would absorb this particular
//! replay; most other families have no such guard.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use icn_core::supervisor::decision_executor::{
    DecisionExecutor, MAX_CONFIRMED_AGE_SECS, MAX_CONFIRMED_COUNT,
};
use icn_core::supervisor::effect_dispatcher::EffectDispatcher;
use icn_core::supervisor::execution_store::SledExecutionStore;
use icn_core::supervisor::governance_executor::KernelGovernanceExecutor;
use icn_kernel_api::effects::{KernelEffect, TreasuryEffect};
use icn_kernel_api::execution::{ExecutionRecord, ExecutionStatus, ExecutionStore};
use icn_kernel_api::protocol_params::StubParamStore;
use icn_kernel_api::services::LedgerEvent;
use icn_kernel_api::{
    AllowAllOracle, Did, LedgerService, PolicyOracle, TreasuryEntryRequest, TreasuryEntryResult,
};
use icn_store::{SledStore, Store};
use tempfile::TempDir;

const TREASURY: &str = "did:icn:zAKnL4NNf3DGWZJS6cPknBuEGnVsV4A4m5tgebLHaRSZ9";
const RECIPIENT: &str = "did:icn:zGyGKxMyg1p9SsHfm15MkNUu1u9TN2JtTspcdmrtGUdse";
/// Past the step-7 age threshold by a full day.
const AGED_BY: u64 = MAX_CONFIRMED_AGE_SECS + 86_400;

/// Ledger stub that counts treasury submissions: one submission is one
/// application of the decision's spend.
struct CountingLedger {
    oracle: Arc<dyn PolicyOracle>,
    submits: AtomicUsize,
}

impl CountingLedger {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            oracle: Arc::new(AllowAllOracle::wildcard()),
            submits: AtomicUsize::new(0),
        })
    }

    fn submits(&self) -> usize {
        self.submits.load(Ordering::SeqCst)
    }
}

impl LedgerService for CountingLedger {
    fn oracle(&self) -> Arc<dyn PolicyOracle> {
        self.oracle.clone()
    }

    fn balance(&self, _account: &Did, _currency: &str) -> i64 {
        0
    }

    fn credit_limit(&self, _account: &Did, _currency: &str) -> i64 {
        0
    }

    fn record_event(&self, _event: LedgerEvent) {}

    fn submit_treasury_entry(
        &self,
        entry: TreasuryEntryRequest,
    ) -> Result<TreasuryEntryResult, String> {
        self.submits.fetch_add(1, Ordering::SeqCst);
        Ok(TreasuryEntryResult {
            entry_hash: "0000000000000000000000000000000000000000000000000000000000000001"
                .to_string(),
            decision_receipt_id: entry.decision_receipt_id,
            decision_hash: entry.decision_hash,
        })
    }

    fn get_treasury_nonce(&self, _treasury_id: &str) -> Result<u64, String> {
        Ok(0)
    }
}

/// One daemon "boot": the execution sled directory opened as `lifecycle.rs`
/// opens it (`<store>/execution`), with a fresh executor over it.
struct Boot {
    executor: Arc<DecisionExecutor>,
    exec_store: Arc<SledExecutionStore<SledStore>>,
    sled: Arc<SledStore>,
}

fn boot(data_dir: &Path, ledger: Arc<CountingLedger>) -> Boot {
    let sled = Arc::new(SledStore::open(data_dir.join("execution")).unwrap());
    let exec_store = Arc::new(SledExecutionStore::new(sled.clone()));
    let ledger: Arc<dyn LedgerService> = ledger;
    let kernel_executor =
        KernelGovernanceExecutor::new(Arc::new(StubParamStore)).with_ledger_service(ledger);
    let dispatcher = Arc::new(EffectDispatcher::new(Arc::new(kernel_executor)));
    let executor = Arc::new(DecisionExecutor::new(dispatcher, exec_store.clone()));
    Boot {
        executor,
        exec_store,
        sled,
    }
}

/// Flush and close the boot so the next `boot` reopens the same directory.
fn shutdown(b: Boot) {
    b.sled.flush().unwrap();
    // `b` (executor, store and sled handle) is dropped here, closing the db.
}

fn spend(decision_hash: &str, receipt: &str, amount: i64, memo: &str) -> Vec<KernelEffect> {
    vec![KernelEffect::Treasury(TreasuryEffect::Spend {
        treasury_did: TREASURY.to_string(),
        recipient_did: RECIPIENT.to_string(),
        amount,
        currency: "HOURS".to_string(),
        memo: memo.to_string(),
        budget_id: None,
        expected_nonce: 0,
        decision_receipt_id: receipt.to_string(),
        decision_hash: decision_hash.to_string(),
    })]
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn raw_key(decision_hash: &str) -> Vec<u8> {
    format!(
        "{}{}",
        icn_kernel_api::execution::EXECUTION_RECORD_KEY_PREFIX,
        decision_hash
    )
    .into_bytes()
}

/// Back-date a stored record so step 7 sees it as `by` seconds old.
fn age_record(store: &SledExecutionStore<SledStore>, decision_hash: &str, by: u64) {
    let mut record = store.get(decision_hash).unwrap().unwrap();
    let at = now_secs().saturating_sub(by);
    record.started_at = at;
    record.finished_at = Some(at);
    store.put(&record).unwrap();
}

/// Every `exec:` row, raw bytes, in key order.
fn exec_rows(sled: &SledStore) -> Vec<(Vec<u8>, Vec<u8>)> {
    sled.scan(icn_kernel_api::execution::EXECUTION_RECORD_KEY_PREFIX.as_bytes())
        .unwrap()
}

/// V5 multi-boot path (no race needed): a close-journal entry that keeps
/// failing its obligations is re-emitted every boot. Boot 2's E6 re-emit
/// dedups against the 31-day-old terminal record, then boot 2's E8 runs.
/// Boot 3's E6 re-emit must still dedup, with the identical translation and
/// with a changed one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn r3i_multi_boot_journal_reemit_after_retention_does_not_redispatch() {
    let tmp = TempDir::new().unwrap();
    let ledger = CountingLedger::new();
    let hash = "sha256:r3i-multi-boot-decision";
    let receipt = "receipt-r3i-multi-boot";

    // Boot 1: the acceptance is dispatched once.
    let b1 = boot(tmp.path(), ledger.clone());
    let first = b1
        .executor
        .execute(spend(hash, receipt, 500, "v1"), receipt, hash, receipt)
        .await
        .unwrap();
    assert_eq!(first.len(), 1);
    assert!(first[0].success, "spend must apply on first dispatch");
    assert_eq!(ledger.submits(), 1);
    assert_eq!(
        b1.exec_store.get(hash).unwrap().unwrap().status,
        ExecutionStatus::Confirmed
    );
    // Thirty-one days pass while the journal entry stays live.
    age_record(&b1.exec_store, hash, AGED_BY);
    let aged_row = b1.sled.get(&raw_key(hash)).unwrap().unwrap();
    shutdown(b1);

    // Boot 2: E6 re-emit (dedups), then E8 retention.
    let b2 = boot(tmp.path(), ledger.clone());
    let reemit = b2
        .executor
        .execute(spend(hash, receipt, 500, "v1"), receipt, hash, receipt)
        .await
        .unwrap();
    assert!(reemit.is_empty(), "boot-2 re-emit must dedup");
    assert_eq!(ledger.submits(), 1);
    b2.executor.cleanup_old_records().unwrap();
    shutdown(b2);

    // Boot 3: E6 re-emits again; a newer translator may differ.
    let b3 = boot(tmp.path(), ledger.clone());
    let identical = b3
        .executor
        .execute(spend(hash, receipt, 500, "v1"), receipt, hash, receipt)
        .await
        .unwrap();
    let changed = b3
        .executor
        .execute(
            spend(hash, receipt, 900, "v2 translator"),
            receipt,
            hash,
            receipt,
        )
        .await
        .unwrap();
    assert_eq!(
        ledger.submits(),
        1,
        "REPLAY: the decision was applied again after step 7 ran on a 31-day-old \
         terminal record"
    );
    assert!(identical.is_empty() && changed.is_empty());
    assert_eq!(
        b3.sled.get(&raw_key(hash)).unwrap(),
        Some(aged_row),
        "the terminal record must survive step 7 byte-identical"
    );
    shutdown(b3);
}

/// Deleting a `NotExecuted` row erases a refusal: a later translator that
/// yields an effect for the same decision key must still be refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn r3i_not_executed_refusal_survives_retention() {
    let tmp = TempDir::new().unwrap();
    let ledger = CountingLedger::new();
    // Effects without a decision hash are keyed by receipt id (callback fallback).
    let key = "receipt-r3i-refusal";

    let b1 = boot(tmp.path(), ledger.clone());
    let first = b1
        .executor
        .execute(
            vec![KernelEffect::NoOp {
                reason: "not executable when decided".to_string(),
            }],
            key,
            key,
            key,
        )
        .await
        .unwrap();
    assert_eq!(first.len(), 1);
    assert!(!first[0].success);
    assert_eq!(
        b1.exec_store.get(key).unwrap().unwrap().status,
        ExecutionStatus::NotExecuted
    );
    age_record(&b1.exec_store, key, AGED_BY);
    let refused_row = b1.sled.get(&raw_key(key)).unwrap().unwrap();
    shutdown(b1);

    let b2 = boot(tmp.path(), ledger.clone());
    b2.executor.cleanup_old_records().unwrap();
    shutdown(b2);

    // A newer translator now yields a spend for the same decision key.
    let b3 = boot(tmp.path(), ledger.clone());
    let replay = b3
        .executor
        .execute(spend(key, key, 500, "later translator"), key, key, key)
        .await
        .unwrap();
    assert_eq!(
        ledger.submits(),
        0,
        "REPLAY: a decision recorded as NotExecuted was executed after step 7"
    );
    assert!(replay.is_empty());
    assert_eq!(b3.sled.get(&raw_key(key)).unwrap(), Some(refused_row));
    shutdown(b3);
}

/// Aged terminal rows of all three terminal statuses, and rows beyond the
/// count cap, survive step 7 byte-identical. Non-terminal rows too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn r3i_step7_deletes_no_execution_record_aged_or_over_cap() {
    let tmp = TempDir::new().unwrap();
    let b = boot(tmp.path(), CountingLedger::new());
    let now = now_secs();
    let aged = now.saturating_sub(AGED_BY);

    let seed = |hash: String, status: ExecutionStatus, at: u64| {
        let mut r = ExecutionRecord::new_pending(hash, "p-r3i", "r-r3i", vec![]);
        r.status = status;
        r.started_at = at;
        r.finished_at = Some(at);
        b.exec_store.put(&r).unwrap();
    };
    for status in [
        ExecutionStatus::Confirmed,
        ExecutionStatus::NotExecuted,
        ExecutionStatus::PermanentlyFailed,
        ExecutionStatus::Pending,
        ExecutionStatus::Executing,
        ExecutionStatus::Failed,
    ] {
        seed(format!("aged-{status:?}"), status, aged);
    }
    // Recent terminal rows: more than the cap even after the aged ones go.
    for i in 0..(MAX_CONFIRMED_COUNT + 5) {
        seed(
            format!("recent-{i:06}"),
            ExecutionStatus::Confirmed,
            now.saturating_sub(60 + i as u64),
        );
    }
    b.sled.flush().unwrap();
    let before = exec_rows(&b.sled);
    assert_eq!(before.len(), MAX_CONFIRMED_COUNT + 11);

    b.executor.cleanup_old_records().unwrap();

    let after = exec_rows(&b.sled);
    assert_eq!(
        after.len(),
        before.len(),
        "step 7 deleted {} execution records",
        before.len().saturating_sub(after.len())
    );
    assert!(
        after == before,
        "step 7 must leave every row byte-identical"
    );
    shutdown(b);
}
