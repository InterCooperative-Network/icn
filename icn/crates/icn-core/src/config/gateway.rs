//! Gateway API configuration

use serde::{Deserialize, Serialize};

use super::observability::AuditRetentionConfig;

/// Minimum gateway JWT signing key length in bytes.
///
/// The gateway signs with HS256 (HMAC-SHA-256). RFC 7518 section 3.2 requires an HMAC key at
/// least as long as the hash output, 256 bits, so a shorter secret is below the algorithm's
/// own requirement, not merely a matter of taste.
pub const GATEWAY_JWT_SECRET_MIN_BYTES: usize = 32;

/// Number of OS-random bytes behind a generated gateway JWT secret (256 bits).
pub const GATEWAY_JWT_SECRET_RANDOM_BYTES: usize = 32;

/// Generate a gateway JWT secret from the operating system's randomness.
///
/// 32 bytes (256 bits) are read from the OS CSPRNG and hex-encoded, giving a 64-character
/// ASCII secret. The gateway uses the secret's bytes as the HS256 key, so the key is 64 bytes
/// long and carries 256 bits of entropy. There is no fallback: if the OS cannot supply
/// randomness this returns an error and the caller must not write a configuration.
pub fn generate_gateway_jwt_secret() -> anyhow::Result<String> {
    use rand::TryRngCore as _;
    let mut bytes = [0u8; GATEWAY_JWT_SECRET_RANDOM_BYTES];
    rand::rngs::OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|e| anyhow::anyhow!("operating-system randomness unavailable: {e}"))?;
    Ok(hex::encode(bytes))
}

/// Gateway API configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayConfig {
    /// Enable the gateway API server
    #[serde(default)]
    pub enabled: bool,

    /// Gateway HTTP bind address (format: "IP:PORT")
    #[serde(default = "default_gateway_bind_addr")]
    pub bind_addr: String,

    /// JWT token expiration time in hours
    #[serde(default = "default_token_expiry_hours")]
    pub token_expiry_hours: u64,

    /// Challenge TTL in minutes
    #[serde(default = "default_challenge_ttl_minutes")]
    pub challenge_ttl_minutes: u64,

    /// JWT secret key (should be loaded from environment variable or secure file)
    /// If empty, gateway will fail to start
    #[serde(default)]
    pub jwt_secret: String,

    /// Audit retention policy configuration
    #[serde(default)]
    pub audit_retention: AuditRetentionConfig,

    /// Default trust score for unknown peers (0.0 to 1.0)
    #[serde(default)]
    pub default_trust_score: Option<f64>,

    /// Persist service discovery endpoints to sled across restarts.
    ///
    /// When true, `ServiceDiscoveryManager` is backed by a sled tree at
    /// `<store_path>/service-discovery`. Endpoints survive daemon restarts and
    /// are automatically expired on reload.
    #[serde(default)]
    pub service_discovery_persist: bool,

    /// Dev/demo posture: allow self-asserted `/auth/verify` coop issuance without
    /// the `ICN_DEV_MODE` env var (issue #2075). Runtime-only — the daemon sets
    /// this in-memory for the loopback-only `--insecure-gateway-no-jwt` hatch so
    /// its challenge/verify smoke path keeps working without mutating process
    /// environment after the Tokio runtime starts.
    ///
    /// SECURITY: `#[serde(skip)]` (NOT `serde(default)`) so it can NEVER be set
    /// from a config file. Otherwise `[gateway] dev_self_serve_auth = true` in
    /// operator TOML would silently reopen arbitrary coop-token issuance on an
    /// externally-bound, real-JWT gateway. It is reachable only via the
    /// insecure-loopback CLI path. Always deserializes to `false`.
    #[serde(skip)]
    pub dev_self_serve_auth: bool,
}

fn default_gateway_bind_addr() -> String {
    "[::1]:8080".to_string()
}

fn default_token_expiry_hours() -> u64 {
    icn_gateway::session_authority::DEFAULT_TOKEN_TTL.as_secs() / 3600
}

fn default_challenge_ttl_minutes() -> u64 {
    5
}

impl Default for GatewayConfig {
    fn default() -> Self {
        GatewayConfig {
            enabled: false,
            bind_addr: default_gateway_bind_addr(),
            token_expiry_hours: default_token_expiry_hours(),
            challenge_ttl_minutes: default_challenge_ttl_minutes(),
            jwt_secret: String::new(),
            audit_retention: AuditRetentionConfig::default(),
            default_trust_score: None,
            service_discovery_persist: false,
            dev_self_serve_auth: false,
        }
    }
}
