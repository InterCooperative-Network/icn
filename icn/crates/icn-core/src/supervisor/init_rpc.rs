//! RPC server initialization
//!
//! Initializes the RPC server for daemon communication. The REST/WebSocket
//! gateway is constructed only by `init_gateway::spawn_gateway`, behind the
//! governance-evidence ingress guard (ADR-0094 S4-a).

use anyhow::Context;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{info, warn};

use icn_ccl::ContractRuntime;
use icn_compute::ComputeHandle;
use icn_coop::{CoopHandle, MemberStatus};
use icn_gossip::GossipActor;
use icn_identity::IdentityBundle;
use icn_kernel_api::authz::PolicyOracle;
use icn_kernel_api::services::TrustService;
use icn_net::NetworkHandle;
use icn_rpc::RpcServer;

use super::actors::{DisputeManagerHandle, LedgerHandle};
use icn_governance_actor::GovernanceHandle;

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

    let coop_handle_for_suspension = deps.coop_handle;
    rpc_server.set_suspension_checker(Arc::new(move |did, domain_id| {
        let handle = coop_handle_for_suspension.clone();
        Box::pin(async move {
            handle
                .list_members(domain_id)
                .await
                .map(|members| {
                    members
                        .iter()
                        .any(|member| member.did == did && member.status == MemberStatus::Suspended)
                })
                .unwrap_or(false)
        })
    }));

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
