//! S46 Phase A1: once a decision's ordered effect sequence has been admitted and persisted, a
//! retry or recovery must dispatch THAT sequence. A later, differing translation of the same
//! decision is not a new act of institutional authorization and must not replace it.
//!
//! Observed through the real sled-backed execution store (raw row bytes and reopen) and a
//! recording ledger service (the effect actually applied), not through a helper's return value.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use icn_core::supervisor::decision_executor::{
    create_decision_executor_callback_with_sink, AmbiguousLegacyExecutionRecord, DecisionExecutor,
    RecoveryOptions,
};
use icn_core::supervisor::effect_dispatcher::EffectDispatcher;
use icn_core::supervisor::execution_store::SledExecutionStore;
use icn_core::supervisor::KernelGovernanceExecutor;
use icn_kernel_api::effects::{DispatchEvidenceSink, EffectResult, KernelEffect, TreasuryEffect};
use icn_kernel_api::execution::{
    ExecutionRecord, ExecutionStatus, ExecutionStore, EXECUTION_RECORD_KEY_PREFIX,
};
use icn_kernel_api::protocol_params::StubParamStore;
use icn_kernel_api::services::{LedgerEvent, TreasuryEntryRequest, TreasuryEntryResult};
use icn_kernel_api::{AllowAllOracle, Did, LedgerService, PolicyOracle};
use icn_store::{SledStore, Store};

const TREASURY: &str = "did:icn:zAKnL4NNf3DGWZJS6cPknBuEGnVsV4A4m5tgebLHaRSZ9";
const RECIPIENT: &str = "did:icn:zGyGKxMyg1p9SsHfm15MkNUu1u9TN2JtTspcdmrtGUdse";
const RECEIPT: &str = "receipt-s46-a1";
const PROPOSAL: &str = "proposal-s46-a1";
const HASH: &str = "sha256:s46-a1-decision";

/// A spend for `amount` under decision `hash`. Two translations of one decision differ only in
/// the amount, so their effect bytes differ meaningfully.
fn spend(hash: &str, receipt: &str, amount: i64) -> Vec<KernelEffect> {
    vec![KernelEffect::Treasury(TreasuryEffect::Spend {
        treasury_did: TREASURY.to_string(),
        recipient_did: RECIPIENT.to_string(),
        amount,
        currency: "HOURS".to_string(),
        memo: "s46-a1".to_string(),
        budget_id: None,
        expected_nonce: 0,
        decision_receipt_id: receipt.to_string(),
        decision_hash: hash.to_string(),
    })]
}

