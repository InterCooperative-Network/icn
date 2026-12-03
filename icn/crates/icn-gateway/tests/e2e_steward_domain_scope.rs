//! E2E: steward standing is scoped to the steward's own jurisdiction.
//!
//! Steward office is held in one institution. A steward of D1 has no standing
//! to propose steward appointments or removals in D2, even when it is a Member
//! of D2; a steward record with no jurisdiction confers standing nowhere.
//!
//! The gate under test is the production `steward_standing_checker` wired
//! exactly as `server.rs` wires it, behind the real `/v1/gov` router.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use actix_web::{test, web, App};
use actix_web_httpauth::middleware::HttpAuthentication;
use icn_gateway::{
    api, auth::AuthManager, commons_mgr::CommonsManager, middleware::jwt_auth,
    rate_limit::IpRateLimiter, server::steward_standing_checker,
};
use icn_governance::{
    Charter, DisputePolicy, GovernanceConfig, GovernanceDomainId, GovernanceParams,
    MembershipConfig, MembershipPolicy, MembershipSource, OrgType,
};
use icn_governance_actor::{
    events::NoopEventEmitter,
    http::configure::{GovernanceContext, MemberStandingChecker},
    manager::GovernanceManager,
};
use icn_identity::{
    commons::{JurisdictionId, MembershipCapability, MembershipStatus},
    Did, IdentityBundle, KeyPair,
};
use serde_json::{json, Value};
use std::sync::Arc;

const D1: &str = "steward-scope-coop-one";
const D2: &str = "steward-scope-coop-two";

async fn get_jwt(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    did: &str,
    bundle: &IdentityBundle,
) -> String {
    let challenge_req = test::TestRequest::post()
        .uri("/v1/auth/challenge")
        .set_json(json!({ "did": did }))
        .to_request();
    let challenge_resp: Value = test::call_and_read_body_json(app, challenge_req).await;
    let nonce = challenge_resp["nonce"].as_str().expect("nonce").to_string();
    let signature = bundle
        .sign(&hex::decode(&nonce).expect("hex nonce"))
        .expect("sign");
    let verify_req = test::TestRequest::post()
        .uri("/v1/auth/verify")
        .set_json(json!({
            "did": did,
            "signature": hex::encode(signature.to_bytes()),
            "coop_id": "steward-scope-test",
            "scopes": ["governance:read", "governance:write"]
        }))
        .to_request();
    let token_resp: Value = test::call_and_read_body_json(app, verify_req).await;
    token_resp["token"].as_str().expect("token").to_string()
}

fn make_member_checker(commons: Arc<CommonsManager>) -> MemberStandingChecker {
    Arc::new(move |did: Did, domain_id: String| {
        let c = commons.clone();
        Box::pin(async move {
            let Ok(Some(holder)) = c.get_holder_by_did(&did).await else {
                return false;
            };
            let Ok(affiliations) = c.list_affiliations(&hex::encode(holder.id())).await else {
                return false;
            };
            affiliations.iter().any(|a| {
                a.jurisdiction_id == JurisdictionId::new(&domain_id)
                    && a.membership_status == MembershipStatus::Member
            })
        })
    })
}

/// Router with both domains, the production steward gate, and `jwt_auth`.
async fn build_app(
    commons_mgr: Arc<CommonsManager>,
    actor_did: &Did,
) -> impl actix_web::dev::Service<
    actix_http::Request,
    Response = actix_web::dev::ServiceResponse,
    Error = actix_web::Error,
> {
    let governance_manager = Arc::new(GovernanceManager::new());
    for d in [D1, D2] {
        governance_manager
            .create_domain(
                GovernanceDomainId(d.to_string()),
                format!("Steward scope test {d}"),
                "cooperative".to_string(),
                GovernanceParams::new(50, 50, 86_400),
                MembershipConfig {
                    source: MembershipSource::StaticList(vec![actor_did.clone()]),
                },
            )
            .await
            .expect("create_domain");
    }

    let auth_manager = Arc::new(
        AuthManager::new(b"steward-scope-test-jwt-secret-32b".to_vec())
            .with_self_asserted_coop(true),
    );
    let gov_ctx = GovernanceContext {
        manager: governance_manager,
        emitter: NoopEventEmitter,
        on_charter_accepted: None,
        on_proposal_accepted: None,
        on_proposal_accepted_with_evidence: None,
        member_checker: Some(make_member_checker(commons_mgr.clone())),
        steward_checker: Some(steward_standing_checker(commons_mgr)),
        suspension_checker: None,
        membership_resolver: None,
        sdis_service: None,
        mandate_gate: None,
        build_mode: icn_governance_actor::http::GovernanceContextBuildMode::Test,
    };

    test::init_service(
        App::new()
            .app_data(web::Data::new(auth_manager.clone()))
            // `jwt_auth` fails closed without the session authority the
            // production composition installs (#2436/#2437).
            .app_data(web::Data::new(Arc::new(
                icn_gateway::session_authority::SessionAuthority::evaluator(auth_manager.clone()),
            )))
            .app_data(web::Data::new(Arc::new(IpRateLimiter::new_for_auth())))
            .service(
                web::scope("/v1")
                    .service(api::auth::challenge)
                    .service(api::auth::verify)
                    .service(
                        web::scope("/gov")
                            .configure({
                                let ctx = gov_ctx.clone();
                                move |cfg| {
                                    icn_governance_actor::http::configure::configure(
                                        cfg,
                                        ctx.clone(),
                                    )
                                }
                            })
                            .wrap(HttpAuthentication::bearer(jwt_auth)),
                    ),
            ),
    )
    .await
}

