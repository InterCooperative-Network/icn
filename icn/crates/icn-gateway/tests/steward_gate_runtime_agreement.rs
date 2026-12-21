//! The N2-A startup gate accepts the `commons/stewards/by_did/` state that the
//! live steward-registration path writes, and still refuses the alias state.
//!
//! Observed at runtime: after one steward was registered through
//! `CommonsHandle::register_steward` — the seam `POST /v1/steward` and governed
//! steward appointment both reach — `icnd` refused to restart with
//! `UNCOVERED … shape commons/stewards/by_did/<did>`. Any node holding a
//! steward record could not start.
//!
//! Both halves run against one real `commons.sled` at the data-directory level,
//! where `icn_core::supervisor::lifecycle` and `icn_gateway::server` open it, so
//! the gate reads exactly the bytes Commons wrote.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use icn_commons::store::{CommonsStoreBackend, SledCommonsStore, STEWARD_BY_DID_PREFIX};
use icn_commons::CommonsHandle;
use icn_governance::{Charter, DisputePolicy, GovernanceConfig, MembershipPolicy, OrgType};
use icn_identity::{Did, POPLevel};
use icn_store::n2a_startup_gate::{enforce, GateRefusal, Verdict};

fn principal_bytes(seed: u8) -> [u8; 32] {
    ed25519_dalek::SigningKey::from_bytes(&[seed; 32])
        .verifying_key()
        .to_bytes()
}

/// One principal, spelled base58btc — what `Did::from_public_key` produces.
fn spelling_a(seed: u8) -> Did {
    Did::from_public_key(&ed25519_dalek::SigningKey::from_bytes(&[seed; 32]).verifying_key())
}

/// The same principal, spelled base16-lower. A different string, one identity.
fn spelling_b(seed: u8) -> Did {
    format!("did:icn:f{}", hex::encode(principal_bytes(seed)))
        .parse()
        .unwrap()
}

fn commons_path(data_dir: &Path) -> PathBuf {
    data_dir.join("commons.sled")
}

fn steward_index_rows(data_dir: &Path) -> Vec<(Vec<u8>, Vec<u8>)> {
    let store = SledCommonsStore::open(commons_path(data_dir)).unwrap();
    let rows = store.scan(STEWARD_BY_DID_PREFIX).unwrap();
    drop(store);
    rows
}

fn blocker_lines(
    refusal: Result<icn_store::n2a_startup_gate::GateReceipt, GateRefusal>,
) -> Vec<String> {
    match refusal {
        Err(GateRefusal::Blocked { receipt, .. }) => receipt
            .stores
            .iter()
            .flat_map(|s| s.blocking.iter().map(|b| b.describe()))
            .collect(),
        other => panic!("expected the start to be blocked, got {other:?}"),
    }
}

#[tokio::test]
async fn a_steward_registered_through_the_live_seam_is_a_store_the_gate_opens() {
    let dir = tempfile::tempdir().unwrap();
    let member = spelling_a(70);
    let voucher = spelling_a(71);
    let domain = "coop:steward-gate".to_string();

    // --- Runtime: the real registration path, end to end. -------------------
    {
        let handle = CommonsHandle::with_sled_path(commons_path(dir.path())).unwrap();
        handle
            .store_charter(Charter::new(
                OrgType::Cooperative,
                domain.clone(),
                "Steward gate coop".to_string(),
                GovernanceConfig::cooperative_default(),
                MembershipPolicy::default(),
                DisputePolicy::default(),
            ))
            .await
            .unwrap();
        let anchor = handle
            .create_anchor_from_enrollment(&member, Some(&voucher))
            .await
            .unwrap();
        assert_eq!(anchor.pop_level(), Some(POPLevel::Strong));
        let holder = handle
            .create_holder_from_anchor(&hex::encode(anchor.id()), &member)
            .await
            .unwrap();
        assert_eq!(holder.personhood_level, POPLevel::Strong);

        let steward = handle
            .register_steward(
                &member,
                &member,
                365,
                1000,
                "governance-proposal-steward-gate".to_string(),
                Some(domain.clone()),
                vec!["enrollment".to_string()],
            )
            .await
            .expect("a Strong, active holder registers as steward");
        assert!(steward.is_active());
        handle.flush().await.unwrap();
    }

    let rows = steward_index_rows(dir.path());
    assert_eq!(rows.len(), 1, "registration wrote exactly one index row");
    let mut expected_key = STEWARD_BY_DID_PREFIX.to_vec();
    expected_key.extend_from_slice(member.to_string().as_bytes());
    assert_eq!(
        rows[0].0, expected_key,
        "the index key is the prefix plus the holder spelling and nothing else"
    );

    // --- Gate: the state the live seam produced is one a restart accepts. ---
    let receipt = enforce(dir.path(), SystemTime::now())
        .expect("a store the steward-registration seam wrote is a store the gate opens");
    assert_eq!(receipt.verdict, Verdict::Clear);

    // And the gate changed nothing: the steward is still found by its holder.
    {
        let handle = CommonsHandle::with_sled_path(commons_path(dir.path())).unwrap();
        assert!(
            handle.get_steward_by_did(&member).await.unwrap().is_some(),
            "the steward survives the gate and the restart"
        );
    }

    // --- The alias state, planted below the seam. --------------------------
    // A second index row for the same principal under another spelling,
    // naming a second steward id. No domain rule chooses a survivor.
    {
        let store = SledCommonsStore::open(commons_path(dir.path())).unwrap();
        let mut key = STEWARD_BY_DID_PREFIX.to_vec();
        key.extend_from_slice(spelling_b(70).to_string().as_bytes());
        store.put(&key, hex::encode([9u8; 32]).as_bytes()).unwrap();
        store.flush().unwrap();
    }

    let blockers = blocker_lines(enforce(dir.path(), SystemTime::now()));
    assert!(
        blockers
            .iter()
            .any(|b| b.contains("icn-commons/steward_by_did") && b.contains("FAIL-CLOSED")),
        "{blockers:?}"
    );
    assert_eq!(
        steward_index_rows(dir.path()).len(),
        2,
        "the refusal repaired nothing — no survivor is chosen"
    );
}

