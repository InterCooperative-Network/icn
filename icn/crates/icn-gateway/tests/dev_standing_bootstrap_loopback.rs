//! Loopback containment for the dev/demo-only standing bootstrap
//! (`POST /v1/commons/dev/bootstrap-standing`).
//!
//! The bootstrap mints Strong personhood and Member standing for the caller.
//! Like the SDIS admin/dev endpoints it is mounted only when the opt-in
//! (`ICN_ENABLE_ADMIN_ENDPOINTS=true`) AND an explicit `test`/`rehearsal`
//! posture AND a loopback bind all hold. Off loopback the route does not exist.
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
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};

const BOOTSTRAP_PATH: &str = "/v1/commons/dev/bootstrap-standing";
const JURISDICTION: &str = "regression-dev-coop";

const INV_LOOPBACK: &str = "the dev standing bootstrap mints personhood and Member standing; \
     it must never be reachable on a non-loopback bind, whatever the opt-in and posture say";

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

/// Build the commons scope exactly as the gateway server does for `bind`:
/// the default routes plus the dev routes gated on the env and the bind.
async fn build_app(
    commons_mgr: Arc<CommonsManager>,
    bind: SocketAddr,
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
                            .configure(api::commons::configure_dev_routes(
                                api::commons::dev_bootstrap_standing_mountable_from_env(&bind),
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

/// Run the bootstrap as a fresh caller against a gateway bound to `bind`;
/// returns (status, body, state_written).
async fn attempt_bootstrap(bind: &str) -> (StatusCode, String, bool) {
    let bind: SocketAddr = bind.parse().expect("bind addr");
    let commons = Arc::new(CommonsManager::new());
    let bundle = IdentityBundle::generate().expect("identity bundle");
    let app = build_app(commons.clone(), bind).await;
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
    // Any commons state for the caller: a personhood anchor (the first write
    // of the bootstrap) or a holder record.
    let anchor_written = commons
        .get_anchor_by_did(bundle.did())
        .await
        .expect("get_anchor_by_did")
        .is_some();
    let holder_written = commons
        .get_holder_by_did(bundle.did())
        .await
        .expect("get_holder_by_did")
        .is_some();
    (status, body, anchor_written || holder_written)
}

/// opt-in + explicit dev posture + loopback (v4 and v6): available, and the
/// caller gets a holder.
#[actix_web::test]
async fn bootstrap_available_on_loopback_with_optin_and_posture() {
    for (mode, bind) in [
        ("test", "127.0.0.1:8080"),
        ("rehearsal", "127.0.0.1:0"),
        ("test", "[::1]:8080"),
    ] {
        let _env = EnvGuard::acquire(Some("true"), Some(mode));
        let (status, body, state_written) = attempt_bootstrap(bind).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "mode={mode} bind={bind} body={body}"
        );
        assert!(state_written, "mode={mode} bind={bind}");
    }
}

/// opt-in + explicit dev posture on a NON-loopback bind: the route is not
/// mounted (404) and nothing is written.
#[actix_web::test]
async fn bootstrap_not_mounted_off_loopback_even_with_optin_and_posture() {
    for mode in ["test", "rehearsal"] {
        for bind in [
            "0.0.0.0:8080",
            "[::]:8080",
            "192.168.1.20:8080",
            "10.0.0.5:8080",
        ] {
            let _env = EnvGuard::acquire(Some("true"), Some(mode));
            let (status, body, state_written) = attempt_bootstrap(bind).await;
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "INVARIANT VIOLATED: {INV_LOOPBACK}; mode={mode} bind={bind} got {status} body={body}"
            );
            assert!(
                !state_written,
                "INVARIANT VIOLATED: {INV_LOOPBACK}; mode={mode} bind={bind}: state was written"
            );
        }
    }
}

/// Without the opt-in or the posture, loopback alone never makes it available.
#[actix_web::test]
async fn loopback_alone_does_not_enable_bootstrap() {
    for (admin, mode) in [
        (None, None),
        (None, Some("test")),
        (Some("true"), None),
        (Some("true"), Some("production")),
    ] {
        let _env = EnvGuard::acquire(admin, mode);
        let (status, body, state_written) = attempt_bootstrap("127.0.0.1:8080").await;
        assert!(
            status == StatusCode::NOT_FOUND || status == StatusCode::FORBIDDEN,
            "admin={admin:?} mode={mode:?}: got {status} body={body}"
        );
        assert!(!state_written, "admin={admin:?} mode={mode:?}");
    }
}