/// Holder for `did`, a Member of every domain in `domains`.
async fn enroll_member_of(c: &CommonsManager, did: &Did, domains: &[&str]) {
    let voucher = KeyPair::generate().expect("voucher");
    let anchor = c
        .create_anchor_from_enrollment(did, Some(voucher.did()))
        .await
        .expect("create_anchor");
    let holder = c
        .create_holder_from_anchor(&hex::encode(anchor.id()), did)
        .await
        .expect("create_holder");
    let holder_id = hex::encode(holder.id());
    for &d in domains {
        c.join_jurisdiction(
            &holder_id,
            JurisdictionId::new(d),
            vec![MembershipCapability::Vote],
        )
        .await
        .expect("join_jurisdiction");
        c.update_affiliation_status(
            &holder_id,
            &JurisdictionId::new(d),
            MembershipStatus::Member,
        )
        .await
        .expect("Member standing");
    }
}

/// Charters for both domains (register_steward validates the jurisdiction).
async fn charter_both(c: &CommonsManager) {
    for d in [D1, D2] {
        c.store_charter(Charter::new(
            OrgType::Cooperative,
            d.to_string(),
            d.to_string(),
            GovernanceConfig::cooperative_default(),
            MembershipPolicy::default(),
            DisputePolicy::default(),
        ))
        .await
        .expect("store_charter");
    }
}

/// An active steward (holder == steward, as the governed appointment binds
/// them) of `jurisdiction`, where None is a record with no jurisdiction.
/// The subject is a Member of both domains, so membership never decides
/// the outcome. Charters must already exist.
async fn steward_of(c: &CommonsManager, did: &Did, jurisdiction: Option<&str>) {
    enroll_member_of(c, did, &[D1, D2]).await;
    c.register_steward(
        did,
        did,
        365,
        100,
        format!("test-appoint-{}", did),
        jurisdiction.map(str::to_string),
        vec![],
    )
    .await
    .expect("register_steward");
}

fn appoint_body(domain: &str, candidate: &Did) -> Value {
    json!({
        "domain_id": domain,
        "title": "Appoint a steward",
        "description": "Steward appointment for the scope test.",
        "candidate": candidate.to_string(),
        "region": "northeast",
        "bond_amount": 100,
        "term_length_seconds": 31_536_000,
        "sponsors": []
    })
}

fn remove_body(domain: &str, steward: &Did) -> Value {
    json!({
        "domain_id": domain,
        "title": "Remove a steward",
        "description": "Steward removal for the scope test.",
        "steward": steward.to_string(),
        "reason": "scope test",
        "return_bond": false
    })
}

enum Op {
    /// AppointSteward of a fresh candidate who is a Member of the target domain.
    Appoint,
    /// RemoveSteward of a real active steward of the target domain.
    Remove,
}

/// A proposer whose steward office is in `office` (None: a record with no
/// jurisdiction) submits `op` deciding in `target`. Returns status and body.
async fn propose(office: Option<&str>, op: Op, target: &str) -> (u16, String) {
    let commons = Arc::new(CommonsManager::new());
    charter_both(&commons).await;
    let bundle = IdentityBundle::generate().expect("bundle");
    let proposer = bundle.did().clone();
    steward_of(&commons, &proposer, office).await;
    let subject = IdentityBundle::generate().expect("subject").did().clone();
    let (route, body) = match op {
        Op::Appoint => {
            enroll_member_of(&commons, &subject, &[target]).await;
            (
                "/v1/gov/proposals/sdis/appoint-steward",
                appoint_body(target, &subject),
            )
        }
        Op::Remove => {
            steward_of(&commons, &subject, Some(target)).await;
            (
                "/v1/gov/proposals/sdis/remove-steward",
                remove_body(target, &subject),
            )
        }
    };
    let app = build_app(commons, &proposer).await;
    let token = get_jwt(&app, &proposer.to_string(), &bundle).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri(route)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(body)
            .to_request(),
    )
    .await;
    let status = resp.status().as_u16();
    let body = test::read_body(resp).await;
    (status, String::from_utf8_lossy(&body).into_owned())
}