/// Records every treasury entry the kernel actually submits: the applied effect.
struct RecordingLedger {
    oracle: Arc<dyn PolicyOracle>,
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

/// Records the evidence the close path hands to the app layer.
#[derive(Default)]
struct RecordingSink {
    batches: Mutex<Vec<(Vec<KernelEffect>, Vec<EffectResult>)>>,
}

impl DispatchEvidenceSink for RecordingSink {
    fn record_effects(&self, _: &str, effects: &[KernelEffect], results: &[EffectResult], _: u64) {
        self.batches
            .lock()
            .unwrap()
            .push((effects.to_vec(), results.to_vec()));
    }
}

struct Node {
    sled: Arc<SledStore>,
    store: Arc<SledExecutionStore<SledStore>>,
    executor: Arc<DecisionExecutor>,
    ledger: Arc<RecordingLedger>,
}

fn node(dir: &std::path::Path) -> Node {
    let sled = Arc::new(SledStore::open(dir).unwrap());
    let store = Arc::new(SledExecutionStore::new(sled.clone()));
    let ledger = Arc::new(RecordingLedger {
        oracle: Arc::new(AllowAllOracle::wildcard()),
        entries: Mutex::new(Vec::new()),
    });
    let kernel = KernelGovernanceExecutor::new(Arc::new(StubParamStore))
        .with_ledger_service(ledger.clone() as Arc<dyn LedgerService>);
    let dispatcher = Arc::new(EffectDispatcher::new(Arc::new(kernel)));
    let executor = Arc::new(DecisionExecutor::new(dispatcher, store.clone()));
    Node {
        sled,
        store,
        executor,
        ledger,
    }
}

/// The raw persisted row for `hash`, exactly as stored.
fn raw_row(sled: &SledStore, hash: &str) -> Vec<u8> {
    let key = format!("{EXECUTION_RECORD_KEY_PREFIX}{hash}");
    Store::get(sled, key.as_bytes())
        .unwrap()
        .expect("row present")
}

/// The `effects` member of a persisted row, decoded: compared by value, not by re-serialized
/// bytes (a re-serialization through `serde_json::Value` reorders keys).
fn row_effects(raw: &[u8]) -> Vec<KernelEffect> {
    let value: serde_json::Value = serde_json::from_slice(raw).unwrap();
    serde_json::from_value(value["effects"].clone()).unwrap()
}

/// The persisted row contains `effects` serialized exactly as admitted (byte-level check).
fn row_contains_exact_bytes(raw: &[u8], effects: &[KernelEffect]) -> bool {
    let needle = serde_json::to_vec(effects).unwrap();
    raw.windows(needle.len()).any(|w| w == needle.as_slice())
}

/// A decision admitted and persisted with `effects`, whose attempt then crashed mid-execution.
fn admit_and_crash(store: &SledExecutionStore<SledStore>, effects: Vec<KernelEffect>) {
    let mut record = ExecutionRecord::new_pending(HASH, PROPOSAL, RECEIPT, effects);
    record.mark_executing();
    store.put(&record).unwrap();
}

fn admitted() -> Vec<KernelEffect> {
    spend(HASH, RECEIPT, 10)
}

/// Re-dispatch of an existing nonterminal decision with a DIFFERENT later translation applies
/// and keeps the originally admitted sequence, also across reopen.
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_dispatches_the_admitted_effects_not_a_retranslation() {
    let dir = tempfile::tempdir().unwrap();
    {
        let n = node(dir.path());
        admit_and_crash(&n.store, spend(HASH, RECEIPT, 10));
        let before = raw_row(&n.sled, HASH);
        assert_eq!(row_effects(&before), admitted());
        assert!(row_contains_exact_bytes(&before, &admitted()));

        // A later translation of the same decision: same identity, different effect bytes.
        let retranslated = spend(HASH, RECEIPT, 99);
        assert_ne!(
            serde_json::to_vec(&retranslated).unwrap(),
            serde_json::to_vec(&admitted()).unwrap()
        );
        let results = n
            .executor
            .execute(retranslated, RECEIPT, HASH, PROPOSAL)
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert!(results[0].success, "{:?}", results[0]);

        // The effect actually applied is the admitted one.
        assert_eq!(
            *n.ledger.entries.lock().unwrap(),
            vec![(HASH.to_string(), 10)],
            "the retranslated amount must never reach the ledger"
        );
        // The persisted effect sequence is byte-identical to the admitted one.
        let after = raw_row(&n.sled, HASH);
        assert_eq!(row_effects(&after), admitted());
        assert!(
            row_contains_exact_bytes(&after, &admitted()),
            "the persisted effect bytes must be exactly the admitted ones"
        );
        assert_eq!(
            n.store.get(HASH).unwrap().unwrap().status,
            ExecutionStatus::Confirmed
        );
    }
    // Reopen: the durable row still carries the admitted sequence.
    let n = node(dir.path());
    let reopened = raw_row(&n.sled, HASH);
    assert_eq!(row_effects(&reopened), admitted());
    assert!(row_contains_exact_bytes(&reopened, &admitted()));
    assert_eq!(
        n.store.get(HASH).unwrap().unwrap().status,
        ExecutionStatus::Confirmed
    );
}

/// The close path's dispatch evidence pairs the effects actually dispatched with their results.
#[tokio::test(flavor = "multi_thread")]
async fn the_close_path_records_the_dispatched_effects_as_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    admit_and_crash(&n.store, spend(HASH, RECEIPT, 10));
    let sink = Arc::new(RecordingSink::default());
    let callback = create_decision_executor_callback_with_sink(
        n.executor.clone(),
        Some(sink.clone() as Arc<dyn DispatchEvidenceSink>),
    );
    callback(spend(HASH, RECEIPT, 99), RECEIPT.to_string());
    // The callback runs the execution on a spawned task; wait for its evidence.
    let mut waited = Duration::ZERO;
    while sink.batches.lock().unwrap().is_empty() {
        assert!(
            waited < Duration::from_secs(30),
            "no dispatch evidence recorded"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
        waited += Duration::from_millis(20);
    }
    let batches = sink.batches.lock().unwrap().clone();
    assert_eq!(batches.len(), 1);
    assert_eq!(
        batches[0].0,
        admitted(),
        "evidence must name the effects that were dispatched"
    );
    assert_eq!(batches[0].1.len(), 1);
    assert_eq!(
        *n.ledger.entries.lock().unwrap(),
        vec![(HASH.to_string(), 10)]
    );
}

/// Restart recovery dispatches the persisted admitted sequence, and a late redelivery of a
/// differing translation afterwards is idempotently skipped.
#[tokio::test(flavor = "multi_thread")]
async fn recovery_after_reopen_applies_the_admitted_effects_and_a_late_redelivery_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    {
        let n = node(dir.path());
        admit_and_crash(&n.store, spend(HASH, RECEIPT, 10));
    }
    let n = node(dir.path());
    let report = n
        .executor
        .recover_in_flight_with(RecoveryOptions::default())
        .await
        .unwrap();
    assert_eq!(report.recovered_confirmed, 1, "{report:?}");
    let late = n
        .executor
        .execute(spend(HASH, RECEIPT, 99), RECEIPT, HASH, PROPOSAL)
        .await
        .unwrap();
    assert!(late.is_empty(), "terminal decision must not re-dispatch");
    assert_eq!(
        *n.ledger.entries.lock().unwrap(),
        vec![(HASH.to_string(), 10)]
    );
    assert_eq!(row_effects(&raw_row(&n.sled, HASH)), admitted());
}

