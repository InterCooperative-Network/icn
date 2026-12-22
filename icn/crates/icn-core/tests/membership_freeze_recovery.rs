#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Startup recovery of a `FreezeMember` governance effect that was already
//! applied by the same decision before a crash.
//!
//! Crash model: the process died after `MembershipServiceImpl::freeze_member`
//! saved the member (COOP sled DB) and before the executor wrote the terminal
//! execution record (separate execution sled DB). On disk: member Suspended
//! carrying THIS decision's provenance (`gov_decision_receipt_id`,
//! `gov_decision_hash`, `gov_operation=freeze`), execution record `Executing`.
//!
//! The tests build that state through public APIs (the same
//! `FreezeMemberRequest` the kernel membership executor builds, then an
//! `Executing` record) and run the startup recovery scan once per simulated
//! boot. Both DBs are flushed and every handle dropped between boots. No hooks,
//! no sleeps, no timing.
//!
//! Required behaviour:
//! - a freeze already applied by the same decision is recognised as applied
//!   (Confirmed, no retry consumed, no second write);
//! - a member suspended by ANOTHER decision, or suspended without recorded
//!   provenance, is not evidence that this decision executed (genuine refusal);
//! - a freeze that was not applied is applied normally;
//! - repeated restarts do not change the outcome.
//!
//! This file does not show that the daemon can reach the crash state; it
//! constructs it.

use std::path::Path;
use std::sync::Arc;

use icn_coop::{CoopStore, Member, MemberRole, MemberStatus};
use icn_core::services::MembershipServiceImpl;
use icn_core::supervisor::decision_executor::DecisionExecutor;
use icn_core::supervisor::effect_dispatcher::EffectDispatcher;
use icn_core::supervisor::execution_store::SledExecutionStore;
use icn_core::supervisor::governance_executor::KernelGovernanceExecutor;
use icn_identity::{Did, KeyPair};
use icn_kernel_api::effects::{KernelEffect, MembershipEffect};
use icn_kernel_api::execution::{ExecutionRecord, ExecutionStatus, ExecutionStore};
use icn_kernel_api::protocol_params::StubParamStore;
use icn_kernel_api::{FreezeMemberRequest, MembershipService};
use icn_store::{SledStore, Store};
use tempfile::TempDir;

const DOMAIN: &str = "recovery-coop";
const RECEIPT: &str = "gov:recovery-coop:freeze:receipt";
const DECISION_HASH: &str = "freeze-decision-hash";
const OTHER_RECEIPT: &str = "gov:recovery-coop:other-freeze:receipt";
const OTHER_DECISION_HASH: &str = "other-freeze-decision-hash";
const EFFECTIVE_AT: u64 = 1_700_000_000;

type Seen = (ExecutionStatus, u32, Option<String>);

struct Node {
    executor: DecisionExecutor,
    exec_store: Arc<dyn ExecutionStore>,
    exec_db: Arc<SledStore>,
    coop_db: sled::Db,
    coop: Arc<CoopStore>,
    membership: Arc<MembershipServiceImpl>,
}

impl Node {
    /// One "boot": open both sled DBs under `root` and wire the executor the
    /// way the daemon does (membership service -> kernel executor ->
    /// dispatcher -> decision executor over a sled execution store).
    fn boot(root: &Path) -> Self {
        let coop_db = sled::open(root.join("coop")).expect("open coop db");
        let coop = Arc::new(CoopStore::new(Arc::new(coop_db.clone())));
        let membership = Arc::new(MembershipServiceImpl::new(coop.clone()));
        let kernel = KernelGovernanceExecutor::new(Arc::new(StubParamStore))
            .with_membership_service(membership.clone());
        let dispatcher = Arc::new(EffectDispatcher::new(Arc::new(kernel)));
        let exec_db = Arc::new(SledStore::open(root.join("execution")).expect("open exec db"));
        let exec_store: Arc<dyn ExecutionStore> =
            Arc::new(SledExecutionStore::new(exec_db.clone()));
        let executor = DecisionExecutor::new(dispatcher, exec_store.clone());
        Self {
            executor,
            exec_store,
            exec_db,
            coop_db,
            coop,
            membership,
        }
    }

    /// Flush both DBs and drop every handle (end of a boot).
    fn shutdown(self) {
        self.coop_db.flush().expect("flush coop db");
        Store::flush(self.exec_db.as_ref()).expect("flush exec db");
    }

    fn record(&self, decision_hash: &str) -> Seen {
        let r = self
            .exec_store
            .get(decision_hash)
            .expect("read execution record")
            .expect("execution record present");
        (r.status, r.retries, r.error)
    }

