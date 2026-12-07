//! S46 Phase A2, gateway level: a roster or steward listing that cannot be read completely from
//! authoritative Commons state is answered 5xx — never `200 []` or a silently shortened `200`.
//!
//! - `GET /v1/membership/list/{j}` with one unreadable holder primary in the real
//!   `commons.sled` → 500 (`CommonsListingError::Invalid` → `GatewayError::InternalError`).
//!   Control: the same store without the planted row → 200 listing the caller.
//! - `GET /v1/steward` and `GET /v1/steward/attesters` with one unreadable steward primary
//!   → 500. Control → 200 with the seeded steward.
//!
//! The 503 arm (`Unavailable` → `ServiceUnavailable`) needs a scan failure. sled offers no
//! deterministic scan fault and `CommonsHandle` has no public backend-injection constructor
//! (adding one is out of A2's API scope), so that mapping is pinned by the unit tests in
//! `api/membership/mod.rs` and the store/inner-level F2/S2 in `icn-commons/tests/fallible_listing.rs`.
//!
//! Harness reused from `e2e_member_standing_gate.rs`: the challenge/verify JWT minting
//! (`get_jwt`, lines 42-74 there), the `AuthManager::with_self_asserted_coop` +
//! `SessionAuthority::evaluator` + `IpRateLimiter::new_for_auth` app data (lines 127-157), and
//! the anchor → holder → join → Member seeding (lines 180-224). Routes are mounted as
//! `server.rs` mounts them (`/v1/{membership,steward}` behind `jwt_auth`), minus the trust rate
//! limiter, as `steward_office_support/mod.rs` also does. Corrupt rows are planted through a raw
//! `SledCommonsStore` between two opens of the same path (the drop-and-reopen pattern of
//! `icn-commons/tests/commons_persistence.rs`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use actix_web::{test, web, App};
use actix_web_httpauth::middleware::HttpAuthentication;
use icn_commons::store::{
    CommonsStore, CommonsStoreBackend, SledCommonsStore, HOLDER_PREFIX, STEWARD_PREFIX,
};
use icn_gateway::{
    api, auth::AuthManager, commons_mgr::CommonsManager, middleware::jwt_auth,
    rate_limit::IpRateLimiter,
};
use icn_governance::StewardRecord;
use icn_identity::{
    commons::{JurisdictionId, MembershipCapability, MembershipStatus},
    Did, IdentityBundle, KeyPair,
};
use serde_json::{json, Value};

const JURISDICTION: &str = "a2-roster-coop";

/// Challenge/verify JWT minting, as in `e2e_member_standing_gate.rs::get_jwt`.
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

    let nonce_bytes = hex::decode(&nonce).expect("hex nonce");
    let signature = bundle.sign(&nonce_bytes).expect("sign");
    let sig_hex = hex::encode(signature.to_bytes());

    let verify_req = test::TestRequest::post()
        .uri("/v1/auth/verify")
        .set_json(json!({
            "did": did,
            "signature": sig_hex,
            "coop_id": "a2-roster-test",
            "scopes": ["governance:read", "governance:write"]
        }))
        .to_request();
    let token_resp: Value = test::call_and_read_body_json(app, verify_req).await;
    token_resp["token"].as_str().expect("token").to_string()
}

/// `/v1/auth/*` plus `/v1/membership` and `/v1/steward` behind `jwt_auth`, sharing one
/// `CommonsManager`, as `server.rs` mounts them.
async fn build_app(
    commons_mgr: Arc<CommonsManager>,
) -> impl actix_web::dev::Service<
    actix_http::Request,
    Response = actix_web::dev::ServiceResponse,
    Error = actix_web::Error,
> {
    let auth_manager = Arc::new(
        AuthManager::new(b"a2-roster-test-jwt-secret-32bytes".to_vec())
            .with_self_asserted_coop(true),
    );
    let ip_limiter = Arc::new(IpRateLimiter::new_for_auth());

    test::init_service(
        App::new()
            .app_data(web::Data::new(auth_manager.clone()))
            // Authority composition boundary (#2436/#2437): `jwt_auth` fails closed without
            // the session authority the production composition installs.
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
                        web::scope("/membership")
                            .configure(api::membership::configure)
                            .wrap(HttpAuthentication::bearer(jwt_auth)),
                    ),
            ),
    )
    .await
}

/// Enroll `actor` as a full Member of [`JURISDICTION`] in the sled store at `path`, then
/// release the store. Returns the actor's holder id.
async fn seed_member(path: &Path, actor: &IdentityBundle) -> String {
    let commons_mgr = CommonsManager::with_sled_path(path).expect("open commons.sled");
    let voucher = KeyPair::generate().expect("voucher KeyPair");
    let anchor = commons_mgr
        .create_anchor_from_enrollment(actor.did(), Some(voucher.did()))
        .await
        .expect("create_anchor_from_enrollment");
    let holder = commons_mgr
        .create_holder_from_anchor(&hex::encode(anchor.id()), actor.did())
        .await
        .expect("create_holder_from_anchor");
    let holder_id = hex::encode(holder.id());
    commons_mgr
        .join_jurisdiction(
            &holder_id,
            JurisdictionId::new(JURISDICTION),
            vec![MembershipCapability::Vote],
        )
        .await
        .expect("join_jurisdiction");
    commons_mgr
        .update_affiliation_status(
            &holder_id,
            &JurisdictionId::new(JURISDICTION),
            MembershipStatus::Member,
        )
        .await
        .expect("update_affiliation_status to Member");
    commons_mgr.flush().await.expect("flush");
    holder_id
}

