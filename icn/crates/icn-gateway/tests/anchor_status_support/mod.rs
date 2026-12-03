//! Test support for the anchor-status tests (`anchor_status_governed.rs`).
//!
//! Principle under test: **authentication establishes the principal; it does
//! NOT establish authority over another party's personhood anchor.** Anchor
//! status must be derived from verified institutional state, never from caller
//! requests.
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
pub use icn_identity::{AnchorStatus, Did, IdentityBundle, KeyPair};
pub use serde_json::{json, Value};
pub use std::sync::Arc;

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

/// Router mounting `/v1/commons` behind `jwt_auth`, exactly as `server.rs`
/// mounts it (minus the trust rate limiter, which no other gateway route test
/// installs either).
pub async fn build_app(
    commons_mgr: Arc<CommonsManager>,
) -> impl actix_web::dev::Service<
    actix_http::Request,
    Response = actix_web::dev::ServiceResponse,
    Error = actix_web::Error,
> {
    let auth_manager = Arc::new(
        AuthManager::new(b"regression-harness-jwt-secret-32b".to_vec())
            .with_self_asserted_coop(true),
    );
    let ip_limiter = Arc::new(IpRateLimiter::new_for_auth());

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
                        web::scope("/commons")
                            .configure(api::commons::configure)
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
