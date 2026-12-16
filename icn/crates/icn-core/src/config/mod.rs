//! Configuration management for ICNd
//!
//! This module provides configuration types for all ICN subsystems,
//! organized by domain into sub-modules.

mod compute;
mod cooperative;
mod federation;
mod gateway;
pub mod genesis;
mod gossip;
mod identity;
mod ledger;
mod network;
mod obs;
mod observability;
mod privacy;
mod security;
mod steward;
mod supervisor;
mod trust;

// Re-export all types for backwards compatibility
pub use compute::*;
pub use cooperative::*;
pub use federation::*;
pub use gateway::*;
pub use genesis::{GenesisBundle, InitialContract, InitialCoop, GENESIS_SCHEMA_VERSION};
pub use gossip::*;
pub use identity::*;
pub use ledger::*;
pub use network::*;
pub use obs::{ContributionAttestationConfig, ObsConfig};
pub use observability::*;
pub use privacy::*;
pub use security::*;
pub use steward::*;
pub use supervisor::*;
pub use trust::*;

// Re-export topology types from icn-net to avoid circular dependencies
pub use icn_net::{FanoutConfig, NeighborLimitsConfig, NodeRole, TopologyConfig};

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// ICNd configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Data directory for ICN state
    pub data_dir: PathBuf,

    /// Network configuration
    pub network: NetworkConfig,

    /// Observability configuration
    pub observability: ObservabilityConfig,

    /// Rate limiting configuration
    #[serde(default)]
    pub rate_limiting: RateLimitingConfig,

    /// Topology configuration for regional/cluster-based networking
    #[serde(default)]
    pub topology: TopologyConfig,

    /// Gateway API configuration
    #[serde(default)]
    pub gateway: GatewayConfig,

    /// Federation configuration for cross-network connectivity
    #[serde(default)]
    pub federation: FederationConfig,

    /// Privacy configuration for metadata protection and onion routing
    #[serde(default)]
    pub privacy: PrivacyConfig,

    /// Cooperative configuration for cooperative-specific settings
    #[serde(default)]
    pub cooperative: CooperativeConfig,

    /// Steward configuration for SDIS steward network participation
    #[serde(default)]
    pub steward: StewardNodeConfig,

    /// Supervisor configuration for background tasks and timeouts
    #[serde(default)]
    pub supervisor: SupervisorConfig,

    /// Ledger configuration for mutual credit and exchange rate oracle
    #[serde(default)]
    pub ledger: LedgerConfig,

    /// Identity backend configuration (keystore selection)
    #[serde(default)]
    pub identity: IdentityConfig,

    /// Gossip protocol configuration
    #[serde(default)]
    pub gossip: GossipConfig,

    /// Distributed compute configuration
    #[serde(default)]
    pub compute: ComputeConfig,

    /// Trust graph configuration
    #[serde(default)]
    pub trust: TrustConfig,

    /// Security subsystem configuration (misbehavior detection, reputation scoring)
    #[serde(default)]
    pub security: SecurityConfig,

    /// Observability subsystem configuration (contribution attestation thresholds)
    #[serde(default)]
    pub obs: ObsConfig,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            data_dir: dirs::data_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("icn"),
            network: NetworkConfig {
                // Discovery announces the node on the local link: opt in, never by default.
                mdns_enabled: false,
                listen_addr: "[::]:7777".to_string(),
                rpc_port: 5601,
                bootstrap_peers: vec![],
                stun_servers: default_stun_servers(),
                min_trust_threshold: default_min_trust_threshold(),
                turn_server: None,
                turn_username: None,
                turn_password: None,
                e2e_encryption_enabled: true,
                encryption_cleanup_circuit_breaker_threshold: 3,
                nat_dial: NatDialConfig::default(),
                blob_registry: BlobRegistryConfig::default(),
                advertised_addr: None,
            },
            observability: ObservabilityConfig {
                metrics_port: 9100,
                // Explicit so `icnd --init` writes the posture into the file it generates.
                metrics_bind_addr: Some(DEFAULT_METRICS_BIND_ADDR),
                health_port: 8080,
                log_level: "info".to_string(),
                tracing: TracingConfig::default(),
            },
            rate_limiting: RateLimitingConfig::default(),
            topology: TopologyConfig::default(),
            gateway: GatewayConfig::default(),
            federation: FederationConfig::default(),
            privacy: PrivacyConfig::default(),
            cooperative: CooperativeConfig::default(),
            steward: StewardNodeConfig::default(),
            supervisor: SupervisorConfig::default(),
            ledger: LedgerConfig::default(),
            identity: IdentityConfig::default(),
            gossip: GossipConfig::default(),
            compute: ComputeConfig::default(),
            trust: TrustConfig::default(),
            security: SecurityConfig::default(),
            obs: ObsConfig::default(),
        }
    }
}

/// The base store path for a data directory (`{data_dir}/store/`).
///
/// A free function as well as a [`Config`] method because not every consumer of
/// this layout holds a `Config`: `icnctl` works from a `--data-dir` alone. Both
/// forms resolve here, so the layout has one owner instead of a documented
/// convention plus a literal in each caller.
pub fn store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("store")
}

/// The trust store path for a data directory (`{data_dir}/store/trust/`).
///
/// This existed only as a line in [`Config::store_path`]'s doc comment and as a
/// `.join("trust")` literal inside `icnd`. `icnctl init-coop` re-derived the
/// path itself, omitted the subdirectory, and wrote its bootstrap trust edges
/// into `{data_dir}/store` — a different database from the one the daemon
/// reads, so the wizard reported edges the node never saw (#2718). Naming the
/// path here is what stops a third caller repeating that.
pub fn trust_store_path(data_dir: &Path) -> PathBuf {
    store_path(data_dir).join("trust")
}

/// The ledger store path for a data directory (`{data_dir}/store/ledger/`).
///
/// Free function for the same reason [`trust_store_path`] is one, and for the
/// same reason it was needed: this layout existed only as a line in
/// [`Config::store_path`]'s doc comment and as a `Config` *method*, so a caller
/// working from a bare `&Path` had nothing to reach for and re-derived it.
/// `icnctl verify-backup --verify-ledger` re-derived it as `{restore_dir}/ledger`
/// — one level too high — so the double-entry invariant check never opened a
/// database and every run reported success without reading a ledger (#2717).
///
/// That is the third caller to repeat this shape (#2718 was the second), which
/// is precisely what naming the path here is meant to stop.
pub fn ledger_store_path(data_dir: &Path) -> PathBuf {
    store_path(data_dir).join("ledger")
}

/// The N1 authority-fact store path for a data directory
/// (`{data_dir}/store/authority/`).
///
/// Named here from its first caller rather than after a third one re-derives it
/// (#2717, #2718). The daemon opens it through
/// [`crate::authority_registry::AuthorityRegistry`], which also owns the
/// initialization record that says whether this directory must exist.
pub fn authority_fact_store_path(data_dir: &Path) -> PathBuf {
    store_path(data_dir).join("authority")
}

/// The canonical native daemon configuration file inside a data directory.
///
/// One name, owned here, because this path had four spellings and no owner
/// (icn#2755): nothing at all (`icnd` with no `--config` silently builds
/// `Config::default()`), `<data_dir>/icn.toml` published by `icnctl institution
/// runtime-root create`, `<data_dir>/config.toml` written by `icnd --init` and
/// read by `icnctl steward`, and `/etc/icn/icn.toml` in archived and Kubernetes
/// material.
///
/// `icn.toml` wins on ownership evidence, not convention:
///
/// * the runtime-root ceremony already publishes exactly here, and `icnd` takes
///   its configuration lock on *the directory holding the configuration file*
///   precisely so that ceremony and daemon coordinate on these bytes;
/// * that lock is created inside the same directory, so a root-owned
///   `/etc/icn/` would be refused outright under `User=icn` — the conventional
///   split cannot be adopted without also making `/etc/icn` daemon-writable,
///   which defeats its purpose;
/// * secrets keep their own custody at `/etc/icn/icnd.env`, consumed by
///   `EnvironmentFile=`, and mutable state stays under the data directory.
///
/// # `<data_dir>/config.toml` — the compatibility contract, stated explicitly
///
/// **Deprecated as a native daemon configuration location, and deliberately not
/// migrated.** This is an Alpha non-claim, not an oversight:
///
/// * an existing native installation whose configuration exists only as
///   `config.toml` is **not an upgrade target of the Technical Alpha profile**;
/// * the supported Alpha path is a fresh or provisioned `<data_dir>/icn.toml`;
/// * **no dual-path auto-discovery is introduced**, now or later — a loader
///   that searches two names is a loader whose answer depends on which files
///   happen to exist, which is the ambiguity this owner exists to remove.
///
/// Nothing is silently broken by that choice. `--config` still honours whatever
/// path it is given, so an operator with a hand-written unit passing
/// `--config <data_dir>/config.toml` keeps working unchanged; what moved is the
/// file `icnd --init` writes and the file the SHIPPED unit reads.
///
/// Migration machinery was considered and rejected on evidence: there is no
/// existing supported upgrade promise for native installs (`deploy/install.sh`
/// has no upgrade path at all), and reading both names would have to define
/// what a disagreement between them means — inventing a semantics for a
/// situation this project has never shipped.
///
/// The deprecation costs nothing in reach, because `config.toml` was never
/// loaded at daemon startup in the first place — only `--config` is. A treasury
/// provisioned into it could not have reached the running node.
pub fn config_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("icn.toml")
}