    fn seed_member(&self, member: &Did, status: MemberStatus) {
        let mut m = Member::new(member.clone(), DOMAIN.to_string(), MemberRole::Member);
        m.status = status;
        self.coop.save_member(&m).expect("save member");
    }

    /// Apply the freeze exactly as the kernel membership executor builds it.
    fn apply_freeze(&self, member: &Did, receipt: &str, decision_hash: &str) {
        let applied = self
            .membership
            .freeze_member(freeze_request(member, receipt, decision_hash))
            .expect("freeze_member call");
        assert!(
            applied.success,
            "precondition: first application succeeds: {applied:?}"
        );
    }

    fn put_executing(&self, member: &Did, receipt: &str, decision_hash: &str) {
        let mut rec = ExecutionRecord::new_pending(
            decision_hash,
            receipt,
            receipt,
            freeze_effects(member, decision_hash),
        );
        rec.mark_executing();
        self.exec_store.put(&rec).expect("put executing record");
    }
}

fn new_did() -> Did {
    KeyPair::generate().expect("keypair").did().clone()
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime")
}

fn freeze_request(member: &Did, receipt: &str, decision_hash: &str) -> FreezeMemberRequest {
    FreezeMemberRequest {
        entity_id: DOMAIN.to_string(),
        member_did: member.to_string(),
        reason: "recovery".to_string(),
        duration_secs: None,
        decision_receipt_id: receipt.to_string(),
        decision_hash: decision_hash.to_string(),
        effective_at: Some(EFFECTIVE_AT),
    }
}

fn freeze_effects(member: &Did, decision_hash: &str) -> Vec<KernelEffect> {
    vec![KernelEffect::Membership(MembershipEffect::FreezeMember {
        entity_id: DOMAIN.to_string(),
        member_did: member.to_string(),
        reason: "recovery".to_string(),
        duration_secs: None,
        decision_hash: decision_hash.to_string(),
        effective_at: Some(EFFECTIVE_AT),
    })]
}

/// Post-crash disk state: freeze of THIS decision applied, record Executing.
fn crash_after_apply_before_terminal(root: &Path, member: &Did) {
    let node = Node::boot(root);
    node.seed_member(member, MemberStatus::Active);
    node.apply_freeze(member, RECEIPT, DECISION_HASH);
    node.put_executing(member, RECEIPT, DECISION_HASH);
    node.shutdown();
}

/// One boot: open, run the startup recovery scan once, read the record, close.
fn boot_and_recover(root: &Path, decision_hash: &str) -> Seen {
    let rt = runtime();
    let node = Node::boot(root);
    rt.block_on(node.executor.recover_in_flight())
        .expect("recover_in_flight");
    let seen = node.record(decision_hash);
    node.shutdown();
    drop(rt);
    seen
}

fn stored_member(root: &Path, member: &Did) -> Member {
    let node = Node::boot(root);
    let m = node
        .coop
        .get_member(DOMAIN, member)
        .expect("member present");
    node.shutdown();
    m
}

// ------------------------------------------------- applied by this decision

/// One recovery boot over a freeze this decision already applied confirms it
/// without a hard failure, without consuming a retry and without a second
/// write to the member.
#[test]
fn test_recovery_confirms_freeze_already_applied_by_same_decision() {
    let tmp = TempDir::new().expect("tempdir");
    let member = new_did();
    crash_after_apply_before_terminal(tmp.path(), &member);
    let before = stored_member(tmp.path(), &member);

    let (status, retries, err) = boot_and_recover(tmp.path(), DECISION_HASH);
    assert_eq!(
        (status, retries),
        (ExecutionStatus::Confirmed, 0),
        "an applied freeze must be recognised as applied by its own decision \
         (status={status:?}, retries={retries}, error={err:?})"
    );
    let after = stored_member(tmp.path(), &member);
    assert_eq!(after.status, MemberStatus::Suspended);
    assert_eq!(
        after.metadata, before.metadata,
        "recognising the applied freeze must not rewrite the member"
    );
}

/// Repeated restarts after the crash: the first boot confirms, later boots
/// leave the terminal record untouched; no boot is Failed/PermanentlyFailed.
#[test]
fn test_recovery_of_applied_freeze_is_stable_across_repeated_restarts() {
    let tmp = TempDir::new().expect("tempdir");
    let member = new_did();
    crash_after_apply_before_terminal(tmp.path(), &member);

    let trajectory: Vec<Seen> = (0..4)
        .map(|_| boot_and_recover(tmp.path(), DECISION_HASH))
        .collect();
    assert!(
        trajectory
            .iter()
            .all(|(s, r, _)| *s == ExecutionStatus::Confirmed && *r == 0),
        "every boot must see Confirmed with no retry consumed; per-boot \
         (status, retries, error) = {trajectory:?}"
    );
    assert_eq!(
        stored_member(tmp.path(), &member).status,
        MemberStatus::Suspended
    );
}

