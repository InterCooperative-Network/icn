//! Posture gate for the dev/demo-only standing bootstrap
//! (`POST /v1/commons/dev/bootstrap-standing`).
//!
//! The bootstrap mints Strong personhood and Member standing for the caller,
//! so it is available only with `ICN_ENABLE_ADMIN_ENDPOINTS=true` AND an
//! explicit `test` or `rehearsal` posture; an unset or unrecognized posture is
//! not a development posture.
//!
//! Env isolation: this file is its OWN test binary (own process). Every test in
//! it holds `ENV_TEST_LOCK` for its whole body, so no test in this binary can
//! observe another's env mutation. Do not add tests here that skip the guard.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    // The env guard serializes process-global env across async tests; the lock
    // is intentionally held across request `.await`s.
    clippy::await_holding_lock
)]

use actix_web::{http::StatusCode, test, web, App};
use actix_web_httpauth::middleware::HttpAuthentication;
use icn_gateway::{
    api, auth::AuthManager, commons_mgr::CommonsManager, middleware::jwt_auth,
    rate_limit::IpRateLimiter,
};
use icn_identity::IdentityBundle;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, MutexGuard};

const BOOTSTRAP_PATH: &str = "/v1/commons/dev/bootstrap-standing";
const JURISDICTION: &str = "regression-dev-coop";

const INV_POSTURE: &str = "dev bootstrap is not an operational authority path: an unset \
     governance posture is not a dev posture, so the opt-in flag alone must not mint \
     personhood or Member standing";

static ENV_TEST_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    prior_admin: Option<String>,
    prior_mode: Option<String>,
}

