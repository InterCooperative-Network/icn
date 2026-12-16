//! Compute actor initialization and callback setup
//!
//! This module extracts the compute actor setup from the supervisor,
//! providing a cleaner separation of concerns for distributed compute.

use icn_compute::ComputeActor;
use icn_identity::Did;
use icn_kernel_api::services::TrustService;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{info, warn};

/// Type alias for common handle types
pub type GossipHandle = Arc<RwLock<icn_gossip::GossipActor>>;
pub type ComputeHandleHolder = Arc<RwLock<Option<icn_compute::ComputeHandle>>>;
pub type DisputeHandleHolder = Arc<RwLock<Option<icn_ccl::DisputeActorHandle>>>;

/// Dependencies required for compute actor initialization
#[derive(Clone)]
pub struct ComputeDeps {
    /// Trust service for trust score lookups (kernel/app separated)
    pub trust_service: Arc<dyn TrustService>,
    /// Gossip handle for message routing
    pub gossip_handle: GossipHandle,
    /// This node's DID
    pub own_did: Did,
    /// Compute handle holder (filled after spawn)
    pub compute_handle_holder: ComputeHandleHolder,
    /// Dispute handle holder (filled after spawn)
    pub dispute_handle_holder: DisputeHandleHolder,
    /// Network handle for neighbor sets
    pub network_handle: icn_net::NetworkHandle,
    /// Misbehavior detector for Byzantine fault detection
    pub misbehavior_detector: Arc<RwLock<icn_security::MisbehaviorDetector>>,
    /// Identity bundle for signing
    pub identity_bundle: icn_identity::IdentityBundle,
    /// Store path for dispute storage
    pub store_path: std::path::PathBuf,
    /// Contract registry for CclRef resolution (optional)
    pub contract_registry: Option<icn_ccl::ContractRegistryHandle>,
    /// The daemon's `[compute]` configuration, applied by [`configure_compute_actor`]
    pub compute_config: crate::config::ComputeConfig,
    /// Handle to the receipt clearing queue for cross-entity clearing (optional).
    /// When set, a `FederationClearingCallback` is wired so that federated task
    /// completions are queued for periodic batch settlement.
    pub federation_clearing_handle:
        Option<std::sync::Arc<tokio::sync::RwLock<Option<icn_federation::ReceiptClearingManager>>>>,
    /// Pre-built balance callback (built by daemon composition root).
    /// When None, the balance gate is skipped (advisory check only).
    pub balance_callback: Option<icn_compute::BalanceCallback>,
    /// Pre-built payment callback (built by daemon composition root).
    /// When None, ledger payment entries are not posted on task completion.
    pub payment_callback: Option<icn_compute::PaymentCallback>,
    /// Pre-built commons settlement callback (built by daemon composition root).
    /// When None, commons-scope task completions do not produce ledger entries.
    pub commons_settlement_callback: Option<icn_compute::CommonsSettlementCallback>,
    /// Pre-built settlement query engine (built by daemon composition root).
    /// When None, the settlement audit surface returns not_found for all queries.
    pub settlement_query_engine: Option<Arc<dyn icn_kernel_api::services::SettlementQueryService>>,
}

/// Services returned from compute initialization
pub struct ComputeServices {
    /// Handle to the compute actor
    pub compute_handle: icn_compute::ComputeHandle,
    /// Handle to the dispute actor
    pub dispute_handle: icn_ccl::DisputeActorHandle,
    /// Event broadcaster for WebSocket delivery
    pub broadcaster: Arc<icn_gateway::EventBroadcaster>,
    /// Policy manager for cooperative scheduling
    pub policy_manager: Arc<icn_compute::PolicyManager>,
    /// Settlement engine — shared handle for audit queries (task_id → settled status).
    pub settlement_engine: Arc<dyn icn_kernel_api::services::SettlementQueryService>,
}

/// Create the trust callback for compute actor
pub fn create_trust_callback(trust_service: Arc<dyn TrustService>) -> icn_compute::TrustCallback {
    Arc::new(move |did_str: &str| trust_service.trust_score(&did_str.to_string()))
}

