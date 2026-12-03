//! Affiliation status: `PUT /v1/commons/holder/{did}/affiliations/{jurisdiction}`
//! caller-set membership standing.
//!
//! Failing-first contracts and legitimate-operation controls: membership
//! standing changes only through the jurisdiction's institutional decisions,
//! never by a caller's request. Test support: `affiliation_status_support`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod affiliation_status_support;
use affiliation_status_support::*;

const INV_SELF: &str = "membership standing is conferred only by the jurisdiction's \
     institutional decision, never by the holder's own authenticated request";
const INV_OTHER: &str = "an authenticated caller without authority over a jurisdiction \
     cannot change another holder's membership status there";

/// RED: a Strong holder joins (Candidate) and then promotes ITSELF to Member.
#[actix_web::test]
async fn red_holder_cannot_self_promote_to_member() {
    let commons = Arc::new(CommonsManager::new());
    let mallory = Actor::new();
    seed_strong_holder(&commons, &mallory.did()).await;

    let app = build_app(commons.clone()).await;
    let token = jwt(&app, &mallory).await;

    // Legitimate step: self-join lands at Candidate.
    let (join_status, join_body) = send(
        &app,
        test::TestRequest::post().uri(&format!(
            "/v1/commons/holder/{}/affiliations",
            mallory.did()
        )),
        &token,
        Some(json!({ "jurisdiction_id": DOMAIN_ID })),
    )
    .await;
    assert_eq!(join_status, StatusCode::CREATED, "join body={join_body}");
    assert_eq!(
        affiliation_status(&commons, &mallory.did()).await,
        Some(MembershipStatus::Candidate)
    );

    // Attack: self-promotion.
    let (status, body) = send(
        &app,
        test::TestRequest::put().uri(&affiliation_path(&mallory.did())),
        &token,
        Some(json!({ "status": "member" })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "INVARIANT VIOLATED: {INV_SELF}; body={body}"
    );
    assert_eq!(
        affiliation_status(&commons, &mallory.did()).await,
        Some(MembershipStatus::Candidate),
        "INVARIANT VIOLATED: {INV_SELF} — affiliation must remain Candidate"
    );
}

/// RED: an unrelated authenticated caller bans another holder.
#[actix_web::test]
async fn red_caller_cannot_change_other_holders_affiliation() {
    let commons = Arc::new(CommonsManager::new());
    let alice = Actor::new();
    let mallory = Actor::new();
    seed_member(&commons, &alice.did(), DOMAIN_ID).await;
    // Mallory even has personhood — still no authority over DOMAIN_ID.
    seed_strong_holder(&commons, &mallory.did()).await;

    let app = build_app(commons.clone()).await;
    let token = jwt(&app, &mallory).await;

    for target in ["banned", "suspended", "exited"] {
        let (status, body) = send(
            &app,
            test::TestRequest::put().uri(&affiliation_path(&alice.did())),
            &token,
            Some(json!({ "status": target })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "INVARIANT VIOLATED: {INV_OTHER} (attempted {target}); body={body}"
        );
        assert_eq!(
            affiliation_status(&commons, &alice.did()).await,
            Some(MembershipStatus::Member),
            "INVARIANT VIOLATED: {INV_OTHER} — alice must remain Member after {target}"
        );
    }
}

/// CONTROL: the existing self-service join route still works and lands at
/// Candidate. The internal status transition stays available to governed
/// effects; this route was the only HTTP caller.
#[actix_web::test]
async fn control_holder_join_and_internal_transition_primitive_still_work() {
    let commons = Arc::new(CommonsManager::new());
    let alice = Actor::new();
    let holder_id = seed_strong_holder(&commons, &alice.did()).await;

    let app = build_app(commons.clone()).await;
    let token = jwt(&app, &alice).await;

    let (status, body) = send(
        &app,
        test::TestRequest::post().uri(&format!("/v1/commons/holder/{}/affiliations", alice.did())),
        &token,
        Some(json!({ "jurisdiction_id": DOMAIN_ID })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "self-join must work; body={body}"
    );
    assert_eq!(
        affiliation_status(&commons, &alice.did()).await,
        Some(MembershipStatus::Candidate)
    );

    // The internal transition used by governed membership effects must remain
    // available to governance.
    commons
        .update_affiliation_status(
            &holder_id,
            &JurisdictionId::new(DOMAIN_ID),
            MembershipStatus::Member,
        )
        .await
        .expect("governed transition primitive");
    assert_eq!(
        affiliation_status(&commons, &alice.did()).await,
        Some(MembershipStatus::Member)
    );
}
