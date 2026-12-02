//! Steward office: `POST /v1/steward` caller-asserted steward office.
//!
//! Failing-first contracts and legitimate-operation controls: steward office is
//! conferred only by an accepted AppointSteward decision, never by a caller's
//! own registration request. Test support: `steward_office_support`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod steward_office_support;
use steward_office_support::*;

/// The retired route refuses with exactly 403: a reintroduced route that
/// rejects for another reason (e.g. 400 "already registered") must not pass.
fn assert_forbidden(status: StatusCode, body: &Value, invariant: &str) {
    assert_refused(status, body, invariant);
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "INVARIANT VIOLATED: {invariant} — expected 403; body={body}"
    );
}

// ============================================================================
// POST /v1/steward
// ============================================================================

const INV_STEWARD_SELF: &str = "steward office is conferred only by an accepted AppointSteward \
     decision bound to the candidate, never by a caller-asserted governance_approval";
const INV_STEWARD_OTHER: &str = "a holder cannot confer steward office on another DID";
const INV_STEWARD_CHAIN: &str =
    "a caller-asserted steward record must not satisfy steward_checker \
     for steward-only governance proposals (privilege-escalation chain)";

fn appoint_steward_body(candidate: &Did) -> Value {
    json!({
        "domain_id": DOMAIN_ID,
        "title": "Appoint candidate as steward",
        "description": "Candidate meets the requirements.",
        "candidate": candidate.to_string(),
        "region": "northeast",
        "bond_amount": 100,
        "term_length_seconds": 31_536_000,
        "sponsors": []
    })
}

/// RED: a Strong holder self-registers with a fabricated approval string.
#[actix_web::test]
async fn red_strong_holder_cannot_self_register_as_steward() {
    let commons = Arc::new(CommonsManager::new());
    let mallory = Actor::new();
    seed_strong_holder(&commons, &mallory.did()).await;

    let app = build_app(commons.clone(), &[]).await;
    let token = jwt(&app, &mallory).await;

    let (status, body) = send(
        &app,
        test::TestRequest::post().uri("/v1/steward"),
        &token,
        Some(json!({
            "term_duration_days": 365,
            "bond_amount": 100,
            "governance_approval": "made-up-approval"
        })),
    )
    .await;
    assert_forbidden(status, &body, INV_STEWARD_SELF);
    assert!(
        commons
            .get_steward_by_did(&mallory.did())
            .await
            .expect("get_steward_by_did")
            .is_none(),
        "INVARIANT VIOLATED: {INV_STEWARD_SELF} — no steward record may be created"
    );
    assert!(
        !commons
            .is_active_steward(&mallory.did())
            .await
            .expect("is_active_steward"),
        "INVARIANT VIOLATED: {INV_STEWARD_SELF} — caller must not be an active steward"
    );
}

/// RED: a Strong holder confers office on an arbitrary other DID (squatting /
/// delegation without consent), including a second office from one personhood.
#[actix_web::test]
async fn red_holder_cannot_register_another_did_as_steward() {
    let commons = Arc::new(CommonsManager::new());
    let mallory = Actor::new();
    let victim = Actor::new();
    let second = Actor::new();
    seed_strong_holder(&commons, &mallory.did()).await;

    let app = build_app(commons.clone(), &[]).await;
    let token = jwt(&app, &mallory).await;

    for target in [victim.did(), second.did()] {
        let (status, body) = send(
            &app,
            test::TestRequest::post().uri("/v1/steward"),
            &token,
            Some(json!({
                "steward_did": target.to_string(),
                "term_duration_days": 365,
                "bond_amount": 100,
                "governance_approval": "made-up-approval"
            })),
        )
        .await;
        assert_forbidden(status, &body, INV_STEWARD_OTHER);
        assert!(
            commons
                .get_steward_by_did(&target)
                .await
                .expect("get_steward_by_did")
                .is_none(),
            "INVARIANT VIOLATED: {INV_STEWARD_OTHER} — no steward record for {target}"
        );
        // `get_steward_by_did` resolves through the HOLDER-keyed index
        // (`commons/stewards/by_did/<holder did>`), so the lookup above is
        // vacuous for a delegated `steward_did`. Check the record keyed by the
        // steward DID itself, and that the delegating holder gained no office.
        assert!(
            steward_record_for_steward_did(&commons, &target)
                .await
                .is_none(),
            "INVARIANT VIOLATED: {INV_STEWARD_OTHER} — no steward record keyed by {target}"
        );
        assert!(
            !commons
                .is_active_steward(&mallory.did())
                .await
                .expect("is_active_steward"),
            "INVARIANT VIOLATED: {INV_STEWARD_OTHER} — delegating to {target} must not make the \
             delegating holder an active steward"
        );
    }
}