/// Create the send callback for routing compute messages through gossip
pub fn create_send_callback(gossip_handle: GossipHandle) -> icn_compute::SendCallback {
    Arc::new(move |compute_msg| {
        let gossip = gossip_handle.clone();
        tokio::spawn(async move {
            let (topic, data) = get_message_topic_and_data(&compute_msg);

            match data {
                Ok(bytes) => {
                    let mut gossip = gossip.write().await;
                    if let Err(e) = gossip.publish(topic, bytes).await {
                        warn!("Failed to publish compute message to {}: {}", topic, e);
                    }
                }
                Err(e) => {
                    warn!("Failed to serialize compute message: {}", e);
                }
            }
        });
    })
}

/// Get the topic and serialized data for a compute message
fn get_message_topic_and_data(
    compute_msg: &icn_compute::ComputeMessage,
) -> (&'static str, Result<Vec<u8>, icn_encoding::Error>) {
    use icn_compute::ComputeMessage;

    match compute_msg {
        ComputeMessage::TaskSubmitted(_) => {
            (icn_compute::TOPIC_SUBMIT, icn_encoding::encode(compute_msg))
        }
        ComputeMessage::TaskClaimed { .. } => {
            (icn_compute::TOPIC_CLAIM, icn_encoding::encode(compute_msg))
        }
        ComputeMessage::TaskResult(_) => {
            (icn_compute::TOPIC_RESULT, icn_encoding::encode(compute_msg))
        }
        ComputeMessage::TaskCancelled { .. } => {
            (icn_compute::TOPIC_CANCEL, icn_encoding::encode(compute_msg))
        }
        ComputeMessage::ExecutorAnnounce { .. } => {
            (icn_compute::TOPIC_SUBMIT, icn_encoding::encode(compute_msg))
        }
        ComputeMessage::PlacementRequest { .. } => {
            (icn_compute::TOPIC_SUBMIT, icn_encoding::encode(compute_msg))
        }
        ComputeMessage::PlacementOffer { .. } => {
            (icn_compute::TOPIC_CLAIM, icn_encoding::encode(compute_msg))
        }
        ComputeMessage::NodeCapacityAnnounce { .. } => {
            (icn_compute::TOPIC_SUBMIT, icn_encoding::encode(compute_msg))
        }
        ComputeMessage::CheckpointQuery { .. } => (
            icn_compute::TOPIC_CHECKPOINT,
            icn_encoding::encode(compute_msg),
        ),
        ComputeMessage::CheckpointResponse { .. } => (
            icn_compute::TOPIC_CHECKPOINT,
            icn_encoding::encode(compute_msg),
        ),
        ComputeMessage::MigrationRequest { .. } => (
            icn_compute::TOPIC_MIGRATION,
            icn_encoding::encode(compute_msg),
        ),
        ComputeMessage::MigrationAccept { .. } => (
            icn_compute::TOPIC_MIGRATION,
            icn_encoding::encode(compute_msg),
        ),
        ComputeMessage::CheckpointAnnounce { .. } => (
            icn_compute::TOPIC_CHECKPOINT,
            icn_encoding::encode(compute_msg),
        ),
        ComputeMessage::MigrationReject { .. } => (
            icn_compute::TOPIC_MIGRATION,
            icn_encoding::encode(compute_msg),
        ),
        ComputeMessage::MigrationComplete { .. } => (
            icn_compute::TOPIC_MIGRATION,
            icn_encoding::encode(compute_msg),
        ),
        // Phase 21: Cross-cooperative federation messages
        ComputeMessage::FederatedExecutorAnnounce { .. } => (
            icn_compute::TOPIC_FEDERATION,
            icn_encoding::encode(compute_msg),
        ),
        ComputeMessage::FederatedTaskRequest { .. } => (
            icn_compute::TOPIC_FEDERATION,
            icn_encoding::encode(compute_msg),
        ),
        ComputeMessage::FederatedTaskResult { .. } => (
            icn_compute::TOPIC_FEDERATION,
            icn_encoding::encode(compute_msg),
        ),
    }
}

