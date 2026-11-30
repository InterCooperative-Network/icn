//! F1 (Session 34): an accepted decision's execution obligation must already be
//! recorded when the accepted-effects hand-off returns.
//!
//! The governance actor's close path emits `ProposalAccepted` on the event bus.
//! `EventBus::emit` calls each subscriber inline; the daemon's subscriber
//! (`create_effect_subscription`) translates the payload to effects and calls the
//! decision-executor callback. Once the emission returns, the actor fsyncs its own
//! stores and deletes the close write-ahead journal entry, so the journal no longer
//! holds a recovery handle for the decision.
//!
//! The callback only *spawns* the execution. The first `ExecutionRecord` is written
//! later, by the spawned task, after it acquires a concurrency permit. A process
//! death in between leaves a durably accepted decision with neither a close-journal
//! entry nor an execution record, and no startup path re-derives it:
//! `recover_in_flight` scans existing execution records only.
//!
//! This file reproduces that window deterministically, without sleeps. The hand-off
//! runs on a current-thread runtime whose only future completes on its first poll,
//! so the spawned execution task is never polled. Dropping that runtime is the
//! process death. The test then reopens the same on-disk execution store, as a
//! restarted daemon does, and runs the startup recovery scan.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::Arc;

use icn_core::services::LedgerServiceImpl;
use icn_core::supervisor::decision_executor::{
    create_decision_executor_callback, DecisionExecutor,
};
use icn_core::supervisor::effect_dispatcher::EffectDispatcher;
use icn_core::supervisor::execution_store::SledExecutionStore;
use icn_core::supervisor::governance_executor::KernelGovernanceExecutor;
use icn_identity::Did;
use icn_kernel_api::effects::{KernelEffect, TreasuryEffect};
use icn_kernel_api::execution::{ExecutionStatus, ExecutionStore};
use icn_kernel_api::protocol_params::StubParamStore;
use icn_kernel_api::AllowAllOracle;
use icn_ledger::Ledger;
use icn_store::SledStore;
use tempfile::TempDir;
use tokio::sync::RwLock as TokioRwLock;

const TREASURY: &str = "did:icn:zAKnL4NNf3DGWZJS6cPknBuEGnVsV4A4m5tgebLHaRSZ9";
const RECIPIENT: &str = "did:icn:zGyGKxMyg1p9SsHfm15MkNUu1u9TN2JtTspcdmrtGUdse";
const DECISION_HASH: &str = "f1-decision-hash";
const RECEIPT_ID: &str = "gov:f1-domain:f1-proposal:receipt";

fn spend_effects() -> Vec<KernelEffect> {
    vec![KernelEffect::Treasury(TreasuryEffect::Spend {
        treasury_did: TREASURY.to_string(),
        recipient_did: RECIPIENT.to_string(),
        amount: 100,
        currency: "HOURS".to_string(),
        memo: "F1 accepted decision".to_string(),
        budget_id: None,
        expected_nonce: 0,
        decision_receipt_id: RECEIPT_ID.to_string(),
        decision_hash: DECISION_HASH.to_string(),
    })]
}

/// A node's executor over on-disk execution and ledger stores under `root`, wired
/// as `supervisor/lifecycle.rs` wires it (sled-backed `SledExecutionStore`).
fn open_node(root: &Path) -> (Arc<DecisionExecutor>, Arc<dyn ExecutionStore>) {
    let ledger_path = root.join("ledger");
    std::fs::create_dir_all(&ledger_path).unwrap();
    let ledger = Ledger::new(Arc::new(SledStore::open(&ledger_path).unwrap())).unwrap();
    let ledger_service = Arc::new(LedgerServiceImpl::new(
        Arc::new(TokioRwLock::new(ledger)),
        Arc::new(AllowAllOracle::wildcard()),
        TREASURY.parse::<Did>().unwrap(),
    ));
    let kernel_executor =
        KernelGovernanceExecutor::new(Arc::new(StubParamStore)).with_ledger_service(ledger_service);
    let dispatcher = Arc::new(EffectDispatcher::new(Arc::new(kernel_executor)));
    let exec_store: Arc<dyn ExecutionStore> = Arc::new(SledExecutionStore::new(Arc::new(
        SledStore::open(root.join("execution")).unwrap(),
    )));
    let executor = Arc::new(DecisionExecutor::new(dispatcher, exec_store.clone()));
    (executor, exec_store)
}