impl Config {
    /// Load configuration from a TOML file
    pub fn from_file(path: impl AsRef<std::path::Path>) -> anyhow::Result<Self> {
        let contents = std::fs::read_to_string(path)?;
        let config = toml::from_str(&contents)?;
        Ok(config)
    }

    /// Save configuration to a TOML file
    pub fn to_file(&self, path: impl AsRef<std::path::Path>) -> anyhow::Result<()> {
        let contents = toml::to_string_pretty(self)?;
        std::fs::write(path, contents)?;
        Ok(())
    }

    /// Save configuration to a TOML file that may hold secrets (the gateway JWT secret).
    ///
    /// On Unix the file is created with mode 0600 so no other account can read it, even
    /// briefly, and an existing file is tightened to 0600 before the contents are written.
    /// Elsewhere this behaves like [`Config::to_file`]. Nothing is logged.
    pub fn to_file_private(&self, path: impl AsRef<std::path::Path>) -> anyhow::Result<()> {
        let contents = toml::to_string_pretty(self)?;
        #[cfg(unix)]
        {
            use std::io::Write as _;
            use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(path.as_ref())?;
            // `mode` only applies to a file this call creates; tighten a pre-existing one
            // BEFORE any secret is written into it.
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            file.set_len(0)?;
            file.write_all(contents.as_bytes())?;
            file.sync_all()?;
            Ok(())
        }
        #[cfg(not(unix))]
        {
            std::fs::write(path, contents)?;
            Ok(())
        }
    }