/// Positive control: a genuinely new decision (no existing record) dispatches and persists the
/// effects it is given.
#[tokio::test(flavor = "multi_thread")]
async fn a_genuinely_new_decision_dispatches_and_persists_its_own_effects() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    let fresh = spend(HASH, RECEIPT, 99);
    let results = n
        .executor
        .execute(fresh.clone(), RECEIPT, HASH, PROPOSAL)
        .await
        .unwrap();
    assert!(results[0].success, "{:?}", results[0]);
    assert_eq!(
        *n.ledger.entries.lock().unwrap(),
        vec![(HASH.to_string(), 99)]
    );
    assert_eq!(row_effects(&raw_row(&n.sled, HASH)), fresh);
    assert!(row_contains_exact_bytes(&raw_row(&n.sled, HASH), &fresh));
}

/// A retranslation with a different effect COUNT is still not dispatched; the close-path evidence
/// pairs the admitted effect with its single result.
#[tokio::test(flavor = "multi_thread")]
async fn a_retranslation_with_more_effects_is_not_dispatched_and_evidence_stays_paired() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    admit_and_crash(&n.store, spend(HASH, RECEIPT, 10));
    let sink = Arc::new(RecordingSink::default());
    let callback = create_decision_executor_callback_with_sink(
        n.executor.clone(),
        Some(sink.clone() as Arc<dyn DispatchEvidenceSink>),
    );
    let mut offered = spend(HASH, RECEIPT, 99);
    offered.extend(spend(HASH, RECEIPT, 7));
    callback(offered, RECEIPT.to_string());
    let mut waited = Duration::ZERO;
    while sink.batches.lock().unwrap().is_empty() {
        assert!(
            waited < Duration::from_secs(30),
            "no dispatch evidence recorded"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
        waited += Duration::from_millis(20);
    }
    let batches = sink.batches.lock().unwrap().clone();
    assert_eq!(batches[0].0, admitted());
    assert_eq!(
        batches[0].1.len(),
        batches[0].0.len(),
        "effects[i] pairs results[i]"
    );
    assert_eq!(
        *n.ledger.entries.lock().unwrap(),
        vec![(HASH.to_string(), 10)]
    );
    assert_eq!(row_effects(&raw_row(&n.sled, HASH)), admitted());
}