fn multi_thread_runtime() -> tokio::runtime::Runtime {
    // The ledger service bridges sync->async with `block_in_place`, which needs
    // the multi-threaded runtime (as in `icnd`).
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// Restart: reopen the same on-disk stores and run the startup recovery scan.
/// Returns the decision's record before recovery, the report, and the record after.
fn restart_and_recover(
    root: &Path,
) -> (
    Option<ExecutionStatus>,
    icn_core::supervisor::decision_executor::RecoveryReport,
    Option<ExecutionStatus>,
) {
    let rt = multi_thread_runtime();
    let (executor, exec_store) = open_node(root);
    let before = exec_store.get(DECISION_HASH).unwrap().map(|r| r.status);
    let report = rt.block_on(executor.recover_in_flight()).unwrap();
    let after = exec_store.get(DECISION_HASH).unwrap().map(|r| r.status);
    (before, report, after)
}

/// F1 fail-first. The accepted-effects hand-off has returned (from here the actor
/// clears its close journal), then the process dies before the spawned execution
/// task runs. On restart the decision must still be recoverable.
#[test]
fn f1_obligation_survives_death_right_after_accepted_effects_handoff() {
    let tmp = TempDir::new().unwrap();
    {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (executor, _exec_store) = open_node(tmp.path());
            let handoff = create_decision_executor_callback(executor);
            handoff(spend_effects(), RECEIPT_ID.to_string());
            // No await after the hand-off: this future completes on its first
            // poll, so the spawned execution task is never polled.
        });
        // Process death: the runtime and its never-polled task are dropped.
        drop(rt);
    }

    let (before, report, after) = restart_and_recover(tmp.path());
    assert!(
        before.is_some(),
        "F1: the accepted-effects hand-off returned (the actor then clears its close \
         journal) but no execution obligation survived the process death; the accepted \
         decision is unrecoverable"
    );
    assert_eq!(
        report.recovered_confirmed, 1,
        "startup recovery must complete the surviving obligation: {report:?}"
    );
    assert_eq!(after, Some(ExecutionStatus::Confirmed));
}

/// Harness control: when execution completes before the process dies, the reopened
/// store holds the terminal record and recovery has nothing to do. This shows the
/// restart above really reopens persisted state, so a RED result in the F1 test is
/// the hand-off ordering, not the harness.
#[test]
fn control_completed_execution_persists_across_restart() {
    let tmp = TempDir::new().unwrap();
    {
        let rt = multi_thread_runtime();
        rt.block_on(async {
            let (executor, _exec_store) = open_node(tmp.path());
            executor
                .execute(spend_effects(), RECEIPT_ID, DECISION_HASH, RECEIPT_ID)
                .await
                .unwrap();
        });
        drop(rt);
    }

    let (before, report, after) = restart_and_recover(tmp.path());
    assert_eq!(before, Some(ExecutionStatus::Confirmed));
    assert_eq!(report.recovered_confirmed, 0, "{report:?}");
    assert_eq!(after, Some(ExecutionStatus::Confirmed));
}

const ABORT_CHILD_ROOT: &str = "ICN_F1_ABORT_CHILD_ROOT";

/// F1 with a real process death. The test re-executes itself as a child process,
/// which performs the hand-off and then calls `std::process::abort()`, so no
/// destructor runs and the stores get no implicit flush. Whatever the parent then
/// reads from disk is exactly what was durable when the hand-off returned.
#[test]
fn f1_obligation_is_on_disk_when_handoff_returns_then_process_aborts() {
    if let Ok(root) = std::env::var(ABORT_CHILD_ROOT) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (executor, _exec_store) = open_node(Path::new(&root));
            let handoff = create_decision_executor_callback(executor);
            handoff(spend_effects(), RECEIPT_ID.to_string());
            std::process::abort();
        });
        unreachable!("the child aborts inside the hand-off future");
    }

    let tmp = TempDir::new().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "f1_obligation_is_on_disk_when_handoff_returns_then_process_aborts",
            "--test-threads=1",
            "--nocapture",
        ])
        .env(ABORT_CHILD_ROOT, tmp.path())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(
        !status.success(),
        "the child must die by abort, not exit cleanly: {status:?}"
    );

    let (before, report, after) = restart_and_recover(tmp.path());
    assert_eq!(
        before,
        Some(ExecutionStatus::Pending),
        "F1: the hand-off returned but the obligation was not on disk at process death"
    );
    assert_eq!(report.recovered_confirmed, 1, "{report:?}");
    assert_eq!(after, Some(ExecutionStatus::Confirmed));
}

