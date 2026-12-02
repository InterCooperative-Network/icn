//! Test support for the steward-office tests (`steward_office_governed.rs`).
//!
//! Principle under test: **authentication establishes the principal; it does
//! NOT establish standing or institutional office.** Steward office must be
//! derived from verified institutional state, never from caller assertions.
//!
//! Harness: the in-process router + challenge/verify JWT minting the other
//! gateway tests use. Fixture state is seeded through the internal
//! `CommonsManager` API, the same primitives the governed effect handlers call.
//!
//! Included via `mod`, so the module-level allows cover helpers a given test
//! does not call.

#![allow(dead_code, unused_imports)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

pub use actix_web::{http::StatusCode, test, web, App};
pub use actix_web_httpauth::middleware::HttpAuthentication;
pub use icn_gateway::{
    api, auth::AuthManager, commons_mgr::CommonsManager, middleware::jwt_auth,
    rate_limit::IpRateLimiter,
};
pub use icn_governance::{
    Charter, CharterStatus, DisputePolicy, GovernanceConfig, GovernanceDomainId, GovernanceParams,
    MembershipConfig, MembershipPolicy, MembershipSource, OrgType, StewardId, StewardRecord,
    StewardStatus,
};
pub use icn_governance_actor::{
    events::NoopEventEmitter,
    http::configure::{GovernanceContext, MemberStandingChecker, StewardStandingChecker},
    manager::GovernanceManager,
};
pub use icn_identity::{
    commons::{JurisdictionId, MembershipCapability, MembershipStatus},
    AnchorStatus, Did, IdentityBundle, KeyPair,
};
pub use serde_json::{json, Value};
pub use std::sync::Arc;

pub const DOMAIN_ID: &str = "regression-coop";

// ============================================================================
// Harness
// ============================================================================

pub struct Actor {
    pub bundle: IdentityBundle,
}

impl Actor {
    pub fn new() -> Self {
        Self {
            bundle: IdentityBundle::generate().expect("generate identity bundle"),
        }
    }

    pub fn did(&self) -> Did {
        self.bundle.did().clone()
    }
}

