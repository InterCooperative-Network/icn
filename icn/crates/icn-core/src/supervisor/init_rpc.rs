//! RPC and Gateway server initialization
//!
//! Initializes the gRPC server for daemon communication and the REST/WebSocket
//! gateway for cooperative applications.

use anyhow::Context;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use icn_ccl::ContractRuntime;
use icn_compute::ComputeHandle;
use icn_coop::{CoopHandle, MemberStatus};
use icn_gossip::GossipActor;
use icn_identity::{Did, IdentityBundle};
use icn_kernel_api::authz::PolicyOracle;
use icn_kernel_api::services::TrustService;
use icn_net::NetworkHandle;
use icn_rpc::RpcServer;

use super::actors::{DisputeManagerHandle, LedgerHandle};
use icn_governance_actor::GovernanceHandle;

/// One COOP member row, reduced to what the RPC suspension gate reads.
#[derive(Debug, Clone)]
struct SuspensionRow {
    did: Did,
    coop_id: String,
    suspended: bool,
}

/// The RPC suspension checker, backed by the COOP actor's member rows.
fn coop_suspension_checker(handle: CoopHandle) -> icn_rpc::server::SuspensionChecker {
    Arc::new(move |did, domain_id| {
        let handle = handle.clone();
        Box::pin(async move {
            let rows = handle.list_members(domain_id.clone()).await.map(|members| {
                members
                    .into_iter()
                    .map(|member| SuspensionRow {
                        suspended: member.status == MemberStatus::Suspended,
                        did: member.did,
                        coop_id: member.coop_id,
                    })
                    .collect::<Vec<_>>()
            });
            standing_from_rows(rows, &did, &domain_id)
        })
    })
}

/// Suspension standing of `did` in `coop_id`, from a member-list read.
///
/// Rows are keyed by DID spelling and one principal has several spellings, so
/// rows are compared by `Did` equality. The COOP list scan prefix
/// `member:{coop}:` also matches a coop whose id extends `{coop}` with a
/// colon, so rows are also filtered on `coop_id`. A failed read (actor gone,
/// store error, any undecodable row) is `Unavailable`, never "not suspended".
fn standing_from_rows<E: std::fmt::Display>(
    rows: Result<Vec<SuspensionRow>, E>,
    did: &Did,
    coop_id: &str,
) -> icn_rpc::server::SuspensionStanding {
    use icn_rpc::server::SuspensionStanding;
    match rows {
        Ok(rows) => {
            if rows
                .iter()
                .any(|row| row.coop_id == coop_id && row.did == *did && row.suspended)
            {
                SuspensionStanding::Suspended
            } else {
                SuspensionStanding::NotSuspended
            }
        }
        Err(e) => {
            warn!(
                error = %e,
                %did,
                coop_id,
                "RPC suspension standing could not be established"
            );
            SuspensionStanding::Unavailable
        }
    }
}

/// Dependencies for RPC server initialization
pub struct RpcDeps {
    pub network_handle: NetworkHandle,
    pub ledger_handle: LedgerHandle,
    pub contract_runtime: Arc<RwLock<ContractRuntime>>,
    pub gossip_handle: Arc<RwLock<GossipActor>>,
    pub governance_handle: GovernanceHandle,
    /// Cooperative membership source for delegation suspension checks.
    pub coop_handle: CoopHandle,
    pub compute_handle: ComputeHandle,
    /// Trust service for trust-based operations
    pub trust_service: Option<Arc<dyn TrustService>>,
    pub dispute_manager: DisputeManagerHandle,
    pub federation_registry: Option<Arc<icn_federation::CooperativeRegistry>>,
    /// Optional policy oracle for trust-based rate limiting.
    /// When provided, this should be used instead of trust_graph for policy decisions.
    /// This enables proper kernel/app separation (trust semantics stay in apps/trust).
    pub policy_oracle: Option<Arc<dyn PolicyOracle>>,
    /// The node's identity. Required — `RpcServer` cannot be constructed without
    /// it, so RPC can never run with an absent node key (issue #2497).
    pub identity_bundle: IdentityBundle,
}

/// Configuration for RPC server
pub struct RpcConfig {
    /// RPC server address (typically [::1]:rpc_port — IPv6 loopback)
    pub addr: SocketAddr,
    /// JWT secret for authentication (optional, enables auth if provided)
    pub jwt_secret: Option<Vec<u8>>,
    /// Enable trust-based rate limiting
    pub enable_trust_rate_limiting: bool,
    /// Persistent store backing RPC token revocation (issue #2437).
    ///
    /// Supplied by the daemon; `None` leaves revocation uninstalled, which is
    /// logged explicitly rather than presented as revocation support. Opened by
    /// the caller (not derived here) so the store path stays with the rest of
    /// the daemon's store layout in `lifecycle`.
    pub revocation_store: Option<Arc<icn_store::SledStore>>,
}