impl EnvGuard {
    fn acquire(admin: Option<&str>, mode: Option<&str>) -> Self {
        let lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prior_admin = std::env::var("ICN_ENABLE_ADMIN_ENDPOINTS").ok();
        let prior_mode = std::env::var("ICN_GOVERNANCE_BUILD_MODE").ok();
        set_or_clear("ICN_ENABLE_ADMIN_ENDPOINTS", admin);
        set_or_clear("ICN_GOVERNANCE_BUILD_MODE", mode);
        Self {
            _lock: lock,
            prior_admin,
            prior_mode,
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        set_or_clear("ICN_ENABLE_ADMIN_ENDPOINTS", self.prior_admin.as_deref());
        set_or_clear("ICN_GOVERNANCE_BUILD_MODE", self.prior_mode.as_deref());
    }
}

fn set_or_clear(key: &str, value: Option<&str>) {
    match value {
        Some(v) => std::env::set_var(key, v),
        None => std::env::remove_var(key),
    }
}

async fn build_app(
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
    test::init_service(
        App::new()
            .app_data(web::Data::new(auth_manager.clone()))
            .app_data(web::Data::new(Arc::new(
                icn_gateway::session_authority::SessionAuthority::evaluator(auth_manager.clone()),
            )))
            .app_data(web::Data::new(Arc::new(IpRateLimiter::new_for_auth())))
            .app_data(web::Data::new(commons_mgr))
            .service(
                web::scope("/v1")
                    .service(api::auth::challenge)
                    .service(api::auth::verify)
                    .service(
                        web::scope("/commons")
                            .configure(api::commons::configure)
                            // A loopback gateway: the dev route is mounted
                            // exactly when the env gates hold.
                            .configure(api::commons::configure_dev_routes(
                                api::commons::dev_bootstrap_standing_mountable_from_env(
                                    &std::net::SocketAddr::from(([127, 0, 0, 1], 8080)),
                                ),
                            ))
                            .wrap(HttpAuthentication::bearer(jwt_auth)),
                    ),
            ),
    )
    .await
}

async fn jwt(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    bundle: &IdentityBundle,
) -> String {
    let did = bundle.did().to_string();
    let challenge: Value = test::call_and_read_body_json(
        app,
        test::TestRequest::post()
            .uri("/v1/auth/challenge")
            .set_json(json!({ "did": did }))
            .to_request(),
    )
    .await;
    let nonce = hex::decode(challenge["nonce"].as_str().expect("nonce")).expect("hex nonce");
    let sig = bundle.sign(&nonce).expect("sign nonce");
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

/// Run the bootstrap as a fresh caller; returns (status, body, holder_created).
async fn attempt_bootstrap() -> (StatusCode, String, bool) {
    let commons = Arc::new(CommonsManager::new());
    let bundle = IdentityBundle::generate().expect("identity bundle");
    let app = build_app(commons.clone()).await;
    let token = jwt(&app, &bundle).await;

    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri(BOOTSTRAP_PATH)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(json!({ "jurisdiction_id": JURISDICTION }))
            .to_request(),
    )
    .await;
    let status = resp.status();
    let body = String::from_utf8_lossy(&test::read_body(resp).await).into_owned();
    let holder_created = commons
        .get_holder_by_did(bundle.did())
        .await
        .expect("get_holder_by_did")
        .is_some();
    (status, body, holder_created)
}

fn is_unavailable(status: StatusCode) -> bool {
    status == StatusCode::FORBIDDEN || status == StatusCode::NOT_FOUND
}

/// CONTROL (GREEN): with the opt-in unset the route is unavailable (403 today;
/// 404 accepted if a fix stops mounting it) and mints nothing.
#[actix_web::test]
async fn control_bootstrap_unavailable_when_opt_in_unset() {
    let _env = EnvGuard::acquire(None, None);
    let (status, body, holder_created) = attempt_bootstrap().await;
    assert!(
        is_unavailable(status),
        "bootstrap must be unavailable without ICN_ENABLE_ADMIN_ENDPOINTS; got {status} body={body}"
    );
    assert!(
        !holder_created,
        "no holder/personhood may be minted when disabled"
    );
}

/// CONTROL (GREEN): explicit Production posture refuses even with the opt-in.
#[actix_web::test]
async fn control_bootstrap_unavailable_in_production_posture() {
    let _env = EnvGuard::acquire(Some("true"), Some("production"));
    let (status, body, holder_created) = attempt_bootstrap().await;
    assert!(
        is_unavailable(status),
        "bootstrap must be unavailable in Production posture; got {status} body={body}"
    );
    assert!(
        !holder_created,
        "no holder/personhood may be minted in Production"
    );
}

/// CONTROL (GREEN): an explicit dev posture (`test`) with the opt-in still
/// works — the fix must not remove the deliberate local-demo path.
#[actix_web::test]
async fn control_bootstrap_available_in_explicit_test_posture() {
    let _env = EnvGuard::acquire(Some("true"), Some("test"));
    let (status, body, holder_created) = attempt_bootstrap().await;
    assert_eq!(
        status,
        StatusCode::OK,
        "explicit dev posture + opt-in must still bootstrap; body={body}"
    );
    assert!(holder_created);
}

/// RED: opt-in set, posture UNSET (an unset posture resolves to Bootstrap).
/// Today: 200 and a Strong holder with Member standing is minted.
#[actix_web::test]
async fn red_bootstrap_refused_when_posture_unset() {
    let _env = EnvGuard::acquire(Some("true"), None);
    let (status, body, holder_created) = attempt_bootstrap().await;
    assert!(
        is_unavailable(status),
        "INVARIANT VIOLATED: {INV_POSTURE}; got {status} body={body}"
    );
    assert!(
        !holder_created,
        "INVARIANT VIOLATED: {INV_POSTURE} — no holder/personhood may be minted"
    );
}

/// Configuration matrix: only an EXPLICIT `test` or `rehearsal` posture,
/// together with the opt-in, enables the bootstrap. Every other posture value
/// (empty, explicit `bootstrap`, `production` in any case, malformed) refuses
/// and mints nothing; the opt-in alone never suffices.
#[actix_web::test]
async fn posture_matrix_enables_only_explicit_dev_postures() {
    let cases: &[(Option<&str>, Option<&str>, bool)] = &[
        (Some("true"), Some("test"), true),
        (Some("true"), Some(" Rehearsal "), true),
        (Some("true"), Some("rehearsal"), true),
        (Some("true"), Some(""), false),
        (Some("true"), Some("bootstrap"), false),
        (Some("true"), Some("PRODUCTION"), false),
        (Some("true"), Some("prod"), false),
        (Some("true"), Some("test,production"), false),
        (Some("false"), Some("test"), false),
        (None, Some("rehearsal"), false),
    ];
    for (admin, mode, enabled) in cases {
        let _env = EnvGuard::acquire(*admin, *mode);
        let (status, body, holder_created) = attempt_bootstrap().await;
        if *enabled {
            assert_eq!(
                status,
                StatusCode::OK,
                "admin={admin:?} mode={mode:?} body={body}"
            );
            assert!(holder_created, "admin={admin:?} mode={mode:?}");
        } else {
            assert!(
                is_unavailable(status),
                "admin={admin:?} mode={mode:?}: expected refusal, got {status} body={body}"
            );
            assert!(
                !holder_created,
                "admin={admin:?} mode={mode:?}: nothing may be minted"
            );
        }
    }
}
