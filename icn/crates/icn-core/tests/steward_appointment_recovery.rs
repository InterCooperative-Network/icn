#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Startup recovery of an `ApproveSteward` governance effect that was already
//! applied by the same decision before a crash.
//!
//! Crash model: the process died after the SDIS service registered the steward
//! in commons and before the executor wrote the terminal execution record. On
//! disk: a steward whose `governance_approval` is THIS decision's proposal
//! receipt id, execution record `Executing`.
//!
//! The tests build that state through public APIs (the same
//! `AppointStewardRequest` the kernel SDIS executor builds, then an `Executing`
//! record) and run the startup recovery scan once per simulated boot. The
//! execution store is reopened from disk on every boot; the commons handle is
//! shared across boots, standing in for durable commons state (commons
//! durability itself is not under test here). No hooks, no sleeps, no timing.
//!
//! Required behaviour:
//! - an appointment already applied by the same decision is recognised as
//!   applied (Confirmed, no retry consumed, no second steward);
//! - a steward appointed by ANOTHER decision is not evidence that this
//!   decision executed (genuine refusal);
//! - an appointment that was not applied is applied normally;
//! - repeated restarts do not change the outcome.

use std::path::Path;
use std::sync::Arc;

use icn_commons::CommonsHandle;
use icn_core::services::SdisServiceImpl;
use icn_core::supervisor::decision_executor::DecisionExecutor;
use icn_core::supervisor::effect_dispatcher::EffectDispatcher;
use icn_core::supervisor::execution_store::SledExecutionStore;
use icn_core::supervisor::governance_executor::KernelGovernanceExecutor;
use icn_identity::{Did, KeyPair};
use icn_kernel_api::effects::{KernelEffect, SdisEffect};
use icn_kernel_api::execution::{ExecutionRecord, ExecutionStatus, ExecutionStore};
use icn_kernel_api::protocol_params::StubParamStore;
use icn_kernel_api::{AppointStewardRequest, SdisService};
use icn_store::{SledStore, Store};
use tempfile::TempDir;

const PROPOSAL: &str = "gov:recovery-domain:prop-appoint:receipt";
const DECISION_HASH: &str = "appoint-decision-hash";
const OTHER_PROPOSAL: &str = "gov:recovery-domain:prop-other:receipt";
const TERM_SECS: i64 = 86_400 * 365;
const BOND: i64 = 1_000;

type Seen = (ExecutionStatus, u32, Option<String>);

struct Boot {
    executor: DecisionExecutor,
    exec_store: Arc<dyn ExecutionStore>,
    exec_db: Arc<SledStore>,
}

impl Boot {
    /// Wire the executor the way the daemon does (SDIS service -> kernel
    /// executor -> dispatcher -> decision executor over a sled execution
    /// store reopened from `root`).
    fn open(root: &Path, commons: &Arc<CommonsHandle>) -> Self {
        let sdis = Arc::new(SdisServiceImpl::new(commons.clone()));
        let kernel =
            KernelGovernanceExecutor::new(Arc::new(StubParamStore)).with_sdis_service(sdis);
        let dispatcher = Arc::new(EffectDispatcher::new(Arc::new(kernel)));
        let exec_db = Arc::new(SledStore::open(root.join("execution")).expect("open exec db"));
        let exec_store: Arc<dyn ExecutionStore> =
            Arc::new(SledExecutionStore::new(exec_db.clone()));
        let executor = DecisionExecutor::new(dispatcher, exec_store.clone());
        Self {
            executor,
            exec_store,
            exec_db,
        }
    }

    fn shutdown(self) {
        Store::flush(self.exec_db.as_ref()).expect("flush exec db");
    }

    fn record(&self) -> Seen {
        let r = self
            .exec_store
            .get(DECISION_HASH)
            .expect("read execution record")
            .expect("execution record present");
        (r.status, r.retries, r.error)
    }

    fn put_executing(&self, steward: &Did, proposal: &str) {
        let mut rec = ExecutionRecord::new_pending(
            DECISION_HASH,
            proposal,
            proposal,
            appoint_effects(steward, proposal),
        );
        rec.mark_executing();
        self.exec_store.put(&rec).expect("put executing record");
    }
}

fn new_did() -> Did {
    KeyPair::generate().expect("keypair").did().clone()
}

async fn strong_holder(commons: &CommonsHandle, holder: &Did) {
    let sponsor = new_did();
    let anchor = commons
        .create_anchor_from_enrollment(holder, Some(&sponsor))
        .await
        .expect("create anchor");
    commons
        .get_or_create_holder(&anchor.id_hex(), holder, None)
        .await
        .expect("create holder");
}

fn appoint_request(steward: &Did, proposal: &str, jurisdiction: &str) -> AppointStewardRequest {
    AppointStewardRequest {
        steward_did: steward.to_string(),
        jurisdiction_id: jurisdiction.to_string(),
        term_length_seconds: TERM_SECS,
        bond_amount: BOND,
        region: None,
        proposal_id: proposal.to_string(),
    }
}