impl RpcConfig {
    /// Create RPC config from daemon config
    pub fn from_daemon_config(config: &crate::config::Config) -> Self {
        // SAFETY: [::1] is always valid, and rpc_port is u16, so this format always parses
        #[allow(clippy::expect_used)]
        let rpc_addr: SocketAddr = format!("[::1]:{}", config.network.rpc_port)
            .parse()
            .expect("[::1]:port is always a valid socket address");

        let jwt_secret = if config.gateway.enabled && !config.gateway.jwt_secret.is_empty() {
            Some(config.gateway.jwt_secret.as_bytes().to_vec())
        } else {
            None
        };

        Self {
            addr: rpc_addr,
            jwt_secret,
            enable_trust_rate_limiting: true,
            revocation_store: None,
        }
    }

    /// Attach the persistent store that backs RPC token revocation.
    pub fn with_revocation_store(mut self, store: Arc<icn_store::SledStore>) -> Self {
        self.revocation_store = Some(store);
        self
    }
}

/// Spawn the RPC server with all necessary handles
///
/// Returns the compute handle for use by the gateway (if needed)
///
/// `governance_evidence` is the proof that governance evidence initialization
/// (receipt store, dispatch backend, close recovery, backfills) completed and
/// readiness was settled; the RPC server cannot be started before it exists.
pub fn spawn_rpc_server(
    config: RpcConfig,
    deps: RpcDeps,
    background_tasks: &mut tokio::task::JoinSet<()>,
    governance_evidence: &super::init_governance_evidence::GovernanceEvidenceSettled,
) -> anyhow::Result<ComputeHandle> {
    tracing::info!(
        readiness = ?governance_evidence.readiness(),
        "RPC ingress starting after governance evidence settlement"
    );
    // The node's own identity is a construction requirement, not something
    // installed afterwards (#2497).
    //
    // It used to be an `Option` filled by `RpcServer::set_own_keypair`, which had
    // no caller anywhere in the workspace — so it stayed `None` for the daemon's
    // whole lifetime. Trust and recovery RPC answered "Node keypair not
    // available", and `handler/federation.rs` took the unsigned branch of
    // `if let Some(keypair)` and emitted vouches with no signature while still
    // reporting success.
    //
    // Passing it to the constructor removes the "unconfigured" state entirely, so
    // that class of omission cannot recur here: there is no server to misconfigure.
    // Fail-closed: a node that cannot obtain a signing capability does not serve RPC.
    //
    // What is required is the *capability*, not the key (#2501). The first fix
    // asked for `IdentityBundle::keypair()`, which fails by design on a
    // hardware-backed bundle — so fail-closed startup would have turned PKCS#11
    // and TPM identities into a daemon that refuses to serve RPC. No handler ever
    // needed the private bytes; they need a DID and a `sign()`.
    let own_signer = deps
        .identity_bundle
        .signing_capability()
        .context("failed to obtain node signing capability for RPC server")?;

    let mut rpc_server = if let Some(ref jwt_secret) = config.jwt_secret {
        RpcServer::new_with_auth(config.addr, jwt_secret.clone(), own_signer)
    } else {
        RpcServer::new(config.addr, own_signer)
    };

    // Install the store-backed auth manager so token revocation actually exists
    // in the assembled daemon (issue #2437).
    //
    // `new_with_auth` alone constructs `revocation_list: None`, which made the
    // `auth.revoke` RPC method answer "Token revocation not available" at
    // runtime even though the full `TokenRevocationList` machinery was
    // implemented and tested — the library had the capability, the daemon did
    // not install it. Wiring is fail-closed: if the revocation store cannot be
    // opened we refuse to start rather than serve RPC with silently
    // unrevocable credentials.
    if let Some(ref jwt_secret) = config.jwt_secret {
        match config.revocation_store.clone() {
            Some(store) => {
                rpc_server
                    .set_auth_manager_with_store(jwt_secret.clone(), store)
                    .map_err(|e| {
                        anyhow::anyhow!("failed to install RPC token revocation store: {e}")
                    })?;
                info!("RPC server auth enabled with durable token revocation");
            }
            None => {
                // Only reachable for callers that build an RpcConfig without a
                // store (tests, embedded uses). Say so plainly rather than
                // implying revocation exists.
                warn!(
                    "RPC server auth enabled WITHOUT a revocation store: issued credentials \
                     cannot be revoked (auth.revoke will report revocation unavailable)"
                );
            }
        }
    }

    // Wire up all handles
    rpc_server.set_network_handle(deps.network_handle);
    rpc_server.set_ledger_handle(deps.ledger_handle);
    rpc_server.set_contract_runtime(deps.contract_runtime);
    rpc_server.set_gossip_handle(deps.gossip_handle);
    rpc_server.set_governance_handle(deps.governance_handle);

    rpc_server.set_suspension_checker(coop_suspension_checker(deps.coop_handle));
    // Startup refusal rather than a silently unchecked governance surface.
    rpc_server
        .check_governance_wiring()
        .context("RPC governance wiring is incomplete")?;

    // Clone compute handle for gateway before giving to RPC
    let compute_handle_for_gateway = deps.compute_handle.clone();
    rpc_server.set_compute_handle(deps.compute_handle);

    if let Some(trust_svc) = deps.trust_service {
        rpc_server.set_trust_service(trust_svc);
    }
    rpc_server.set_dispute_manager(deps.dispute_manager);

    if let Some(registry) = deps.federation_registry {
        rpc_server.set_federation_registry(registry);
    }

    // Enable trust-based rate limiting for API requests (C8)
    // TODO(Phase 2.3): Replace with PolicyOracle-based rate limiting
    // When policy_oracle is available, use it instead of direct trust_graph access.
    #[allow(deprecated)]
    if config.enable_trust_rate_limiting {
        if deps.policy_oracle.is_some() {
            info!("PolicyOracle available for RPC rate limiting (migration in progress)");
            // TODO: rpc_server.set_policy_oracle(deps.policy_oracle.unwrap());
        }
        rpc_server.enable_trust_rate_limiting();
    }

    // Spawn RPC server
    let rpc_addr = config.addr;
    background_tasks.spawn(async move {
        if let Err(e) = rpc_server.run().await {
            warn!("RPC server error: {}", e);
            icn_obs::metrics::supervisor::error_inc("rpc_server");
        }
    });

    icn_obs::metrics::supervisor::actor_spawned_inc("rpc_server");
    icn_obs::metrics::supervisor::actor_active_set("rpc_server", true);
    info!("RPC server spawned on {}", rpc_addr);

    Ok(compute_handle_for_gateway)
}