/// Direct re-dispatch of the same request (what recovery does) reports success
/// with the same state-change hash the first application reported.
#[test]
fn test_freeze_redispatch_by_same_decision_reports_original_state_change() {
    let tmp = TempDir::new().expect("tempdir");
    let member = new_did();
    let node = Node::boot(tmp.path());
    node.seed_member(&member, MemberStatus::Active);
    let first = node
        .membership
        .freeze_member(freeze_request(&member, RECEIPT, DECISION_HASH))
        .expect("first");
    let again = node
        .membership
        .freeze_member(freeze_request(&member, RECEIPT, DECISION_HASH))
        .expect("again");
    node.shutdown();
    assert!(first.success, "{first:?}");
    assert!(again.success, "same-decision re-dispatch: {again:?}");
    assert_eq!(again.state_change_hash, first.state_change_hash);
    assert_eq!(again.expires_at, first.expires_at);
}

// ---------------------------------------------------------------- controls

/// Control: the same Executing record over a NOT-yet-applied freeze confirms
/// on recovery and suspends the member.
#[test]
fn test_recovery_applies_freeze_not_yet_applied() {
    let tmp = TempDir::new().expect("tempdir");
    let member = new_did();
    {
        let node = Node::boot(tmp.path());
        node.seed_member(&member, MemberStatus::Active);
        node.put_executing(&member, RECEIPT, DECISION_HASH);
        node.shutdown();
    }
    let (status, retries, err) = boot_and_recover(tmp.path(), DECISION_HASH);
    assert_eq!(
        (status, retries),
        (ExecutionStatus::Confirmed, 0),
        "fresh freeze should confirm (error={err:?})"
    );
    let m = stored_member(tmp.path(), &member);
    assert_eq!(m.status, MemberStatus::Suspended);
    assert_eq!(
        m.metadata.get("gov_decision_hash").map(String::as_str),
        Some(DECISION_HASH)
    );
}

/// Control: a member already suspended by a DIFFERENT decision is a genuine
/// refusal for this decision, and the other decision's provenance is kept.
#[test]
fn test_recovery_refuses_freeze_when_member_suspended_by_other_decision() {
    let tmp = TempDir::new().expect("tempdir");
    let member = new_did();
    {
        let node = Node::boot(tmp.path());
        node.seed_member(&member, MemberStatus::Active);
        node.apply_freeze(&member, OTHER_RECEIPT, OTHER_DECISION_HASH);
        node.put_executing(&member, RECEIPT, DECISION_HASH);
        node.shutdown();
    }
    let (status, _retries, err) = boot_and_recover(tmp.path(), DECISION_HASH);
    assert_ne!(
        status,
        ExecutionStatus::Confirmed,
        "another decision's freeze must not count as this decision applied (error={err:?})"
    );
    let m = stored_member(tmp.path(), &member);
    assert_eq!(
        m.metadata.get("gov_decision_hash").map(String::as_str),
        Some(OTHER_DECISION_HASH),
        "the other decision's provenance must be kept"
    );
}

/// Control: same receipt id but a different decision hash is not a match
/// (both identifiers must agree).
#[test]
fn test_freeze_redispatch_with_same_receipt_but_other_hash_is_refused() {
    let tmp = TempDir::new().expect("tempdir");
    let member = new_did();
    let node = Node::boot(tmp.path());
    node.seed_member(&member, MemberStatus::Active);
    node.apply_freeze(&member, RECEIPT, DECISION_HASH);
    let other = node
        .membership
        .freeze_member(freeze_request(&member, RECEIPT, OTHER_DECISION_HASH))
        .expect("call");
    node.shutdown();
    assert!(!other.success, "hash mismatch must be refused: {other:?}");
}

/// Control: a Suspended member with no recorded governance provenance (legacy
/// row, or suspended by a non-governance path) is not evidence of execution.
#[test]
fn test_recovery_refuses_freeze_when_member_suspended_without_provenance() {
    let tmp = TempDir::new().expect("tempdir");
    let member = new_did();
    {
        let node = Node::boot(tmp.path());
        node.seed_member(&member, MemberStatus::Suspended);
        node.put_executing(&member, RECEIPT, DECISION_HASH);
        node.shutdown();
    }
    let (status, _retries, err) = boot_and_recover(tmp.path(), DECISION_HASH);
    assert_ne!(
        status,
        ExecutionStatus::Confirmed,
        "a suspension without provenance must not count as applied (error={err:?})"
    );
}

