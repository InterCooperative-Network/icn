#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Fail-first probes: the gateway suspension gate on a failed read.
//!
//! The gateway's suspension checker is `CoopManager::is_member_suspended`
//! (wired in `server.rs`), consumed by the proposal submit, open, vote and
//! delegation gates. It returns `bool` and maps every COOP read error to
//! `false` ("not suspended"). `CoopStore::list_members` fails as a whole when
//! any single row under `member:{coop}:` does not decode.
//!
//! These tests assert the fail-closed contract with the current signature: an
//! unreadable suspension state must not be reported as "not suspended", and a
//! genuinely suspended member must stay blocked. On the current code the two
//! `..._when_read_fails` / `..._when_unrelated_row_is_corrupt` tests are
//! expected to FAIL; that failure is the observation. The controls must pass.
//!
//! If a fix changes the signature (e.g. `Result<bool>` or a tri-state), these
//! assertions become "is not Ok(false)" plus a handler-level refusal test.

use std::sync::Arc;

use icn_coop::{CoopActor, CoopHandle, CoopStore, Member, MemberRole, MemberStatus};
use icn_gateway::coop::CoopManager;
use icn_identity::{Did, KeyPair};

const COOP: &str = "gate-coop";

fn new_did() -> Did {
    KeyPair::generate().expect("keypair").did().clone()
}

/// A temporary COOP sled DB holding one member of `COOP` with `status`.
fn store_with_member(status: MemberStatus) -> (sled::Db, Did) {
    let db = sled::Config::new()
        .temporary(true)
        .open()
        .expect("temporary sled db");
    let store = CoopStore::new(Arc::new(db.clone()));
    let did = new_did();
    let mut member = Member::new(did.clone(), COOP.to_string(), MemberRole::Member);
    member.status = status;
    store.save_member(&member).expect("save member");
    (db, did)
}

fn manager_over(db: sled::Db) -> CoopManager {
    let tx = CoopActor::spawn(CoopStore::new(Arc::new(db)), None);
    CoopManager::with_handle(CoopHandle::new(tx))
}

fn insert_undecodable_member_row(db: &sled::Db) {
    db.insert(
        format!("member:{COOP}:zz-corrupt").as_bytes(),
        b"not a versioned member".to_vec(),
    )
    .expect("insert corrupt row");
}

// ---------------------------------------------------------------- controls

/// Control: a readable store reports a suspended member as suspended.
#[tokio::test]
async fn test_suspension_gate_reports_suspended_when_store_readable() {
    let (db, did) = store_with_member(MemberStatus::Suspended);
    let mgr = manager_over(db);
    assert!(mgr.is_member_suspended(COOP, &did).await);
}

/// Control: a readable store reports an active member as not suspended
/// (the gate does not over-block on the happy path).
#[tokio::test]
async fn test_suspension_gate_reports_not_suspended_when_member_active() {
    let (db, did) = store_with_member(MemberStatus::Active);
    let mgr = manager_over(db);
    assert!(!mgr.is_member_suspended(COOP, &did).await);
}

/// Mechanism control: one undecodable row under the coop prefix makes the
/// whole `list_members` read fail (the precondition of the corrupt-row probe).
#[tokio::test]
async fn test_coop_list_members_fails_when_one_member_row_undecodable() {
    let (db, _did) = store_with_member(MemberStatus::Suspended);
    insert_undecodable_member_row(&db);
    let tx = CoopActor::spawn(CoopStore::new(Arc::new(db)), None);
    let handle = CoopHandle::new(tx);
    let result = handle.list_members(COOP.to_string()).await;
    assert!(
        result.is_err(),
        "precondition: expected list_members to fail on an undecodable row, got {result:?}"
    );
}

// ------------------------------------------------------- fail-first probes

/// Read failure: the COOP actor is gone (channel closed), so `list_members`
/// returns "Actor disconnected". The gate must not answer "not suspended".
#[tokio::test]
async fn test_suspension_gate_does_not_report_not_suspended_when_read_fails() {
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    drop(rx);
    let mgr = CoopManager::with_handle(CoopHandle::new(tx));
    let did = new_did();
    assert!(
        mgr.is_member_suspended(COOP, &did).await,
        "OBSERVED: the COOP membership read failed and the suspension gate answered \
         'not suspended'; every governance gate consuming it admits the caller"
    );
}

/// Unrelated corrupt row: one undecodable row elsewhere in the coop's member prefix must not
/// turn the gate off for a genuinely Suspended member.
#[tokio::test]
async fn test_suspension_gate_keeps_suspended_member_blocked_when_unrelated_row_is_corrupt() {
    let (db, suspended) = store_with_member(MemberStatus::Suspended);
    insert_undecodable_member_row(&db);
    let mgr = manager_over(db);
    assert!(
        mgr.is_member_suspended(COOP, &suspended).await,
        "OBSERVED: a genuinely Suspended member is reported not-suspended because an \
         unrelated row in the same coop failed to decode"
    );
}