/// A Failed attempt with retries left retries the admitted sequence, not a retranslation.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_attempt_retries_the_admitted_effects() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    let mut record = ExecutionRecord::new_pending(HASH, PROPOSAL, RECEIPT, admitted());
    record.mark_executing();
    record.mark_failed("transient");
    n.store.put(&record).unwrap();
    let results = n
        .executor
        .execute(spend(HASH, RECEIPT, 99), RECEIPT, HASH, PROPOSAL)
        .await
        .unwrap();
    assert!(results[0].success, "{:?}", results[0]);
    assert_eq!(
        *n.ledger.entries.lock().unwrap(),
        vec![(HASH.to_string(), 10)]
    );
    assert_eq!(row_effects(&raw_row(&n.sled, HASH)), admitted());
}

/// A nonterminal row that holds no effects is AMBIGUOUS: since 4ecb6d6ce every production row
/// stores its admitted effects, so an empty sequence means a pre-effects legacy row (or a
/// corrupted/raw-written one, `effects` being `serde(default)`) whose decision may already have
/// executed. Re-dispatch is refused, nothing is applied, and the row is left byte-identical.
#[tokio::test(flavor = "multi_thread")]
async fn a_row_without_effects_is_ambiguous_and_is_refused_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    admit_and_crash(&n.store, vec![]);
    let before = raw_row(&n.sled, HASH);
    let err = n
        .executor
        .execute(spend(HASH, RECEIPT, 99), RECEIPT, HASH, PROPOSAL)
        .await
        .expect_err("an ambiguous legacy row must not be re-dispatched");
    assert!(
        err.downcast_ref::<AmbiguousLegacyExecutionRecord>()
            .is_some(),
        "{err:#}"
    );
    assert!(
        n.ledger.entries.lock().unwrap().is_empty(),
        "nothing applied"
    );
    assert_eq!(raw_row(&n.sled, HASH), before, "the row is left untouched");
}

const LEGACY_RECEIPT: &str = "zz-legacy-receipt";

/// Dual-row legacy adoption during recovery (the #2094 -> #2096 upgrade window): a canonical
/// hash-keyed row and a legacy receipt-keyed row of the SAME decision, with different stored
/// effects. Recovery orders rows by `started_at` (stable sort; the canonical row is created first,
/// and the key order "exec:sha256:..." < "exec:zz-..." only breaks ties within one second), so the
/// canonical row is processed first; key adoption then dispatches the legacy row's admitted
/// sequence. The recovery evidence must name the sequence actually dispatched, paired with its
/// results.
#[tokio::test(flavor = "multi_thread")]
async fn recovery_evidence_names_the_adopted_legacy_sequence_actually_dispatched() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    let canonical = spend(HASH, LEGACY_RECEIPT, 10);
    let legacy = spend(HASH, LEGACY_RECEIPT, 20);
    let mut c = ExecutionRecord::new_pending(HASH, PROPOSAL, LEGACY_RECEIPT, canonical.clone());
    c.mark_executing();
    n.store.put(&c).unwrap();
    let mut l =
        ExecutionRecord::new_pending(LEGACY_RECEIPT, PROPOSAL, LEGACY_RECEIPT, legacy.clone());
    l.mark_executing();
    n.store.put(&l).unwrap();

    let sink = Arc::new(RecordingSink::default());
    n.executor
        .recover_in_flight_with(RecoveryOptions {
            defer_actor_control: false,
            sink: Some(sink.clone() as Arc<dyn DispatchEvidenceSink>),
        })
        .await
        .unwrap();

    let applied = n.ledger.entries.lock().unwrap().clone();
    assert_eq!(
        applied,
        vec![(HASH.to_string(), 20)],
        "the legacy admitted sequence ran once"
    );
    let batches = sink.batches.lock().unwrap().clone();
    assert_eq!(batches.len(), 1, "{batches:?}");
    assert_eq!(
        batches[0].0, legacy,
        "evidence names the dispatched (adopted) sequence"
    );
    assert_eq!(
        batches[0].1.len(),
        batches[0].0.len(),
        "effects[i] pairs results[i]"
    );
    assert!(batches[0].1[0].success, "{:?}", batches[0].1[0]);
}

