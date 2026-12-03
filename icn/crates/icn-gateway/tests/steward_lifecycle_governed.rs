//! Steward lifecycle: authority-increasing HTTP paths.
//!
//! A HoldOffice holder may exercise delegated authority-REDUCING steward
//! actions (suspend). Authority-INCREASING lifecycle changes — reinstating a
//! suspended steward, extending a term — are institutional decisions with
//! governed paths (SDIS `ReinstateSteward`, `ReconfirmSteward`); an
//! officeholder must not circumvent a governed suspension or reconfirmation
//! through an ungoverned HTTP call. Test support: `steward_lifecycle_support`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod steward_lifecycle_support;
use steward_lifecycle_support::*;

const INV_REINSTATE: &str = "reinstating a suspended steward is an institutional decision \
     (governed ReinstateSteward), not an officeholder's HTTP call";
const INV_EXTEND: &str = "extending a steward's term is an institutional decision \
     (governed ReconfirmSteward), not an officeholder's HTTP call";

/// An office holder (HoldOffice in DOMAIN_ID) and a governed steward in DOMAIN_ID.
async fn officeholder_and_steward(commons: &CommonsManager) -> (Actor, Actor, String) {
    // A governed steward's jurisdiction must be a chartered domain.
    seed_charter(commons, DOMAIN_ID).await;
    let officer = Actor::new();
    let officer_holder = seed_member(commons, &officer.did(), DOMAIN_ID).await;
    commons
        .grant_capability(
            &officer_holder,
            &JurisdictionId::new(DOMAIN_ID),
            MembershipCapability::HoldOffice,
        )
        .await
        .expect("grant HoldOffice");
    let steward = Actor::new();
    seed_strong_holder(commons, &steward.did()).await;
    seed_governed_steward(commons, &steward.did()).await;
    let record = commons
        .get_steward_by_did(&steward.did())
        .await
        .expect("get_steward_by_did")
        .expect("steward record");
    (officer, steward, record.id().to_hex())
}

/// RED: after a (governed) suspension, an office holder reinstates by HTTP.
#[actix_web::test]
async fn red_officeholder_cannot_reinstate_a_suspended_steward() {
    let commons = Arc::new(CommonsManager::new());
    let (officer, _steward, sid) = officeholder_and_steward(&commons).await;
    commons
        .suspend_steward(&sid, "governed suspension".to_string())
        .await
        .expect("seed governed suspension");
    let app = build_app(commons.clone()).await;
    let token = jwt(&app, &officer).await;
    for status_word in ["reinstate", "active"] {
        let (status, body) = send(
            &app,
            test::TestRequest::put().uri(&format!("/v1/steward/{sid}/status")),
            &token,
            Some(json!({ "status": status_word })),
        )
        .await;
        assert_refused(status, &body, INV_REINSTATE);
        let rec = commons.get_steward(&sid).await.unwrap().unwrap();
        assert!(
            !rec.is_active(),
            "INVARIANT VIOLATED: {INV_REINSTATE} — steward must remain suspended ({status_word})"
        );
    }
}

/// RED: an office holder extends a steward's term by HTTP.
#[actix_web::test]
async fn red_officeholder_cannot_extend_a_steward_term() {
    let commons = Arc::new(CommonsManager::new());
    let (officer, _steward, sid) = officeholder_and_steward(&commons).await;
    let before = commons.get_steward(&sid).await.unwrap().unwrap().term_end;
    let app = build_app(commons.clone()).await;
    let token = jwt(&app, &officer).await;
    let (status, body) = send(
        &app,
        test::TestRequest::post().uri(&format!("/v1/steward/{sid}/extend-term")),
        &token,
        Some(json!({ "additional_days": 365 })),
    )
    .await;
    assert_refused(status, &body, INV_EXTEND);
    assert_eq!(
        commons.get_steward(&sid).await.unwrap().unwrap().term_end,
        before,
        "INVARIANT VIOLATED: {INV_EXTEND} — term must be unchanged"
    );
}

/// CONTROL: the office holder's delegated authority-REDUCING action (suspend)
/// still works.
#[actix_web::test]
async fn control_officeholder_can_suspend_a_steward() {
    let commons = Arc::new(CommonsManager::new());
    let (officer, _steward, sid) = officeholder_and_steward(&commons).await;
    let app = build_app(commons.clone()).await;
    let token = jwt(&app, &officer).await;
    let (status, body) = send(
        &app,
        test::TestRequest::put().uri(&format!("/v1/steward/{sid}/status")),
        &token,
        Some(json!({ "status": "suspended", "reason": "review" })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "suspend must still work; body={body}"
    );
    assert!(!commons
        .get_steward(&sid)
        .await
        .unwrap()
        .unwrap()
        .is_active());
}
