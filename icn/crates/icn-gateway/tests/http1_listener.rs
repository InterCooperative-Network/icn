//! HTTP/1.1 listener regression tests.
//!
//! The gateway binds plain TCP listeners, which speak HTTP/1.x only. The
//! `http2` feature of `actix-web` is therefore switched off. These tests use a
//! real listener to pin what that leaves in place: persistent HTTP/1.1
//! connections work, and a plain listener does not answer in HTTP/2.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::net::TcpListener;
use std::time::Duration;

use actix_web::{web, App, HttpResponse, HttpServer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const WAIT: Duration = Duration::from_secs(3);

async fn pong() -> HttpResponse {
    HttpResponse::Ok().body("pong")
}

async fn start_server() -> (actix_web::dev::ServerHandle, String) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
    let address = listener.local_addr().expect("test server address");
    let server = HttpServer::new(|| App::new().route("/ping", web::get().to(pong)))
        .workers(1)
        .listen(listener)
        .expect("listen on test socket")
        .run();
    let handle = server.handle();
    actix_web::rt::spawn(server);
    (handle, address.to_string())
}

/// Reads one response with a `Content-Length` body and leaves the rest unread.
async fn read_response(stream: &mut TcpStream) -> (String, Vec<u8>) {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let byte = tokio::time::timeout(WAIT, stream.read_u8())
            .await
            .expect("timed out waiting for response head")
            .expect("read response head");
        head.push(byte);
    }
    let head = String::from_utf8(head).expect("UTF-8 response head");
    let length: usize = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| value.trim().parse().expect("numeric content length"))
        .expect("content-length header");
    let mut body = vec![0; length];
    tokio::time::timeout(WAIT, stream.read_exact(&mut body))
        .await
        .expect("timed out waiting for response body")
        .expect("read response body");
    (head, body)
}

#[actix_web::test]
async fn one_connection_serves_consecutive_http1_requests() {
    let (server, address) = start_server().await;
    let mut stream = TcpStream::connect(&address)
        .await
        .expect("connect to test server");
    let request = format!("GET /ping HTTP/1.1\r\nHost: {address}\r\n\r\n");

    for _ in 0..2 {
        stream
            .write_all(request.as_bytes())
            .await
            .expect("send request");
        let (head, body) = read_response(&mut stream).await;
        assert!(
            head.starts_with("HTTP/1.1 200"),
            "expected HTTP/1.1 200, received {head}"
        );
        assert_eq!(body, b"pong");
    }
    server.stop(true).await;
}

#[actix_web::test]
async fn plain_listener_does_not_answer_in_http2() {
    let (server, address) = start_server().await;
    let mut stream = TcpStream::connect(&address)
        .await
        .expect("connect to test server");
    stream
        .write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n")
        .await
        .expect("send HTTP/2 connection preface");

    // The server may refuse in HTTP/1.1, close, or wait. Any of those is
    // acceptable; an HTTP/2 SETTINGS frame is not.
    let mut reply = Vec::new();
    drop(tokio::time::timeout(WAIT, stream.read_to_end(&mut reply)).await);
    assert!(
        reply.is_empty() || reply.starts_with(b"HTTP/1.1 "),
        "plain listener answered an HTTP/2 preface with {reply:?}"
    );
    server.stop(true).await;
}
