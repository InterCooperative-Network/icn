//! JSON-RPC server for daemon communication
//!
//! ## Authentication
//!
//! The RPC server supports JWT-based authentication. When authentication is enabled:
//! 1. Clients must first call `auth.challenge` to get a nonce
//! 2. Sign the nonce with their DID keypair
//! 3. Call `auth.verify` to exchange the signature for a JWT token
//! 4. Include the token in the `Authorization: Bearer <token>` header
//!
//! Methods are protected based on their scope requirements (see `auth::required_scope_for_method`).
//!
//! ## Rate Limiting
//!
//! When trust-based rate limiting is enabled via `enable_trust_rate_limiting()`:
//!
//! | Trust Class   | Score Range | Rate Limit  | Burst Capacity |
//! |--------------|-------------|-------------|----------------|
//! | Isolated     | < 0.1       | 10 req/sec  | 2              |
//! | Known        | 0.1-0.4     | 50 req/sec  | 10             |
//! | Partner      | 0.4-0.7     | 100 req/sec | 20             |
//! | Federated    | 0.7+        | 200 req/sec | 50             |
//!
//! **Important**: Rate limiting applies to ALL requests:
//! - **Authenticated requests**: Limited based on the user's trust class
//! - **Unauthenticated requests**: Limited at Isolated level (strictest)
//!
//! This prevents anonymous users from bypassing rate limits by not authenticating.

use anyhow::Result;
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use metrics::{counter, gauge, histogram};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;
use tokio::net::TcpListener;
use tokio::sync::RwLock;
use tracing::{debug, error, info, warn};

use icn_ccl::ContractRuntime;
use icn_compute::ComputeHandle;
use icn_coop::CoopHandle;
use icn_federation::CooperativeRegistry;
use icn_governance::GovernanceOps;
use icn_identity::Did;
use icn_kernel_api::services::TrustService;
use icn_ledger::{DisputeManager, Ledger};
use icn_net::{NetworkHandle, RateLimiter};
use icn_store::Store;

use crate::auth::{required_scopes_for_method, RpcAuthManager, RpcTokenClaims};
use crate::context::RpcContext;
use crate::handler;
use crate::receipt::ReceiptStore;
use crate::types::{RpcRequest, RpcResponse};

use icn_gossip::GossipActor;
use std::sync::LazyLock;

/// Suspension standing of a principal in a governance domain, as read by the
/// app-provided [`SuspensionChecker`].
///
/// The type and the rule applied to it are shared with the governance HTTP
/// routes (`icn_governance::suspension`). `Unavailable` means standing could
/// not be established; it is never "not suspended".
pub type SuspensionStanding = icn_governance::SuspensionStanding;

