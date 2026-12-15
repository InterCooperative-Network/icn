#![allow(clippy::unwrap_used, clippy::expect_used)]
//! `network.mdns_enabled = false` must leave this process with no mDNS socket at all.
//!
//! `mdns_disabled.rs` reads a log line, which only proves that one code path was not
//! entered. Constructing an `mdns_sd::ServiceDaemon` is what binds UDP 5353 (v4 and v6) and
//! creates the daemon's loopback signal socket, so the operator-visible promise ("no
//! multicast socket") is about sockets, and this test observes sockets: every entry of
//! `/proc/net/udp` and `/proc/net/udp6` is joined to the socket inodes held by *this*
//! process (`/proc/self/fd/*` -> `socket:[inode]`), so a host daemon such as avahi that
//! legitimately owns 5353 is never attributed to the node under test.
//!
//! The test is one function with ordered phases in its own binary (the phases share the
//! process's file descriptors, so they must not run next to other tests):
//!
//! 0. observer self-check: a UDP socket this test binds must be reported as owned by this
//!    process and a wildcard one must classify as such; otherwise the observer cannot be
//!    trusted and the test FAILS as inconclusive.
//! 1. `mdns_enabled = false`: no owned socket on 5353, and the discovered-peer list is empty.
//! 2. positive control, `mdns_enabled = true`: the same observer must now see an owned 5353
//!    socket. If it does not, the environment cannot start mDNS and phase 1's absence proves
//!    nothing, so the test FAILS as inconclusive rather than passing vacuously.
//!
//! The multicast group membership (`/proc/net/igmp`, `/proc/net/igmp6`) is deliberately not
//! asserted: those tables are per interface, not per process, so a membership held by another
//! process on the host would be indistinguishable from ours. The 5353 sockets are the
//! per-process evidence of the same fact (membership is joined on those sockets).
#![cfg(target_os = "linux")]

use icn_identity::IdentityBundle;
use icn_net::{IncomingMessageHandler, NetworkActor, NetworkHandle, NetworkMessage};
use std::collections::HashSet;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

const MDNS_PORT: u16 = 5353;

/// A UDP socket in `/proc/net/udp{,6}` that belongs to this process.
#[derive(Debug, Clone, PartialEq, Eq)]
struct OwnedUdp {
    /// `local_address` column rendered `ip:port` (hex, as the kernel prints it).
    local_hex: String,
    port: u16,
    wildcard: bool,
    inode: u64,
}

/// Inodes of every socket this process holds open.
fn own_socket_inodes() -> HashSet<u64> {
    let mut inodes = HashSet::new();
    for entry in std::fs::read_dir("/proc/self/fd").expect("read /proc/self/fd") {
        let Ok(entry) = entry else { continue };
        let Ok(target) = std::fs::read_link(entry.path()) else {
            continue;
        };
        let target = target.to_string_lossy().into_owned();
        if let Some(rest) = target.strip_prefix("socket:[") {
            if let Some(num) = rest.strip_suffix(']') {
                if let Ok(inode) = num.parse::<u64>() {
                    inodes.insert(inode);
                }
            }
        }
    }
    inodes
}

/// UDP sockets of this process, from `/proc/net/udp` and `/proc/net/udp6`.
fn owned_udp_sockets() -> Vec<OwnedUdp> {
    let owned = own_socket_inodes();
    let mut found = Vec::new();
    for table in ["/proc/net/udp", "/proc/net/udp6"] {
        let text = std::fs::read_to_string(table).unwrap_or_default();
        for line in text.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            // sl local_address rem_address st tx:rx tr:when retrnsmt uid timeout inode ...
            if cols.len() < 10 {
                continue;
            }
            let Ok(inode) = cols[9].parse::<u64>() else {
                continue;
            };
            if inode == 0 || !owned.contains(&inode) {
                continue;
            }
            let Some((addr_hex, port_hex)) = cols[1].rsplit_once(':') else {
                continue;
            };
            let Ok(port) = u16::from_str_radix(port_hex, 16) else {
                continue;
            };
            found.push(OwnedUdp {
                local_hex: cols[1].to_string(),
                port,
                wildcard: addr_hex.chars().all(|c| c == '0'),
                inode,
            });
        }
    }
    found
}

