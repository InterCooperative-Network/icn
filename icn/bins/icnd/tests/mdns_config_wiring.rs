//! The daemon must hand `network.mdns_enabled` to the network layer.
//!
//! `icn-net`'s own test shows that `NetworkActor::spawn_with_mdns(.., false)` never starts
//! discovery. That says nothing about whether the daemon calls it with the operator's setting —
//! a supervisor that went back to `NetworkActor::spawn` would keep every `icn-net` test green
//! while advertising the node's DID on every interface again. So this drives the real `icnd`
//! binary from a real configuration file and reads what its network layer did: with the setting
//! off, discovery must never start; with it on (the positive control), it must.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

fn icnd_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_icnd"))
}

const PASSPHRASE: &str = "test-only-not-a-real-credential";

/// `icnd --init` into a fresh directory, rebound to loopback, with `mdns_enabled` set.
fn node_config(dir: &Path, mdns_enabled: bool) -> PathBuf {
    let init = std::process::Command::new(icnd_bin())
        .args(["--init", "--node-name", "mdns-wiring-witness"])
        .arg("--data-dir")
        .arg(dir)
        .args(["--init-gateway-port", &free_tcp_port().to_string()])
        .args(["--init-gossip-port", &free_udp_port().to_string()])
        .env("ICN_KEYSTORE_PASSPHRASE", PASSPHRASE)
        .output()
        .unwrap();
    assert!(
        init.status.success(),
        "fixture: --init must succeed:\n{}{}",
        String::from_utf8_lossy(&init.stdout),
        String::from_utf8_lossy(&init.stderr)
    );
    let path = icn_core::config::config_file_path(dir);
    let generated = std::fs::read_to_string(&path).unwrap();
    // The generated config states the key, and (since the safe-default change) as `false`.
    assert!(
        generated.contains("mdns_enabled = false"),
        "fixture: `--init` must write an explicit mdns_enabled = false:\n{generated}"
    );
    // Likewise the generated metrics posture is explicit loopback (the in-code default).
    assert!(
        generated.contains("metrics_bind_addr = \"127.0.0.1\""),
        "fixture: `--init` must write an explicit metrics_bind_addr = \"127.0.0.1\":\n{generated}"
    );
    // Round 4: the generated gateway binds loopback. The development JWT secret that `--init`
    // writes is a function of the public DID, so a reachable bind would let any caller mint
    // gateway tokens. The gossip listener stays on the wildcard (peers must reach it).
    let gateway_bind = generated
        .lines()
        .find(|l| l.trim_start().starts_with("bind_addr"))
        .unwrap_or_default();
    assert!(
        gateway_bind.contains("\"127.0.0.1:"),
        "fixture: `--init` must bind the gateway to loopback, got: {gateway_bind:?}\n{generated}"
    );
    // D4: the gateway JWT secret is OS-random (256 bits, hex), not derived from the public DID,
    // the file is private (0600), and the secret never appears in `--init`'s own output.
    // Assertion messages below deliberately do not print the secret.
    let secret = generated
        .lines()
        .find_map(|l| {
            let l = l.trim_start();
            l.strip_prefix("jwt_secret = \"")
                .and_then(|r| r.strip_suffix('"'))
        })
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        secret.len(),
        64,
        "fixture: generated jwt_secret must be 64 hex characters"
    );
    assert!(
        secret.bytes().all(|c| c.is_ascii_hexdigit()),
        "fixture: generated jwt_secret must be hex"
    );
    assert!(
        !secret.starts_with("icn-dev-"),
        "fixture: generated jwt_secret must not be the legacy DID-derived form"
    );
    assert!(
        !String::from_utf8_lossy(&init.stdout).contains(&secret)
            && !String::from_utf8_lossy(&init.stderr).contains(&secret),
        "fixture: `--init` must not print the gateway secret"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600,
            "fixture: the generated config holds a secret and must be 0600"
        );
    }
    let edited = generated.replace("0.0.0.0:", "127.0.0.1:").replace(
        "mdns_enabled = false",
        &format!("mdns_enabled = {mdns_enabled}"),
    );
    // The replace above must have produced the requested value; a silent no-op here would turn
    // the positive control into a vacuous pass of the negative one.
    assert!(
        edited.contains(&format!("mdns_enabled = {mdns_enabled}")),
        "fixture: the config must carry mdns_enabled = {mdns_enabled}"
    );
    std::fs::write(&path, edited).unwrap();
    path
}

/// Run the daemon until its network layer is up, then stop it and return its log.
fn network_startup_log(config: &Path, data_dir: &Path) -> String {
    let log_dir = tempfile::TempDir::new().unwrap();
    let log_path = log_dir.path().join("icnd.log");
    let log = std::fs::File::create(&log_path).unwrap();
    let mut child = std::process::Command::new(icnd_bin())
        .arg("--config")
        .arg(config)
        .arg("--data-dir")
        .arg(data_dir)
        .env("ICN_KEYSTORE_PASSPHRASE", PASSPHRASE)
        .stdin(std::process::Stdio::null())
        .stderr(log.try_clone().unwrap())
        .stdout(log)
        .spawn()
        .expect("the icnd binary must be runnable");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let mut text = String::new();
    while std::time::Instant::now() < deadline {
        text = std::fs::read_to_string(&log_path).unwrap_or_default();
        if text.contains("Network actor running") {
            break;
        }
        if let Ok(Some(status)) = child.try_wait() {
            panic!("fixture: icnd exited ({status}) before its network came up:\n{text}");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        text.contains("Network actor running"),
        "fixture: the network layer never came up:\n{text}"
    );
    text
}

#[test]
fn the_daemon_hands_mdns_enabled_to_the_network_layer() {
    // Positive control first: through this same binary and log, discovery visibly starts.
    let on = tempfile::TempDir::new().unwrap();
    let log = network_startup_log(&node_config(on.path(), true), on.path());
    assert!(
        log.contains("Discovery service starting"),
        "positive control: with mdns_enabled = true the daemon must start discovery:\n{log}"
    );

    let off = tempfile::TempDir::new().unwrap();
    let log = network_startup_log(&node_config(off.path(), false), off.path());
    assert!(
        !log.contains("Discovery service starting"),
        "mdns_enabled = false must reach the network layer: the daemon started discovery \
         (it advertises its DID and browses):\n{log}"
    );
    assert!(
        log.contains("mDNS discovery disabled by configuration"),
        "the daemon must report discovery disabled:\n{log}"
    );
}

fn free_tcp_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn free_udp_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}