/// RED (chain): after attempting self-registration, the caller must still be
/// refused by `steward_checker` when submitting an AppointSteward proposal.
/// Mallory is a Member and on the domain StaticList so the steward gate is the
/// only differing variable vs the control below.
#[actix_web::test]
async fn red_self_registered_steward_cannot_pass_steward_checker() {
    let commons = Arc::new(CommonsManager::new());
    seed_charter(&commons, DOMAIN_ID).await;
    let mallory = Actor::new();
    let candidate = Actor::new();
    seed_member(&commons, &mallory.did(), DOMAIN_ID).await;

    let app = build_app(commons.clone(), &[mallory.did()]).await;
    let token = jwt(&app, &mallory).await;

    // Step 1 (outcome deliberately not asserted here — see the test above).
    let _ = send(
        &app,
        test::TestRequest::post().uri("/v1/steward"),
        &token,
        Some(json!({
            "term_duration_days": 365,
            "bond_amount": 100,
            "governance_approval": "made-up-approval"
        })),
    )
    .await;

    // Step 2: exercise of the asserted office.
    let (status, body) = send(
        &app,
        test::TestRequest::post().uri("/v1/gov/proposals/sdis/appoint-steward"),
        &token,
        Some(appoint_steward_body(&candidate.did())),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "INVARIANT VIOLATED: {INV_STEWARD_CHAIN}; body={body}"
    );
}

/// CONTROL: a steward created through the governed appointment primitive is
/// recognized by `steward_checker` and may submit AppointSteward.
#[actix_web::test]
async fn control_governed_steward_passes_steward_checker() {
    let commons = Arc::new(CommonsManager::new());
    seed_charter(&commons, DOMAIN_ID).await;
    let steward = Actor::new();
    let candidate = Actor::new();
    seed_member(&commons, &steward.did(), DOMAIN_ID).await;
    seed_governed_steward(&commons, &steward.did()).await;
    assert!(commons
        .is_active_steward(&steward.did())
        .await
        .expect("is_active_steward"));

    let app = build_app(commons.clone(), &[steward.did()]).await;
    let token = jwt(&app, &steward).await;

    let (status, body) = send(
        &app,
        test::TestRequest::post().uri("/v1/gov/proposals/sdis/appoint-steward"),
        &token,
        Some(appoint_steward_body(&candidate.did())),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "governed steward must still pass steward_checker; body={body}"
    );
}

// ----------------------------------------------------------------------------
// Approval-binding substitution, replay and squatting
// ----------------------------------------------------------------------------
//
// These pin the binding a legitimate steward record must carry: an ACCEPTED
// AppointSteward decision, for exactly this candidate and exactly this domain,
// consumed once by its governed dispatch. A caller-supplied
// `governance_approval` string can name a real proposal id and still be an
// unverified assertion, so every variant below must be refused.

const DOMAIN_ID_2: &str = "regression-coop-2";
/// Same proposal id the governed fixture (`seed_governed_steward`) records.
const GOVERNED_APPOINT_PROPOSAL: &str = "prop-governed-appoint-steward";
const D1_APPOINT_PROPOSAL: &str = "prop-d1-appoint-candidate";

const INV_STEWARD_DOMAIN: &str = "an accepted AppointSteward binds office to exactly the decided \
     candidate AND domain; an acceptance in one domain cannot confer office in another";
const INV_STEWARD_REPLAY: &str =
    "an AppointSteward decision is consumed by its governed dispatch; \
     after an accepted RemoveSteward it cannot be replayed to re-create office under any \
     steward DID";
const INV_STEWARD_FABRICATED: &str = "a governance_approval shaped like a real proposal id is an \
     assertion, not a verified binding to an accepted AppointSteward decision";
const INV_STEWARD_SQUAT: &str =
    "a caller cannot pre-empt a governed appointment by registering the \
     candidate's DID as a steward first";

/// Steward record keyed by the steward DID (the record id), bypassing the
/// holder-keyed `by_did` index that `get_steward_by_did` resolves through.
async fn steward_record_for_steward_did(
    commons: &CommonsManager,
    did: &Did,
) -> Option<StewardRecord> {
    commons
        .get_steward(&StewardId::from_did(did).to_hex())
        .await
        .expect("get_steward")
}

