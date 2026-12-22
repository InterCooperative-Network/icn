//! Anchor status: `PUT /v1/commons/anchor/{id}/status` caller-set anchor status.
//!
//! Failing-first contract and legitimate-operation control. Test support:
//! `anchor_status_support`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod anchor_status_support;
use anchor_status_support::*;

const INV_ANCHOR: &str = "an authenticated caller without governance authority cannot suspend, \
     revoke or reactivate another party's personhood anchor";

async fn anchor_id_for(commons: &CommonsManager, did: &Did) -> String {
    let anchor = commons
        .get_anchor_by_did(did)
        .await
        .expect("get_anchor_by_did")
        .expect("anchor exists");
    hex::encode(anchor.id())
}

async fn anchor_is_active(commons: &CommonsManager, anchor_id: &str) -> bool {
    let anchor = commons
        .get_anchor(anchor_id)
        .await
        .expect("get_anchor")
        .expect("anchor exists");
    matches!(anchor.status, AnchorStatus::Active)
}

/// RED: an unrelated authenticated caller suspends / revokes alice's anchor.
#[actix_web::test]
async fn red_unrelated_caller_cannot_change_anchor_status() {
    for target in ["suspended", "revoked"] {
        let commons = Arc::new(CommonsManager::new());
        let (alice, mallory) = (Actor::new(), Actor::new());
        seed_strong_holder(&commons, &alice.did()).await;
        let anchor_id = anchor_id_for(&commons, &alice.did()).await;
        let app = build_app(commons.clone()).await;
        let tm = jwt(&app, &mallory).await;

        let (status, body) = send(
            &app,
            test::TestRequest::put().uri(&format!("/v1/commons/anchor/{anchor_id}/status")),
            &tm,
            Some(json!({ "status": target, "reason": "griefing" })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "INVARIANT VIOLATED: {INV_ANCHOR} (attempted {target}); body={body}"
        );
        assert!(
            anchor_is_active(&commons, &anchor_id).await,
            "INVARIANT VIOLATED: {INV_ANCHOR} — anchor must remain Active after {target}"
        );
    }
}

/// CONTROL: the anchor's own holder can still read it (the only legitimate
/// HTTP anchor operation by a non-steward today) and it is Active. There is no
/// governed anchor-status route to use as a positive control; reading one's own
/// anchor is the legitimate HTTP operation.
#[actix_web::test]
async fn control_holder_reads_own_active_anchor() {
    let commons = Arc::new(CommonsManager::new());
    let alice = Actor::new();
    seed_strong_holder(&commons, &alice.did()).await;
    let anchor_id = anchor_id_for(&commons, &alice.did()).await;
    let app = build_app(commons.clone()).await;
    let ta = jwt(&app, &alice).await;

    let (status, body) = send(
        &app,
        test::TestRequest::get().uri(&format!("/v1/commons/anchor/{anchor_id}")),
        &ta,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body={body}");
    assert_eq!(body["anchor_id"], anchor_id);
    assert!(anchor_is_active(&commons, &anchor_id).await);
}