/// The refusal must be the steward-standing gate's own 403, not a refusal
/// for any other reason (membership, validation, auth).
fn assert_steward_standing_refusal(status: u16, body: &str, invariant: &str) {
    assert_eq!(
        status, 403,
        "INVARIANT VIOLATED: {invariant}; got {status} body={body}"
    );
    assert!(
        body.contains("is not an active steward"),
        "refusal must come from the steward-standing gate; body={body}"
    );
}

/// RED: a steward of D1 has no standing to propose an appointment in D2.
#[actix_web::test]
async fn steward_of_one_domain_cannot_propose_appointment_in_another() {
    let (status, body) = propose(Some(D1), Op::Appoint, D2).await;
    assert_steward_standing_refusal(
        status,
        &body,
        "steward office in one institution confers no standing to propose a steward appointment in another",
    );
}

/// RED: a steward of D1 has no standing to propose removing D2's steward.
#[actix_web::test]
async fn steward_of_one_domain_cannot_propose_removal_in_another() {
    let (status, body) = propose(Some(D1), Op::Remove, D2).await;
    assert_steward_standing_refusal(
        status,
        &body,
        "steward office in one institution confers no standing to propose removing another institution's steward",
    );
}

/// RED: a steward record with no jurisdiction confers standing nowhere.
#[actix_web::test]
async fn jurisdictionless_steward_record_confers_no_standing() {
    let (status, body) = propose(None, Op::Appoint, D1).await;
    assert_steward_standing_refusal(
        status,
        &body,
        "a steward record without a jurisdiction must fail closed",
    );
}

/// CONTROL: a steward of D1 proposes an appointment in D1.
#[actix_web::test]
async fn control_steward_proposes_appointment_in_own_domain() {
    let (status, body) = propose(Some(D1), Op::Appoint, D1).await;
    assert_eq!(
        status, 201,
        "own-domain appointment must be accepted; body={body}"
    );
}

/// CONTROL: a steward of D1 proposes removing a steward of D1.
#[actix_web::test]
async fn control_steward_proposes_removal_in_own_domain() {
    let (status, body) = propose(Some(D1), Op::Remove, D1).await;
    assert_eq!(
        status, 201,
        "own-domain removal must be accepted; body={body}"
    );
}

/// CONTROL: D2 itself accepts proposals from its own steward, so a refusal of
/// D1's steward in D2 can only come from the proposer's office jurisdiction.
#[actix_web::test]
async fn control_target_domain_accepts_its_own_steward() {
    let (status, body) = propose(Some(D2), Op::Appoint, D2).await;
    assert_eq!(
        status, 201,
        "D2's own steward must be accepted in D2; body={body}"
    );
    let (status, body) = propose(Some(D2), Op::Remove, D2).await;
    assert_eq!(
        status, 201,
        "D2's own steward must be able to propose a removal; body={body}"
    );
}

/// An own-domain steward record that is Active but whose term has ended (so it
/// cannot attest) confers no standing, even in its own domain.
#[actix_web::test]
async fn own_domain_steward_with_ended_term_has_no_standing() {
    let commons = Arc::new(CommonsManager::new());
    charter_both(&commons).await;
    let bundle = IdentityBundle::generate().expect("bundle");
    let proposer = bundle.did().clone();
    enroll_member_of(&commons, &proposer, &[D1, D2]).await;
    let record = commons
        .register_steward(
            &proposer,
            &proposer,
            0, // a zero-day term ends at registration
            100,
            format!("test-appoint-{proposer}"),
            Some(D1.to_string()),
            vec![],
        )
        .await
        .expect("register_steward");
    assert!(record.is_active(), "the record stays Active");
    assert!(!record.can_attest(), "an ended term cannot attest");
    let candidate = IdentityBundle::generate().expect("candidate").did().clone();
    enroll_member_of(&commons, &candidate, &[D1]).await;
    let app = build_app(commons, &proposer).await;
    let token = get_jwt(&app, &proposer.to_string(), &bundle).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/v1/gov/proposals/sdis/appoint-steward")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(appoint_body(D1, &candidate))
            .to_request(),
    )
    .await;
    let status = resp.status().as_u16();
    let body = String::from_utf8_lossy(&test::read_body(resp).await).into_owned();
    assert_steward_standing_refusal(
        status,
        &body,
        "a steward whose term has ended has no standing even in its own domain",
    );
}