/// Create the event callback for task status changes
pub fn create_event_callback(
    broadcaster: Arc<icn_gateway::EventBroadcaster>,
) -> icn_compute::EventCallback {
    Arc::new(move |event| {
        // Log and update metrics
        match &event {
            icn_compute::ComputeEvent::TaskClaimed {
                task_hash,
                executor,
            } => {
                info!("Task claimed: {} by {}", task_hash, executor);
                icn_obs::metrics::compute::tasks_claimed_inc();
            }
            icn_compute::ComputeEvent::TaskCompleted {
                task_hash,
                executor,
                outcome,
                fuel_used,
                duration_ms,
            } => {
                info!(
                    "Task completed: {} by {} - outcome: {}, fuel: {}, duration: {}ms",
                    task_hash, executor, outcome, fuel_used, duration_ms
                );
                icn_obs::metrics::compute::tasks_completed_inc(outcome);
            }
            // Resource changes are internal monitoring events, already logged
            icn_compute::ComputeEvent::ResourcesChanged { .. } => {}
        }

        // Forward to EventBroadcaster for WebSocket delivery
        let broadcaster = broadcaster.clone();
        tokio::spawn(async move {
            icn_gateway::forward_compute_event(&broadcaster, event).await;
        });
    })
}

/// Create the locality callback for network topology data
pub fn create_locality_callback(
    neighbor_sets: Arc<RwLock<icn_net::NeighborSets>>,
) -> icn_compute::LocalityCallback {
    Arc::new(move |submitter_did: &str| {
        // Parse DID and get RTT if available
        let submitter_rtt_ms: Option<u64> =
            serde_json::from_value::<Did>(serde_json::Value::String(submitter_did.to_string()))
                .ok()
                .and_then(|did| {
                    let peer = icn_net::PeerId(did);
                    let sets = neighbor_sets.blocking_read();
                    sets.get_rtt(&peer)
                });

        icn_compute::LocalityContext {
            submitter_rtt_ms,
            local_blob_count: 0,
            total_blob_count: 0,
            own_region: None,
            submitter_region: None,
        }
    })
}

/// Subscribe to compute-related gossip topics
pub async fn subscribe_compute_topics(gossip: &mut icn_gossip::GossipActor, did: &Did) {
    // Topics must be explicitly created before subscribe/publish will work.
    // Access controls mirror the compute actor's trust thresholds so the gossip
    // ACL and the executor trust gate are consistent.
    let compute_topics = [
        (
            icn_compute::TOPIC_SUBMIT,
            icn_gossip::AccessControl::MinTrustScore(icn_compute::MIN_TRUST_SUBMIT),
        ),
        (
            icn_compute::TOPIC_CLAIM,
            icn_gossip::AccessControl::MinTrustScore(icn_compute::MIN_TRUST_EXECUTE),
        ),
        (
            icn_compute::TOPIC_RESULT,
            icn_gossip::AccessControl::MinTrustScore(icn_compute::MIN_TRUST_SUBMIT),
        ),
        (
            icn_compute::TOPIC_CANCEL,
            icn_gossip::AccessControl::MinTrustScore(icn_compute::MIN_TRUST_SUBMIT),
        ),
    ];

    for (name, acl) in &compute_topics {
        gossip.create_topic(icn_gossip::Topic::new((*name).to_string(), acl.clone()));
        info!("Created compute gossip topic: {}", name);
    }

    for topic in &[
        icn_compute::TOPIC_SUBMIT,
        icn_compute::TOPIC_CLAIM,
        icn_compute::TOPIC_RESULT,
        icn_compute::TOPIC_CANCEL,
    ] {
        if let Err(e) = gossip.subscribe(topic, did.clone()).await {
            warn!("Failed to subscribe to compute topic {}: {}", topic, e);
        } else {
            info!("Subscribed to compute topic: {}", topic);
        }
    }

    // Subscribe to disputes topic
    if let Err(e) = gossip
        .subscribe(icn_ccl::TOPIC_DISPUTES_FILE, did.clone())
        .await
    {
        warn!("Failed to subscribe to disputes topic: {}", e);
    } else {
        info!("Subscribed to disputes topic");
    }
}