/// Async lookup used to deny governance actions by suspended members.
pub type SuspensionChecker = Arc<
    dyn Fn(
            Did,
            String,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = SuspensionStanding> + Send>>
        + Send
        + Sync,
>;

/// Synthetic DID for rate-limiting anonymous/unauthenticated requests.
/// All anonymous requests share this single DID bucket, applying
/// Isolated-level limits (10 req/sec, burst 2) to the aggregate.
///
/// Derives the DID from the Ed25519 public key corresponding to an
/// all-zero secret seed. We only need the DID string (not a signing
/// capability), so we derive the verifying key directly without
/// constructing a full KeyPair.
static ANONYMOUS_DID: LazyLock<Did> = LazyLock::new(|| {
    use ed25519_dalek::SigningKey;
    // Derive the verifying (public) key from a fixed all-zero seed.
    // This is deterministic across restarts and extremely unlikely to
    // collide with any real identity.
    let signing_key = SigningKey::from_bytes(&[0u8; 32]);
    Did::from_public_key(&signing_key.verifying_key())
});

/// Get the synthetic anonymous DID for rate limiting
fn anonymous_did() -> Did {
    ANONYMOUS_DID.clone()
}

/// RPC server state
pub struct RpcServer {
    network_handle: Option<Arc<RwLock<NetworkHandle>>>,
    ledger_handle: Option<Arc<RwLock<Ledger>>>,
    contract_runtime: Option<Arc<RwLock<ContractRuntime>>>,
    gossip_handle: Option<Arc<RwLock<GossipActor>>>,
    governance_handle: Option<Arc<dyn GovernanceOps + Send + Sync>>,
    governance_service: Option<Arc<icn_api::GovernanceService>>,
    ledger_service: Option<Arc<icn_api::LedgerService>>,
    compute_handle: Option<ComputeHandle>,
    compute_service: Option<Arc<icn_api::ComputeService>>,
    trust_service: Option<Arc<dyn TrustService>>,
    store_handle: Option<Arc<dyn Store>>,
    dispute_manager: Option<Arc<RwLock<DisputeManager>>>,
    federation_registry: Option<Arc<CooperativeRegistry>>,
    /// The node's own signing capability. Required at construction so an
    /// RpcServer cannot exist without one — see `own_signer()`.
    own_signer: Arc<dyn icn_identity::DidSigner>,
    receipt_store: Arc<ReceiptStore>,
    auth_manager: Option<Arc<RpcAuthManager>>,
    /// Trust-gated rate limiter for API requests (C8: Trust-based API rate limiting)
    rate_limiter: Option<Arc<RateLimiter>>,
    /// Cooperative handle for membership validation (coop isolation)
    coop_handle: Option<CoopHandle>,
    /// App-provided suspension lookup used by governance mutation handlers.
    suspension_checker: Option<SuspensionChecker>,
    /// Member set of `TrustThreshold` domains, for close-time suspension
    /// exclusions. Without one such a close is refused as unavailable.
    membership_resolver: Option<Arc<dyn icn_governance::MembershipResolver>>,
    listen_addr: SocketAddr,
}

impl RpcServer {
    /// Create a new RPC server (without authentication - for backward compatibility/dev mode)
    pub fn new(listen_addr: SocketAddr, own_signer: Arc<dyn icn_identity::DidSigner>) -> Self {
        RpcServer {
            network_handle: None,
            ledger_handle: None,
            contract_runtime: None,
            gossip_handle: None,
            governance_handle: None,
            governance_service: None,
            ledger_service: None,
            compute_handle: None,
            compute_service: None,
            trust_service: None,
            store_handle: None,
            dispute_manager: None,
            federation_registry: None,
            own_signer,
            receipt_store: Arc::new(ReceiptStore::new(10_000, 86400)), // 10k receipts, 24h TTL
            auth_manager: None,
            rate_limiter: None,
            coop_handle: None,
            suspension_checker: None,
            membership_resolver: None,
            listen_addr,
        }
    }

    /// Create a new RPC server with authentication enabled
    ///
    /// # Arguments
    /// * `listen_addr` - Address to bind the server
    /// * `jwt_secret` - Secret for signing JWT tokens (should be at least 32 bytes)
    pub fn new_with_auth(
        listen_addr: SocketAddr,
        jwt_secret: Vec<u8>,
        own_signer: Arc<dyn icn_identity::DidSigner>,
    ) -> Self {
        RpcServer {
            network_handle: None,
            ledger_handle: None,
            contract_runtime: None,
            gossip_handle: None,
            governance_handle: None,
            governance_service: None,
            ledger_service: None,
            compute_handle: None,
            compute_service: None,
            trust_service: None,
            store_handle: None,
            dispute_manager: None,
            federation_registry: None,
            own_signer,
            receipt_store: Arc::new(ReceiptStore::new(10_000, 86400)),
            auth_manager: Some(Arc::new(RpcAuthManager::new(jwt_secret, true))),
            rate_limiter: None,
            coop_handle: None,
            suspension_checker: None,
            membership_resolver: None,
            listen_addr,
        }
    }

    /// Set the authentication manager (for configuring after construction)
    pub fn set_auth_manager(&mut self, jwt_secret: Vec<u8>) {
        self.auth_manager = Some(Arc::new(RpcAuthManager::new(jwt_secret, true)));
    }

    /// Set authentication manager with persistent storage for token revocation
    ///
    /// This enables token revocation support via `auth.revoke` RPC method.
    /// Revoked tokens and challenges will persist across daemon restarts.
    ///
    /// # Arguments
    /// * `jwt_secret` - Secret for signing JWTs (should be at least 32 bytes)
    /// * `store` - Persistent storage for revocation list and challenges
    pub fn set_auth_manager_with_store(
        &mut self,
        jwt_secret: Vec<u8>,
        store: Arc<icn_store::SledStore>,
    ) -> Result<()> {
        let auth_manager = RpcAuthManager::new_with_store(jwt_secret, true, store)
            .map_err(|e| anyhow::anyhow!("Failed to create auth manager: {e}"))?;
        self.auth_manager = Some(Arc::new(auth_manager));
        Ok(())
    }

    /// Enable trust-based rate limiting for API requests (C8) - Deprecated
    ///
    /// **Note**: This method is deprecated and temporarily disabled. Trust-based rate limiting
    /// should use PolicyOracle. For now, uses basic rate limiter.
    ///
    /// Different trust levels get different rate limits:
    /// - Isolated (< 0.1): 10 req/sec
    /// - Known (0.1-0.4): 50 req/sec
    /// - Partner (0.4-0.7): 100 req/sec
    /// - Federated (0.7+): 200 req/sec
    #[deprecated(note = "Use PolicyOracle for trust-based rate limiting")]
    pub fn enable_trust_rate_limiting(&mut self) {
        // TODO(Phase 2.3): Implement with PolicyOracle
        warn!("Trust-based rate limiting not yet implemented with PolicyOracle - using basic rate limiter");
        use icn_net::RateLimitConfig;
        self.rate_limiter = Some(Arc::new(RateLimiter::new(RateLimitConfig::default())));
        info!("Basic rate limiting enabled for RPC server (trust-based pending Phase 2.3)");
    }

    /// Check if authentication is enabled
    pub fn auth_enabled(&self) -> bool {
        self.auth_manager
            .as_ref()
            .map(|m| m.is_enabled())
            .unwrap_or(false)
    }

    /// Set the network handle (called after NetworkActor spawns)
    pub fn set_network_handle(&mut self, handle: NetworkHandle) {
        self.network_handle = Some(Arc::new(RwLock::new(handle)));
    }

    /// Set the ledger handle (called after Ledger initializes)
    pub fn set_ledger_handle(&mut self, handle: Arc<RwLock<Ledger>>) {
        self.ledger_handle = Some(handle.clone());
        self.ledger_service = Some(Arc::new(icn_api::LedgerService::new(handle)));
    }

    /// Set the contract runtime handle (called after ContractRuntime initializes)
    pub fn set_contract_runtime(&mut self, handle: Arc<RwLock<ContractRuntime>>) {
        self.contract_runtime = Some(handle);
    }

    /// Set the gossip handle (called after GossipActor initializes)
    pub fn set_gossip_handle(&mut self, handle: Arc<RwLock<GossipActor>>) {
        self.gossip_handle = Some(handle);
    }

    /// Set the governance handle (called after GovernanceActor initializes)
    pub fn set_governance_handle(&mut self, handle: impl GovernanceOps + 'static) {
        let handle = Arc::new(handle);
        self.governance_service = Some(Arc::new(icn_api::GovernanceService::new(handle.clone())));
        self.governance_handle = Some(handle);
    }

    /// Set the compute handle (called after ComputeActor spawns)
    pub fn set_compute_handle(&mut self, handle: ComputeHandle) {
        self.compute_handle = Some(handle.clone());
        // Also initialize the ComputeService
        self.compute_service = Some(Arc::new(icn_api::ComputeService::new(handle)));
    }

    /// Set the trust service (called after trust app initializes)
    ///
    /// Also installs the trust-service membership resolver the governance
    /// HTTP routes use for `TrustThreshold` domains, unless a resolver was
    /// set explicitly.
    pub fn set_trust_service(&mut self, service: Arc<dyn TrustService>) {
        if self.membership_resolver.is_none() {
            self.membership_resolver = Some(Arc::new(
                icn_governance::TrustServiceMembershipResolver::new(service.clone()),
            ));
        }
        self.trust_service = Some(service);
    }

    /// Set the store handle (for recovery events and other persistent data)
    pub fn set_store_handle(&mut self, handle: Arc<dyn Store>) {
        self.store_handle = Some(handle);
    }

    /// Set the dispute manager handle (for ledger dispute operations)
    pub fn set_dispute_manager(&mut self, manager: Arc<RwLock<DisputeManager>>) {
        self.dispute_manager = Some(manager);
    }

    /// Set the federation registry handle (for inter-coop federation operations)
    pub fn set_federation_registry(&mut self, registry: Arc<CooperativeRegistry>) {
        self.federation_registry = Some(registry);
    }

    /// Set the cooperative handle (for coop membership validation)
    pub fn set_coop_handle(&mut self, handle: CoopHandle) {
        self.coop_handle = Some(handle);
    }

    /// Set the suspension lookup used to gate governance mutations.
    pub fn set_suspension_checker(&mut self, checker: SuspensionChecker) {
        self.suspension_checker = Some(checker);
    }

    // =========================================================================
    // Accessor methods for handler modules
    // =========================================================================

    /// Get trust service (for handler modules)
    pub fn trust_service(&self) -> Option<&Arc<dyn TrustService>> {
        self.trust_service.as_ref()
    }

    /// Get network handle (for handler modules)
    pub fn network_handle(&self) -> Option<&Arc<RwLock<NetworkHandle>>> {
        self.network_handle.as_ref()
    }

    /// Get listen address (for handler modules)
    pub fn listen_addr(&self) -> SocketAddr {
        self.listen_addr
    }

    /// Get auth manager handle (for handler modules)
    pub fn auth_manager(&self) -> Option<&Arc<RpcAuthManager>> {
        self.auth_manager.as_ref()
    }

    /// Get governance handle (for handler modules)
    pub fn governance_handle(&self) -> Option<&dyn GovernanceOps> {
        self.governance_handle
            .as_ref()
            .map(|handle| handle.as_ref() as &dyn GovernanceOps)
    }

    /// Get ledger handle (for handler modules)
    pub fn ledger_handle(&self) -> Option<&Arc<RwLock<Ledger>>> {
        self.ledger_handle.as_ref()
    }

    /// Get gossip handle (for handler modules)
    pub fn gossip_handle(&self) -> Option<&Arc<RwLock<GossipActor>>> {
        self.gossip_handle.as_ref()
    }

    /// Get contract runtime (for handler modules)
    pub fn contract_runtime(&self) -> Option<&Arc<RwLock<ContractRuntime>>> {
        self.contract_runtime.as_ref()
    }

    /// Get receipt store (for handler modules)
    pub fn receipt_store(&self) -> &ReceiptStore {
        &self.receipt_store
    }

    /// Get compute handle (for handler modules)
    pub fn compute_handle(&self) -> Option<&ComputeHandle> {
        self.compute_handle.as_ref()
    }

    /// Get compute service (for handler modules)
    pub fn compute_service(&self) -> Option<&Arc<icn_api::ComputeService>> {
        self.compute_service.as_ref()
    }

    /// Get governance service (for handler modules)
    pub fn governance_service(&self) -> Option<&Arc<icn_api::GovernanceService>> {
        self.governance_service.as_ref()
    }

    /// Get ledger service (for handler modules)
    pub fn ledger_service(&self) -> Option<&Arc<icn_api::LedgerService>> {
        self.ledger_service.as_ref()
    }

    /// Get store handle (for handler modules)
    pub fn store_handle(&self) -> Option<Arc<dyn Store>> {
        self.store_handle.clone()
    }

    /// The node's own signing capability.
    ///
    /// Infallible by construction: `own_signer` is a required constructor
    /// argument, so there is no "unconfigured" state for a handler to fall
    /// through. Before #2497 this returned an `Option` that was *always* `None`
    /// in production, because the setter that filled it had no caller — which
    /// made `handler/federation.rs` emit unsigned vouches via its `else` branch.
    ///
    /// It is a `DidSigner` rather than a `KeyPair` because none of the handlers
    /// need private key material — they need a DID and the ability to sign
    /// (#2501). Demanding an *exportable* key would lock out PKCS#11 and TPM
    /// identities, which cannot produce one by design.
    pub fn own_signer(&self) -> &Arc<dyn icn_identity::DidSigner> {
        &self.own_signer
    }

    /// Get dispute manager (for handler modules)
    pub fn dispute_manager(&self) -> Option<Arc<RwLock<DisputeManager>>> {
        self.dispute_manager.clone()
    }

    /// Get federation registry (for handler modules)
    pub fn federation_registry(&self) -> Option<&Arc<CooperativeRegistry>> {
        self.federation_registry.as_ref()
    }

    /// Get coop handle (for handler modules)
    pub fn coop_handle(&self) -> Option<&CoopHandle> {
        self.coop_handle.as_ref()
    }

    /// Get the suspension lookup used by governance mutation handlers.
    pub fn suspension_checker(&self) -> Option<&SuspensionChecker> {
        self.suspension_checker.as_ref()
    }

    /// Set the membership resolver used for `TrustThreshold` close exclusions.
    pub fn set_membership_resolver(
        &mut self,
        resolver: Arc<dyn icn_governance::MembershipResolver>,
    ) {
        self.membership_resolver = Some(resolver);
    }

    /// The membership resolver for `TrustThreshold` close exclusions, if any.
    pub fn membership_resolver(&self) -> Option<&dyn icn_governance::MembershipResolver> {
        self.membership_resolver.as_deref()
    }

    /// Refuse a governance wiring with no suspension checker.
    ///
    /// The governance write methods gate on the checker; a server that serves
    /// governance without one would let every write through unchecked. A node
    /// with no suspension authority by design installs a checker that says so
    /// rather than omitting it.
    pub fn check_governance_wiring(&self) -> Result<()> {
        if self.governance_handle.is_some() && self.suspension_checker.is_none() {
            anyhow::bail!(
                "RPC governance is wired without a suspension checker; \
                 refusing to serve governance writes unchecked"
            );
        }
        Ok(())
    }

    /// Start the RPC server
    pub async fn run(self) -> Result<()> {
        self.check_governance_wiring()?;
        let listener = TcpListener::bind(self.listen_addr).await?;
        info!("RPC server listening on {}", self.listen_addr);

        let shared_state = Arc::new(self);

        loop {
            let (stream, _) = match listener.accept().await {
                Ok(conn) => conn,
                Err(e) => {
                    error!("Failed to accept connection: {}", e);
                    continue;
                }
            };

            let io = TokioIo::new(stream);
            let state = shared_state.clone();

            tokio::task::spawn(async move {
                if let Err(err) = http1::Builder::new()
                    .serve_connection(
                        io,
                        service_fn(move |req| {
                            let state = state.clone();
                            async move { handle_request(req, state).await }
                        }),
                    )
                    .await
                {
                    error!("Error serving connection: {:?}", err);
                }
            });
        }
    }
}

/// Extract Bearer token from Authorization header
fn extract_bearer_token(req: &Request<Incoming>) -> Option<String> {
    req.headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|s| s.to_string())
}