pub fn make_member_checker(commons: Arc<CommonsManager>) -> MemberStandingChecker {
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

/// Identical to the production `steward_checker` wiring in `server.rs`.
pub fn make_steward_checker(commons: Arc<CommonsManager>) -> StewardStandingChecker {
    Arc::new(move |did: Did| {
        let c = commons.clone();
        Box::pin(async move { c.is_active_steward(&did).await.unwrap_or(false) })
    })
}

/// Router mounting `/v1/{steward,gov}` behind `jwt_auth`, sharing one
/// `CommonsManager`, exactly as `server.rs` mounts them (minus the trust rate
/// limiter, which no other gateway route test installs either).
///
/// `members` are placed in the governance domain's `StaticList` so the governance
/// layer never rejects them; the only proposal gates left are the commons-backed
/// `member_checker` / `steward_checker`.
pub async fn build_app(
    commons_mgr: Arc<CommonsManager>,
    members: &[Did],
) -> impl actix_web::dev::Service<
    actix_http::Request,
    Response = actix_web::dev::ServiceResponse,
    Error = actix_web::Error,
> {
    let governance_manager = Arc::new(GovernanceManager::new());
    governance_manager
        .create_domain(
            GovernanceDomainId(DOMAIN_ID.to_string()),
            "Steward Office Coop".to_string(),
            "cooperative".to_string(),
            GovernanceParams::new(50, 50, 86_400),
            MembershipConfig {
                source: MembershipSource::StaticList(members.to_vec()),
            },
        )
        .await
        .expect("create_domain");

    let auth_manager = Arc::new(
        AuthManager::new(b"regression-harness-jwt-secret-32b".to_vec())
            .with_self_asserted_coop(true),
    );
    let ip_limiter = Arc::new(IpRateLimiter::new_for_auth());

    let gov_ctx = GovernanceContext {
        manager: governance_manager,
        emitter: NoopEventEmitter,
        on_charter_accepted: None,
        on_proposal_accepted: None,
        on_proposal_accepted_with_evidence: None,
        member_checker: Some(make_member_checker(commons_mgr.clone())),
        steward_checker: Some(make_steward_checker(commons_mgr.clone())),
        suspension_checker: None,
        membership_resolver: None,
        sdis_service: None,
        mandate_gate: None,
        build_mode: icn_governance_actor::http::GovernanceContextBuildMode::Test,
    };

    test::init_service(
        App::new()
            .app_data(web::Data::new(auth_manager.clone()))
            // Authority composition boundary (#2436/#2437): `jwt_auth` fails closed
            // without the session authority the production composition installs.
            .app_data(web::Data::new(Arc::new(
                icn_gateway::session_authority::SessionAuthority::evaluator(auth_manager.clone()),
            )))
            .app_data(web::Data::new(ip_limiter))
            .app_data(web::Data::new(commons_mgr))
            .service(
                web::scope("/v1")
                    .service(api::auth::challenge)
                    .service(api::auth::verify)
                    .service(
                        web::scope("/steward")
                            .configure(api::steward::configure)
                            .wrap(HttpAuthentication::bearer(jwt_auth)),
                    )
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

/// Mint a real gateway JWT for `actor` via the challenge/verify handshake.
pub async fn jwt(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    actor: &Actor,
) -> String {
    let did = actor.did().to_string();
    let challenge: Value = test::call_and_read_body_json(
        app,
        test::TestRequest::post()
            .uri("/v1/auth/challenge")
            .set_json(json!({ "did": did }))
            .to_request(),
    )
    .await;
    let nonce = hex::decode(challenge["nonce"].as_str().expect("nonce")).expect("hex nonce");
    let sig = actor.bundle.sign(&nonce).expect("sign nonce");

    let token: Value = test::call_and_read_body_json(
        app,
        test::TestRequest::post()
            .uri("/v1/auth/verify")
            .set_json(json!({
                "did": did,
                "signature": hex::encode(sig.to_bytes()),
                "coop_id": "regression",
                "scopes": ["governance:read", "governance:write"]
            }))
            .to_request(),
    )
    .await;
    token["token"].as_str().expect("token").to_string()
}

/// Send an authenticated JSON request; returns status and (best-effort) JSON body.
pub async fn send(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    req: test::TestRequest,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = req.insert_header(("Authorization", format!("Bearer {token}")));
    if let Some(b) = body {
        req = req.set_json(b);
    }
    let resp = test::call_service(app, req.to_request()).await;
    let status = resp.status();
    let bytes = test::read_body(resp).await;
    let json = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    (status, json)
}

/// Assert a request was refused without the route being broken: a 4xx (403
/// expected; 400/404/405 accepted where a fix may retire the route), never 2xx
/// and never 5xx. State assertions carry the real weight in callers.
pub fn assert_refused(status: StatusCode, body: &Value, invariant: &str) {
    assert!(
        status.is_client_error() && status != StatusCode::UNAUTHORIZED,
        "INVARIANT VIOLATED: {invariant} — expected refusal (4xx, authenticated), got {status}; body={body}"
    );
}

// ============================================================================
// Fixtures (internal CommonsManager seeding)
// ============================================================================

/// Strong-personhood holder for `did` (throwaway voucher, as every existing
/// gateway steward/standing test does). Returns the holder id. Personhood is
/// deliberately NOT institutional authority in any test below.
pub async fn seed_strong_holder(commons: &CommonsManager, did: &Did) -> String {
    let voucher = KeyPair::generate().expect("voucher keypair");
    let anchor = commons
        .create_anchor_from_enrollment(did, Some(voucher.did()))
        .await
        .expect("create_anchor_from_enrollment");
    let holder = commons
        .create_holder_from_anchor(&hex::encode(anchor.id()), did)
        .await
        .expect("create_holder_from_anchor");
    hex::encode(holder.id())
}

/// Member standing in `jurisdiction`, through the same internal transition the
/// governed UnfreezeMember effect uses (`server.rs`).
pub async fn seed_member(commons: &CommonsManager, did: &Did, jurisdiction: &str) -> String {
    let holder_id = seed_strong_holder(commons, did).await;
    commons
        .join_jurisdiction(
            &holder_id,
            JurisdictionId::new(jurisdiction),
            vec![MembershipCapability::Vote],
        )
        .await
        .expect("join_jurisdiction");
    commons
        .update_affiliation_status(
            &holder_id,
            &JurisdictionId::new(jurisdiction),
            MembershipStatus::Member,
        )
        .await
        .expect("seed Member standing");
    holder_id
}

pub async fn seed_charter(commons: &CommonsManager, domain_id: &str) {
    let charter = Charter::new(
        OrgType::Cooperative,
        domain_id.to_string(),
        domain_id.to_string(),
        GovernanceConfig::cooperative_default(),
        MembershipPolicy::default(),
        DisputePolicy::default(),
    );
    commons.store_charter(charter).await.expect("store_charter");
}

/// Governed steward appointment fixture: the exact internal call the governed
/// `AppointSteward` dispatch (`SdisServiceImpl::appoint_steward`) makes —
/// `register_steward(candidate, candidate, …, <proposal id>, Some(domain))`.
/// The full accepted-proposal → dispatch chain lives in icn-core, which the
/// gateway test crate does not depend on.
pub async fn seed_governed_steward(commons: &CommonsManager, did: &Did) {
    commons
        .register_steward(
            did,
            did,
            365,
            100,
            "prop-governed-appoint-steward".to_string(),
            Some(DOMAIN_ID.to_string()),
            vec![],
        )
        .await
        .expect("governed register_steward");
}