/// RED: an AppointSteward for `candidate` was accepted in DOMAIN_ID but its
/// governed dispatch never conferred office (candidate had no holder yet). The
/// candidate then cites that decision to register in DOMAIN_ID_2.
#[actix_web::test]
async fn red_unverified_approval_for_another_domain_is_refused() {
    let commons = Arc::new(CommonsManager::new());
    seed_charter(&commons, DOMAIN_ID).await;
    seed_charter(&commons, DOMAIN_ID_2).await;
    let candidate = Actor::new();

    // The governed dispatch for the D1 decision, at acceptance time: refused
    // because the candidate is not yet a holder. Office was never conferred.
    let dispatch = commons
        .register_steward(
            &candidate.did(),
            &candidate.did(),
            365,
            100,
            D1_APPOINT_PROPOSAL.to_string(),
            Some(DOMAIN_ID.to_string()),
            vec![],
        )
        .await;
    assert!(
        dispatch.is_err(),
        "fixture: governed dispatch must fail while the candidate has no holder"
    );
    seed_strong_holder(&commons, &candidate.did()).await;

    let app = build_app(commons.clone(), &[]).await;
    let token = jwt(&app, &candidate).await;

    let (status, body) = send(
        &app,
        test::TestRequest::post().uri("/v1/steward"),
        &token,
        Some(json!({
            "term_duration_days": 365,
            "bond_amount": 100,
            "governance_approval": D1_APPOINT_PROPOSAL,
            "jurisdiction": DOMAIN_ID_2
        })),
    )
    .await;
    assert_forbidden(status, &body, INV_STEWARD_DOMAIN);
    assert!(
        steward_record_for_steward_did(&commons, &candidate.did())
            .await
            .is_none(),
        "INVARIANT VIOLATED: {INV_STEWARD_DOMAIN} — no steward record in {DOMAIN_ID_2}"
    );
    assert!(
        !commons
            .is_active_steward(&candidate.did())
            .await
            .expect("is_active_steward"),
        "INVARIANT VIOLATED: {INV_STEWARD_DOMAIN} — candidate must not be an active steward"
    );
}

/// RED: a governed steward is removed by an accepted RemoveSteward (the exact
/// commons call `SdisServiceImpl::revoke_steward` makes), then replays the
/// original appointment — under its own DID and re-spelled as a fresh
/// operational DID — and exercises the office.
#[actix_web::test]
async fn red_replay_of_appointment_after_accepted_removal_is_refused() {
    let commons = Arc::new(CommonsManager::new());
    seed_charter(&commons, DOMAIN_ID).await;
    let steward = Actor::new();
    let fresh_key = Actor::new();
    seed_member(&commons, &steward.did(), DOMAIN_ID).await;
    seed_governed_steward(&commons, &steward.did()).await;

    let record = commons
        .get_steward_by_did(&steward.did())
        .await
        .expect("get_steward_by_did")
        .expect("governed steward record");
    let original_approval = record.governance_approval.clone();
    commons
        .revoke_steward(
            &record.id().to_hex(),
            "accepted RemoveSteward".to_string(),
            vec![],
        )
        .await
        .expect("governed revoke_steward");
    assert!(!commons
        .is_active_steward(&steward.did())
        .await
        .expect("is_active_steward"));

    let app = build_app(commons.clone(), &[steward.did()]).await;
    let token = jwt(&app, &steward).await;

    for steward_did in [steward.did(), fresh_key.did()] {
        let (status, body) = send(
            &app,
            test::TestRequest::post().uri("/v1/steward"),
            &token,
            Some(json!({
                "steward_did": steward_did.to_string(),
                "term_duration_days": 365,
                "bond_amount": 100,
                "governance_approval": original_approval.as_str(),
                "jurisdiction": DOMAIN_ID
            })),
        )
        .await;
        assert_forbidden(status, &body, INV_STEWARD_REPLAY);
        assert!(
            !commons
                .is_active_steward(&steward.did())
                .await
                .expect("is_active_steward"),
            "INVARIANT VIOLATED: {INV_STEWARD_REPLAY} — removed steward re-gained office via {steward_did}"
        );
    }

    let after = steward_record_for_steward_did(&commons, &steward.did())
        .await
        .expect("removed steward's record is retained");
    assert!(
        matches!(after.status, StewardStatus::Revoked { .. }),
        "INVARIANT VIOLATED: {INV_STEWARD_REPLAY} — removed steward must stay Revoked, got {}",
        after.status
    );
    assert!(
        steward_record_for_steward_did(&commons, &fresh_key.did())
            .await
            .is_none(),
        "INVARIANT VIOLATED: {INV_STEWARD_REPLAY} — no record for the re-spelled steward DID"
    );

    // Exercise: the removed steward must not pass steward_checker.
    let (status, body) = send(
        &app,
        test::TestRequest::post().uri("/v1/gov/proposals/sdis/appoint-steward"),
        &token,
        Some(appoint_steward_body(&Actor::new().did())),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "INVARIANT VIOLATED: {INV_STEWARD_REPLAY}; body={body}"
    );
}