fn appoint_effects(steward: &Did, proposal: &str) -> Vec<KernelEffect> {
    vec![KernelEffect::Sdis(SdisEffect::ApproveSteward {
        steward_did: steward.to_string(),
        jurisdiction_id: String::new(),
        term_length_seconds: TERM_SECS,
        bond_amount: BOND,
        region: None,
        proposal_id: proposal.to_string(),
        capabilities_hash: String::new(),
    })]
}

/// Apply the appointment exactly as the kernel SDIS executor builds it.
fn apply(commons: &Arc<CommonsHandle>, steward: &Did, proposal: &str) {
    let r = SdisServiceImpl::new(commons.clone())
        .appoint_steward(appoint_request(steward, proposal, ""))
        .expect("appoint_steward call");
    assert!(r.success, "precondition: first appointment succeeds: {r:?}");
}

async fn boot_and_recover(root: &Path, commons: &Arc<CommonsHandle>) -> Seen {
    let boot = Boot::open(root, commons);
    boot.executor
        .recover_in_flight()
        .await
        .expect("recover_in_flight");
    let seen = boot.record();
    boot.shutdown();
    seen
}

async fn steward_approval(commons: &CommonsHandle, steward: &Did) -> String {
    commons
        .get_steward_by_did(steward)
        .await
        .expect("read steward")
        .expect("steward present")
        .governance_approval
}

// ------------------------------------------------- applied by this decision

/// One recovery boot over an appointment this decision already applied
/// confirms it without a hard failure, a retry, or a second registration.
#[tokio::test(flavor = "multi_thread")]
async fn test_recovery_confirms_appointment_already_applied_by_same_decision() {
    let tmp = TempDir::new().expect("tempdir");
    let commons = Arc::new(CommonsHandle::new_in_memory());
    let steward = new_did();
    strong_holder(&commons, &steward).await;
    apply(&commons, &steward, PROPOSAL);
    let before = commons
        .get_steward_by_did(&steward)
        .await
        .unwrap()
        .expect("steward");
    {
        let b = Boot::open(tmp.path(), &commons);
        b.put_executing(&steward, PROPOSAL);
        b.shutdown();
    }

    let (status, retries, err) = boot_and_recover(tmp.path(), &commons).await;
    assert_eq!(
        (status, retries),
        (ExecutionStatus::Confirmed, 0),
        "an applied appointment must be recognised as applied by its own decision \
         (status={status:?}, retries={retries}, error={err:?})"
    );
    let after = commons
        .get_steward_by_did(&steward)
        .await
        .unwrap()
        .expect("steward");
    assert_eq!(after.id(), before.id(), "no second steward registered");
    assert_eq!(after.term_start, before.term_start, "steward not rewritten");
}

/// Repeated restarts: every boot sees Confirmed with no retry consumed.
#[tokio::test(flavor = "multi_thread")]
async fn test_recovery_of_applied_appointment_is_stable_across_repeated_restarts() {
    let tmp = TempDir::new().expect("tempdir");
    let commons = Arc::new(CommonsHandle::new_in_memory());
    let steward = new_did();
    strong_holder(&commons, &steward).await;
    apply(&commons, &steward, PROPOSAL);
    {
        let b = Boot::open(tmp.path(), &commons);
        b.put_executing(&steward, PROPOSAL);
        b.shutdown();
    }
    let mut trajectory = Vec::new();
    for _ in 0..4 {
        trajectory.push(boot_and_recover(tmp.path(), &commons).await);
    }
    assert!(
        trajectory
            .iter()
            .all(|(s, r, _)| *s == ExecutionStatus::Confirmed && *r == 0),
        "every boot must see Confirmed with no retry consumed; per-boot \
         (status, retries, error) = {trajectory:?}"
    );
}

/// Direct re-dispatch of the same request (what recovery does) reports success
/// with the original state-change hash and steward handle.
#[tokio::test(flavor = "multi_thread")]
async fn test_appointment_redispatch_by_same_decision_reports_original_outcome() {
    let commons = Arc::new(CommonsHandle::new_in_memory());
    let steward = new_did();
    strong_holder(&commons, &steward).await;
    let svc = SdisServiceImpl::new(commons.clone());
    let first = svc
        .appoint_steward(appoint_request(&steward, PROPOSAL, ""))
        .expect("first");
    let again = svc
        .appoint_steward(appoint_request(&steward, PROPOSAL, ""))
        .expect("again");
    assert!(first.success, "{first:?}");
    assert!(again.success, "same-decision re-dispatch: {again:?}");
    assert_eq!(again.state_change_hash, first.state_change_hash);
    assert_eq!(again.receipt_ref, first.receipt_ref);
}

// ---------------------------------------------------------------- controls