fn sled_execution_store(root: &Path) -> Arc<dyn ExecutionStore> {
    Arc::new(SledExecutionStore::new(Arc::new(
        SledStore::open(root.join("execution")).unwrap(),
    )))
}

/// Recording an obligation never overwrites an existing record. A plain put would
/// turn this terminal record back into `Pending`, which recovery would dispatch a
/// second time.
#[test]
fn record_obligation_never_overwrites_an_existing_record() {
    let tmp = TempDir::new().unwrap();
    let store = sled_execution_store(tmp.path());
    let mut done = icn_kernel_api::execution::ExecutionRecord::new_pending(
        DECISION_HASH,
        RECEIPT_ID,
        RECEIPT_ID,
        spend_effects(),
    );
    done.mark_confirmed(Vec::new(), Vec::new());
    store.put(&done).unwrap();

    let obligation = icn_kernel_api::execution::ExecutionRecord::new_pending(
        DECISION_HASH,
        RECEIPT_ID,
        RECEIPT_ID,
        spend_effects(),
    );
    assert!(!store.record_obligation(&obligation).unwrap());
    assert_eq!(
        store.get(DECISION_HASH).unwrap().unwrap().status,
        ExecutionStatus::Confirmed
    );

    let fresh = icn_kernel_api::execution::ExecutionRecord::new_pending(
        "f1-other-hash",
        RECEIPT_ID,
        RECEIPT_ID,
        spend_effects(),
    );
    assert!(store.record_obligation(&fresh).unwrap());
    assert_eq!(
        store.get("f1-other-hash").unwrap().unwrap().status,
        ExecutionStatus::Pending
    );
}

/// A legacy receipt-keyed record that already holds this decision is its
/// obligation; `execute` adopts that key, so no second record is created.
#[test]
fn record_obligation_adopts_a_matching_legacy_receipt_keyed_record() {
    let tmp = TempDir::new().unwrap();
    let (executor, store) = open_node(tmp.path());
    let legacy = icn_kernel_api::execution::ExecutionRecord::new_pending(
        RECEIPT_ID,
        RECEIPT_ID,
        RECEIPT_ID,
        spend_effects(),
    );
    store.put(&legacy).unwrap();

    let recorded = executor
        .record_obligation(&spend_effects(), RECEIPT_ID, DECISION_HASH, RECEIPT_ID)
        .unwrap();
    assert!(!recorded);
    assert!(store.get(DECISION_HASH).unwrap().is_none());
}

/// A store that cannot insert atomically and durably refuses (the trait default).
#[test]
fn execution_store_without_durable_obligation_support_refuses() {
    struct NoObligationStore;
    impl ExecutionStore for NoObligationStore {
        fn get(
            &self,
            _: &str,
        ) -> anyhow::Result<Option<icn_kernel_api::execution::ExecutionRecord>> {
            Ok(None)
        }
        fn put(&self, _: &icn_kernel_api::execution::ExecutionRecord) -> anyhow::Result<()> {
            Ok(())
        }
        fn delete(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn list_by_status(
            &self,
            _: ExecutionStatus,
        ) -> anyhow::Result<Vec<icn_kernel_api::execution::ExecutionRecord>> {
            Ok(Vec::new())
        }
        fn count_by_status(
            &self,
        ) -> anyhow::Result<std::collections::HashMap<ExecutionStatus, usize>> {
            Ok(Default::default())
        }
    }
    let record = icn_kernel_api::execution::ExecutionRecord::new_pending(
        DECISION_HASH,
        RECEIPT_ID,
        RECEIPT_ID,
        spend_effects(),
    );
    assert!(NoObligationStore.record_obligation(&record).is_err());
}
