#![allow(clippy::unwrap_used, clippy::expect_used, dead_code)]
//! T-M5 (loopback): `start_metrics_server(127.0.0.1:p)` opens a loopback-only listener.
//!
//! Own test binary: `start_metrics_server` installs the process-global recorder, which can
//! succeed only once per process. A wildcard-variant lives in `metrics_bind_wildcard.rs`.
//! Observation is of this process's real LISTEN sockets, not of the configuration, with the
//! observer's positive controls run first in the same test.
#![cfg(target_os = "linux")]

use std::net::{IpAddr, Ipv4Addr};

// Shared by the metrics_bind_* test binaries (duplicated into each: each binary must stay
// standalone because `start_metrics_server` installs the process-global recorder once).
//
// Observer: TCP LISTEN sockets of THIS process, from /proc/net/tcp and /proc/net/tcp6, joined to
// the socket inodes in /proc/self/fd. A listener held by another process on the host is never
// attributed to this one.
use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listener {
    pub table: &'static str,
    pub local_hex: String,
    pub port: u16,
    pub wildcard: bool,
    pub loopback: bool,
}

fn own_socket_inodes() -> HashSet<u64> {
    let mut inodes = HashSet::new();
    for entry in std::fs::read_dir("/proc/self/fd").expect("read /proc/self/fd") {
        let Ok(entry) = entry else { continue };
        let Ok(target) = std::fs::read_link(entry.path()) else {
            continue;
        };
        let target = target.to_string_lossy().into_owned();
        if let Some(num) = target
            .strip_prefix("socket:[")
            .and_then(|r| r.strip_suffix(']'))
        {
            if let Ok(inode) = num.parse::<u64>() {
                inodes.insert(inode);
            }
        }
    }
    inodes
}

/// All LISTEN sockets of this process (any port).
pub fn own_listeners() -> Vec<Listener> {
    let owned = own_socket_inodes();
    let mut found = Vec::new();
    for (table, path) in [("tcp", "/proc/net/tcp"), ("tcp6", "/proc/net/tcp6")] {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        for line in text.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 10 || cols[3] != "0A" {
                continue; // 0A = LISTEN
            }
            let Ok(inode) = cols[9].parse::<u64>() else {
                continue;
            };
            if !owned.contains(&inode) {
                continue;
            }
            let Some((addr_hex, port_hex)) = cols[1].rsplit_once(':') else {
                continue;
            };
            let Ok(port) = u16::from_str_radix(port_hex, 16) else {
                continue;
            };
            // /proc prints each 32-bit word in host (little-endian) order.
            let wildcard = addr_hex.chars().all(|c| c == '0');
            let loopback = match table {
                "tcp" => addr_hex == "0100007F",
                _ => addr_hex == "00000000000000000000000001000000",
            };
            found.push(Listener {
                table,
                local_hex: addr_hex.to_string(),
                port,
                wildcard,
                loopback,
            });
        }
    }
    found
}

pub fn own_listeners_on(port: u16) -> Vec<Listener> {
    own_listeners()
        .into_iter()
        .filter(|l| l.port == port)
        .collect()
}

/// Positive control: the observer must see, and classify, sockets we bind ourselves.
/// Fails (INCONCLUSIVE) rather than letting a later negative assertion pass vacuously.
pub fn observer_self_check() {
    let v4 = TcpListener::bind("0.0.0.0:0").expect("bind 0.0.0.0");
    let v6 = TcpListener::bind("[::]:0").expect("INCONCLUSIVE: this host cannot bind [::]");
    let lo = TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1");
    let want = [
        (&v4, "tcp", true, false),
        (&v6, "tcp6", true, false),
        (&lo, "tcp", false, true),
    ];
    for (l, table, wildcard, loopback) in want {
        let port = l.local_addr().unwrap().port();
        let seen = own_listeners_on(port);
        assert_eq!(
            seen.len(),
            1,
            "INCONCLUSIVE: observer must see exactly the probe listener on {port}: {seen:?}"
        );
        assert_eq!(seen[0].table, table, "{seen:?}");
        assert_eq!(seen[0].wildcard, wildcard, "{seen:?}");
        assert_eq!(seen[0].loopback, loopback, "{seen:?}");
    }
}

/// A free TCP port on loopback (bind, read, drop).
pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Minimal HTTP/1.0 GET over std; returns the whole response text.
pub fn http_get(addr: SocketAddr, path: &str) -> std::io::Result<String> {
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(5))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: {addr}\r\n\r\n").as_bytes())?;
    let mut out = String::new();
    s.read_to_string(&mut out)?;
    Ok(out)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exporter_listens_on_loopback_only_when_asked_for_loopback() {
    observer_self_check();

    let mut bound = None;
    for _ in 0..5 {
        let port = free_port();
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
        if icn_obs::start_metrics_server(addr).await.is_ok() {
            bound = Some(addr);
            break;
        }
    }
    let addr = bound.expect("exporter must bind a free loopback port");

    let seen = own_listeners_on(addr.port());
    assert_eq!(
        seen.len(),
        1,
        "exactly one listener on the metrics port expected: {seen:?}"
    );
    assert_eq!(seen[0].table, "tcp", "must be IPv4-only: {seen:?}");
    assert!(seen[0].loopback, "must be 127.0.0.1: {seen:?}");
    assert!(!seen[0].wildcard, "must not be a wildcard: {seen:?}");

    let response = http_get(addr, "/metrics").expect("GET /metrics over loopback");
    assert!(
        response.starts_with("HTTP/1.1 200") || response.starts_with("HTTP/1.0 200"),
        "{response}"
    );
}