/// Configuration for Gateway server
pub struct GatewayConfig {
    /// Gateway server address
    pub addr: SocketAddr,
    /// JWT secret for authentication
    pub jwt_secret: Vec<u8>,
    /// Data directory for persistent storage
    pub data_dir: Option<std::path::PathBuf>,
}

impl GatewayConfig {
    /// Create gateway config from daemon config
    pub fn from_daemon_config(config: &crate::config::Config) -> Option<Self> {
        if !config.gateway.enabled {
            debug!("Gateway API disabled in configuration");
            return None;
        }

        if config.gateway.jwt_secret.is_empty() {
            warn!("Gateway enabled but JWT secret not configured - gateway will not start");
            warn!("Set jwt_secret in config or ICN_GATEWAY_JWT_SECRET environment variable");
            return None;
        }

        let gateway_addr: SocketAddr = match config.gateway.bind_addr.parse() {
            Ok(addr) => addr,
            Err(e) => {
                warn!(
                    "Invalid gateway bind address '{}': {} - gateway will not start",
                    config.gateway.bind_addr, e
                );
                return None;
            }
        };

        Some(Self {
            addr: gateway_addr,
            jwt_secret: config.gateway.jwt_secret.clone().into_bytes(),
            data_dir: Some(config.data_dir.clone()),
        })
    }
}

/// Dependencies for Gateway server initialization
pub struct GatewayDeps {
    /// Event broadcaster for WebSocket delivery
    pub event_broadcaster: Option<Arc<icn_gateway::EventBroadcaster>>,
    /// Compute handle for task submission
    pub compute_handle: Option<ComputeHandle>,
}

