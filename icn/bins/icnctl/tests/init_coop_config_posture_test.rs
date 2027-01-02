//! The configuration `icnctl init-coop` writes is explicit and safe by default.
//!
//! `init-coop` writes a node config. Ordinary nodes get a loopback metrics exporter and no
//! mDNS discovery; exposure or LAN discovery must be opted into in the file. The proof runs the
//! real `icnctl` binary and loads the file it wrote through the real `icn_core::config::Config`,
//! the same type `icnd` loads, so a template that `icnd` could not parse (the generated file
//! used to omit the required `network.bootstrap_peers`) or that resolved to a wildcard cannot
//! pass.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use icn_core::config::{Config, MetricsBindSource};
use icn_identity::Did;
use tempfile::TempDir;

const PASSPHRASE: &str = "init-coop-posture-fixture-passphrase";

fn icnctl_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_icnctl"))
}

fn run(data_dir: &Path, args: &[&str]) -> Output {
    Command::new(icnctl_bin())
        .env("ICN_KEYSTORE_PASSPHRASE", PASSPHRASE)
        // Never reach a real gateway from a test (see init_coop_trust_path_test).
        .env("ICN_GATEWAY", "http://127.0.0.1:1")
        .env_remove("ICN_TOKEN")
        .arg("--data-dir")
        .arg(data_dir)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn init_coop_writes_loopback_metrics_and_no_mdns_through_the_real_config() {
    let dir = TempDir::new().unwrap();
    let id = run(dir.path(), &["id", "init"]);
    assert!(id.status.success(), "fixture: {:?}", id);
    let member: Did = icn_identity::KeyPair::generate().unwrap().did().clone();
    let out = run(
        dir.path(),
        &[
            "init-coop",
            "--name",
            "Posture Coop",
            "--members",
            member.as_str(),
            "--yes",
            "--no-start",
        ],
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    // Positive control: the wizard really wrote a config in this run.
    let path = icn_core::config::config_file_path(dir.path());
    assert!(
        path.exists(),
        "init-coop must have written {path:?}; otherwise nothing below proves anything:\n{text}"
    );
    let raw = std::fs::read_to_string(&path).unwrap();
    let config: Config = toml::from_str(&raw)
        .unwrap_or_else(|e| panic!("the generated config must load as a Config: {e}\n{raw}"));

    assert!(
        !config.network.mdns_enabled,
        "discovery must be opt-in:\n{raw}"
    );
    let (addr, source) = config.observability.metrics_listen_addr();
    assert_eq!(
        source,
        MetricsBindSource::Explicit,
        "the key must be written"
    );
    assert_eq!(addr.to_string(), "127.0.0.1:9090", "{raw}");
    assert!(!addr.ip().is_unspecified());
    // The file states both choices explicitly rather than relying on in-code defaults.
    assert!(raw.contains("mdns_enabled = false"), "{raw}");
    assert!(raw.contains("metrics_bind_addr = \"127.0.0.1\""), "{raw}");
}