// ---------------------------------------------------------------------------------------------
// S46 A1b: the canonical-terminal guard consults the stored (admitted) sequence of a legacy row.
// ---------------------------------------------------------------------------------------------

fn seed(n: &Node, key: &str, effects: Vec<KernelEffect>, terminal: bool) {
    let mut r = ExecutionRecord::new_pending(key, PROPOSAL, LEGACY_RECEIPT, effects);
    r.mark_executing();
    if terminal {
        r.mark_confirmed(vec![], vec![]);
    }
    n.store.put(&r).unwrap();
}

/// A redelivery whose retranslation carries no hash reaches the guard under the receipt key. The
/// legacy row's STORED sequence carries the canonical hash, whose record is already terminal: the
/// stale legacy row must not run.
#[tokio::test(flavor = "multi_thread")]
async fn a_hashless_redelivery_does_not_rerun_a_stale_legacy_row_when_canonical_is_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    seed(&n, HASH, spend(HASH, LEGACY_RECEIPT, 10), true);
    seed(&n, LEGACY_RECEIPT, spend(HASH, LEGACY_RECEIPT, 20), false);
    let (before_c, before_l) = (raw_row(&n.sled, HASH), raw_row(&n.sled, LEGACY_RECEIPT));
    let r = n
        .executor
        .execute_admitted(
            spend("", LEGACY_RECEIPT, 30),
            LEGACY_RECEIPT,
            LEGACY_RECEIPT,
            PROPOSAL,
        )
        .await
        .unwrap();
    assert!(r.effects.is_empty() && r.results.is_empty(), "{r:?}");
    assert!(
        n.ledger.entries.lock().unwrap().is_empty(),
        "nothing applied"
    );
    assert_eq!(raw_row(&n.sled, HASH), before_c);
    assert_eq!(raw_row(&n.sled, LEGACY_RECEIPT), before_l);
}

/// The same through the close-path callback.
#[tokio::test(flavor = "multi_thread")]
async fn the_close_path_does_not_rerun_a_stale_legacy_row_when_canonical_is_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    seed(&n, HASH, spend(HASH, LEGACY_RECEIPT, 10), true);
    seed(&n, LEGACY_RECEIPT, spend(HASH, LEGACY_RECEIPT, 20), false);
    let before_l = raw_row(&n.sled, LEGACY_RECEIPT);
    let callback = create_decision_executor_callback_with_sink(n.executor.clone(), None);
    callback(spend("", LEGACY_RECEIPT, 30), LEGACY_RECEIPT.to_string());
    // The skip leaves no trace, so poll a bounded window that ends early on any ledger write.
    // Non-vacuity of this window is shown by the fail-first run on A1 (the stale row's 20 is
    // applied within it).
    let mut waited = Duration::ZERO;
    while n.ledger.entries.lock().unwrap().is_empty() && waited < Duration::from_secs(3) {
        tokio::time::sleep(Duration::from_millis(20)).await;
        waited += Duration::from_millis(20);
    }
    assert!(
        n.ledger.entries.lock().unwrap().is_empty(),
        "nothing applied"
    );
    assert_eq!(raw_row(&n.sled, LEGACY_RECEIPT), before_l);
}

/// Control: canonical row ABSENT, legacy row nonterminal with stored HASH, hashless offer: the
/// legacy admitted sequence runs once (the guard only skips for a TERMINAL canonical record).
#[tokio::test(flavor = "multi_thread")]
async fn without_a_canonical_record_the_legacy_admitted_sequence_runs_once() {
    let dir = tempfile::tempdir().unwrap();
    let n = node(dir.path());
    seed(&n, LEGACY_RECEIPT, spend(HASH, LEGACY_RECEIPT, 20), false);
    let r = n
        .executor
        .execute_admitted(
            spend("", LEGACY_RECEIPT, 30),
            LEGACY_RECEIPT,
            LEGACY_RECEIPT,
            PROPOSAL,
        )
        .await
        .unwrap();
    assert_eq!(r.effects, spend(HASH, LEGACY_RECEIPT, 20));
    assert_eq!(
        *n.ledger.entries.lock().unwrap(),
        vec![(HASH.to_string(), 20)]
    );
}
