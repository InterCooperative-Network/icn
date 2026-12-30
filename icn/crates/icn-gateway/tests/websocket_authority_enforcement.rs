//! Assembled WebSocket continuing-authorization regression tests.
//!
//! These use a real TCP listener, the production WebSocket handler, and the
//! production `WsSession` actor. They prove that retaining a connection after
//! initial authentication does not retain protected event or backfill access.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::fmt::Debug;
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

use actix_codec::Framed;
use actix_http::ws::{Codec, Frame, Message};
use actix_web::{web, App, HttpServer};
use futures::{Sink, SinkExt, Stream, StreamExt};
use icn_gateway::auth::{AuthManager, TokenClaims};
use icn_gateway::events::{EventBroadcaster, GatewayEvent};
use icn_gateway::session_authority::SessionAuthority;
use icn_identity::IdentityBundle;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const SECRET: &[u8] = b"websocket-authority-integration-secret";
const COOP_ID: &str = "test-coop";

fn authority_and_token(ttl: Duration) -> (Arc<SessionAuthority>, String, TokenClaims) {
    let auth = Arc::new(AuthManager::new(SECRET.to_vec()).with_token_ttl(ttl));
    let authority = Arc::new(SessionAuthority::evaluator(auth.clone()));
    let identity = IdentityBundle::generate().expect("test identity");
    let token = auth
        .issue_token(identity.did(), COOP_ID, vec!["coop:read".to_string()])
        .expect("test token");
    let claims = auth.verify_token(&token).expect("test claims");
    (authority, token, claims)
}

async fn start_server(
    authority: Arc<SessionAuthority>,
    broadcaster: Arc<EventBroadcaster>,
) -> (actix_web::dev::ServerHandle, String) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
    let address = listener.local_addr().expect("test server address");
    let server = HttpServer::new(move || {
        App::new()
            .app_data(web::Data::new(authority.clone()))
            .app_data(web::Data::new(broadcaster.clone()))
            .service(icn_gateway::api::websocket::websocket)
    })
    .listen(listener)
    .expect("listen on test socket")
    .run();
    let handle = server.handle();
    actix_web::rt::spawn(server);
    (handle, address.to_string())
}

// Fixed RFC 6455 example nonce used by the synthetic client below.
const ACCEPT: &str = "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=";

fn valid_upgrade(head: &str) -> bool {
    let mut lines = head.lines();
    let mut status = lines.next().unwrap_or_default().split_ascii_whitespace();
    if status.next() != Some("HTTP/1.1") || status.next() != Some("101") {
        return false;
    }
    let mut upgrade = false;
    let mut connection = false;
    let mut accept = false;
    for line in lines.take_while(|s| !s.is_empty()) {
        let Some((name, value)) = line.split_once(':') else {
            return false;
        };
        let has = |token: &str| {
            value
                .split(',')
                .any(|v| v.trim().eq_ignore_ascii_case(token))
        };
        if name.eq_ignore_ascii_case("upgrade") {
            upgrade |= has("websocket");
        } else if name.eq_ignore_ascii_case("connection") {
            connection |= has("upgrade");
        } else if name.eq_ignore_ascii_case("sec-websocket-accept") {
            if accept || value.trim() != ACCEPT {
                return false;
            }
            accept = true;
        }
    }
    upgrade && connection && accept
}

#[test]
fn upgrade_requires_all_three_response_headers() {
    let head = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: WebSocket\r\n\
         connection: keep-alive, Upgrade\r\nSec-WebSocket-Accept: {ACCEPT}\r\n\r\n"
    );
    assert!(valid_upgrade(&head));
    for field in ["Upgrade:", "connection:", "Sec-WebSocket-Accept:"] {
        assert!(!valid_upgrade(&head.replace(field, "Other:")));
    }
    assert!(!valid_upgrade(&head.replace(ACCEPT, "incorrect")));
    assert!(!valid_upgrade(&head.replace("101", "1010")));
}

