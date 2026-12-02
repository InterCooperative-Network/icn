#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Fail-first probes: the gateway suspension gate on a failed read.
//!
//! The gateway's suspension checker is `CoopManager::is_member_suspended`
//! (wired in `server.rs`), consumed by the proposal submit, open, vote, close
//! and delegation gates. It returns `Result<bool>`; `server.rs` maps `Err` to
//! `SuspensionStanding::Unavailable`, which the governance handlers refuse.
//! It reads the caller's single member record first; a `Suspended` hit
//! answers directly, so an undecodable row belonging to another member cannot
//! unblock it. Any other outcome scans `list_members` for an equal `Did` (a DID
//! has more than one spelling) in the same `coop_id` that is `Suspended`, and
//! `CoopStore::list_members` fails as a whole on any undecodable row, so that
//! scan reports standing unavailable.
//!
//! An unreadable suspension state must never be reported as "not suspended"
//! (`Ok(false)`), and a genuinely suspended member must stay blocked. The
//! handler-level refusal (503) is covered in the governance app's handler
//! tests.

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
    assert!(matches!(
        mgr.is_member_suspended(COOP, &did).await,
        Ok(true)
    ));
}

/// Control: a readable store reports an active member as not suspended
/// (the gate does not over-block on the happy path).
#[tokio::test]
async fn test_suspension_gate_reports_not_suspended_when_member_active() {
    let (db, did) = store_with_member(MemberStatus::Active);
    let mgr = manager_over(db);
    assert!(matches!(
        mgr.is_member_suspended(COOP, &did).await,
        Ok(false)
    ));
}

/// Control: a DID with no member record in the coop is not suspended.
#[tokio::test]
async fn test_suspension_gate_reports_not_suspended_for_non_member() {
    let (db, _did) = store_with_member(MemberStatus::Suspended);
    let mgr = manager_over(db);
    let stranger = new_did();
    assert!(matches!(
        mgr.is_member_suspended(COOP, &stranger).await,
        Ok(false)
    ));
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
    let result = mgr.is_member_suspended(COOP, &did).await;
    assert!(
        result.is_err(),
        "the COOP membership read failed and the suspension gate must report that \
         standing could not be established, got {result:?}"
    );
}

/// Unrelated corrupt row: one undecodable row elsewhere in the coop's member prefix must not
/// turn the gate off for a genuinely Suspended member.
#[tokio::test]
async fn test_suspension_gate_keeps_suspended_member_blocked_when_unrelated_row_is_corrupt() {
    let (db, suspended) = store_with_member(MemberStatus::Suspended);
    insert_undecodable_member_row(&db);
    let mgr = manager_over(db);
    let result = mgr.is_member_suspended(COOP, &suspended).await;
    assert!(
        matches!(result, Ok(true)),
        "a genuinely Suspended member must stay Suspended when an unrelated row in \
         the same coop fails to decode, got {result:?}"
    );
}

/// The member's own record does not decode: standing cannot be established
/// and must not be reported as "not suspended".
#[tokio::test]
async fn test_suspension_gate_reports_unavailable_when_own_row_is_corrupt() {
    let db = sled::Config::new()
        .temporary(true)
        .open()
        .expect("temporary sled db");
    let did = new_did();
    db.insert(
        format!("member:{COOP}:{did}").as_bytes(),
        b"not a versioned member".to_vec(),
    )
    .expect("insert corrupt own row");
    let mgr = manager_over(db);
    let result = mgr.is_member_suspended(COOP, &did).await;
    assert!(
        result.is_err(),
        "an undecodable own member record must not read as not-suspended, got {result:?}"
    );
}

/// Re-spell `did` with the base16 multibase alphabet: a different string that
/// names the same principal.
fn base16_alias(did: &Did) -> Did {
    let bytes = did.identifier_bytes().expect("identifier bytes");
    let alias: Did = format!("did:icn:f{}", hex::encode(bytes))
        .parse()
        .expect("base16 spelling parses");
    assert_ne!(
        alias.as_str(),
        did.as_str(),
        "CONTROL: alias must be a different string"
    );
    assert_eq!(&alias, did, "CONTROL: alias must be the same principal");
    alias
}