fn principal() -> Did {
    KeyPair::generate().expect("KeyPair").did().clone()
}

/// Write one active, unexpired steward (an attester) through the real writer, which files the
/// by-DID index beside the primary.
fn seed_steward(path: &Path) {
    let store = CommonsStore::new(SledCommonsStore::open(path).expect("open commons.sled"));
    let start = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs();
    let steward = StewardRecord::new(
        principal(),
        principal(),
        start,
        start + 365 * 86_400,
        1_000,
        "governance-proposal".to_string(),
    );
    store.put_steward(&steward).expect("put_steward");
    store.backend().flush().expect("flush");
}

/// Plant one primary row of the right key shape (64 lowercase hex) whose value is not a record.
fn plant_unreadable_primary(path: &Path, prefix: &[u8]) {
    let raw = SledCommonsStore::open(path).expect("reopen commons.sled raw");
    let mut key = prefix.to_vec();
    key.extend_from_slice(hex::encode([0xee; 32]).as_bytes());
    raw.put(&key, b"not json").expect("plant row");
    raw.flush().expect("flush");
}

async fn get_status_and_body(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    uri: &str,
    token: &str,
) -> (u16, Value) {
    let resp = test::call_service(
        app,
        test::TestRequest::get()
            .uri(uri)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request(),
    )
    .await;
    let status = resp.status().as_u16();
    let body = test::read_body(resp).await;
    let json = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (status, json)
}

/// Seed the roster at a fresh path, optionally plant an unreadable holder primary, reopen, and
/// GET the roster as the seeded member.
async fn roster_response(plant: bool) -> (u16, Value, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("commons.sled");
    let actor = IdentityBundle::generate().expect("IdentityBundle");
    let holder_id = seed_member(&path, &actor).await;
    if plant {
        plant_unreadable_primary(&path, HOLDER_PREFIX);
    }

    let commons_mgr = Arc::new(CommonsManager::with_sled_path(&path).expect("reopen commons.sled"));
    let app = build_app(commons_mgr).await;
    let token = get_jwt(&app, &actor.did().to_string(), &actor).await;
    let (status, body) =
        get_status_and_body(&app, &format!("/v1/membership/list/{JURISDICTION}"), &token).await;
    (status, body, holder_id)
}

/// Control: a completely readable roster answers 200 and lists the caller.
#[actix_web::test]
async fn roster_readable_answers_200_with_the_caller() {
    let (status, body, holder_id) = roster_response(false).await;
    assert_eq!(status, 200, "readable roster: {body}");
    let items = body["items"].as_array().expect("paginated items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["holder_id"], json!(holder_id));
}

/// One unreadable holder primary: the roster is refused 5xx (500, Invalid), not `200 []` and
/// not a `200` that silently omits the row. The caller's own standing check (a point lookup)
/// still passes, so this is not a 403.
#[actix_web::test]
async fn roster_with_unreadable_holder_row_is_5xx_not_200() {
    let (status, body, _) = roster_response(true).await;
    assert_ne!(
        status, 200,
        "an unreadable roster must not answer 200: {body}"
    );
    assert_eq!(status, 500, "invalid persisted state is a 500: {body}");
}

/// Seed a steward at a fresh path, optionally plant an unreadable steward primary, reopen, and
/// GET `uri` as an authenticated caller.
async fn steward_response(plant: bool, uri: &str) -> (u16, Value) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("commons.sled");
    seed_steward(&path);
    if plant {
        plant_unreadable_primary(&path, STEWARD_PREFIX);
    }

    let commons_mgr = Arc::new(CommonsManager::with_sled_path(&path).expect("reopen commons.sled"));
    let app = build_app(commons_mgr).await;
    let caller = IdentityBundle::generate().expect("IdentityBundle");
    let token = get_jwt(&app, &caller.did().to_string(), &caller).await;
    get_status_and_body(&app, uri, &token).await
}

/// Control: a readable steward keyspace answers 200 with the seeded steward on both listings.
#[actix_web::test]
async fn steward_listings_readable_answer_200() {
    for uri in ["/v1/steward", "/v1/steward/attesters"] {
        let (status, body) = steward_response(false, uri).await;
        assert_eq!(status, 200, "{uri}: {body}");
        assert_eq!(body.as_array().expect("array").len(), 1, "{uri}");
    }
}

/// One unreadable steward primary: both steward listings are 500, not a shortened 200.
#[actix_web::test]
async fn steward_listings_with_unreadable_row_are_500() {
    for uri in ["/v1/steward", "/v1/steward/attesters"] {
        let (status, body) = steward_response(true, uri).await;
        assert_eq!(status, 500, "{uri}: {body}");
    }
}