/// Opens a WebSocket to the test server over plain HTTP/1.1.
///
/// The upgrade request is written by hand so that the test needs no HTTP
/// client crate. The response head is read one byte at a time so that no
/// WebSocket frame is consumed before the codec takes over.
async fn connect(address: &str) -> Framed<TcpStream, Codec> {
    let mut stream = TcpStream::connect(address)
        .await
        .expect("connect to test server");
    let request = format!(
        "GET /ws/{COOP_ID} HTTP/1.1\r\n\
         Host: {address}\r\n\
         Connection: Upgrade\r\n\
         Upgrade: websocket\r\n\
         Sec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         \r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("send upgrade request");
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let byte = tokio::time::timeout(Duration::from_secs(3), stream.read_u8())
            .await
            .expect("timed out waiting for upgrade response")
            .expect("read upgrade response");
        head.push(byte);
    }
    let head = String::from_utf8_lossy(&head);
    assert!(
        valid_upgrade(&head),
        "expected a WebSocket upgrade, received {head}"
    );
    Framed::new(stream, Codec::new().client_mode())
}

async fn authenticate<S, E>(socket: &mut S, token: &str)
where
    S: Sink<Message, Error = E> + Stream<Item = Result<Frame, E>> + Unpin,
    E: Debug,
{
    socket
        .send(Message::Text(
            serde_json::json!({ "type": "Auth", "token": token })
                .to_string()
                .into(),
        ))
        .await
        .expect("send auth frame");
    let response = next_text(socket).await;
    assert!(
        response.contains("\"type\":\"AuthOk\""),
        "expected AuthOk, received {response}"
    );
}

async fn next_text<S, E>(socket: &mut S) -> String
where
    S: Stream<Item = Result<Frame, E>> + Unpin,
    E: Debug,
{
    let frame = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .expect("timed out waiting for WebSocket frame")
        .expect("WebSocket stream ended")
        .expect("WebSocket protocol error");
    match frame {
        Frame::Text(bytes) => String::from_utf8(bytes.to_vec()).expect("UTF-8 server message"),
        other => panic!("expected text frame, received {other:?}"),
    }
}

fn protected_event() -> GatewayEvent {
    GatewayEvent::MemberAdded {
        coop_id: COOP_ID.to_string(),
        did: "did:icn:protected-member".to_string(),
        role: "member".to_string(),
    }
}

#[actix_web::test]
async fn revoked_connection_receives_no_live_event() {
    let (authority, token, claims) = authority_and_token(Duration::from_secs(3600));
    let broadcaster = Arc::new(EventBroadcaster::new());
    let (server, address) = start_server(authority.clone(), broadcaster.clone()).await;
    let mut socket = connect(&address).await;
    authenticate(&mut socket, &token).await;

    authority.revoke(&claims).expect("revoke credential");
    broadcaster.broadcast(COOP_ID, protected_event()).await;

    let response = next_text(&mut socket).await;
    assert!(
        response.contains("\"type\":\"AuthError\""),
        "revoked socket must close before event delivery: {response}"
    );
    assert!(!response.contains("\"type\":\"Event\""));
    server.stop(true).await;
}

#[actix_web::test]
async fn revoked_connection_receives_no_backfill() {
    let (authority, token, claims) = authority_and_token(Duration::from_secs(3600));
    let broadcaster = Arc::new(EventBroadcaster::new());
    broadcaster.broadcast(COOP_ID, protected_event()).await;
    let (server, address) = start_server(authority.clone(), broadcaster).await;
    let mut socket = connect(&address).await;
    authenticate(&mut socket, &token).await;

    authority.revoke(&claims).expect("revoke credential");
    socket
        .send(Message::Text(
            serde_json::json!({ "type": "Backfill", "after_seq": 0 })
                .to_string()
                .into(),
        ))
        .await
        .expect("send backfill request");

    let response = next_text(&mut socket).await;
    assert!(
        response.contains("\"type\":\"AuthError\""),
        "revoked socket must close before backfill delivery: {response}"
    );
    assert!(!response.contains("\"type\":\"Event\""));
    server.stop(true).await;
}

#[actix_web::test]
async fn expired_connection_receives_no_live_event() {
    let (authority, token, _claims) = authority_and_token(Duration::from_secs(1));
    let broadcaster = Arc::new(EventBroadcaster::new());
    let (server, address) = start_server(authority, broadcaster.clone()).await;
    let mut socket = connect(&address).await;
    authenticate(&mut socket, &token).await;

    tokio::time::sleep(Duration::from_secs(2)).await;
    broadcaster.broadcast(COOP_ID, protected_event()).await;

    let response = next_text(&mut socket).await;
    assert!(
        response.contains("\"type\":\"AuthError\""),
        "expired socket must close before event delivery: {response}"
    );
    assert!(!response.contains("\"type\":\"Event\""));
    server.stop(true).await;
}