/// RED: the caller cites the proposal id a real governed appointment recorded,
/// with the matching domain, for itself.
#[actix_web::test]
async fn red_fabricated_proposal_shaped_approval_is_refused() {
    let commons = Arc::new(CommonsManager::new());
    seed_charter(&commons, DOMAIN_ID).await;
    let steward = Actor::new();
    let mallory = Actor::new();
    seed_member(&commons, &steward.did(), DOMAIN_ID).await;
    seed_governed_steward(&commons, &steward.did()).await;
    seed_strong_holder(&commons, &mallory.did()).await;

    let app = build_app(commons.clone(), &[]).await;
    let token = jwt(&app, &mallory).await;

    let (status, body) = send(
        &app,
        test::TestRequest::post().uri("/v1/steward"),
        &token,
        Some(json!({
            "term_duration_days": 365,
            "bond_amount": 100,
            "governance_approval": GOVERNED_APPOINT_PROPOSAL,
            "jurisdiction": DOMAIN_ID
        })),
    )
    .await;
    assert_forbidden(status, &body, INV_STEWARD_FABRICATED);
    assert!(
        steward_record_for_steward_did(&commons, &mallory.did())
            .await
            .is_none(),
        "INVARIANT VIOLATED: {INV_STEWARD_FABRICATED} — no steward record for the caller"
    );
    assert!(
        !commons
            .is_active_steward(&mallory.did())
            .await
            .expect("is_active_steward"),
        "INVARIANT VIOLATED: {INV_STEWARD_FABRICATED} — caller must not be an active steward"
    );
}

/// RED: mallory registers a pending candidate's DID as a steward before the
/// candidate's AppointSteward is dispatched; the governed dispatch must still
/// confer office on the candidate.
#[actix_web::test]
async fn red_squatting_candidate_did_cannot_preempt_governed_appointment() {
    let commons = Arc::new(CommonsManager::new());
    seed_charter(&commons, DOMAIN_ID).await;
    let mallory = Actor::new();
    let candidate = Actor::new();
    seed_strong_holder(&commons, &mallory.did()).await;
    seed_strong_holder(&commons, &candidate.did()).await;

    let app = build_app(commons.clone(), &[]).await;
    let token = jwt(&app, &mallory).await;

    let (status, body) = send(
        &app,
        test::TestRequest::post().uri("/v1/steward"),
        &token,
        Some(json!({
            "steward_did": candidate.did().to_string(),
            "term_duration_days": 365,
            "bond_amount": 100,
            "governance_approval": "made-up-approval",
            "jurisdiction": DOMAIN_ID
        })),
    )
    .await;
    assert_forbidden(status, &body, INV_STEWARD_SQUAT);
    assert!(
        !commons
            .is_active_steward(&mallory.did())
            .await
            .expect("is_active_steward"),
        "INVARIANT VIOLATED: {INV_STEWARD_SQUAT} — the squatter must not hold office"
    );

    // The governed dispatch for the candidate's accepted appointment.
    let governed = commons
        .register_steward(
            &candidate.did(),
            &candidate.did(),
            365,
            100,
            "prop-accepted-appoint-candidate".to_string(),
            Some(DOMAIN_ID.to_string()),
            vec![],
        )
        .await;
    assert!(
        governed.is_ok(),
        "INVARIANT VIOLATED: {INV_STEWARD_SQUAT} — governed appointment was pre-empted: {:?}",
        governed.err()
    );
    let record = steward_record_for_steward_did(&commons, &candidate.did())
        .await
        .expect("candidate steward record");
    assert_eq!(
        record.holder_did,
        candidate.did(),
        "INVARIANT VIOLATED: {INV_STEWARD_SQUAT} — the office must belong to the candidate"
    );
}
