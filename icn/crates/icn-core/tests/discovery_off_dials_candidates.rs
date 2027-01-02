#![allow(clippy::unwrap_used, clippy::expect_used)]
//! With discovery off, a fresh connection candidate IS dialed (T-D4, discovery half).
//!
//! `handle_connection_candidate` skips a dial when `get_peers()` already contains the
//! candidate's DID. `get_peers()` returns the mDNS-discovered list, not live connections, so
//! the answer depends on whether discovery runs. With `network.mdns_enabled = false` the list
//! is permanently empty and every fresh candidate is dialed. This pins that disclosed side
//! effect of making `mdns_enabled` effective.
//!
//! Observation is a real datagram: the candidate's local address is a UDP socket owned by the
//! test, and the dial shows up as the QUIC Initial packet that socket receives. The
//! complementary half (discovery ON and the DID already in the list => no dial) needs a second
//! node that real mDNS has discovered, which is not reproducible in an arbitrary environment;
//! it is deliberately not asserted here and is recorded as not covered.

use icn_core::config::NatDialConfig;
use icn_core::supervisor::init_notifications::handle_connection_candidate;
use icn_identity::IdentityBundle;
use icn_net::{
    CandidateCache, ConnectionCandidate, IncomingMessageHandler, NetworkActor, NetworkMessage,
};
use std::net::UdpSocket;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_candidate_is_dialed_when_discovery_is_off() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    // The "remote" node: a UDP socket that records whether anything dials it.
    let remote = UdpSocket::bind("127.0.0.1:0").unwrap();
    remote
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let remote_addr = remote.local_addr().unwrap();

    let own = IdentityBundle::generate().unwrap();
    let own_did = own.did().clone();
    let peer_did = IdentityBundle::generate().unwrap().did().clone();

    let (shutdown, _) = broadcast::channel(1);
    let handler: IncomingMessageHandler = Arc::new(|_msg: NetworkMessage| {});
    let listen_port = portpicker::pick_unused_port().expect("no free port");
    let handle = NetworkActor::spawn_with_mdns(
        own,
        format!("127.0.0.1:{listen_port}").parse().unwrap(),
        shutdown.clone(),
        Some(handler),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        false,
    )
    .await
    .expect("the actor must start");

    // Precondition the dial decision rests on: with discovery off the list is empty.
    assert!(handle.get_peers().await.unwrap().is_empty());

    let candidate = ConnectionCandidate::new(peer_did, remote_addr, None, None);
    let entry = serde_json::to_vec(&candidate).unwrap();
    let cache = Arc::new(CandidateCache::new(own_did));
    let task = tokio::spawn(handle_connection_candidate(
        entry,
        cache,
        handle.clone(),
        NatDialConfig::default(),
    ));

    let received = tokio::task::spawn_blocking(move || {
        let mut buf = [0u8; 2048];
        remote.recv_from(&mut buf).map(|(n, _)| n)
    })
    .await
    .unwrap();
    let n = received.expect(
        "the candidate must be dialed when discovery is off: no datagram reached the remote socket",
    );
    assert!(n > 0, "a QUIC Initial datagram is expected");

    task.abort();
    let _ = shutdown.send(());
}