/// Control: an empty decision hash never matches, even against a row that
/// recorded an empty hash.
#[test]
fn test_freeze_redispatch_with_empty_decision_hash_is_refused() {
    let tmp = TempDir::new().expect("tempdir");
    let member = new_did();
    let node = Node::boot(tmp.path());
    node.seed_member(&member, MemberStatus::Active);
    node.apply_freeze(&member, RECEIPT, "");
    let again = node
        .membership
        .freeze_member(freeze_request(&member, RECEIPT, ""))
        .expect("call");
    node.shutdown();
    assert!(
        !again.success,
        "an empty decision hash is not an identity: {again:?}"
    );
}

/// Control: the same decision hash under a different receipt id is not a
/// match (both identifiers must agree).
#[test]
fn test_freeze_redispatch_with_same_hash_but_other_receipt_is_refused() {
    let tmp = TempDir::new().expect("tempdir");
    let member = new_did();
    let node = Node::boot(tmp.path());
    node.seed_member(&member, MemberStatus::Active);
    node.apply_freeze(&member, RECEIPT, DECISION_HASH);
    let other = node
        .membership
        .freeze_member(freeze_request(&member, OTHER_RECEIPT, DECISION_HASH))
        .expect("call");
    node.shutdown();
    assert!(
        !other.success,
        "receipt mismatch must be refused: {other:?}"
    );
}

/// Control: an empty receipt id never matches, even against a row that
/// recorded an empty receipt.
#[test]
fn test_freeze_redispatch_with_empty_receipt_is_refused() {
    let tmp = TempDir::new().expect("tempdir");
    let member = new_did();
    let node = Node::boot(tmp.path());
    node.seed_member(&member, MemberStatus::Active);
    node.apply_freeze(&member, "", DECISION_HASH);
    let again = node
        .membership
        .freeze_member(freeze_request(&member, "", DECISION_HASH))
        .expect("call");
    node.shutdown();
    assert!(
        !again.success,
        "an empty receipt id is not an identity: {again:?}"
    );
}

/// Control: a Suspended member whose provenance names this decision's hash
/// and receipt but a DIFFERENT governance operation (one decision can carry
/// several membership effects) is not evidence that this freeze executed.
#[test]
fn test_freeze_redispatch_refused_when_same_decision_recorded_other_operation() {
    let tmp = TempDir::new().expect("tempdir");
    let member = new_did();
    let node = Node::boot(tmp.path());
    let mut m = Member::new(member.clone(), DOMAIN.to_string(), MemberRole::Member);
    m.status = MemberStatus::Suspended;
    for (k, v) in [
        ("gov_decision_receipt_id", RECEIPT),
        ("gov_decision_hash", DECISION_HASH),
        ("gov_operation", "add"),
    ] {
        m.metadata.insert(k.to_string(), v.to_string());
    }
    node.coop.save_member(&m).expect("save member");
    let again = node
        .membership
        .freeze_member(freeze_request(&member, RECEIPT, DECISION_HASH))
        .expect("call");
    node.shutdown();
    assert!(
        !again.success,
        "another operation of the same decision is not this freeze: {again:?}"
    );
}

/// Historical execution is distinct from current state: a member whose
/// durable provenance records THIS decision's freeze, but whose status has
/// since changed, is recognised as applied by this decision and is not frozen
/// a second time (a later transition must not make recovery repeat the
/// consequence). The state is constructed directly; no current writer is known
/// to produce it, so this pins the rule rather than an observed path.
#[test]
fn test_freeze_redispatch_confirms_own_decision_without_reapplying_after_status_change() {
    let tmp = TempDir::new().expect("tempdir");
    let member = new_did();
    let node = Node::boot(tmp.path());
    let mut m = Member::new(member.clone(), DOMAIN.to_string(), MemberRole::Member);
    m.status = MemberStatus::Active;
    for (k, v) in [
        ("gov_decision_receipt_id", RECEIPT),
        ("gov_decision_hash", DECISION_HASH),
        ("gov_operation", "freeze"),
        ("frozen_at", "1"),
    ] {
        m.metadata.insert(k.to_string(), v.to_string());
    }
    node.coop.save_member(&m).expect("save member");
    let again = node
        .membership
        .freeze_member(freeze_request(&member, RECEIPT, DECISION_HASH))
        .expect("call");
    let after = node.coop.get_member(DOMAIN, &member).expect("member");
    node.shutdown();
    assert!(again.success, "own decision's freeze is applied: {again:?}");
    assert_eq!(
        after.status,
        MemberStatus::Active,
        "recovery must not freeze the member a second time"
    );
    assert_eq!(
        after.metadata.get("frozen_at").map(String::as_str),
        Some("1"),
        "the member row must not be rewritten"
    );
}