/// Apply the daemon's `[compute]` configuration to a not-yet-spawned compute actor.
///
/// This is the one place `ComputeConfig` reaches the actor: [`init_compute_services`] calls it
/// before `spawn()`, and the configuration-wiring tests call it too, so they exercise the
/// production path rather than a test-only setter. It runs before spawn because the actor's
/// setters take `&mut self`; a spawned actor never handles a task with a stale region.
///
/// Applies `compute.policy` and `compute.region`. The region is applied verbatim; `None` leaves
/// the actor without a region, so it refuses every region-constrained task (fail closed). The
/// region grammar is re-checked here, so a caller that skipped `Config::validate` gets an error
/// and an unconfigured actor rather than an unvalidated region. The remaining fields
/// (`max_concurrent_tasks`, `verification`, `actor_model_enabled`, `max_actors`) are not applied
/// here (#2920 non-goal).
///
/// The region is an operator assertion, not authenticated geography; see
/// [`crate::config::ComputeConfig::region`].
pub fn configure_compute_actor(
    actor: &mut ComputeActor,
    config: &crate::config::ComputeConfig,
) -> anyhow::Result<()> {
    if let Some(region) = &config.region {
        crate::config::validate_compute_region(region).map_err(|e| anyhow::anyhow!(e))?;
    }

    // Provider consent (D3): an unconfigured node never claims or executes peer tasks.
    actor.set_accept_tasks(config.accept_tasks);

    // Governance policy thresholds.
    // min_standing, fuel_cost_divisor, credit_ceiling, and preemptable_priorities
    // go into CommonsPoolPolicy (submission gate + preemption control).
    // min_trust_score goes into SybilPolicy (pool admission gate).
    let policy = &config.policy;
    actor.set_commons_pool_policy(icn_compute::CommonsPoolPolicy {
        min_standing: policy.min_standing,
        fuel_cost_divisor: policy.fuel_cost_divisor,
        credit_ceiling: policy.credit_ceiling,
        preemptable_priorities: policy.preemptable_priorities.clone(),
        ..icn_compute::CommonsPoolPolicy::default()
    });
    actor.set_commons_sybil_policy(icn_compute::SybilPolicy {
        min_trust_score: policy.min_trust_score,
        ..icn_compute::SybilPolicy::default()
    });
    info!(
        "Policy manager initialized (min_standing={}, min_trust_score={}, fuel_cost_divisor={}, credit_ceiling={:?}, preemptable_priorities={:?})",
        policy.min_standing,
        policy.min_trust_score,
        policy.fuel_cost_divisor,
        policy.credit_ceiling,
        policy.preemptable_priorities
    );

    // Operator-asserted compute region (#2920).
    match &config.region {
        Some(region) => {
            actor.set_region(region.clone());
            info!(
                "Compute region set to {:?} (operator-asserted, not verified)",
                region
            );
        }
        None => info!("No compute region configured; region-constrained tasks will be refused"),
    }
    Ok(())
}