/// Control: the same Executing record over an appointment NOT yet applied
/// registers the steward on recovery.
#[tokio::test(flavor = "multi_thread")]
async fn test_recovery_applies_appointment_not_yet_applied() {
    let tmp = TempDir::new().expect("tempdir");
    let commons = Arc::new(CommonsHandle::new_in_memory());
    let steward = new_did();
    strong_holder(&commons, &steward).await;
    {
        let b = Boot::open(tmp.path(), &commons);
        b.put_executing(&steward, PROPOSAL);
        b.shutdown();
    }
    let (status, retries, err) = boot_and_recover(tmp.path(), &commons).await;
    assert_eq!(
        (status, retries),
        (ExecutionStatus::Confirmed, 0),
        "fresh appointment should confirm (error={err:?})"
    );
    assert_eq!(steward_approval(&commons, &steward).await, PROPOSAL);
}

/// Control: a steward appointed by a DIFFERENT decision is a genuine refusal
/// for this decision, and the existing record is kept.
#[tokio::test(flavor = "multi_thread")]
async fn test_recovery_refuses_appointment_when_steward_appointed_by_other_decision() {
    let tmp = TempDir::new().expect("tempdir");
    let commons = Arc::new(CommonsHandle::new_in_memory());
    let steward = new_did();
    strong_holder(&commons, &steward).await;
    apply(&commons, &steward, OTHER_PROPOSAL);
    {
        let b = Boot::open(tmp.path(), &commons);
        b.put_executing(&steward, PROPOSAL);
        b.shutdown();
    }
    let (status, _retries, err) = boot_and_recover(tmp.path(), &commons).await;
    assert_ne!(
        status,
        ExecutionStatus::Confirmed,
        "another decision's appointment must not count as this decision applied \
         (error={err:?})"
    );
    assert_eq!(steward_approval(&commons, &steward).await, OTHER_PROPOSAL);
}

/// Control: the same proposal id with a different jurisdiction is not a match.
#[tokio::test(flavor = "multi_thread")]
async fn test_appointment_redispatch_with_other_jurisdiction_is_refused() {
    let commons = Arc::new(CommonsHandle::new_in_memory());
    let steward = new_did();
    strong_holder(&commons, &steward).await;
    apply(&commons, &steward, PROPOSAL);
    let other = SdisServiceImpl::new(commons.clone())
        .appoint_steward(appoint_request(&steward, PROPOSAL, "other-domain"))
        .expect("call");
    assert!(
        !other.success,
        "jurisdiction mismatch must be refused: {other:?}"
    );
}

/// Control: an empty proposal id is never an identity, even against a steward
/// that recorded an empty approval.
#[tokio::test(flavor = "multi_thread")]
async fn test_appointment_redispatch_with_empty_proposal_id_is_refused() {
    let commons = Arc::new(CommonsHandle::new_in_memory());
    let steward = new_did();
    strong_holder(&commons, &steward).await;
    apply(&commons, &steward, "");
    let again = SdisServiceImpl::new(commons.clone())
        .appoint_steward(appoint_request(&steward, "", ""))
        .expect("call");
    assert!(
        !again.success,
        "an empty proposal id is not an identity: {again:?}"
    );
}

/// Historical execution is distinct from current state: after this decision's
/// appointment, another decision revokes the steward. Re-dispatching the
/// appointment confirms it without registering or reactivating anything.
#[tokio::test(flavor = "multi_thread")]
async fn test_appointment_redispatch_after_later_revocation_confirms_without_reactivating() {
    let commons = Arc::new(CommonsHandle::new_in_memory());
    let steward = new_did();
    strong_holder(&commons, &steward).await;
    apply(&commons, &steward, PROPOSAL);
    let id = commons
        .get_steward_by_did(&steward)
        .await
        .unwrap()
        .expect("steward")
        .id()
        .to_hex();
    commons
        .revoke_steward(&id, "later decision".to_string(), vec![])
        .await
        .expect("revoke");
    let again = SdisServiceImpl::new(commons.clone())
        .appoint_steward(appoint_request(&steward, PROPOSAL, ""))
        .expect("call");
    assert!(
        again.success,
        "own decision's appointment is applied: {again:?}"
    );
    let after = commons
        .get_steward_by_did(&steward)
        .await
        .unwrap()
        .expect("steward");
    assert!(
        !after.is_active(),
        "recovery must not reactivate a steward revoked later: {:?}",
        after.status
    );
}

/// Control: a steward record carrying this decision's approval but held by a
/// DIFFERENT holder was not created by this decision's appointment (the
/// governed path registers the steward as its own holder).
#[tokio::test(flavor = "multi_thread")]
async fn test_appointment_redispatch_refused_when_record_has_other_holder() {
    let commons = Arc::new(CommonsHandle::new_in_memory());
    let steward = new_did();
    let other_holder = new_did();
    strong_holder(&commons, &steward).await;
    let record = icn_governance::steward::StewardRecord::new(
        steward.clone(),
        other_holder,
        1,
        2,
        BOND as u64,
        PROPOSAL.to_string(),
    );
    commons.store_steward(record).await.expect("store");
    let again = SdisServiceImpl::new(commons.clone())
        .appoint_steward(appoint_request(&steward, PROPOSAL, ""))
        .expect("call");
    assert!(
        !again.success,
        "a record held by another holder is not this decision's appointment: {again:?}"
    );
}