/// Handle a single HTTP request
async fn handle_request(
    req: Request<Incoming>,
    state: Arc<RpcServer>,
) -> Result<Response<Full<Bytes>>, hyper::Error> {
    // Extract Bearer token before consuming request body
    let bearer_token = extract_bearer_token(&req);

    // Parse JSON-RPC request
    let whole_body = req.collect().await?.to_bytes();

    let rpc_request: RpcRequest = match serde_json::from_slice(&whole_body) {
        Ok(req) => req,
        Err(e) => {
            warn!("Failed to parse RPC request: {}", e);
            counter!("icn_rpc_errors_total", "method" => "unknown", "error_code" => "-32700")
                .increment(1);
            let response = RpcResponse::error(0, -32700, "Parse error".to_string());
            return Ok(json_response(StatusCode::OK, &response));
        }
    };

    let method = rpc_request.method.clone();
    debug!("RPC request: {:?}", rpc_request);

    // Track active requests
    gauge!("icn_rpc_active_requests").increment(1.0);
    let start_time = Instant::now();

    // Check authentication if enabled
    let claims: Option<RpcTokenClaims> = if let Some(auth_manager) = &state.auth_manager {
        // Check if this method requires authentication
        if let Some(required_scopes) = required_scopes_for_method(&rpc_request.method) {
            // An empty candidate list is a server-side configuration error, not a
            // client auth failure: fail closed as an internal error rather than a
            // 403 (mirrors the gateway `require_any_scope` guard). The mapping
            // always returns >=1 candidate, so this is defensive.
            if required_scopes.is_empty() {
                error!(
                    "No candidate scopes configured for method {}",
                    rpc_request.method
                );
                counter!(
                    "icn_rpc_errors_total",
                    "method" => rpc_request.method.clone(),
                    "error_code" => "-32603"
                )
                .increment(1);
                gauge!("icn_rpc_active_requests").decrement(1.0);
                let response = RpcResponse::error(
                    rpc_request.id,
                    -32603,
                    "Internal error: method scope misconfigured".to_string(),
                );
                return Ok(json_response(StatusCode::OK, &response));
            }
            // Method requires auth - verify token
            match bearer_token {
                Some(token) => match auth_manager.verify_token(&token) {
                    Ok(claims) => {
                        // Check scope: authorized if ANY candidate scope is granted
                        // (accepted-also). `has_scope` semantics are unchanged.
                        if !required_scopes.iter().any(|s| claims.has_scope(s)) {
                            warn!(
                                "Insufficient scope for method {}: requires one of {:?}, has {:?}",
                                rpc_request.method, required_scopes, claims.scopes
                            );
                            counter!("icn_rpc_auth_failures_total", "reason" => "insufficient_scope").increment(1);
                            gauge!("icn_rpc_active_requests").decrement(1.0);
                            let response = RpcResponse::error(
                                rpc_request.id,
                                -32403,
                                format!(
                                    "Insufficient scope: requires one of: {}",
                                    required_scopes.join(", ")
                                ),
                            );
                            return Ok(json_response(StatusCode::OK, &response));
                        }
                        Some(claims)
                    }
                    Err(e) => {
                        warn!("Token verification failed: {}", e);
                        counter!("icn_rpc_auth_failures_total", "reason" => "invalid_token")
                            .increment(1);
                        gauge!("icn_rpc_active_requests").decrement(1.0);
                        let response = RpcResponse::error(
                            rpc_request.id,
                            -32401,
                            "Authentication failed: invalid token".to_string(),
                        );
                        return Ok(json_response(StatusCode::OK, &response));
                    }
                },
                None => {
                    warn!(
                        "Missing Authorization header for method {}",
                        rpc_request.method
                    );
                    counter!("icn_rpc_auth_failures_total", "reason" => "missing_token")
                        .increment(1);
                    gauge!("icn_rpc_active_requests").decrement(1.0);
                    let response = RpcResponse::error(
                        rpc_request.id,
                        -32401,
                        "Authentication required: include Authorization: Bearer <token>"
                            .to_string(),
                    );
                    return Ok(json_response(StatusCode::OK, &response));
                }
            }
        } else {
            // Method doesn't require auth (e.g., auth.challenge, auth.revoke)
            // But if a token IS present, extract claims for optional authorization
            // (e.g., auth.revoke uses caller claims to verify ownership/admin)
            if let Some(token) = &bearer_token {
                auth_manager.verify_token(token).ok()
            } else {
                None
            }
        }
    } else {
        // Auth not enabled - allow all (backward compatibility / dev mode)
        None
    };

    // Apply trust-based rate limiting if enabled (C8)
    // Rate limits apply to ALL requests:
    // - Authenticated: Based on user's trust class
    // - Unauthenticated: Strictest limits (Isolated = 10 req/sec)
    if let Some(ref rate_limiter) = &state.rate_limiter {
        let rate_limit_did = if let Some(ref claims) = claims {
            // Authenticated: use their DID
            claims.sub.parse::<Did>().ok()
        } else {
            // Unauthenticated: use a synthetic anonymous DID
            // This applies Isolated-level limits to all anonymous requests
            Some(anonymous_did())
        };

        if let Some(did) = rate_limit_did {
            let allowed = rate_limiter.check_rate_limit(&did).await;
            if !allowed {
                let identity = claims
                    .as_ref()
                    .map(|c| c.sub.as_str())
                    .unwrap_or("anonymous");
                warn!(
                    "Rate limit exceeded for {} on method {}",
                    identity, rpc_request.method
                );
                counter!("icn_rpc_rate_limited_total", "method" => method.clone()).increment(1);
                gauge!("icn_rpc_active_requests").decrement(1.0);
                let response = RpcResponse::error(
                    rpc_request.id,
                    -32429, // Custom error code for rate limiting
                    "Rate limit exceeded. Please slow down your requests.".to_string(),
                );
                return Ok(json_response(StatusCode::TOO_MANY_REQUESTS, &response));
            }
        }
    }

    // Increment request counter
    counter!("icn_rpc_requests_total", "method" => method.clone()).increment(1);

    // Dispatch to handler with claims
    let response = dispatch_request(&rpc_request, &state, claims.as_ref()).await;

    // Record duration and decrement active requests
    let duration = start_time.elapsed().as_secs_f64();
    histogram!("icn_rpc_request_duration_seconds", "method" => method.clone()).record(duration);
    gauge!("icn_rpc_active_requests").decrement(1.0);

    // Track errors
    if response.error.is_some() {
        let error_code = response
            .error
            .as_ref()
            .map(|e| e.code.to_string())
            .unwrap_or_default();
        counter!("icn_rpc_errors_total", "method" => method, "error_code" => error_code)
            .increment(1);
    }

    Ok(json_response(StatusCode::OK, &response))
}