/// Initialize the compute actor and related services
///
/// This sets up the compute actor with all required callbacks:
/// - Trust callback for trust score lookups
/// - Send callback for gossip routing
/// - Payment callback for ledger settlement
/// - Event callback for status changes and WebSocket delivery
/// - Locality callback for network topology
///
/// Returns the compute handle, dispute handle, event broadcaster, and policy manager.
pub async fn init_compute_services(deps: ComputeDeps) -> anyhow::Result<ComputeServices> {
    // Create trust callback
    let trust_callback = create_trust_callback(deps.trust_service.clone());

    // Create compute actor
    let mut compute_actor = ComputeActor::new(deps.own_did.to_string(), trust_callback);

    // Set up send callback
    let send_callback = create_send_callback(deps.gossip_handle.clone());
    compute_actor.set_send_callback(send_callback);

    // Set up payment callback (pre-built by daemon composition root).
    // When present, fires on task completion and posts a ledger debit/credit entry.
    if let Some(payment_callback) = deps.payment_callback {
        compute_actor.set_payment_callback(payment_callback);
    }

    // Set up balance callback for commons credit gate checks (advisory floor + ceiling).
    // Must be registered before the actor spawns so handle_submit sees it immediately.
    if let Some(balance_callback) = deps.balance_callback {
        compute_actor.set_balance_callback(balance_callback);
    }

    // Resolve settlement query engine: use the pre-built one from deps when available,
    // otherwise fall back to a no-op in-memory engine (test/standalone mode).
    let settlement_engine: Arc<dyn icn_kernel_api::services::SettlementQueryService> = deps
        .settlement_query_engine
        .unwrap_or_else(|| Arc::new(icn_kernel_api::services::NoOpSettlementQueryService));

    // Set up commons settlement callback — posts earn+spend journal entries to the ledger
    // when a commons-scope task completes successfully (closes the durability gap).
    if let Some(commons_settlement_callback) = deps.commons_settlement_callback {
        compute_actor.set_commons_settlement_callback(commons_settlement_callback);
    }

    // Create event broadcaster
    let broadcaster = Arc::new(icn_gateway::EventBroadcaster::new());

    // Set up event callback
    let event_callback = create_event_callback(broadcaster.clone());
    compute_actor.set_event_callback(event_callback);

    // Initialize policy manager
    let usage_tracker = Arc::new(icn_compute::UsageTracker::new());
    let policy_manager = Arc::new(icn_compute::PolicyManager::new(usage_tracker.clone()));
    compute_actor.set_policy_manager(policy_manager.clone());

    // Apply the operator's [compute] configuration before the actor spawns.
    configure_compute_actor(&mut compute_actor, &deps.compute_config)?;

    // Spawn DisputeActor with shared system
    let dispute_store_path = deps.store_path.join("disputes");
    let dispute_store: Arc<dyn icn_store::Store> =
        Arc::new(icn_store::SledStore::open(&dispute_store_path)?);
    let dispute_config = icn_ccl::DisputeConfig::default();
    let (dispute_system, dispute_handle) =
        icn_ccl::DisputeActor::spawn_shared(dispute_config.clone(), dispute_store);

    // Fill dispute handle holder
    *deps.dispute_handle_holder.write().await = Some(dispute_handle.clone());

    info!(
        "DisputeActor spawned (re-execution timeout: {:?})",
        dispute_config.re_execution_timeout
    );

    // Set signing key
    let signing_key_bytes = deps.identity_bundle.keypair()?.to_signing_key_bytes();
    compute_actor.set_signing_key(signing_key_bytes.to_vec());

    // Connect dispute system
    compute_actor.set_dispute_resolution(dispute_system);

    // Set misbehavior detector
    compute_actor.set_misbehavior_detector(deps.misbehavior_detector.clone());

    // Set locality callback if neighbor sets available
    if let Some(ref neighbor_sets) = deps.network_handle.neighbor_sets() {
        let locality_callback = create_locality_callback(neighbor_sets.clone());
        compute_actor.set_locality_callback(locality_callback);
        info!("Locality callback set for compute placement");
    }

    // Set contract registry for CclRef resolution
    if let Some(ref registry) = deps.contract_registry {
        compute_actor.set_contract_registry(registry.clone());
        info!("Contract registry set for CclRef resolution");
    }

    // Wire WASM registry and executor
    #[cfg(feature = "wasm")]
    {
        let wasm_store_path = deps.store_path.join("wasm");
        match sled::open(&wasm_store_path) {
            Ok(db) => {
                let registry = std::sync::Arc::new(icn_compute::WasmRegistry::with_store(db));
                compute_actor.set_wasm_registry(registry.clone());
                compute_actor.wire_wasm_executor(registry).await;
                info!(
                    "WASM registry and executor wired (sled path: {:?})",
                    wasm_store_path
                );
            }
            Err(e) => {
                warn!(
                    "Failed to open WASM sled store at {:?}: {e}",
                    wasm_store_path
                );
                warn!("WASM execution will not be available");
            }
        }
    }

    // Wire cross-entity clearing callback (if federation clearing handle is provided)
    if let Some(rcm_handle) = deps.federation_clearing_handle {
        let cb = std::sync::Arc::new(
            move |notification: icn_compute::FederationClearingNotification| {
                let rcm_handle = rcm_handle.clone();
                let receipt = icn_federation::ClearingReceipt {
                    receipt_hash: notification.attestation_hash,
                    executor_did: notification.to_did.clone(),
                    executor_coop: notification.to_entity_id.clone(),
                    submitter_did: notification.from_did.clone(),
                    submitter_coop: notification.from_entity_id.clone(),
                    cost: notification.amount,
                    currency: notification.currency.clone(),
                    scope: notification.scope,
                    created_at: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                    disputed: false,
                    dispute_reason: None,
                };
                // Fire-and-forget: best-effort enqueue. If the lock is poisoned or the
                // manager is uninit'd, we log a warning and continue — clearing is non-critical
                // for task completion.
                tokio::spawn(async move {
                    let guard = rcm_handle.read().await;
                    if let Some(ref rcm) = *guard {
                        if let Err(e) = rcm.submit_receipt(receipt) {
                            warn!("Failed to queue clearing receipt: {e}");
                        }
                    }
                });
            },
        );
        compute_actor.set_federation_clearing_callback(cb);
        info!("Federation clearing callback wired for cross-entity settlement");
    }

    // Spawn the compute actor
    let compute_handle = compute_actor.spawn();
    icn_obs::metrics::supervisor::actor_spawned_inc("compute");

    // Fill compute handle holder
    *deps.compute_handle_holder.write().await = Some(compute_handle.clone());

    info!("Compute actor spawned with payment settlement");

    // Subscribe to topics
    {
        let mut gossip = deps.gossip_handle.write().await;
        subscribe_compute_topics(&mut gossip, &deps.own_did).await;
    }

    Ok(ComputeServices {
        compute_handle,
        dispute_handle,
        broadcaster,
        policy_manager,
        settlement_engine: settlement_engine.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #2920: a caller that skipped `Config::validate` cannot push an invalid region into the
    /// actor; configuration fails instead.
    #[test]
    fn issue2920_configure_refuses_an_unvalidated_region() {
        for bad in ["", " eu-central", "eu central", "eu/central"] {
            let mut actor =
                ComputeActor::new("did:icn:configure-test".into(), Arc::new(|_: &str| 1.0));
            let config = crate::config::ComputeConfig {
                region: Some(bad.into()),
                ..Default::default()
            };
            assert!(
                configure_compute_actor(&mut actor, &config).is_err(),
                "{bad:?} must be refused"
            );
        }
        let mut actor = ComputeActor::new("did:icn:configure-test".into(), Arc::new(|_: &str| 1.0));
        let config = crate::config::ComputeConfig {
            region: Some("eu-central".into()),
            ..Default::default()
        };
        assert!(configure_compute_actor(&mut actor, &config).is_ok());
        assert!(configure_compute_actor(&mut actor, &Default::default()).is_ok());
    }

    #[test]
    fn test_compute_deps_clone() {
        // Verify ComputeDeps implements Clone
        fn assert_clone<T: Clone>() {}
        assert_clone::<ComputeDeps>();
    }

    #[test]
    fn test_compute_services_struct() {
        // Verify ComputeServices fields are accessible
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Arc<icn_gateway::EventBroadcaster>>();
        assert_send_sync::<Arc<icn_compute::PolicyManager>>();
    }
}