/// Spawn the Gateway server in a dedicated thread
///
/// The gateway uses actix-web which has its own runtime, so we spawn it
/// in a separate thread to avoid conflicts with the main tokio runtime.
pub fn spawn_gateway_server(config: GatewayConfig, deps: GatewayDeps) -> JoinHandle<()> {
    info!("Gateway JWT secret verified, spawning server...");

    let addr = config.addr;
    let broadcaster = deps.event_broadcaster;
    let compute_handle = deps.compute_handle;

    // Spawn gateway in a dedicated thread (actix-web has its own runtime)
    let join_handle = std::thread::spawn(move || {
        // SAFETY: Runtime creation only fails with invalid config or resource exhaustion
        #[allow(clippy::unwrap_used)]
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let mut gateway_server = if let Some(b) = broadcaster {
                info!("Using shared EventBroadcaster for real-time WebSocket delivery");
                icn_gateway::GatewayServer::new_with_broadcaster(
                    config.addr,
                    config.jwt_secret,
                    config.data_dir,
                    b,
                )
            } else {
                icn_gateway::GatewayServer::new(config.addr, config.jwt_secret)
            };

            // Connect compute handle if available
            if let Some(handle) = compute_handle {
                gateway_server = gateway_server.with_compute_handle(handle);
            }

            if let Err(e) = gateway_server.run().await {
                warn!("Gateway server error: {}", e);
            }
        });
    });

    info!("Gateway API spawned on {}", addr);

    // Note: std::thread::JoinHandle needs to be converted to tokio::task::JoinHandle
    // The gateway runs in its own thread, so we return a blocking task that waits for it
    tokio::task::spawn_blocking(move || {
        let _ = join_handle.join();
    })
}

#[cfg(test)]
mod suspension_checker_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use icn_identity::KeyPair;
    use icn_rpc::server::SuspensionStanding;
    const COOP: &str = "rpc-gate-coop";

    fn new_did() -> Did {
        KeyPair::generate().unwrap().did().clone()
    }

    fn row(did: &Did, coop_id: &str, suspended: bool) -> SuspensionRow {
        SuspensionRow {
            did: did.clone(),
            coop_id: coop_id.to_string(),
            suspended,
        }
    }

    /// The same principal in another spelling (base16 multibase).
    fn base16_alias(did: &Did) -> Did {
        let bytes = did.identifier_bytes().unwrap();
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let alias: Did = format!("did:icn:f{hex}").parse().unwrap();
        assert_ne!(alias.as_str(), did.as_str(), "CONTROL: different string");
        assert_eq!(&alias, did, "CONTROL: same principal");
        alias
    }

    fn decide(rows: Result<Vec<SuspensionRow>, &str>, did: &Did) -> SuspensionStanding {
        standing_from_rows(rows, did, COOP)
    }

    #[test]
    fn suspended_member_reads_suspended() {
        let did = new_did();
        let a = decide(Ok(vec![row(&did, COOP, true)]), &did);
        assert_eq!(a, SuspensionStanding::Suspended);
    }

    #[test]
    fn active_member_reads_not_suspended() {
        let did = new_did();
        let a = decide(Ok(vec![row(&did, COOP, false)]), &did);
        assert_eq!(a, SuspensionStanding::NotSuspended);
    }

    /// A suspended member queried under another spelling of the same DID is
    /// still suspended (Did equality, not string equality).
    #[test]
    fn suspended_member_reads_suspended_under_alias_spelling() {
        let did = new_did();
        let a = decide(Ok(vec![row(&did, COOP, true)]), &base16_alias(&did));
        assert_eq!(a, SuspensionStanding::Suspended);
    }

    /// A failed member-list read (store error, or one undecodable row, which
    /// fails the whole COOP list) is not "not suspended".
    #[test]
    fn failed_member_list_reads_unavailable() {
        let a = decide(Err("member list could not be decoded"), &new_did());
        assert_eq!(a, SuspensionStanding::Unavailable);
    }

    /// The COOP list for `{coop}` also returns rows of coop `{coop}:sub`
    /// (shared key prefix `member:{coop}:`); a suspension there is not a
    /// suspension in `{coop}`.
    #[test]
    fn suspension_in_colon_extended_coop_does_not_count() {
        let did = new_did();
        let a = decide(Ok(vec![row(&did, &format!("{COOP}:sub"), true)]), &did);
        assert_eq!(a, SuspensionStanding::NotSuspended);
    }

    /// End to end through a real COOP handle whose actor is gone: the read
    /// fails, and the checker must not answer "not suspended".
    #[tokio::test]
    async fn checker_reads_unavailable_when_coop_actor_is_gone() {
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        drop(rx);
        let checker = coop_suspension_checker(CoopHandle::new(tx));
        let a = checker(new_did(), COOP.to_string()).await;
        assert_eq!(a, SuspensionStanding::Unavailable);
    }
}