fn owned_on_mdns_port() -> Vec<OwnedUdp> {
    owned_udp_sockets()
        .into_iter()
        .filter(|s| s.port == MDNS_PORT)
        .collect()
}

async fn spawn(mdns_enabled: bool, port: u16) -> (NetworkHandle, broadcast::Sender<()>) {
    let (shutdown, _) = broadcast::channel(1);
    let handler: IncomingMessageHandler = Arc::new(|_msg: NetworkMessage| {});
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let handle = NetworkActor::spawn_with_mdns(
        IdentityBundle::generate().unwrap(),
        addr,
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
        mdns_enabled,
    )
    .await
    .expect("the actor must start");
    (handle, shutdown)
}

/// Wait up to `limit` for `pred` over the owned 5353 sockets (the daemon binds from its own
/// thread, so the sockets appear shortly after `spawn` returns).
async fn wait_for_mdns_sockets(limit: Duration, want_present: bool) -> Vec<OwnedUdp> {
    let deadline = Instant::now() + limit;
    loop {
        let now = owned_on_mdns_port();
        if now.is_empty() != want_present || Instant::now() >= deadline {
            return now;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mdns_enabled_flag_controls_whether_this_process_owns_mdns_sockets() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    // Phase 0: the observer must see a socket we know we own, and must classify wildcards.
    let probe_v4 = UdpSocket::bind("0.0.0.0:0").unwrap();
    let probe_v6 = UdpSocket::bind("[::]:0").unwrap();
    let probe_lo = UdpSocket::bind("127.0.0.1:0").unwrap();
    let ports = [
        (probe_v4.local_addr().unwrap().port(), true),
        (probe_v6.local_addr().unwrap().port(), true),
        (probe_lo.local_addr().unwrap().port(), false),
    ];
    let seen = owned_udp_sockets();
    for (port, wildcard) in ports {
        let s = seen.iter().find(|s| s.port == port).unwrap_or_else(|| {
            panic!("INCONCLUSIVE: observer cannot see the probe socket on port {port}: {seen:?}")
        });
        assert_eq!(
            s.wildcard, wildcard,
            "INCONCLUSIVE: observer misclassified probe {s:?}"
        );
    }
    drop((probe_v4, probe_v6, probe_lo));

    // Another process (e.g. avahi) may hold 5353; it must not be attributed to us.
    assert!(
        owned_on_mdns_port().is_empty(),
        "fixture: this test process already owns a 5353 socket before spawning anything: {:?}",
        owned_on_mdns_port()
    );

    // Phase 1: disabled.
    let quic_port = portpicker::pick_unused_port().expect("no free port");
    let (handle, shutdown) = spawn(false, quic_port).await;
    // Give a (wrongly) constructed daemon time to bind; the daemon binds on its own thread.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let disabled_5353 = owned_on_mdns_port();
    let disabled_udp = owned_udp_sockets();
    let peers = handle.get_peers().await.expect("get_peers");
    let stats = handle.get_stats().await.expect("get_stats");
    assert!(
        disabled_5353.is_empty(),
        "mdns_enabled = false must leave this process with no UDP 5353 socket, found {disabled_5353:?}"
    );
    assert!(
        peers.is_empty(),
        "no discovery => empty peer list: {peers:?}"
    );
    assert_eq!(stats.peers_discovered, 0);
    let _ = shutdown.send(());
    drop(handle);
    tokio::time::sleep(Duration::from_millis(500)).await;

    // Phase 2: positive control.
    let quic_port = portpicker::pick_unused_port().expect("no free port");
    let (handle, shutdown) = spawn(true, quic_port).await;
    let enabled_5353 = wait_for_mdns_sockets(Duration::from_secs(10), true).await;
    let enabled_udp = owned_udp_sockets();
    assert!(
        !enabled_5353.is_empty(),
        "INCONCLUSIVE: with mdns_enabled = true the observer saw no owned UDP 5353 socket, so \
         the absence asserted in phase 1 proves nothing in this environment. \
         owned UDP sockets: {enabled_udp:?}"
    );
    assert!(
        enabled_udp.len() > disabled_udp.len(),
        "enabled node must own more UDP sockets than the disabled one \
         (disabled {disabled_udp:?}, enabled {enabled_udp:?})"
    );
    let _ = shutdown.send(());
    drop(handle);
    tokio::time::sleep(Duration::from_millis(300)).await;
}