    /// Check a configuration that is being NEWLY generated or newly accepted, and refuse
    /// credentials that existing installations are merely warned about.
    ///
    /// This is deliberately stricter than [`Config::validate`], which must keep starting
    /// installations that predate it. Callers: `icnd --init` (before writing), and any future
    /// rotation tool. It never prints the secret.
    pub fn check_new_gateway_credentials(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if self.gateway.enabled {
            let secret = &self.gateway.jwt_secret;
            if secret.is_empty() {
                errors.push("gateway.jwt_secret is empty".to_string());
            } else {
                if secret.len() < GATEWAY_JWT_SECRET_MIN_BYTES {
                    errors.push(format!(
                        "gateway.jwt_secret is {} bytes; HS256 needs at least {} (RFC 7518 section 3.2)",
                        secret.len(),
                        GATEWAY_JWT_SECRET_MIN_BYTES
                    ));
                }
                if secret.starts_with(LEGACY_INIT_JWT_SECRET_PREFIX) {
                    errors.push(
                        "gateway.jwt_secret has the predictable development form derived from the node DID"
                            .to_string(),
                    );
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Get the keystore path
    pub fn keystore_path(&self) -> PathBuf {
        self.data_dir.join("identity.age")
    }

    /// Get the base store path (`{data_dir}/store/`)
    ///
    /// Subdirectory layout (each opened once by the daemon):
    /// - `store/trust/`           — Trust attestations and scores
    /// - `store/protocol_params/` — Governance protocol parameters
    /// - `store/ledger/`          — Double-entry transactions, disputes, treasury
    /// - `store/governance/`      — Governance actor state (proposals, votes)
    /// - `store/dead_letter/`     — Failed operation recovery queue
    /// - `store/authority/`       — N1 authority facts (ADR-0087)
    pub fn store_path(&self) -> PathBuf {
        store_path(&self.data_dir)
    }

    /// Get the trust store path (sled DB for trust edges, scores and attestations)
    pub fn trust_store_path(&self) -> PathBuf {
        trust_store_path(&self.data_dir)
    }

    /// Get the protocol parameter store path (sled DB for governance parameters)
    pub fn protocol_params_path(&self) -> PathBuf {
        self.store_path().join("protocol_params")
    }

    /// Get the ledger store path (sled DB for double-entry ledger)
    pub fn ledger_store_path(&self) -> PathBuf {
        ledger_store_path(&self.data_dir)
    }

    /// Get the N1 authority-fact store path (sled DB for authority facts)
    pub fn authority_fact_store_path(&self) -> PathBuf {
        authority_fact_store_path(&self.data_dir)
    }

    /// Validate configuration and return a list of warnings/errors
    ///
    /// Returns Ok(warnings) if config is valid (warnings are non-fatal),
    /// Returns Err(errors) if config has fatal issues.
    pub fn validate(&self) -> Result<Vec<String>, Vec<String>> {
        let mut warnings = Vec::new();
        let mut errors = Vec::new();

        // Gateway validation
        if self.gateway.enabled {
            if self.gateway.jwt_secret.is_empty() {
                errors.push(
                    "Gateway is enabled but jwt_secret is empty. Set via:\n  \
                     - Config: gateway.jwt_secret = \"your-secret\"\n  \
                     - Environment: ICN_GATEWAY_JWT_SECRET\n  \
                     - CLI: --gateway-jwt-secret"
                        .to_string(),
                );
            } else if self.gateway.jwt_secret.len() < 32 {
                warnings.push(format!(
                    "Gateway jwt_secret is {} bytes, recommend at least 32 bytes for security",
                    self.gateway.jwt_secret.len()
                ));
            }

            // `icnd --init` before this check wrote a DID-derived development secret
            // (`icn-dev-<did prefix>`) together with a wildcard gateway bind. The DID
            // is public, so on a reachable bind that secret lets any caller mint
            // gateway tokens. Warn rather than refuse: existing installations must
            // keep starting, and the operator has to rotate the secret deliberately.
            if self
                .gateway
                .jwt_secret
                .starts_with(LEGACY_INIT_JWT_SECRET_PREFIX)
                && !bind_addr_is_loopback(&self.gateway.bind_addr)
            {
                warnings.push(format!(
                    "gateway.jwt_secret looks like the development value written by older `icnd --init` \
                     ('{LEGACY_INIT_JWT_SECRET_PREFIX}<node DID prefix>'), which anyone who knows the node's \
                     public DID can compute, and gateway.bind_addr '{}' is not loopback. Replace the secret \
                     with an operator-provisioned value (ICN_GATEWAY_JWT_SECRET / gateway.jwt_secret) or bind the \
                     gateway to 127.0.0.1.",
                    self.gateway.bind_addr
                ));
            }

            if self.gateway.bind_addr.starts_with("0.0.0.0")
                || self.gateway.bind_addr.starts_with("[::]:")
            {
                warnings.push(
                    "Gateway binding to all interfaces - ensure proper firewall/reverse proxy in production"
                        .to_string(),
                );
            }
        }

        // Observability validation
        if let Some(ip) = self.observability.metrics_bind_addr {
            if ip.is_unspecified() {
                warnings.push(format!(
                    "observability.metrics_bind_addr = {ip} binds the unauthenticated metrics exporter to all interfaces - \
                     restrict it with a firewall/NetworkPolicy, or bind a specific address"
                ));
            }
        }

        // Network validation
        if self.network.listen_addr.is_empty() {
            errors.push("network.listen_addr cannot be empty".to_string());
        }

        // Trust threshold validation
        if self.network.min_trust_threshold < 0.0 || self.network.min_trust_threshold > 1.0 {
            errors.push(format!(
                "network.min_trust_threshold must be in [0.0, 1.0], got {}",
                self.network.min_trust_threshold
            ));
        } else if self.network.min_trust_threshold == 0.0 {
            warnings.push(
                "network.min_trust_threshold is 0.0 - trust-gated TLS is disabled, \
                 all authenticated DIDs will be accepted"
                    .to_string(),
            );
        }

        // Validate all trust-score config fields are in [0.0, 1.0]
        let trust_fields: &[(&str, f64)] = &[
            (
                "gossip.replication.min_replica_trust",
                self.gossip.replication.min_replica_trust,
            ),
            ("privacy.min_relay_trust", self.privacy.min_relay_trust),
            (
                "trust.attestation.min_attester_trust",
                self.trust.attestation.min_attester_trust,
            ),
            (
                "trust.attestation.min_evidence_score",
                self.trust.attestation.min_evidence_score,
            ),
            (
                "trust.propagation.decay_factor",
                self.trust.propagation.decay_factor,
            ),
            (
                "trust.propagation.min_edge_trust",
                self.trust.propagation.min_edge_trust,
            ),
            (
                "trust.sybil_resistance.max_trust_concentration",
                self.trust.sybil_resistance.max_trust_concentration,
            ),
            (
                "trust.sybil_resistance.min_diversity_ratio",
                self.trust.sybil_resistance.min_diversity_ratio,
            ),
        ];
        for (name, value) in trust_fields {
            if !(0.0..=1.0).contains(value) {
                errors.push(format!("{name} must be in [0.0, 1.0], got {value}"));
            }
        }

        // Federation validation
        if self.federation.enabled {
            if self.federation.coop_id.is_empty() {
                warnings.push(
                    "Federation enabled but coop_id is empty - will be derived from network_name"
                        .to_string(),
                );
            }

            if self.federation.bootstrap_peer_trust < 0.0
                || self.federation.bootstrap_peer_trust > 1.0
            {
                errors.push(format!(
                    "federation.bootstrap_peer_trust must be 0.0-1.0, got {}",
                    self.federation.bootstrap_peer_trust
                ));
            }
        }

        // Privacy validation
        if self.privacy.enabled && self.privacy.onion_routing_enabled {
            if self.privacy.onion_hops < 2 {
                warnings.push(format!(
                    "privacy.onion_hops is {} - recommend at least 2 for meaningful anonymity",
                    self.privacy.onion_hops
                ));
            }
            if self.privacy.onion_hops > 5 {
                warnings.push(format!(
                    "privacy.onion_hops is {} - high latency expected, consider reducing",
                    self.privacy.onion_hops
                ));
            }
        }

        // Steward validation
        if self.steward.enabled {
            if self.steward.vui_threshold > self.steward.vui_total_shares {
                errors.push(format!(
                    "steward.vui_threshold ({}) cannot exceed vui_total_shares ({})",
                    self.steward.vui_threshold, self.steward.vui_total_shares
                ));
            }
            if self.steward.vui_threshold < 2 {
                warnings
                    .push("steward.vui_threshold < 2 provides no threshold security".to_string());
            }
        }

        // Rate limiting validation
        if self.rate_limiting.enabled {
            if self.rate_limiting.refill_interval_ms == 0 {
                errors.push("rate_limiting.refill_interval_ms cannot be 0".to_string());
            }

            // A burst capacity of 0 means the bucket can never hold a whole token,
            // so every message is denied forever regardless of the configured rate
            // — the node silently stops peering. Rejected explicitly rather than
            // left as a silent brick.
            //
            // A configured *rate* of 0 is left valid: since #2503 it honestly means
            // "no sustained replenishment, burst is a one-time allowance". It used
            // to be inflated to the limiter's one-token-per-interval floor
            // (10 msg/s at the default interval), which was the misleading case.
            for (name, tier) in [
                ("isolated", &self.rate_limiting.isolated),
                ("known", &self.rate_limiting.known),
                ("partner", &self.rate_limiting.partner),
                ("federated", &self.rate_limiting.federated),
                ("fallback", &self.rate_limiting.fallback),
            ] {
                if tier.burst_capacity == 0 {
                    errors.push(format!(
                        "rate_limiting.{name}.burst_capacity cannot be 0                          (a zero bucket denies every message permanently)"
                    ));
                }
            }
        }

        // Topology validation
        if self.topology.fanout.local_cluster == 0 {
            errors.push("topology.fanout.local_cluster cannot be 0".to_string());
        }

        // Trust validation
        if self.trust.propagation.max_path_length == 0 {
            errors.push("trust.propagation.max_path_length cannot be 0".to_string());
        }

        // Gossip validation
        if self.gossip.replication.target_replicas == 0 {
            errors.push("gossip.replication.target_replicas cannot be 0".to_string());
        }
        // Compute validation
        if self.compute.verification.consensus_threshold < 0.0
            || self.compute.verification.consensus_threshold > 1.0
        {
            errors.push(format!(
                "compute.verification.consensus_threshold must be 0.0-1.0, got {}",
                self.compute.verification.consensus_threshold
            ));
        }
        if self.compute.verification.high_value_quorum == 0 {
            errors.push("compute.verification.high_value_quorum cannot be 0".to_string());
        }
        if self.compute.max_concurrent_tasks == 0 {
            errors.push("compute.max_concurrent_tasks cannot be 0".to_string());
        }
        // An invalid region is fatal: it is never coerced to "no region" (#2920).
        if let Some(region) = &self.compute.region {
            if let Err(e) = validate_compute_region(region) {
                errors.push(e);
            }
        }

        // Identity backend validation
        match self.identity.validate() {
            Ok(id_warnings) => warnings.extend(id_warnings),
            Err(id_errors) => errors.extend(id_errors),
        }

        // A configured treasury that cannot parse.
        //
        // `--validate-config` is documented as predicting whether the daemon
        // accepts a file. It did not predict this one: nothing here looked at
        // `[cooperative] treasury_did`, so validation reported success and
        // normal startup then failed much later, after stores and services had
        // begun initializing. `resolve_treasury_did` refuses an unparseable
        // value rather than silently substituting the node's own DID (#2744),
        // so the failure is certain — which is exactly what validation is for.
        //
        // Through `CooperativeConfig::parse_configured_treasury_did`, which is
        // the same rule startup applies — not a second copy of the parse. Two
        // definitions of "usable configured treasury DID" would make this
        // prediction true only until one of them changed.
        //
        // Structural only: it parses the string. No store, no key material, no
        // authorization, no claim that the treasury exists.
        if let Err(e) = self.cooperative.parse_configured_treasury_did() {
            errors.push(format!("{e:#}"));
        }

        if errors.is_empty() {
            Ok(warnings)
        } else {
            Err(errors)
        }
    }

    /// Print validation results to stderr with formatting
    pub fn print_validation_results(&self) {
        match self.validate() {
            Ok(warnings) => {
                for warning in warnings {
                    eprintln!("\x1b[33mWarning:\x1b[0m {warning}");
                }
            }
            Err(errors) => {
                for error in &errors {
                    eprintln!("\x1b[31mError:\x1b[0m {error}");
                }
                eprintln!(
                    "\n\x1b[31mConfiguration has {} error(s). Fix them before starting.\x1b[0m",
                    errors.len()
                );
            }
        }
    }
}

/// Prefix of the development JWT secret older `icnd --init` derived from the node DID.
const LEGACY_INIT_JWT_SECRET_PREFIX: &str = "icn-dev-";

/// `true` when `bind` is a syntactically valid loopback `IP:PORT` (the only form the
/// gateway spawn path accepts); anything else, including hostnames, is not loopback.
fn bind_addr_is_loopback(bind: &str) -> bool {
    bind.parse::<std::net::SocketAddr>()
        .map(|a| a.ip().is_loopback())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    // D4: generated gateway credentials.
    #[test]
    fn d4_generated_gateway_secret_is_random_and_algorithm_sized() {
        let a = generate_gateway_jwt_secret().expect("os randomness");
        let b = generate_gateway_jwt_secret().expect("os randomness");
        assert_ne!(a, b, "two generated secrets must differ");
        assert_eq!(a.len(), GATEWAY_JWT_SECRET_RANDOM_BYTES * 2);
        assert!(a.len() >= GATEWAY_JWT_SECRET_MIN_BYTES);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert!(!a.starts_with(LEGACY_INIT_JWT_SECRET_PREFIX));
    }

    #[test]
    fn d4_new_credentials_check_refuses_legacy_short_and_empty_but_accepts_generated() {
        let mut config = Config::default();
        config.gateway.enabled = true;
        config.gateway.jwt_secret = generate_gateway_jwt_secret().unwrap();
        assert!(config.check_new_gateway_credentials().is_ok());
        for bad in [
            String::new(),
            "short".to_string(),
            "icn-dev-z6MkSYNTHETICSYNTHETICSYNTHETIC00".to_string(),
        ] {
            config.gateway.jwt_secret = bad;
            assert!(
                config.check_new_gateway_credentials().is_err(),
                "must refuse a weak new credential"
            );
        }
        // A disabled gateway has no credential to check.
        config.gateway.enabled = false;
        assert!(config.check_new_gateway_credentials().is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn d4_to_file_private_creates_0600_and_tightens_an_existing_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let fresh = dir.path().join("fresh.toml");
        Config::default().to_file_private(&fresh).unwrap();
        assert_eq!(
            std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let loose = dir.path().join("loose.toml");
        std::fs::write(&loose, "PRE-EXISTING-MARKER-9f3a").unwrap();
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o644)).unwrap();
        Config::default().to_file_private(&loose).unwrap();
        assert_eq!(
            std::fs::metadata(&loose).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!std::fs::read_to_string(&loose)
            .unwrap()
            .contains("PRE-EXISTING-MARKER-9f3a"));
    }

    // R4: older `icnd --init` wrote `icn-dev-<did prefix>` with a wildcard bind.
    #[test]
    fn round4_legacy_init_secret_on_reachable_bind_warns() {
        let mut config = Config::default();
        config.gateway.enabled = true;
        config.gateway.jwt_secret = "icn-dev-z6MkSYNTHETICSYNTHETICSYNTHETIC00".to_string();
        config.gateway.bind_addr = "0.0.0.0:8000".to_string();
        let warnings = config.validate().expect("valid");
        assert!(
            warnings.iter().any(|w| w.contains("older `icnd --init`")),
            "{warnings:?}"
        );
    }

    #[test]
    fn round4_legacy_init_secret_on_loopback_does_not_warn() {
        let mut config = Config::default();
        config.gateway.enabled = true;
        config.gateway.jwt_secret = "icn-dev-z6MkSYNTHETICSYNTHETICSYNTHETIC00".to_string();
        config.gateway.bind_addr = "127.0.0.1:8000".to_string();
        let warnings = config.validate().expect("valid");
        assert!(
            !warnings.iter().any(|w| w.contains("older `icnd --init`")),
            "{warnings:?}"
        );
    }

    #[test]
    fn round4_operator_secret_on_reachable_bind_has_no_legacy_warning() {
        let mut config = Config::default();
        config.gateway.enabled = true;
        config.gateway.jwt_secret = "an-operator-provisioned-secret-0123456789abcdef".to_string();
        config.gateway.bind_addr = "0.0.0.0:8000".to_string();
        let warnings = config.validate().expect("valid");
        assert!(!warnings.iter().any(|w| w.contains("older `icnd --init`")));
    }
    #[test]
    fn test_config_serialization() {
        let config = Config::default();

        // Serialize to TOML
        let toml_str = toml::to_string_pretty(&config).unwrap();

        // Should contain rate limiting section
        assert!(toml_str.contains("[rate_limiting]"));
        assert!(toml_str.contains("enabled"));
        assert!(toml_str.contains("[rate_limiting.isolated]"));
        assert!(toml_str.contains("[rate_limiting.known]"));
        assert!(toml_str.contains("[rate_limiting.partner]"));
        assert!(toml_str.contains("[rate_limiting.federated]"));
        assert!(toml_str.contains("[rate_limiting.fallback]"));

        // Deserialize back
        let deserialized: Config = toml::from_str(&toml_str).unwrap();

        // Verify rate limiting config
        assert!(deserialized.rate_limiting.enabled);
        assert_eq!(deserialized.rate_limiting.refill_interval_ms, 100);
        assert_eq!(
            deserialized.rate_limiting.isolated.max_messages_per_second,
            10
        );
        assert_eq!(deserialized.rate_limiting.isolated.burst_capacity, 2);
        assert_eq!(deserialized.rate_limiting.known.max_messages_per_second, 50);
        assert_eq!(deserialized.rate_limiting.known.burst_capacity, 10);
        assert_eq!(
            deserialized.rate_limiting.partner.max_messages_per_second,
            100
        );
        assert_eq!(deserialized.rate_limiting.partner.burst_capacity, 20);
        assert_eq!(
            deserialized.rate_limiting.federated.max_messages_per_second,
            200
        );
        assert_eq!(deserialized.rate_limiting.federated.burst_capacity, 50);
        assert_eq!(
            deserialized.rate_limiting.fallback.max_messages_per_second,
            100
        );
        assert_eq!(deserialized.rate_limiting.fallback.burst_capacity, 20);
    }

    #[test]
    fn test_rate_limiting_config_conversion() {
        let config = RateLimitingConfig::default();

        // Convert to icn-net types
        let fallback = config.to_fallback_config();

        // Verify fallback config
        assert_eq!(fallback.max_messages_per_second, 100);
        assert_eq!(fallback.burst_capacity, 20);
        assert_eq!(fallback.refill_interval.as_millis(), 100);
    }

    #[test]
    fn test_repository_config_files() {
        // Golden integration test: validates that actual config files in the repository
        // parse correctly AND pass validation checks
        // CARGO_MANIFEST_DIR is always set during cargo test and points to the crate directory
        let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")
            .expect("CARGO_MANIFEST_DIR should be set during cargo test");

        // From icn-core crate: icn/crates/icn-core -> icn (workspace root) -> project root
        let workspace_root = std::path::PathBuf::from(manifest_dir)
            .parent() // -> crates/
            .expect("manifest dir should have parent")
            .parent() // -> icn/
            .expect("crates dir should have parent")
            .parent() // -> project root
            .expect("workspace should have parent")
            .to_path_buf();

        let config_dir = workspace_root.join("config");

        // Test icn-alpha.toml
        let alpha_path = config_dir.join("icn-alpha.toml");
        if alpha_path.exists() {
            let alpha = Config::from_file(&alpha_path).unwrap();
            assert_eq!(alpha.network.listen_addr, "0.0.0.0:7777");
            assert_eq!(alpha.observability.metrics_port, 9100);
            assert!(alpha.rate_limiting.enabled);
            assert_eq!(alpha.rate_limiting.isolated.max_messages_per_second, 10);
            assert_eq!(alpha.rate_limiting.federated.max_messages_per_second, 200);

            // Validate configuration - should have zero fatal errors
            let validation = alpha.validate();
            match validation {
                Ok(warnings) => {
                    // Warnings are acceptable for example configs (e.g., missing JWT secret)
                    // but we want to ensure there are no fatal errors
                    eprintln!("icn-alpha.toml validation warnings: {:?}", warnings);
                }
                Err(errors) => {
                    panic!("icn-alpha.toml has fatal validation errors: {:?}", errors);
                }
            }
        }

        // Test icn-beta.toml
        let beta_path = config_dir.join("icn-beta.toml");
        if beta_path.exists() {
            let beta = Config::from_file(&beta_path).unwrap();
            assert_eq!(beta.network.listen_addr, "0.0.0.0:7778");
            assert_eq!(beta.observability.metrics_port, 9101);
            assert!(beta.rate_limiting.enabled);

            // Validate configuration
            let validation = beta.validate();
            match validation {
                Ok(warnings) => {
                    eprintln!("icn-beta.toml validation warnings: {:?}", warnings);
                }
                Err(errors) => {
                    panic!("icn-beta.toml has fatal validation errors: {:?}", errors);
                }
            }
        }

        // Test icn.toml.example
        let example_path = config_dir.join("icn.toml.example");
        if example_path.exists() {
            let example = Config::from_file(&example_path).unwrap();
            assert!(example.rate_limiting.enabled);
            assert_eq!(example.rate_limiting.partner.max_messages_per_second, 100);

            // Validate configuration - example file should be production-ready
            let validation = example.validate();
            match validation {
                Ok(warnings) => {
                    // Document expected warnings for the example config
                    // Example configs may have warnings (e.g., missing JWT secret, 0.0.0.0 binding)
                    // but should have zero fatal errors
                    eprintln!("icn.toml.example validation warnings: {:?}", warnings);
                }
                Err(errors) => {
                    panic!("icn.toml.example has fatal validation errors: {:?}", errors);
                }
            }
        }
    }

    #[test]
    fn test_partial_rate_limiting_config() {
        // Test that we can override individual rate limiting settings
        let toml_str = r#"
data_dir = "/tmp/icn"

[network]
mdns_enabled = true
listen_addr = "0.0.0.0:7777"
rpc_port = 5601
bootstrap_peers = []

[observability]
metrics_port = 9100
health_port = 8080
log_level = "info"

[rate_limiting]
enabled = false
refill_interval_ms = 200

[rate_limiting.isolated]
max_messages_per_second = 5
burst_capacity = 3
"#;

        let config: Config = toml::from_str(toml_str).unwrap();

        assert!(!config.rate_limiting.enabled);
        assert_eq!(config.rate_limiting.refill_interval_ms, 200); // custom
        assert_eq!(config.rate_limiting.isolated.max_messages_per_second, 5); // custom
        assert_eq!(config.rate_limiting.isolated.burst_capacity, 3); // custom
                                                                     // Other fields should use defaults
        assert_eq!(config.rate_limiting.known.max_messages_per_second, 50);
        assert_eq!(config.rate_limiting.known.burst_capacity, 10);
    }

    #[test]
    fn test_gateway_config_defaults() {
        let config = GatewayConfig::default();

        assert!(!config.enabled); // Disabled by default
        assert_eq!(config.bind_addr, "[::1]:8080");
        assert_eq!(config.token_expiry_hours, 24);
        assert_eq!(config.challenge_ttl_minutes, 5);
        assert_eq!(config.jwt_secret, "");
    }

    #[test]
    fn test_gateway_config_serialization() {
        let toml_str = r#"
enabled = true
bind_addr = "0.0.0.0:8080"
token_expiry_hours = 48
challenge_ttl_minutes = 10
jwt_secret = "test-secret"
"#;

        let config: GatewayConfig = toml::from_str(toml_str).unwrap();

        assert!(config.enabled);
        assert_eq!(config.bind_addr, "0.0.0.0:8080");
        assert_eq!(config.token_expiry_hours, 48);
        assert_eq!(config.challenge_ttl_minutes, 10);
        assert_eq!(config.jwt_secret, "test-secret");
    }

    #[test]
    fn test_config_with_gateway() {
        let config = Config::default();

        // Verify gateway config is present and has defaults
        assert!(!config.gateway.enabled);
        assert_eq!(config.gateway.bind_addr, "[::1]:8080");

        // Serialize to TOML
        let toml_str = toml::to_string_pretty(&config).unwrap();
        assert!(toml_str.contains("[gateway]"));

        // Deserialize back
        let deserialized: Config = toml::from_str(&toml_str).unwrap();
        assert!(!deserialized.gateway.enabled);
        assert_eq!(deserialized.gateway.bind_addr, "[::1]:8080");
    }

    #[test]
    fn test_federation_config_defaults() {
        let config = FederationConfig::default();

        assert!(!config.enabled); // Disabled by default
        assert_eq!(config.network_name, "icn-mainnet");
        assert!((config.bootstrap_peer_trust - 0.3).abs() < f64::EPSILON);
        assert!(!config.auto_accept_invites);
        assert!((config.min_invite_trust - 0.5).abs() < f64::EPSILON);
        assert_eq!(config.max_federations, 10);
        assert!(config.announce_public_addr);

        // Retry defaults
        assert_eq!(config.retry.max_retries, 5);
        assert_eq!(config.retry.initial_delay_secs, 1);
        assert_eq!(config.retry.max_delay_secs, 60);
        assert_eq!(config.retry.reconnect_interval_secs, 30);
    }

    #[test]
    fn test_federation_config_serialization() {
        let toml_str = r#"
enabled = true
network_name = "my-coop-network"
bootstrap_peer_trust = 0.5
auto_accept_invites = true
min_invite_trust = 0.7
max_federations = 5
announce_public_addr = false

[retry]
max_retries = 10
initial_delay_secs = 2
max_delay_secs = 120
reconnect_interval_secs = 60
"#;

        let config: FederationConfig = toml::from_str(toml_str).unwrap();

        assert!(config.enabled);
        assert_eq!(config.network_name, "my-coop-network");
        assert!((config.bootstrap_peer_trust - 0.5).abs() < f64::EPSILON);
        assert!(config.auto_accept_invites);
        assert!((config.min_invite_trust - 0.7).abs() < f64::EPSILON);
        assert_eq!(config.max_federations, 5);
        assert!(!config.announce_public_addr);

        // Retry settings
        assert_eq!(config.retry.max_retries, 10);
        assert_eq!(config.retry.initial_delay_secs, 2);
        assert_eq!(config.retry.max_delay_secs, 120);
        assert_eq!(config.retry.reconnect_interval_secs, 60);
    }

    #[test]
    fn test_config_with_federation() {
        let config = Config::default();

        // Verify federation config is present and has defaults
        assert!(!config.federation.enabled);
        assert_eq!(config.federation.network_name, "icn-mainnet");

        // Serialize to TOML
        let toml_str = toml::to_string_pretty(&config).unwrap();
        assert!(toml_str.contains("[federation]"));
        assert!(toml_str.contains("[federation.retry]"));

        // Deserialize back
        let deserialized: Config = toml::from_str(&toml_str).unwrap();
        assert!(!deserialized.federation.enabled);
        assert_eq!(deserialized.federation.network_name, "icn-mainnet");
    }

    #[test]
    fn test_partial_federation_config() {
        // Test that we can override individual federation settings
        let toml_str = r#"
data_dir = "/tmp/icn"

[network]
mdns_enabled = true
listen_addr = "0.0.0.0:7777"
rpc_port = 5601
bootstrap_peers = ["icn://did:icn:test@192.168.1.100:7777"]

[observability]
metrics_port = 9100
health_port = 8080
log_level = "info"

[federation]
enabled = true
network_name = "test-network"
bootstrap_peer_trust = 0.4
"#;

        let config: Config = toml::from_str(toml_str).unwrap();

        // Custom federation settings
        assert!(config.federation.enabled);
        assert_eq!(config.federation.network_name, "test-network");
        assert!((config.federation.bootstrap_peer_trust - 0.4).abs() < f64::EPSILON);

        // Default federation settings
        assert!(!config.federation.auto_accept_invites);
        assert_eq!(config.federation.max_federations, 10);
        assert_eq!(config.federation.retry.max_retries, 5);

        // Verify bootstrap peers in network config
        assert_eq!(config.network.bootstrap_peers.len(), 1);
        assert!(config.network.bootstrap_peers[0].contains("did:icn:test"));
    }

    #[test]
    fn test_steward_config_defaults() {
        let config = StewardNodeConfig::default();

        assert!(!config.enabled);
        assert_eq!(config.vui_threshold, 3);
        assert_eq!(config.vui_total_shares, 5);
        assert_eq!(config.max_concurrent_enrollments, 100);
        assert_eq!(config.max_concurrent_recoveries, 50);
        assert_eq!(config.token_validity_secs, 7 * 24 * 60 * 60);
    }

    #[test]
    fn test_steward_config_serialization() {
        let toml_str = r#"
enabled = true
vui_threshold = 5
vui_total_shares = 9
max_concurrent_enrollments = 200
max_concurrent_recoveries = 100
token_validity_secs = 86400
"#;

        let config: StewardNodeConfig = toml::from_str(toml_str).unwrap();

        assert!(config.enabled);
        assert_eq!(config.vui_threshold, 5);
        assert_eq!(config.vui_total_shares, 9);
        assert_eq!(config.max_concurrent_enrollments, 200);
        assert_eq!(config.max_concurrent_recoveries, 100);
        assert_eq!(config.token_validity_secs, 86400);
    }

    #[test]
    fn test_steward_config_conversion() {
        let node_config = StewardNodeConfig {
            enabled: true,
            vui_threshold: 5,
            vui_total_shares: 9,
            max_concurrent_enrollments: 200,
            max_concurrent_recoveries: 100,
            token_validity_secs: 86400,
        };

        let steward_config = node_config.to_steward_config();

        assert_eq!(steward_config.vui_threshold, 5);
        assert_eq!(steward_config.vui_total_shares, 9);
        assert_eq!(steward_config.max_concurrent_enrollments, 200);
        assert_eq!(steward_config.max_concurrent_recoveries, 100);
        assert_eq!(steward_config.token_validity_secs, 86400);
    }

    #[test]
    fn test_config_with_steward() {
        let config = Config::default();

        // Verify steward config is present and has defaults
        assert!(!config.steward.enabled);
        assert_eq!(config.steward.vui_threshold, 3);
        assert_eq!(config.steward.vui_total_shares, 5);

        // Serialize to TOML
        let toml_str = toml::to_string_pretty(&config).unwrap();
        assert!(toml_str.contains("[steward]"));

        // Deserialize back
        let deserialized: Config = toml::from_str(&toml_str).unwrap();
        assert!(!deserialized.steward.enabled);
        assert_eq!(deserialized.steward.vui_threshold, 3);
    }

    #[test]
    fn test_min_trust_threshold_config() {
        // Test default value
        let config = Config::default();
        assert!((config.network.min_trust_threshold - 0.1).abs() < f64::EPSILON);

        // Test serialization with default
        let toml_str = toml::to_string_pretty(&config).unwrap();
        assert!(toml_str.contains("min_trust_threshold"));

        // Test custom value parsing
        let custom_toml = r#"
data_dir = "/tmp/icn"

[network]
mdns_enabled = true
listen_addr = "0.0.0.0:7777"
rpc_port = 5601
bootstrap_peers = []
min_trust_threshold = 0.0

[observability]
metrics_port = 9100
health_port = 8080
log_level = "info"
"#;

        let config: Config = toml::from_str(custom_toml).unwrap();
        assert!((config.network.min_trust_threshold - 0.0).abs() < f64::EPSILON);

        // Test that fallback config can be generated
        let _fallback = config.rate_limiting.to_fallback_config();
    }

    #[test]
    fn test_config_validation_default_passes() {
        let config = Config::default();
        let result = config.validate();
        // Default config should pass validation (may have warnings)
        assert!(result.is_ok());
    }

    #[test]
    fn test_config_validation_gateway_jwt_required() {
        let mut config = Config::default();
        config.gateway.enabled = true;
        config.gateway.jwt_secret = String::new();

        let result = config.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors.iter().any(|e| e.contains("jwt_secret")));
    }

    #[test]
    fn test_config_validation_gateway_jwt_short_warning() {
        let mut config = Config::default();
        config.gateway.enabled = true;
        config.gateway.jwt_secret = "short".to_string();

        let result = config.validate();
        assert!(result.is_ok());
        let warnings = result.unwrap();
        assert!(warnings.iter().any(|w| w.contains("32 bytes")));
    }

    #[test]
    fn test_config_validation_steward_threshold() {
        let mut config = Config::default();
        config.steward.enabled = true;
        config.steward.vui_threshold = 10;
        config.steward.vui_total_shares = 5;

        let result = config.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors.iter().any(|e| e.contains("vui_threshold")));
    }

    #[test]
    fn test_config_deser_accepts_out_of_range_trust() {
        // f64 fields deserialize any numeric value — range is validated at runtime.
        let toml_str = r#"
mdns_enabled = true
listen_addr = "0.0.0.0:7777"
rpc_port = 5601
bootstrap_peers = []
min_trust_threshold = 1.5
"#;
        let result: Result<NetworkConfig, _> = toml::from_str(toml_str);
        assert!(result.is_ok());
        assert!((result.unwrap().min_trust_threshold - 1.5).abs() < f64::EPSILON);
    }

    #[test]
    fn test_config_validation_rejects_out_of_range_trust() {
        let mut config = Config::default();
        config.network.min_trust_threshold = 1.5;
        let result = config.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors
            .iter()
            .any(|e| e.contains("min_trust_threshold must be in [0.0, 1.0]")));

        config.network.min_trust_threshold = -0.5;
        let result = config.validate();
        assert!(result.is_err());
    }

    #[test]
    fn test_config_validation_zero_trust_warning() {
        let mut config = Config::default();
        config.network.min_trust_threshold = 0.0;

        let result = config.validate();
        assert!(result.is_ok());
        let warnings = result.unwrap();
        assert!(warnings
            .iter()
            .any(|w| w.contains("trust-gated TLS is disabled")));
    }

    #[test]
    fn test_config_validation_rejects_out_of_range_trust_fields() {
        let mut config = Config::default();
        // Set one trust field out of range
        config.trust.propagation.decay_factor = 1.5;
        let result = config.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors
            .iter()
            .any(|e| e.contains("trust.propagation.decay_factor")));

        // Reset and try another
        let mut config = Config::default();
        config.gossip.replication.min_replica_trust = -0.1;
        let result = config.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors
            .iter()
            .any(|e| e.contains("gossip.replication.min_replica_trust")));
    }

    #[test]
    fn test_config_validation_trust_decay_factor_range() {
        // With f64, any value deserializes — parse just the PropagationConfig sub-section.
        let toml_str = r#"
max_path_length = 3
decay_factor = 1.5
"#;
        let result: Result<PropagationConfig, _> = toml::from_str(toml_str);
        assert!(result.is_ok());
        assert!((result.unwrap().decay_factor - 1.5).abs() < f64::EPSILON);
    }

    #[test]
    fn test_config_validation_gossip_replica_trust_range() {
        // With f64, any value deserializes — parse just the ReplicationConfig sub-section.
        let toml_str = r#"
target_replicas = 3
min_replica_trust = -0.5
"#;
        let result: Result<ReplicationConfig, _> = toml::from_str(toml_str);
        assert!(result.is_ok());
        assert!((result.unwrap().min_replica_trust - (-0.5)).abs() < f64::EPSILON);
    }

    #[test]
    fn test_config_validation_compute_consensus_threshold_range() {
        let mut config = Config::default();
        config.compute.verification.consensus_threshold = 2.0;

        let result = config.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors.iter().any(|e| e.contains("consensus_threshold")));
    }

    // Safe default: link-local discovery is opt-in.

    #[test]
    fn default_config_disables_mdns_discovery() {
        let config = Config::default();
        assert!(
            !config.network.mdns_enabled,
            "a generated or no-config node must not announce itself by default"
        );
        // The key is still required and still round-trips through the generated TOML, so
        // `icnd --init` states the value explicitly rather than relying on a serde default.
        let text = toml::to_string(&config).unwrap();
        assert!(text.contains("mdns_enabled = false"), "{text}");
        let back: Config = toml::from_str(&text).unwrap();
        assert!(!back.network.mdns_enabled);
    }

    #[test]
    fn explicit_mdns_enabled_true_still_parses_true() {
        let mut config = Config::default();
        config.network.mdns_enabled = true;
        let text = toml::to_string(&config).unwrap();
        assert!(text.contains("mdns_enabled = true"), "{text}");
        let back: Config = toml::from_str(&text).unwrap();
        assert!(back.network.mdns_enabled);
    }

    // Metrics listener address (T-M1, T-M4).

    fn metrics_listen_of(text: &str) -> (std::net::SocketAddr, MetricsBindSource) {
        let config: Config = toml::from_str(text).unwrap();
        config.observability.metrics_listen_addr()
    }

    fn repo_root() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("icn/crates/icn-core has a repository root three levels up")
            .to_path_buf()
    }

    /// T-M1: every in-repo template parses with and without the new key, and resolves to the
    /// address its role needs. Cross-host/pod/container scrapers carry an explicit `::`
    /// (exact parity with the previous hard-coded bind); examples and local-only templates
    /// leave the key absent and get loopback. A missing file fails the test.
    #[test]
    fn every_in_repo_template_resolves_its_intended_metrics_address() {
        let wildcard: std::net::SocketAddr = "[::]:0".parse().unwrap();
        // A literal, not DEFAULT_METRICS_BIND_ADDR: comparing the default with itself would
        // pass whatever the default is.
        let loopback: std::net::IpAddr = "127.0.0.1".parse().unwrap();
        // (path, expects the explicit dual-stack wildcard)
        let templates: [(&str, bool); 10] = [
            ("config/icn-alpha.toml", true),
            ("config/icn-beta.toml", true),
            ("config/node1.toml", true),
            ("config/node2.toml", true),
            ("config/node3.toml", true),
            ("config/node4.toml", true),
            ("deploy/config/icn.toml", true),
            ("config/icn.toml.example", false),
            ("icn.toml.example", false),
            ("icn/config/icn.toml.example", false),
        ];
        for (rel, expects_wildcard) in templates {
            let path = repo_root().join(rel);
            assert!(path.exists(), "template {rel} must exist at {path:?}");
            let text = std::fs::read_to_string(&path).unwrap();
            let config: Config = toml::from_str(&text)
                .unwrap_or_else(|e| panic!("{rel} must parse as a Config: {e}"));
            let (addr, source) = config.observability.metrics_listen_addr();
            if expects_wildcard {
                assert_eq!(source, MetricsBindSource::Explicit, "{rel}");
                assert_eq!(
                    addr.ip(),
                    wildcard.ip(),
                    "{rel} must keep the previous `::` bind"
                );
            } else {
                assert_eq!(source, MetricsBindSource::AbsentKeyDefault, "{rel}");
                assert_eq!(addr.ip(), loopback, "{rel}");
            }
            assert_eq!(addr.port(), config.observability.metrics_port, "{rel}");
        }
    }

    /// `config/icn-minimal.toml.example` does not parse as a full `Config` (it omits the
    /// required `network.bootstrap_peers`; true on `origin/main` before this change), so it is
    /// checked at the TOML level: it must not carry a wildcard metrics bind.
    #[test]
    fn minimal_example_does_not_opt_into_a_wildcard_metrics_bind() {
        let text =
            std::fs::read_to_string(repo_root().join("config/icn-minimal.toml.example")).unwrap();
        let value: toml::Value = toml::from_str(&text).unwrap();
        let observability = value
            .get("observability")
            .and_then(|v| v.as_table())
            .expect("the minimal example has an [observability] table");
        assert!(
            observability.get("metrics_port").is_some(),
            "fixture: observer must see the table's keys"
        );
        assert!(observability.get("metrics_bind_addr").is_none());
    }

    /// T-M1: the configuration embedded in the Kubernetes ConfigMap (the manifest that the
    /// ServiceMonitor and NetworkPolicy depend on) parses and keeps the wildcard bind.
    #[test]
    fn k8s_configmap_icn_toml_keeps_the_wildcard_metrics_bind_and_disables_mdns() {
        let text = std::fs::read_to_string(repo_root().join("deploy/k8s/configmap.yaml")).unwrap();
        let start = text
            .find("icn.toml: |")
            .expect("ConfigMap carries icn.toml");
        let mut toml_lines = Vec::new();
        for line in text[start..].lines().skip(1) {
            if line.is_empty() {
                toml_lines.push(String::new());
            } else if let Some(rest) = line.strip_prefix("    ") {
                toml_lines.push(rest.to_string());
            } else {
                break;
            }
        }
        let config: Config = toml::from_str(&toml_lines.join("\n")).unwrap();
        let (addr, source) = config.observability.metrics_listen_addr();
        assert_eq!(source, MetricsBindSource::Explicit);
        assert_eq!(addr.to_string(), "[::]:9100");
        assert!(!config.network.mdns_enabled, "production-labelled manifest");
    }

    #[test]
    fn metrics_bind_addr_absent_in_a_minimal_file_means_loopback() {
        let (addr, source) = metrics_listen_of(&issue2920_toml_text());
        assert_eq!(addr.to_string(), "127.0.0.1:9100");
        assert_eq!(source, MetricsBindSource::AbsentKeyDefault);
    }

    fn issue2920_toml_text() -> String {
        r#"
data_dir = "/tmp/icn"

[network]
mdns_enabled = false
listen_addr = "127.0.0.1:7777"
rpc_port = 5601
bootstrap_peers = []

[observability]
metrics_port = 9100
health_port = 8080
log_level = "info"
"#
        .to_string()
    }

    #[test]
    fn default_config_binds_metrics_to_explicit_loopback_and_init_writes_it() {
        let config = Config::default();
        assert_eq!(
            config.observability.metrics_bind_addr,
            Some(DEFAULT_METRICS_BIND_ADDR)
        );
        assert_eq!(
            config.observability.metrics_listen_addr().0.to_string(),
            "127.0.0.1:9100"
        );
        let text = toml::to_string(&config).unwrap();
        assert!(text.contains("metrics_bind_addr = \"127.0.0.1\""), "{text}");
    }

    /// T-M4: wildcard warning present, loopback/absent/specific silent.
    #[test]
    fn validate_warns_when_metrics_bind_addr_is_a_wildcard_only() {
        let warns = |bind: Option<&str>| -> bool {
            let mut config = Config::default();
            config.observability.metrics_bind_addr = bind.map(|b| b.parse().unwrap());
            config
                .validate()
                .unwrap()
                .iter()
                .any(|w| w.contains("metrics_bind_addr"))
        };
        assert!(warns(Some("::")), "`::` is all interfaces");
        assert!(warns(Some("0.0.0.0")), "`0.0.0.0` is all IPv4 interfaces");
        assert!(!warns(Some("127.0.0.1")));
        assert!(!warns(Some("::1")));
        assert!(!warns(Some("192.0.2.7")));
        assert!(!warns(None));
    }

    // #2920: operator-configured compute region.

    /// A daemon config file: the required sections followed by `extra`.
    fn issue2920_daemon_toml(extra: &str) -> Config {
        let toml_str = format!(
            r#"
data_dir = "/tmp/icn"

[network]
mdns_enabled = false
listen_addr = "127.0.0.1:7777"
rpc_port = 5601
bootstrap_peers = []

[observability]
metrics_port = 9100
health_port = 8080
log_level = "info"

{extra}"#
        );
        toml::from_str(&toml_str).unwrap()
    }

    #[test]
    fn issue2920_compute_region_parses_from_daemon_toml() {
        let config = issue2920_daemon_toml("[compute]\nregion = \"eu-central\"\n");
        assert_eq!(config.compute.region.as_deref(), Some("eu-central"));
        assert!(config.validate().is_ok());
    }

    #[test]
    fn issue2920_compute_region_absent_is_none() {
        let config = issue2920_daemon_toml("[compute]\nmax_concurrent_tasks = 4\n");
        assert_eq!(config.compute.region, None);
        let config = issue2920_daemon_toml("");
        assert_eq!(config.compute.region, None);
        assert_eq!(Config::default().compute.region, None);
        assert!(Config::default().validate().is_ok());
    }

    #[test]
    fn issue2920_topology_region_never_supplies_compute_region() {
        let config = issue2920_daemon_toml(
            r#"
[topology]
region = "eu-central"
cluster_id = "fra-1"
role = "edge"

[topology.neighbor_limits]
max_local_cluster = 10
max_regional = 10
max_backbone = 5
max_trusted = 20

[topology.fanout]
local_cluster = 8
regional = 6
global = 4
"#,
        );
        assert_eq!(config.topology.region, "eu-central");
        assert_eq!(config.compute.region, None);
        // The topology default ("default") is not a compute region either.
        assert_eq!(Config::default().compute.region, None);
    }

    #[test]
    fn issue2920_compute_region_survives_toml_round_trip() {
        let mut config = Config::default();
        config.compute.region = Some("eu-central".into());
        let back: Config = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(back.compute.region.as_deref(), Some("eu-central"));

        let back: Config = toml::from_str(&toml::to_string(&Config::default()).unwrap()).unwrap();
        assert_eq!(back.compute.region, None);
    }

    fn compute_region_errors(region: &str) -> Vec<String> {
        let mut config = Config::default();
        config.compute.region = Some(region.to_string());
        match config.validate() {
            Ok(_) => Vec::new(),
            Err(errors) => errors
                .into_iter()
                .filter(|e| e.contains("compute.region"))
                .collect(),
        }
    }

    #[test]
    fn issue2920_compute_region_accepts_the_documented_grammar() {
        let max = format!("a{}z", "0".repeat(COMPUTE_REGION_MAX_LEN - 2));
        assert_eq!(max.len(), COMPUTE_REGION_MAX_LEN);
        for ok in [
            "eu-central",
            "us-west-2",
            "a",
            "7",
            "EU-Central",
            "ca.qc_montreal-1",
            max.as_str(),
        ] {
            assert!(
                compute_region_errors(ok).is_empty(),
                "{ok:?} must be accepted, got {:?}",
                compute_region_errors(ok)
            );
        }
    }

    #[test]
    fn issue2920_compute_region_rejects_invalid_values() {
        let overlong = "a".repeat(COMPUTE_REGION_MAX_LEN + 1);
        for bad in [
            "",
            " ",
            " eu-central",
            "eu-central ",
            "\teu-central",
            "eu-central\n",
            "eu central",
            "eu/central",
            "eu:central",
            "eu-centrál",
            "-eu-central",
            "eu-central-",
            ".eu",
            "eu_",
            overlong.as_str(),
        ] {
            assert_eq!(
                compute_region_errors(bad).len(),
                1,
                "{bad:?} must be rejected with one compute.region error"
            );
        }
    }

    #[test]
    fn issue2920_invalid_compute_region_from_toml_is_a_validation_error() {
        let config = issue2920_daemon_toml("[compute]\nregion = \" eu-central\"\n");
        // Parsed verbatim, never trimmed or coerced to None ...
        assert_eq!(config.compute.region.as_deref(), Some(" eu-central"));
        // ... and refused by validation, which is fatal at daemon startup.
        let errors = config.validate().unwrap_err();
        assert!(errors.iter().any(|e| e.contains("compute.region")));
    }

    #[test]
    fn test_config_validation_zero_values() {
        let mut config = Config::default();
        config.trust.propagation.max_path_length = 0;

        let result = config.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors.iter().any(|e| e.contains("max_path_length")));

        let mut config = Config::default();
        config.gossip.replication.target_replicas = 0;

        let result = config.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors.iter().any(|e| e.contains("target_replicas")));

        let mut config = Config::default();
        config.compute.verification.high_value_quorum = 0;

        let result = config.validate();
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors.iter().any(|e| e.contains("high_value_quorum")));
    }

    #[test]
    fn test_gossip_config_defaults() {
        let config = GossipConfig::default();

        // Replication defaults
        assert_eq!(config.replication.target_replicas, 3);
        assert!((config.replication.min_replica_trust - 0.4).abs() < f64::EPSILON);
        assert_eq!(config.replication.health_check_interval_secs, 60);
        assert_eq!(config.replication.stale_threshold_secs, 300);
        assert_eq!(config.replication.unreachable_threshold_secs, 900);

        // Partition defaults
        assert_eq!(config.partition.silence_threshold_secs, 300);
        assert_eq!(config.partition.check_interval_secs, 30);
        assert!(config.partition.auto_heal_enabled);
        assert_eq!(config.partition.heal_interval_secs, 60);
    }

    #[test]
    fn test_gossip_config_serialization() {
        let toml_str = r#"
[replication]
target_replicas = 5
min_replica_trust = 0.5
health_check_interval_secs = 120

[partition]
silence_threshold_secs = 600
check_interval_secs = 60
auto_heal_enabled = false
"#;

        let config: GossipConfig = toml::from_str(toml_str).unwrap();

        assert_eq!(config.replication.target_replicas, 5);
        assert!((config.replication.min_replica_trust - 0.5).abs() < f64::EPSILON);
        assert_eq!(config.replication.health_check_interval_secs, 120);
        assert_eq!(config.partition.silence_threshold_secs, 600);
        assert_eq!(config.partition.check_interval_secs, 60);
        assert!(!config.partition.auto_heal_enabled);
    }

    #[test]
    fn test_compute_config_defaults() {
        let config = ComputeConfig::default();

        assert_eq!(config.max_concurrent_tasks, 10);
        assert!(!config.actor_model_enabled);
        assert_eq!(config.max_actors, 100);

        // Verification defaults
        assert_eq!(config.verification.low_value_threshold, 100);
        assert_eq!(config.verification.medium_value_threshold, 1000);
        assert_eq!(config.verification.high_value_threshold, 10000);
        assert_eq!(config.verification.high_value_quorum, 3);
        assert!((config.verification.consensus_threshold - 0.67).abs() < f64::EPSILON);
        assert_eq!(config.verification.collection_window_ms, 30_000);
    }

    #[test]
    fn test_compute_config_serialization() {
        let toml_str = r#"
max_concurrent_tasks = 20
actor_model_enabled = true
max_actors = 200

[verification]
low_value_threshold = 50
high_value_quorum = 5
"#;

        let config: ComputeConfig = toml::from_str(toml_str).unwrap();

        assert_eq!(config.max_concurrent_tasks, 20);
        assert!(config.actor_model_enabled);
        assert_eq!(config.max_actors, 200);
        assert_eq!(config.verification.low_value_threshold, 50);
        assert_eq!(config.verification.high_value_quorum, 5);
        // Other fields should use defaults
        assert_eq!(config.verification.medium_value_threshold, 1000);
    }

    #[test]
    fn test_trust_config_defaults() {
        let config = TrustConfig::default();

        // Attestation defaults
        assert!((config.attestation.min_attester_trust - 0.3).abs() < f64::EPSILON);
        assert_eq!(config.attestation.max_attestations_per_day, 10);
        assert!(config.attestation.evidence_required);
        assert!((config.attestation.min_evidence_score - 0.5).abs() < f64::EPSILON);

        // Propagation defaults
        assert_eq!(config.propagation.max_path_length, 3);
        assert!((config.propagation.decay_factor - 0.8).abs() < f64::EPSILON);
        assert!((config.propagation.min_edge_trust - 0.1).abs() < f64::EPSILON);
        assert!(config.propagation.cache_enabled);
        assert_eq!(config.propagation.cache_ttl_secs, 300);

        // Sybil resistance defaults
        assert!(config.sybil_resistance.enabled);
        assert!((config.sybil_resistance.max_trust_concentration - 0.3).abs() < f64::EPSILON);
        assert_eq!(config.sybil_resistance.sample_size, 100);
        assert!((config.sybil_resistance.min_diversity_ratio - 0.2).abs() < f64::EPSILON);
    }

    #[test]
    fn test_trust_config_serialization() {
        let toml_str = r#"
[attestation]
min_attester_trust = 0.5
max_attestations_per_day = 20
evidence_required = false

[propagation]
max_path_length = 5
decay_factor = 0.9

[sybil_resistance]
enabled = false
"#;

        let config: TrustConfig = toml::from_str(toml_str).unwrap();

        assert!((config.attestation.min_attester_trust - 0.5).abs() < f64::EPSILON);
        assert_eq!(config.attestation.max_attestations_per_day, 20);
        assert!(!config.attestation.evidence_required);
        assert_eq!(config.propagation.max_path_length, 5);
        assert!((config.propagation.decay_factor - 0.9).abs() < f64::EPSILON);
        assert!(!config.sybil_resistance.enabled);
        // Other fields should use defaults
        assert_eq!(config.propagation.cache_ttl_secs, 300);
    }

    #[test]
    fn test_config_with_new_subsystems() {
        let config = Config::default();

        // Verify new configs are present and have defaults
        assert_eq!(config.gossip.replication.target_replicas, 3);
        assert_eq!(config.compute.max_concurrent_tasks, 10);
        assert!((config.trust.attestation.min_attester_trust - 0.3).abs() < f64::EPSILON);

        // Serialize to TOML
        let toml_str = toml::to_string_pretty(&config).unwrap();

        // Note: Default values may not appear in serialized TOML due to #[serde(default)]
        // So we test deserialization to ensure defaults work correctly
        let deserialized: Config = toml::from_str(&toml_str).unwrap();

        // Verify defaults are properly restored
        assert_eq!(deserialized.gossip.replication.target_replicas, 3);
        assert_eq!(deserialized.compute.max_concurrent_tasks, 10);
        assert!((deserialized.trust.attestation.min_attester_trust - 0.3).abs() < f64::EPSILON);

        // Test with explicit values to ensure they serialize
        let mut custom_config = Config::default();
        custom_config.gossip.replication.target_replicas = 5;
        custom_config.compute.max_concurrent_tasks = 20;
        custom_config.trust.attestation.min_attester_trust = 0.5;

        let custom_toml = toml::to_string_pretty(&custom_config).unwrap();
        let custom_deserialized: Config = toml::from_str(&custom_toml).unwrap();

        assert_eq!(custom_deserialized.gossip.replication.target_replicas, 5);
        assert_eq!(custom_deserialized.compute.max_concurrent_tasks, 20);
        assert!(
            (custom_deserialized.trust.attestation.min_attester_trust - 0.5).abs() < f64::EPSILON
        );
    }

    #[test]
    fn test_gossip_config_conversion() {
        let config = GossipConfig::default();

        // Test ReplicationConfig conversion
        let manager_config = config.replication.to_manager_config();
        assert_eq!(manager_config.target_replicas, 3);
        assert_eq!(manager_config.health_check_interval_secs, 60);
        assert_eq!(manager_config.stale_threshold_secs, 300);
        assert_eq!(manager_config.unreachable_threshold_secs, 900);

        // Test PartitionConfig conversion
        let partition_config = config.partition.to_gossip_config();
        assert_eq!(partition_config.partition_threshold.as_secs(), 300);
        assert_eq!(partition_config.check_interval.as_secs(), 30);
    }

    #[test]
    fn test_compute_config_conversion() {
        let config = ComputeConfig::default();

        // Test VerificationConfig conversion
        let verification = config.verification.to_compute_config();
        assert_eq!(verification.low_value_threshold, 100);
        assert_eq!(verification.medium_value_threshold, 1000);
        assert_eq!(verification.high_value_threshold, 10000);
        assert_eq!(verification.high_value_quorum, 3);
        assert!((verification.consensus_threshold - 0.67).abs() < f64::EPSILON);
        assert_eq!(verification.collection_window_ms, 30_000);
    }

    #[test]
    fn test_gossip_config_conversion_trust_class_semantic() {
        // Verify that default min_replica_trust (0.4) converts to the correct score
        let config = GossipConfig::default();
        let manager_config = config.replication.to_manager_config();

        // Default should be 0.4 (Partner threshold)
        assert_eq!(manager_config.min_trust_score, 0.4);

        // Test boundary cases
        let mut config_known = GossipConfig::default();
        config_known.replication.min_replica_trust = 0.3;
        let manager_known = config_known.replication.to_manager_config();
        assert_eq!(manager_known.min_trust_score, 0.3);

        let mut config_federated = GossipConfig::default();
        config_federated.replication.min_replica_trust = 0.8;
        let manager_federated = config_federated.replication.to_manager_config();
        assert_eq!(manager_federated.min_trust_score, 0.8);
    }
}