/// Register a Strong, active holder for `member` through the live enrollment
/// path, vouched by `voucher`.
async fn enroll_strong_holder(handle: &CommonsHandle, member: &Did, voucher: &Did) {
    let anchor = handle
        .create_anchor_from_enrollment(member, Some(voucher))
        .await
        .unwrap();
    assert_eq!(anchor.pop_level(), Some(POPLevel::Strong));
    handle
        .create_holder_from_anchor(&hex::encode(anchor.id()), member)
        .await
        .unwrap();
}

/// Write-side integrity: legitimate stewards — including a holder whose
/// steward DID differs from its holder DID — register and transition, the
/// writes that would split or re-point the index are refused *at write time*,
/// and the store those seams leave behind is one the N2-A gate still opens.
///
/// Before the write-side guard both refused writes succeeded: the second
/// registration silently re-pointed the holder's row (orphaning the first
/// steward), and the alias write produced a store the next start refused.
#[tokio::test]
async fn refused_steward_writes_leave_a_store_the_gate_still_opens() {
    let dir = tempfile::tempdir().unwrap();
    let m1 = spelling_a(72);
    let m2 = spelling_a(74);
    let m2_operational = spelling_a(76);

    let (id1, id2) = {
        let handle = CommonsHandle::with_sled_path(commons_path(dir.path())).unwrap();
        enroll_strong_holder(&handle, &m1, &spelling_a(73)).await;
        enroll_strong_holder(&handle, &m2, &spelling_a(75)).await;

        let s1 = handle
            .register_steward(&m1, &m1, 365, 1000, "p-1".to_string(), None, vec![])
            .await
            .expect("INVARIANT distinct-principals-independent: m1 registers");
        let s2 = handle
            .register_steward(
                &m2,
                &m2_operational,
                365,
                1000,
                "p-2".to_string(),
                None,
                vec![],
            )
            .await
            .expect("INVARIANT distinct-principals-independent: m2 registers a split steward DID");
        let (id1, id2) = (s1.steward_id.to_hex(), s2.steward_id.to_hex());

        handle
            .suspend_steward(&id1, "review".to_string())
            .await
            .unwrap();
        handle.reinstate_steward(&id1).await.unwrap();
        handle.record_steward_attestation(&id2).await.unwrap();

        // Defect 2: a second steward for a holder that already is one.
        handle
            .register_steward(
                &m1,
                &spelling_a(77),
                365,
                1000,
                "p-3".to_string(),
                None,
                vec![],
            )
            .await
            .expect_err(
                "INVARIANT registration-lookup-by-holder: m1 is already a steward under its \
                 holder principal",
            );

        // Defect 1: an alias spelling of m1 at the writer seam.
        let alias = spelling_b(72);
        let mut forged = s1.clone();
        forged.steward_did = alias.clone();
        forged.holder_did = alias.clone();
        forged.steward_id = icn_governance::StewardId::from_did(&alias);
        handle.store_steward(forged).await.expect_err(
            "INVARIANT one-principal-one-steward-row: an alias spelling is refused at write time",
        );
        handle.flush().await.unwrap();
        (id1, id2)
    };

    let mut rows: Vec<(Vec<u8>, Vec<u8>)> = steward_index_rows(dir.path());
    rows.sort();
    let row = |did: &Did, id: &str| {
        let mut key = STEWARD_BY_DID_PREFIX.to_vec();
        key.extend_from_slice(did.to_string().as_bytes());
        (key, id.as_bytes().to_vec())
    };
    let mut expected = vec![row(&m1, &id1), row(&m2, &id2)];
    expected.sort();
    assert_eq!(
        rows, expected,
        "INVARIANT refusal-writes-nothing: one row per principal, each naming its own steward"
    );

    let receipt = enforce(dir.path(), SystemTime::now())
        .expect("INVARIANT write-side-agrees-with-startup-gate: the store restarts");
    assert_eq!(receipt.verdict, Verdict::Clear);

    let handle = CommonsHandle::with_sled_path(commons_path(dir.path())).unwrap();
    assert_eq!(
        handle
            .get_steward_by_did(&m1)
            .await
            .unwrap()
            .unwrap()
            .steward_id
            .to_hex(),
        id1,
        "m1's steward survives the restart, not orphaned"
    );
    assert_eq!(
        handle
            .get_steward_by_did(&m2)
            .await
            .unwrap()
            .unwrap()
            .steward_did,
        m2_operational,
        "the holder/steward DID split is preserved across restart"
    );
}