/// Dispatch RPC request to appropriate handler
async fn dispatch_request(
    req: &RpcRequest,
    state: &Arc<RpcServer>,
    claims: Option<&RpcTokenClaims>,
) -> RpcResponse {
    // Build RpcContext from claims for coop-scoped handlers
    let ctx = claims.and_then(|c| {
        // Parse the DID from claims.sub
        c.sub
            .parse::<Did>()
            .ok()
            .map(|caller_did| RpcContext::new(caller_did, c.coop_id.clone(), c.scopes.clone()))
    });

    match req.method.as_str() {
        // Authentication methods (no auth required - bootstrap)
        "auth.challenge" => handler::auth::handle_auth_challenge(req.id, &req.params, state).await,
        "auth.verify" => handler::auth::handle_auth_verify(req.id, &req.params, state).await,
        // Token revocation (caller claims passed for ownership/admin check)
        "auth.revoke" => {
            handler::auth::handle_auth_revoke(req.id, &req.params, state, claims).await
        }

        // Network methods
        "network.peers" => handler::network::handle_network_peers(req.id, state).await,
        "network.dial" => handler::network::handle_network_dial(req.id, &req.params, state).await,
        "network.stats" => handler::network::handle_network_stats(req.id, state).await,
        "network.status" => handler::network::handle_network_status(req.id, state).await,
        "network.nat_status" => handler::network::handle_network_nat_status(req.id, state).await,

        // Ledger methods (coop-scoped, ctx passed for future isolation)
        "ledger.head" => handler::ledger::handle_ledger_head(req.id, state, ctx.as_ref()).await,
        "ledger.balance" => {
            handler::ledger::handle_ledger_balance(req.id, &req.params, state, ctx.as_ref()).await
        }
        "ledger.history" => {
            handler::ledger::handle_ledger_history(req.id, &req.params, state, ctx.as_ref()).await
        }
        "ledger.quarantine.list" => {
            handler::ledger::handle_quarantine_list(req.id, &req.params, state, ctx.as_ref()).await
        }
        "ledger.quarantine.get" => {
            handler::ledger::handle_quarantine_get(req.id, &req.params, state, ctx.as_ref()).await
        }
        "ledger.quarantine.release" => {
            handler::ledger::handle_quarantine_release(req.id, &req.params, state, ctx.as_ref())
                .await
        }
        "ledger.quarantine.drop" => {
            handler::ledger::handle_quarantine_drop(req.id, &req.params, state, ctx.as_ref()).await
        }
        "ledger.quarantine.purge" => {
            handler::ledger::handle_quarantine_purge(req.id, state, ctx.as_ref()).await
        }

        // Contract methods (coop-scoped, ctx passed for future isolation)
        "contract.deploy" => {
            handler::contract::handle_contract_deploy(req.id, &req.params, state, ctx.as_ref())
                .await
        }
        "contract.call" => {
            handler::contract::handle_contract_call(req.id, &req.params, state, ctx.as_ref()).await
        }
        "contract.list" => {
            handler::contract::handle_contract_list(req.id, &req.params, state, ctx.as_ref()).await
        }
        "receipt.get" => {
            handler::ledger::handle_receipt_get(req.id, &req.params, state, ctx.as_ref()).await
        }

        // Governance methods (coop-scoped, ctx passed for future isolation)
        "governance.domain.list" => {
            handler::governance::handle_governance_domain_list(req.id, state, ctx.as_ref()).await
        }
        "governance.domain.get" => {
            handler::governance::handle_governance_domain_get(
                req.id,
                &req.params,
                state,
                ctx.as_ref(),
            )
            .await
        }
        "governance.domain.create" => {
            handler::governance::handle_governance_domain_create(
                req.id,
                &req.params,
                state,
                ctx.as_ref(),
            )
            .await
        }
        "governance.proposal.list" => {
            handler::governance::handle_governance_proposal_list(req.id, state, ctx.as_ref()).await
        }
        "governance.proposal.get" => {
            handler::governance::handle_governance_proposal_get(
                req.id,
                &req.params,
                state,
                ctx.as_ref(),
            )
            .await
        }
        "governance.proposal.create" => {
            handler::governance::handle_governance_proposal_create(
                req.id,
                &req.params,
                state,
                ctx.as_ref(),
            )
            .await
        }
        "governance.proposal.open" => {
            handler::governance::handle_governance_proposal_open(
                req.id,
                &req.params,
                state,
                ctx.as_ref(),
            )
            .await
        }
        "governance.proposal.close" => {
            handler::governance::handle_governance_proposal_close(
                req.id,
                &req.params,
                state,
                ctx.as_ref(),
            )
            .await
        }
        "governance.vote.cast" => {
            handler::governance::handle_governance_vote_cast(
                req.id,
                &req.params,
                state,
                ctx.as_ref(),
            )
            .await
        }

        // Vote delegation (issue #2113). Each handler gates on ctx.caller_did:
        // create binds the delegator to the caller, list returns only the caller's
        // own delegations, revoke only succeeds for the delegation's delegator.
        "governance.delegation.create" => {
            handler::governance::handle_governance_delegation_create(
                req.id,
                &req.params,
                state,
                ctx.as_ref(),
            )
            .await
        }
        "governance.delegation.list" => {
            handler::governance::handle_governance_delegation_list(req.id, state, ctx.as_ref())
                .await
        }
        "governance.delegation.revoke" => {
            handler::governance::handle_governance_delegation_revoke(
                req.id,
                &req.params,
                state,
                ctx.as_ref(),
            )
            .await
        }

        // Compute methods (coop-scoped, ctx passed for future isolation)
        "compute.submit" => {
            handler::compute::handle_compute_submit(req.id, &req.params, state, ctx.as_ref()).await
        }
        "compute.status" => {
            handler::compute::handle_compute_status(req.id, &req.params, state, ctx.as_ref()).await
        }
        "compute.cancel" => {
            handler::compute::handle_compute_cancel(req.id, &req.params, state, ctx.as_ref()).await
        }

        // Policy methods (coop-scoped, ctx passed for future isolation)
        "policy.set" => {
            handler::policy::handle_policy_set(req.id, &req.params, state, ctx.as_ref()).await
        }
        "policy.get" => {
            handler::policy::handle_policy_get(req.id, &req.params, state, ctx.as_ref()).await
        }
        "policy.list" => {
            handler::policy::handle_policy_list(req.id, &req.params, state, ctx.as_ref()).await
        }
        "policy.remove" => {
            handler::policy::handle_policy_remove(req.id, &req.params, state, ctx.as_ref()).await
        }
        "quota.usage" => {
            handler::policy::handle_quota_usage(req.id, &req.params, state, ctx.as_ref()).await
        }
        "quota.list" => {
            handler::policy::handle_quota_list(req.id, &req.params, state, ctx.as_ref()).await
        }

        // Trust methods (coop-scoped, ctx passed for future isolation)
        "trust.add" => {
            handler::trust::handle_trust_add(req.id, &req.params, state, ctx.as_ref()).await
        }
        "trust.remove" => {
            handler::trust::handle_trust_remove(req.id, &req.params, state, ctx.as_ref()).await
        }
        "trust.list" => handler::trust::handle_trust_list(req.id, state, ctx.as_ref()).await,
        "trust.compute" => {
            handler::trust::handle_trust_compute(req.id, &req.params, state, ctx.as_ref()).await
        }

        // Recovery methods (coop-scoped, ctx passed for future isolation)
        "recovery.initiate" => {
            handler::recovery::handle_recovery_initiate(req.id, &req.params, state, ctx.as_ref())
                .await
        }
        "recovery.attest" => {
            handler::recovery::handle_recovery_attest(req.id, &req.params, state, ctx.as_ref())
                .await
        }
        "recovery.list" => {
            handler::recovery::handle_recovery_list(req.id, state, ctx.as_ref()).await
        }
        "recovery.status" => {
            handler::recovery::handle_recovery_status(req.id, &req.params, state, ctx.as_ref())
                .await
        }
        "recovery.finalize" => {
            handler::recovery::handle_recovery_finalize(req.id, &req.params, state, ctx.as_ref())
                .await
        }
        "recovery.cancel" => {
            handler::recovery::handle_recovery_cancel(req.id, &req.params, state, ctx.as_ref())
                .await
        }

        // Dispute methods (ledger entry disputes, coop-scoped)
        "dispute.file" => {
            handler::dispute::handle_dispute_file(req.id, &req.params, state, ctx.as_ref()).await
        }
        "dispute.list" => {
            handler::dispute::handle_dispute_list(req.id, &req.params, state, ctx.as_ref()).await
        }
        "dispute.get" => {
            handler::dispute::handle_dispute_get(req.id, &req.params, state, ctx.as_ref()).await
        }
        "dispute.add_evidence" => {
            handler::dispute::handle_dispute_add_evidence(req.id, &req.params, state, ctx.as_ref())
                .await
        }
        "dispute.assign_mediator" => {
            handler::dispute::handle_dispute_assign_mediator(
                req.id,
                &req.params,
                state,
                ctx.as_ref(),
            )
            .await
        }
        "dispute.resolve" => {
            handler::dispute::handle_dispute_resolve(req.id, &req.params, state, ctx.as_ref()).await
        }

        // Federation methods (inter-cooperative coordination)
        "federation.coop.list" => {
            handler::federation::handle_federation_coop_list(req.id, state).await
        }
        "federation.coop.get" => {
            handler::federation::handle_federation_coop_get(req.id, &req.params, state).await
        }
        "federation.coop.register" => {
            handler::federation::handle_federation_coop_register(req.id, &req.params, state).await
        }
        "federation.coop.remove" => {
            handler::federation::handle_federation_coop_remove(req.id, &req.params, state).await
        }
        "federation.own.get" => handler::federation::handle_federation_own_get(req.id, state).await,
        "federation.own.update" => {
            handler::federation::handle_federation_own_update(req.id, &req.params, state).await
        }
        "federation.vouch.list" => {
            handler::federation::handle_federation_vouch_list(req.id, &req.params, state).await
        }
        "federation.vouch.issue" => {
            handler::federation::handle_federation_vouch_issue(req.id, &req.params, state, claims)
                .await
        }
        "federation.vouch.remove" => {
            handler::federation::handle_federation_vouch_remove(req.id, &req.params, state).await
        }

        // Attestation methods (cross-cooperative trust)
        "federation.attestation.list" => {
            handler::federation::handle_federation_attestation_list(req.id, &req.params, state)
                .await
        }
        "federation.attestation.from" => {
            handler::federation::handle_federation_attestation_from(req.id, &req.params, state)
                .await
        }
        "federation.attestation.issue" => {
            handler::federation::handle_federation_attestation_issue(
                req.id,
                &req.params,
                state,
                claims,
            )
            .await
        }

        // Clearing methods (bilateral settlement)
        "federation.clearing.list" => {
            handler::federation::handle_federation_clearing_list(req.id, state).await
        }
        "federation.clearing.show" => {
            handler::federation::handle_federation_clearing_show(req.id, &req.params, state).await
        }
        "federation.clearing.create" => {
            handler::federation::handle_federation_clearing_create(
                req.id,
                &req.params,
                state,
                claims,
            )
            .await
        }
        "federation.clearing.position" => {
            handler::federation::handle_federation_clearing_position(req.id, &req.params, state)
                .await
        }
        "federation.clearing.settle" => {
            handler::federation::handle_federation_clearing_settle(
                req.id,
                &req.params,
                state,
                claims,
            )
            .await
        }

        _ => {
            counter!("icn_rpc_method_not_found_total").increment(1);
            RpcResponse::error(req.id, -32601, format!("Method not found: {}", req.method))
        }
    }
}

/// Create a JSON response
fn json_response(status: StatusCode, response: &RpcResponse) -> Response<Full<Bytes>> {
    let json = serde_json::to_string(response).unwrap_or_else(|_| "{}".to_string());
    let body = Full::new(Bytes::from(json));
    Response::builder()
        .status(status)
        .header("Content-Type", "application/json")
        .body(body)
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::from("{}"))))
}