/// A member stored under one spelling and queried with an equal `Did` in
/// another spelling: the exact-key read misses, and that miss must not be
/// read as "not suspended".
#[tokio::test]
async fn test_suspension_gate_reports_suspended_when_queried_with_alias_spelling() {
    let (db, stored) = store_with_member(MemberStatus::Suspended);
    let mgr = manager_over(db);
    let alias = base16_alias(&stored);
    let result = mgr.is_member_suspended(COOP, &alias).await;
    assert!(
        matches!(result, Ok(true)),
        "a Suspended member queried under an alias spelling must stay Suspended, got {result:?}"
    );
}

/// Alias query whose fallback list read fails: standing is unavailable, not
/// "not suspended".
#[tokio::test]
async fn test_suspension_gate_reports_unavailable_when_alias_fallback_read_fails() {
    let (db, stored) = store_with_member(MemberStatus::Suspended);
    insert_undecodable_member_row(&db);
    let mgr = manager_over(db);
    let alias = base16_alias(&stored);
    let result = mgr.is_member_suspended(COOP, &alias).await;
    assert!(
        result.is_err(),
        "an alias-spelled query whose fallback list read fails must report unavailable, \
         got {result:?}"
    );
}

/// Control: an Active member queried under an alias spelling is not suspended.
#[tokio::test]
async fn test_suspension_gate_reports_not_suspended_for_active_member_alias() {
    let (db, stored) = store_with_member(MemberStatus::Active);
    let mgr = manager_over(db);
    let alias = base16_alias(&stored);
    assert!(matches!(
        mgr.is_member_suspended(COOP, &alias).await,
        Ok(false)
    ));
}

// ------------------------------------------- duplicate spellings, coop framing

/// One principal, two rows: Suspended under its original spelling and Active
/// under an alias spelling (member adds do no alias check). Queried by the
/// alias, the exact-key hit is the Active row; the Suspended row under the
/// other spelling must still make the principal suspended.
#[tokio::test]
async fn test_suspension_gate_reports_suspended_when_alias_row_is_active_but_original_suspended() {
    let (db, stored) = store_with_member(MemberStatus::Suspended);
    let alias = base16_alias(&stored);
    let store = CoopStore::new(Arc::new(db.clone()));
    let mut alias_row = Member::new(alias.clone(), COOP.to_string(), MemberRole::Member);
    alias_row.status = MemberStatus::Active;
    store.save_member(&alias_row).expect("save alias row");
    assert!(
        store.get_member(COOP, &alias).is_ok(),
        "CONTROL: the alias spelling has its own exact-key row"
    );
    let mgr = manager_over(db);
    let result = mgr.is_member_suspended(COOP, &alias).await;
    assert!(
        matches!(result, Ok(true)),
        "a principal with a Suspended row under any spelling must read as suspended, \
         got {result:?}"
    );
}

/// The member-row prefix `member:{coop}:` also matches rows of a coop whose
/// id extends it with a colon. A Suspended row in coop `{COOP}:sub` must not
/// make the same principal suspended in `COOP`.
#[tokio::test]
async fn test_suspension_gate_ignores_suspended_row_of_colon_extended_coop() {
    let db = sled::Config::new()
        .temporary(true)
        .open()
        .expect("temporary sled db");
    let store = CoopStore::new(Arc::new(db.clone()));
    let did = new_did();
    let other_coop = format!("{COOP}:sub");
    let mut member = Member::new(did.clone(), other_coop.clone(), MemberRole::Member);
    member.status = MemberStatus::Suspended;
    store.save_member(&member).expect("save member");
    assert_eq!(
        store.list_members(COOP).expect("list").len(),
        1,
        "CONTROL: the {COOP} prefix scan sees the {other_coop} row"
    );
    let mgr = manager_over(db);
    let result = mgr.is_member_suspended(COOP, &did).await;
    assert!(
        matches!(result, Ok(false)),
        "a suspension in coop {other_coop} must not read as a suspension in {COOP}, \
         got {result:?}"
    );
}