/// Revocation safety (option 2): a store written before the write-side
/// guard can hold an orphaned steward (its holder's row names a later steward)
/// and an unindexed one (crash between the primary and index puts). Revoking
/// either through the live seam succeeds as a record-only write, creates or
/// moves no index row, and leaves a store the N2-A gate still opens.
#[tokio::test]
async fn revoking_pre_guard_orphaned_and_unindexed_stewards_keeps_the_gate_clear() {
    let dir = tempfile::tempdir().unwrap();
    let m1 = spelling_a(78);

    let orphan = {
        let handle = CommonsHandle::with_sled_path(commons_path(dir.path())).unwrap();
        enroll_strong_holder(&handle, &m1, &spelling_a(79)).await;
        let s = handle
            .register_steward(&m1, &m1, 365, 1000, "p-1".to_string(), None, vec![])
            .await
            .unwrap();
        handle.flush().await.unwrap();
        s
    };

    // Plant the pre-guard state below the seam.
    let later = icn_governance::StewardRecord::new(
        spelling_a(81),
        m1.clone(),
        1_000,
        2_000_000_000,
        1000,
        "p-legacy".to_string(),
    );
    let unindexed = icn_governance::StewardRecord::new(
        spelling_a(82),
        spelling_a(83),
        1_000,
        2_000_000_000,
        1000,
        "p-crash".to_string(),
    );
    let index_key = {
        let mut k = STEWARD_BY_DID_PREFIX.to_vec();
        k.extend_from_slice(m1.to_string().as_bytes());
        k
    };
    {
        let store = SledCommonsStore::open(commons_path(dir.path())).unwrap();
        for rec in [&later, &unindexed] {
            let mut k = icn_commons::store::STEWARD_PREFIX.to_vec();
            k.extend_from_slice(rec.steward_id.to_hex().as_bytes());
            store.put(&k, &serde_json::to_vec(rec).unwrap()).unwrap();
        }
        store
            .put(&index_key, later.steward_id.to_hex().as_bytes())
            .unwrap();
        store.flush().unwrap();
    }
    let rows_before = steward_index_rows(dir.path());
    assert_eq!(rows_before.len(), 1);

    {
        let handle = CommonsHandle::with_sled_path(commons_path(dir.path())).unwrap();
        handle
            .suspend_steward(&orphan.steward_id.to_hex(), "review".to_string())
            .await
            .expect("INVARIANT revocation-safe: an orphaned steward can be suspended");
        // A real authority increase (Suspended -> Active), so the refusal comes
        // from the increase rule, not from a no-op.
        handle
            .reinstate_steward(&orphan.steward_id.to_hex())
            .await
            .expect_err("INVARIANT authority-increasing-refused: no reinstate of an orphan");
        assert!(
            matches!(
                handle
                    .get_steward(&orphan.steward_id.to_hex())
                    .await
                    .unwrap()
                    .unwrap()
                    .status,
                icn_governance::StewardStatus::Suspended { .. }
            ),
            "the refused reinstate left the orphan Suspended"
        );
        handle
            .revoke_steward(&orphan.steward_id.to_hex(), "cause".to_string(), vec![])
            .await
            .expect("INVARIANT revocation-safe: an orphaned steward can be revoked");
        handle
            .revoke_steward(&unindexed.steward_id.to_hex(), "cause".to_string(), vec![])
            .await
            .expect("INVARIANT revocation-safe: an unindexed steward can be revoked");
        handle.flush().await.unwrap();
    }

    assert_eq!(
        steward_index_rows(dir.path()),
        rows_before,
        "INVARIANT record-only: no index row created, moved or rewritten"
    );
    let receipt = enforce(dir.path(), SystemTime::now())
        .expect("INVARIANT write-side-agrees-with-startup-gate: the store restarts");
    assert_eq!(receipt.verdict, Verdict::Clear);

    let handle = CommonsHandle::with_sled_path(commons_path(dir.path())).unwrap();
    assert!(
        !handle
            .get_steward(&orphan.steward_id.to_hex())
            .await
            .unwrap()
            .unwrap()
            .is_active(),
        "the orphan's revocation is durable"
    );
}
