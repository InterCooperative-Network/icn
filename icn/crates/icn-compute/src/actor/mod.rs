//! Compute actor for distributed task execution.
//!
//! This module contains the ComputeActor for distributed compute coordination.
//! The actor handles task submission, executor coordination, and result consensus.

mod command;
mod consensus;
mod handle;
mod lifecycle;
mod migration;
mod placement;
mod types;

// Re-export public types
pub use handle::ComputeHandle;
pub use types::{
    BalanceCallback, CommonsPaymentRequest, CommonsReleaseCallback, CommonsReleaseRequest,
    CommonsRequiredCreditsCallback, CommonsReserveCallback, CommonsReserveRequest,
    CommonsSettlementCallback, ComputeEvent, EventCallback, FederationClearingCallback,
    FederationClearingNotification, LocalityCallback, PaymentCallback, PaymentRequest,
    SendCallback, TrustCallback,
};

// Internal imports from submodules
use command::ComputeCommand;
use types::{ExecutorInfo, ResultConsensus};

use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex, RwLock};

use crate::checkpoint_store::CheckpointStore;
use crate::error::ComputeError;
use crate::executor::LocalExecutor;
use crate::migration_manager::ActorMigrationManager;
use crate::result_quorum::{ResultQuorumManager, VerificationConfig};
use crate::task::TaskManager;
use crate::types::{ComputeMessage, TaskHash};
use crate::wasm_registry::WasmRegistry;

/// The capacity announcement this node may broadcast, if any. Advertising capacity is an offer to
/// peers, so it exists only when the node has consented to provide (`compute.accept_tasks`).
/// A pure function so the consent gate is directly testable (the refresh loop is a spawned task).
pub(crate) fn capacity_announcement(
    accept_tasks: bool,
    own_did: &str,
    capacity: &crate::scheduler::NodeCapacity,
) -> Option<crate::types::ComputeMessage> {
    accept_tasks.then(|| crate::types::ComputeMessage::NodeCapacityAnnounce {
        executor: own_did.to_string(),
        capacity: capacity.clone(),
        cell_id: None,
        capacity_budget: None,
    })
}

/// Actor managing distributed compute tasks
pub struct ComputeActor {
    /// Our DID
    own_did: String,
    /// Task manager
    task_manager: Arc<Mutex<TaskManager>>,
    /// Local executor
    executor: Arc<RwLock<LocalExecutor>>,
    /// Callback to send gossip messages
    send_callback: Option<SendCallback>,
    /// Callback to lookup trust scores
    trust_callback: TrustCallback,
    /// Callback to settle payments
    payment_callback: Option<PaymentCallback>,
    /// Callback to broadcast compute events
    event_callback: Option<EventCallback>,
    /// Signing key for results
    /// Reserved: Result signing for verifiable execution proofs
    #[allow(dead_code)]
    signing_key: Vec<u8>,
    /// Registry of available executors
    executor_registry: Arc<Mutex<HashMap<String, ExecutorInfo>>>,
    /// Pending consensus tracking for task results
    pending_consensus: Arc<Mutex<HashMap<TaskHash, ResultConsensus>>>,
    /// Pending placement offers (Phase 16B)
    pending_offers: Arc<Mutex<HashMap<TaskHash, Vec<crate::scheduler::PlacementOffer>>>>,
    /// Track when placement requests were sent (for duration metrics)
    pending_request_timestamps: Arc<Mutex<HashMap<TaskHash, u64>>>,
    /// Track required executor count for multi-executor verification (Issue #511)
    pending_executor_requirements: Arc<Mutex<HashMap<TaskHash, usize>>>,
    /// Maximum concurrent tasks this executor will claim
    max_concurrent_tasks: usize,
    /// Checkpoint store for actor state persistence (Phase 16D)
    checkpoint_store: Option<Arc<CheckpointStore>>,
    /// Migration manager for actor migrations (Phase 16D)
    migration_manager: Option<Arc<ActorMigrationManager>>,
    /// Policy manager for cooperative scheduling policies (Phase 16E)
    policy_manager: Option<Arc<crate::policy::PolicyManager>>,
    /// Dispute resolution system for contract execution (Phase 18 Week 4)
    dispute_resolution: Option<Arc<tokio::sync::RwLock<icn_ccl::DisputeResolutionSystem>>>,
    /// Byzantine fault detector for compute verification failures (Phase 18)
    misbehavior_detector: Option<Arc<tokio::sync::RwLock<icn_security::MisbehaviorDetector>>>,
    /// Locality callback for network topology data (Phase 16C M5)
    locality_callback: Option<LocalityCallback>,
    /// Node's own region identifier (e.g., "us-west", "eu-central")
    own_region: Option<String>,
    /// Contract registry handle for CclRef resolution
    contract_registry: Option<icn_ccl::ContractRegistryHandle>,
    /// Result quorum manager for multi-executor verification (Issue #511)
    quorum_manager: Arc<ResultQuorumManager>,
    /// Federated executor registry for cross-cooperative task placement (Phase 21)
    federation_registry: Option<Arc<crate::federation::FederatedExecutorRegistry>>,
    /// Our cooperative ID for federation purposes
    own_cooperative_id: Option<String>,
    /// Rate limiter for federated announcements (per cooperative)
    /// Maps cooperative_id -> (last_announce_time, count_in_window)
    federated_announce_rate_limiter: Arc<Mutex<HashMap<String, (u64, u32)>>>,
    /// Cell service for scope-aware placement (Epic 2 #932)
    cell_service: Option<Arc<dyn icn_kernel_api::CellService>>,
    /// Per-scope queue depths for demand tracking (Epic 2 #933)
    scope_queue_depths: Arc<Mutex<HashMap<icn_kernel_api::ScopeLevel, usize>>>,
    /// Maps task_hash → scope level for decrement on completion (Epic 2 #933)
    task_scope_map: Arc<Mutex<HashMap<TaskHash, icn_kernel_api::ScopeLevel>>>,
    /// Live capacity budget adjusted by demand feedback (Epic 2 #933).
    /// Uses RwLock because reads (every placement request) vastly outnumber
    /// writes (once per demand adjustment interval, default 60s).
    capacity_budget: Arc<RwLock<crate::scheduler::CapacityBudget>>,
    /// Configuration for demand-feedback adjustment loop (Epic 2 #933)
    demand_adjustment_config: crate::scheduler::DemandAdjustmentConfig,
    /// Commons resource pool for tracking nodes contributing to the commons (Epic 6 #946).
    /// Advisory scheduling state only — ledger is authoritative economic state.
    commons_pool: Arc<RwLock<crate::commons_pool::CommonsPool>>,
    /// Maximum age before a commons pool participant is considered stale (#964).
    /// None = expiry disabled (default). Set via `set_stale_participant_config()`.
    stale_participant_max_age: Option<std::time::Duration>,
    /// Commons pool governance policy (E7 - #1134).
    /// When set, all task submissions are validated against this policy:
    /// standing checks, credit ceiling enforcement, and charter priority ordering.
    commons_pool_policy: Option<crate::policy::CommonsPoolPolicy>,
    /// Test-only scheduling seam: when set, local execution signals `.0` after executing a
    /// claimed task and waits on `.1` before recording its completion, so a test can run the
    /// timeout sweep in exactly that window. Compiled out of non-test builds.
    #[cfg(test)]
    pre_complete_gate: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
    /// Callback for querying submitter ledger balances (E7 - #1134).
    /// Required for credit ceiling enforcement via `CommonsPoolPolicy::validate_submitter_credit`.
    balance_callback: Option<BalanceCallback>,
    /// Policy-owned deterministic credit requirement contract for commons admission.
    /// When configured, `handle_submit()` uses this callback instead of the local
    /// `cost::compute_credits_required` fallback.
    commons_required_credits_callback: Option<CommonsRequiredCreditsCallback>,
    /// Callback for settling commons credits on task completion (E7 - #948).
    /// Fires when a commons-scope task completes successfully.
    /// App-layer implementation must reconcile against the reservation established
    /// by `commons_reserve_callback` rather than performing a free-pool debit (#1404).
    commons_settlement_callback: Option<CommonsSettlementCallback>,
    /// Authoritative race-free admission gate for commons tasks (#1404).
    /// When set, `handle_submit()` calls this after the advisory balance check.
    /// The callee atomically holds `amount` credits; on Err the task is rejected.
    /// Not set = rollout compatibility mode (advisory check only, no hold).
    commons_reserve_callback: Option<CommonsReserveCallback>,
    /// Callback to release a commons credit hold on non-success outcomes (#1404).
    /// Fires on task failure, out-of-fuel, or timeout. Must be idempotent.
    commons_release_callback: Option<CommonsReleaseCallback>,
    /// Ephemeral index of outstanding commons credit reservations (#1404).
    /// Maps task_id → reserved_amount. Populated on successful reserve_cb call;
    /// cleared on settlement (Success) or release (non-Success / timeout).
    /// Not persisted — consistent with task state loss on process crash (V1 limitation).
    pending_reservations: Arc<Mutex<HashMap<String, i64>>>,
    /// Callback for recording cross-entity clearing obligations on federated task completion.
    /// Fires when a federated executor (different entity than submitter) confirms a result.
    /// The receiving layer converts the notification into a `ClearingReceipt` queued in
    /// `ReceiptClearingManager`. Not set = clearing obligations are not recorded (local-only mode).
    federation_clearing_callback: Option<FederationClearingCallback>,
    /// WASM registry for execute-by-hash (Issue #1074)
    wasm_registry: Option<Arc<WasmRegistry>>,
    /// Resource refresh configuration
    resource_refresh_config: crate::scheduler::ResourceRefreshConfig,
    /// Current cached resource profile
    cached_capacity: Arc<Mutex<Option<crate::scheduler::NodeCapacity>>>,
    /// Shutdown signal sender for graceful termination
    shutdown_tx: tokio::sync::broadcast::Sender<()>,
    /// Provider consent. `false` (the constructor default, so every construction path is
    /// fail-closed) means this actor never claims, executes, offers placement for, accepts
    /// migration of, or advertises capacity for peer tasks. Set from `compute.accept_tasks`.
    accept_tasks: bool,
}

impl ComputeActor {
    /// Create a new compute actor
    pub fn new(own_did: String, trust_callback: TrustCallback) -> Self {
        Self {
            own_did,
            task_manager: Arc::new(Mutex::new(TaskManager::default())),
            executor: Arc::new(RwLock::new(LocalExecutor::new())),
            send_callback: None,
            trust_callback,
            payment_callback: None,
            event_callback: None,
            signing_key: vec![],
            executor_registry: Arc::new(Mutex::new(HashMap::new())),
            pending_consensus: Arc::new(Mutex::new(HashMap::new())),
            pending_offers: Arc::new(Mutex::new(HashMap::new())),
            pending_request_timestamps: Arc::new(Mutex::new(HashMap::new())),
            pending_executor_requirements: Arc::new(Mutex::new(HashMap::new())),
            max_concurrent_tasks: 10, // Default: 10 concurrent tasks
            checkpoint_store: None,
            migration_manager: None,
            policy_manager: None,
            dispute_resolution: None,   // Phase 18 Week 4
            misbehavior_detector: None, // Set via set_misbehavior_detector()
            locality_callback: None,    // Phase 16C M5: Set via set_locality_callback()
            own_region: None,           // Set via set_region() or from config
            contract_registry: None,    // Set via set_contract_registry()
            quorum_manager: Arc::new(ResultQuorumManager::new(VerificationConfig::default())),
            federation_registry: None, // Phase 21: Set via set_federation_registry()
            own_cooperative_id: None,  // Phase 21: Set via set_cooperative_id()
            federated_announce_rate_limiter: Arc::new(Mutex::new(HashMap::new())),
            accept_tasks: false,
            cell_service: None,
            scope_queue_depths: Arc::new(Mutex::new(HashMap::new())),
            task_scope_map: Arc::new(Mutex::new(HashMap::new())),
            capacity_budget: Arc::new(RwLock::new(crate::scheduler::CapacityBudget::default())),
            demand_adjustment_config: crate::scheduler::DemandAdjustmentConfig::default(),
            commons_pool: Arc::new(RwLock::new(crate::commons_pool::CommonsPool::new())),
            stale_participant_max_age: None,
            commons_pool_policy: None,
            #[cfg(test)]
            pre_complete_gate: None,
            balance_callback: None,
            commons_required_credits_callback: None,
            commons_settlement_callback: None,
            commons_reserve_callback: None,
            commons_release_callback: None,
            pending_reservations: Arc::new(Mutex::new(HashMap::new())),
            federation_clearing_callback: None,
            wasm_registry: None,
            resource_refresh_config: crate::scheduler::ResourceRefreshConfig::default(),
            cached_capacity: Arc::new(Mutex::new(None)),
            shutdown_tx: tokio::sync::broadcast::channel(1).0,
        }
    }

    /// Set checkpoint store for actor state persistence
    pub fn set_checkpoint_store(&mut self, store: Arc<CheckpointStore>) {
        self.checkpoint_store = Some(store);
    }

    /// Set migration manager for actor migrations
    pub fn set_migration_manager(&mut self, manager: Arc<ActorMigrationManager>) {
        self.migration_manager = Some(manager);
    }

    /// Set provider consent (`compute.accept_tasks`).
    ///
    /// Default `false`. Call before the actor is spawned; a spawned actor's background
    /// capacity announcements capture the value at spawn time.
    pub fn set_accept_tasks(&mut self, accept: bool) {
        self.accept_tasks = accept;
    }

    /// Whether this actor consents to execute peer tasks.
    pub fn accepts_tasks(&self) -> bool {
        self.accept_tasks
    }

    /// Set policy manager for cooperative scheduling policies
    pub fn set_policy_manager(&mut self, manager: Arc<crate::policy::PolicyManager>) {
        self.policy_manager = Some(manager);
    }

    /// Set commons pool governance policy (E7 - #1134).
    ///
    /// When set, task submissions are validated against this policy:
    /// - Minimum standing check (`CommonsPoolPolicy::check_standing`)
    /// - Credit ceiling check (`CommonsPoolPolicy::validate_submitter_credit`, requires balance callback)
    /// - Charter priority ordering applied to the adjusted task priority
    pub fn set_commons_pool_policy(&mut self, policy: crate::policy::CommonsPoolPolicy) {
        self.commons_pool_policy = Some(policy);
    }

    /// Set the sybil resistance policy for commons pool participation.
    ///
    /// Replaces the commons pool with a fresh instance configured with the given
    /// sybil policy. Must be called at startup before any participants join.
    pub fn set_commons_sybil_policy(&mut self, policy: crate::commons_pool::SybilPolicy) {
        self.commons_pool = Arc::new(RwLock::new(crate::commons_pool::CommonsPool::with_policy(
            policy,
        )));
    }

    /// Configure stale participant expiry for the commons pool (#964).
    ///
    /// When set, `on_capacity_announce` prunes participants whose
    /// `last_announce` exceeds `config.max_age` before each new admission.
    /// Disabled by default — participants accumulate until explicitly expired.
    pub fn set_stale_participant_config(
        &mut self,
        config: crate::commons_pool::StaleParticipantConfig,
    ) {
        self.stale_participant_max_age = Some(config.max_age);
    }

    /// Set balance callback for commons credit ceiling enforcement (E7 - #1134).
    ///
    /// The callback receives a submitter DID string and returns their current credit balance.
    /// Must be set alongside `set_commons_pool_policy` for credit validation to activate.
    pub fn set_balance_callback(&mut self, cb: BalanceCallback) {
        self.balance_callback = Some(cb);
    }

    /// Set deterministic commons credit requirement policy callback.
    ///
    /// This is the preferred seam for policy-owned cost meaning. Compute uses
    /// the returned requirement mechanically at submit time and for reservation.
    /// When not set, compute falls back to `cost::compute_credits_required`.
    pub fn set_commons_required_credits_callback(&mut self, cb: CommonsRequiredCreditsCallback) {
        self.commons_required_credits_callback = Some(cb);
    }

    /// Set the authoritative commons credit reservation callback (#1404).
    ///
    /// When set, `handle_submit()` calls this after the advisory balance floor check
    /// to atomically hold the policy-determined required credits. If the callee
    /// returns `Err`, the task is rejected with `InsufficientCommonsCredits`.
    ///
    /// **Must be set alongside `set_commons_release_callback`** for complete two-phase
    /// commit semantics. Without both, reservation is silently skipped.
    ///
    /// Without this callback: advisory check only — rollout compatibility mode, not
    /// race-free. Configure to enable correct concurrent-submission enforcement.
    pub fn set_commons_reserve_callback(&mut self, cb: CommonsReserveCallback) {
        if self.commons_release_callback.is_none() {
            tracing::warn!(
                "setting commons_reserve_callback without commons_release_callback; \
                 reservations will not be released on failure/timeout — \
                 call set_commons_release_callback before first submit"
            );
        }
        self.commons_reserve_callback = Some(cb);
    }

    /// Set the commons credit release callback (#1404).
    ///
    /// Fires when a commons-scope task fails, runs out of fuel, or times out.
    /// The callee must release the hold established by `CommonsReserveCallback`
    /// for the given `task_id`. Must be idempotent (no-op if task_id not found).
    pub fn set_commons_release_callback(&mut self, cb: CommonsReleaseCallback) {
        self.commons_release_callback = Some(cb);
    }

    /// Set dispute resolution system (Phase 18 Week 4)
    pub fn set_dispute_resolution(
        &mut self,
        system: Arc<tokio::sync::RwLock<icn_ccl::DisputeResolutionSystem>>,
    ) {
        self.dispute_resolution = Some(system);
    }

    /// Set misbehavior detector for Byzantine fault detection (Phase 18)
    pub fn set_misbehavior_detector(
        &mut self,
        detector: Arc<tokio::sync::RwLock<icn_security::MisbehaviorDetector>>,
    ) {
        self.misbehavior_detector = Some(detector);
    }

    /// Set locality callback for network topology data (Phase 16C M5)
    ///
    /// This callback provides RTT and data locality information for task placement.
    /// When set, placement offers will use real network topology data instead of defaults.
    pub fn set_locality_callback(&mut self, cb: LocalityCallback) {
        self.locality_callback = Some(cb);
    }

    /// Set the node's region identifier
    ///
    /// Used for region-based task placement constraints, matched by exact string equality.
    /// Region identifiers should follow a consistent naming scheme (e.g., "us-west", "eu-central").
    ///
    /// In the daemon this is set from the operator's `compute.region` before spawn (#2920). It is
    /// the operator's assertion about this node, not authenticated geography: enforcement is
    /// cooperative, and with no region set a region-constrained task is refused (fail closed).
    pub fn set_region(&mut self, region: String) {
        self.own_region = Some(region);
    }

    /// Set the contract registry handle for CclRef resolution
    ///
    /// When set, CclRef task codes can be resolved to their contract definitions
    /// from the contract registry before execution.
    pub fn set_contract_registry(&mut self, registry: icn_ccl::ContractRegistryHandle) {
        // Create a resolver callback that synchronously fetches contracts from the registry
        let registry_clone = registry.clone();
        let resolver: crate::executor::ContractResolverCallback =
            Arc::new(move |hash: [u8; 32]| {
                let registry = registry_clone.clone();
                // Use block_in_place to safely call async from sync context
                tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(async {
                        match registry.get_contract(&hash).await {
                            Ok(Some(contract)) => Some(contract),
                            Ok(None) => None,
                            Err(e) => {
                                tracing::warn!("Failed to get contract from registry: {}", e);
                                None
                            }
                        }
                    })
                })
            });

        // Set the resolver on the executor
        // Note: This requires exclusive access before spawning
        if let Some(executor) = Arc::get_mut(&mut self.executor) {
            executor.get_mut().set_contract_resolver(resolver);
            // Only record the registry if we successfully configured the resolver
            self.contract_registry = Some(registry);
        } else {
            tracing::warn!("Cannot set contract resolver: executor already shared");
        }
    }

    /// Set maximum concurrent tasks this executor will claim
    pub fn set_max_concurrent_tasks(&mut self, max: usize) {
        self.max_concurrent_tasks = max;
    }

    /// Set verification configuration for result quorum
    ///
    /// This configures thresholds for multi-executor verification:
    /// - Tasks below `low_value_threshold` use single executor
    /// - Tasks above `medium_value_threshold` require 3+ executors
    /// - Critical tasks above `high_value_threshold` require 5 executors
    pub fn set_verification_config(&mut self, config: VerificationConfig) {
        self.quorum_manager = Arc::new(ResultQuorumManager::new(config));
    }

    /// Replace the quorum manager, for example with one built by
    /// [`ResultQuorumManager::with_clock`]. Call before [`Self::spawn`]: the expiry sweep holds the
    /// manager it finds at spawn.
    pub fn set_quorum_manager(&mut self, manager: Arc<ResultQuorumManager>) {
        self.quorum_manager = manager;
    }

    /// Get a reference to the quorum manager for result verification
    pub fn quorum_manager(&self) -> &Arc<ResultQuorumManager> {
        &self.quorum_manager
    }

    /// Set the federated executor registry for cross-cooperative task placement (Phase 21)
    ///
    /// When set, the compute actor can discover and use executors from federated
    /// cooperatives for task execution.
    pub fn set_federation_registry(
        &mut self,
        registry: Arc<crate::federation::FederatedExecutorRegistry>,
    ) {
        self.federation_registry = Some(registry);
    }

    /// Set this node's cooperative ID for federation purposes (Phase 21)
    ///
    /// This is used to identify which cooperative this node belongs to when
    /// coordinating with federated executors.
    pub fn set_cooperative_id(&mut self, coop_id: String) {
        self.own_cooperative_id = Some(coop_id);
    }

    /// Get this node's cooperative ID
    pub fn cooperative_id(&self) -> Option<&str> {
        self.own_cooperative_id.as_deref()
    }

    /// Set the WASM registry for execute-by-hash (Issue #1074).
    ///
    /// When set, tasks using `TaskCode::WasmRef(hash)` will resolve the module
    /// from this registry (local or remote) before execution.
    pub fn set_wasm_registry(&mut self, registry: Arc<WasmRegistry>) {
        self.wasm_registry = Some(registry);
    }

    /// Wire the WASM executor into the local executor.
    ///
    /// Creates a `WasmExecutor` with the given registry and installs it
    /// inside the `LocalExecutor` so that `WasmRef` and `WasmInline` tasks
    /// are delegated to wasmtime instead of returning "not supported".
    #[cfg(feature = "wasm")]
    pub async fn wire_wasm_executor(&self, registry: Arc<WasmRegistry>) {
        use crate::wasm_executor::WasmExecutor;

        match WasmExecutor::new() {
            Ok(wasm_exec) => {
                let wasm_exec = wasm_exec.with_registry(registry);
                self.executor
                    .write()
                    .await
                    .set_wasm_executor(Arc::new(wasm_exec));
                tracing::info!("WASM executor wired into LocalExecutor");
            }
            Err(e) => {
                tracing::error!("Failed to create WasmExecutor: {e}");
            }
        }
    }

    /// Set the demand adjustment configuration (Epic 2 #933).
    pub fn set_demand_adjustment_config(
        &mut self,
        config: crate::scheduler::DemandAdjustmentConfig,
    ) {
        self.demand_adjustment_config = config;
    }

    /// Set the cell service for scope-aware placement (Epic 2 #932).
    ///
    /// When set, placement scoring uses real scope relationships from the
    /// cell service instead of defaulting to `ScopeContext::empty()`.
    pub fn set_cell_service(&mut self, service: Arc<dyn icn_kernel_api::CellService>) {
        self.cell_service = Some(service);
    }

    /// Check if we're at capacity for claiming new tasks
    async fn at_capacity(&self) -> bool {
        let registry = self.executor_registry.lock().await;
        if let Some(info) = registry.get(&self.own_did) {
            info.tasks_executing >= self.max_concurrent_tasks
        } else {
            false // If we're not registered, we can claim
        }
    }

    /// Set the callback for sending gossip messages
    pub fn set_send_callback(&mut self, cb: SendCallback) {
        self.send_callback = Some(cb);
    }

    /// Set the callback for settling payments
    pub fn set_payment_callback(&mut self, cb: PaymentCallback) {
        self.payment_callback = Some(cb);
    }

    /// Set the callback for settling commons credits on task completion (E7 - #948).
    pub fn set_commons_settlement_callback(&mut self, cb: CommonsSettlementCallback) {
        self.commons_settlement_callback = Some(cb);
    }

    /// Set the callback for recording cross-entity clearing obligations.
    ///
    /// When set, fires on every federated task completion where the executor's entity differs
    /// from the submitter's entity. The notification carries entity IDs (not coop-specific),
    /// allowing the receiving layer to route to the appropriate clearing infrastructure.
    pub fn set_federation_clearing_callback(&mut self, cb: FederationClearingCallback) {
        self.federation_clearing_callback = Some(cb);
    }

    /// Set the callback for broadcasting compute events
    pub fn set_event_callback(&mut self, cb: EventCallback) {
        self.event_callback = Some(cb);
    }

    /// Set the signing key for result signatures
    pub fn set_signing_key(&mut self, key: Vec<u8>) {
        self.signing_key = key;
    }

    /// Set resource refresh configuration
    pub fn set_resource_refresh_config(&mut self, config: crate::scheduler::ResourceRefreshConfig) {
        self.resource_refresh_config = config;
    }

    /// Returns a cloned Arc to the internal commons pool.
    ///
    /// Test-only: allows integration tests to inspect pool state after driving
    /// messages through the actor, without adding a production observability API.
    /// Named `_for_test` to signal intent; kept `#[doc(hidden)]` to suppress
    /// documentation but still compile in integration test binaries.
    #[doc(hidden)]
    pub fn commons_pool_for_test(
        &self,
    ) -> std::sync::Arc<tokio::sync::RwLock<crate::commons_pool::CommonsPool>> {
        std::sync::Arc::clone(&self.commons_pool)
    }

    /// Spawn the actor and return a handle
    pub fn spawn(self) -> ComputeHandle {
        let (tx, mut rx) = mpsc::channel::<ComputeCommand>(256);

        if self.cell_service.is_none() {
            tracing::warn!("CellService not configured; all peers treated as Commons scope");
        }

        // Clone Arc references for the timeout checker
        let task_manager_clone = Arc::clone(&self.task_manager);
        let executor_registry_clone = Arc::clone(&self.executor_registry);
        let send_callback_clone = self.send_callback.clone();
        let scope_depths_clone = Arc::clone(&self.scope_queue_depths);
        let task_scope_map_clone = Arc::clone(&self.task_scope_map);
        let pending_reservations_clone = Arc::clone(&self.pending_reservations);
        let commons_release_cb_clone = self.commons_release_callback.clone();

        // Spawn timeout checker task
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(10));
            loop {
                interval.tick().await;
                if let Err(e) = Self::check_timeouts(
                    &task_manager_clone,
                    &executor_registry_clone,
                    &send_callback_clone,
                    &scope_depths_clone,
                    &task_scope_map_clone,
                    &pending_reservations_clone,
                    &commons_release_cb_clone,
                )
                .await
                {
                    tracing::warn!("timeout checker error: {}", e);
                }
            }
        });

        // Spawn migration manager task (Phase 16D Week 4)
        if let Some(ref migration_manager) = self.migration_manager {
            let manager_clone = Arc::clone(migration_manager);
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(30));
                loop {
                    interval.tick().await;

                    // Detect and fail timed-out migrations (60 second timeout)
                    if let Err(e) = manager_clone.detect_timeouts(60).await {
                        tracing::warn!("migration timeout detection error: {}", e);
                    }

                    // Cleanup old migration records (keep for 5 minutes)
                    let _removed = manager_clone.cleanup_migrations(300).await;
                }
            });
        }

        // Spawn quorum aggregator cleanup task (Issue #511)
        {
            let quorum_manager_clone = Arc::clone(&self.quorum_manager);
            tokio::spawn(async move {
                // Run cleanup every 30 seconds (collection window is 30s by default)
                let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(30));
                loop {
                    interval.tick().await;

                    match quorum_manager_clone.cleanup_expired() {
                        Ok(expired) => {
                            if !expired.is_empty() {
                                tracing::debug!(
                                    expired_count = expired.len(),
                                    "Cleaned up expired quorum aggregators"
                                );
                            }
                        }
                        Err(e) => {
                            tracing::warn!(
                                error = %e,
                                "Failed to cleanup expired quorum aggregators"
                            );
                        }
                    }
                }
            });
        }

        // Spawn resource refresh task with graceful shutdown
        {
            let own_did = self.own_did.clone();
            let executor_registry_clone = Arc::clone(&self.executor_registry);
            let cached_capacity_clone = Arc::clone(&self.cached_capacity);
            let send_callback_clone = self.send_callback.clone();
            let accept_tasks_clone = self.accept_tasks;
            let event_callback_clone = self.event_callback.clone();
            let refresh_config = self.resource_refresh_config.clone();
            let mut shutdown_rx = self.shutdown_tx.subscribe();

            tokio::spawn(async move {
                let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(
                    refresh_config.refresh_interval_secs,
                ));

                // Discard the immediate first tick so the first refresh happens
                // after `refresh_interval_secs`, not immediately on actor start.
                interval.tick().await;

                loop {
                    tokio::select! {
                        _ = interval.tick() => {
                            // Sense current resources
                            let new_capacity = crate::scheduler::NodeCapacity::sense_system_resources();

                            // Record refresh metric
                            icn_obs::metrics::compute::resource_refresh_inc();

                            // Check for changes
                            let mut cached = cached_capacity_clone.lock().await;
                            let changes = if let Some(ref old_capacity) = *cached {
                                new_capacity.detect_changes(old_capacity, refresh_config.change_threshold)
                            } else {
                                // First refresh - no previous capacity to compare
                                vec![]
                            };

                            // Update cache
                            *cached = Some(new_capacity.clone());
                            drop(cached);

                            // Record change metrics and emit events
                            if !changes.is_empty() {
                                tracing::info!(
                                    changes = ?changes,
                                    cpu_available = new_capacity.cpu_cores_available,
                                    memory_available = new_capacity.memory_mb_available,
                                    gpu_count = new_capacity.gpu_devices.len(),
                                    "Resource profile changed significantly"
                                );

                                for change_type in &changes {
                                    icn_obs::metrics::compute::resource_changes_inc(change_type.as_str());
                                }

                                // Emit event if callback is configured
                                if let Some(ref event_cb) = event_callback_clone {
                                    let event = crate::actor::ComputeEvent::ResourcesChanged {
                                        executor: own_did.clone(),
                                        capacity: new_capacity.clone(),
                                        changes: changes.clone(),
                                    };
                                    event_cb(event);
                                }

                                // Announce capacity via gossip only when changes detected, and
                                // only if this node has consented to provide (compute.accept_tasks):
                                // advertising capacity is an offer to peers.
                                if let (Some(send_cb), Some(msg)) = (
                                    send_callback_clone.as_ref(),
                                    capacity_announcement(accept_tasks_clone, &own_did, &new_capacity),
                                ) {
                                    send_cb(msg);
                                }
                            }

                            // Update executor registry with new capacity
                            let mut registry = executor_registry_clone.lock().await;
                            if let Some(info) = registry.get_mut(&own_did) {
                                info.capacity = Some(new_capacity);
                                tracing::debug!(
                                    "Updated own executor capacity in registry"
                                );
                            }
                            drop(registry);
                        }
                        _ = shutdown_rx.recv() => {
                            tracing::info!("Resource refresh task received shutdown signal");
                            break;
                        }
                    }
                }
            });
        }

        // Spawn demand-feedback capacity adjustment loop (Epic 2 #933)
        {
            let scope_depths = Arc::clone(&self.scope_queue_depths);
            let capacity_budget = Arc::clone(&self.capacity_budget);
            let config = self.demand_adjustment_config.clone();
            let mut shutdown_rx = self.shutdown_tx.subscribe();

            tokio::spawn(async move {
                tracing::info!(
                    interval_secs = config.interval_secs,
                    learning_rate = config.learning_rate,
                    min_samples = config.min_samples,
                    "Demand adjustment loop started"
                );
                let mut interval =
                    tokio::time::interval(tokio::time::Duration::from_secs(config.interval_secs));
                // Skip the immediate first tick
                interval.tick().await;

                loop {
                    tokio::select! {
                        _ = interval.tick() => {
                            let depths = scope_depths.lock().await;
                            let total: usize = depths.values().sum();

                            // Only adjust if we have enough data points
                            if total >= config.min_samples {
                                // Build utilization map: fraction of total queue per scope
                                let mut utilization = HashMap::new();
                                for (&scope, &count) in depths.iter() {
                                    utilization.insert(scope, count as f64 / total as f64);
                                }
                                drop(depths);

                                let mut budget = capacity_budget.write().await;
                                budget.adjust_from_demand(&utilization, config.learning_rate);
                                tracing::debug!(
                                    total_queued = total,
                                    budget = ?*budget,
                                    "Adjusted capacity budget from demand"
                                );
                            }
                        }
                        _ = shutdown_rx.recv() => {
                            tracing::info!("Demand adjustment task received shutdown signal");
                            break;
                        }
                    }
                }
            });
        }

        // Spawn main command loop
        tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    ComputeCommand::Submit { task, resp } => {
                        let result = self.handle_submit(*task).await;
                        let _ = resp.send(result);
                    }
                    ComputeCommand::Status { hash, resp } => {
                        let status = self.task_manager.lock().await.status(&hash).cloned();
                        let _ = resp.send(status);
                    }
                    ComputeCommand::Cancel {
                        hash,
                        requester,
                        reason,
                        resp,
                    } => {
                        let result = self.cancel_task(&hash, &requester, reason).await;
                        let _ = resp.send(result);
                    }
                    ComputeCommand::GossipMessage(msg) => {
                        if let Err(e) = self.handle_message(*msg).await {
                            tracing::warn!("compute message error: {}", e);
                        }
                    }
                    // Policy management commands (Phase 16E)
                    ComputeCommand::SetPolicy { policy, resp } => {
                        if let Some(ref pm) = self.policy_manager {
                            pm.set_policy(policy).await;
                            let _ = resp.send(Ok(()));
                        } else {
                            let _ = resp.send(Err(ComputeError::Internal(
                                "policy manager not available".into(),
                            )));
                        }
                    }
                    ComputeCommand::GetPolicy { coop_id, resp } => {
                        if let Some(ref pm) = self.policy_manager {
                            let policy = pm.get_policy(&coop_id).await;
                            let _ = resp.send(policy);
                        } else {
                            let _ = resp.send(None);
                        }
                    }
                    ComputeCommand::ListPolicies { resp } => {
                        if let Some(ref pm) = self.policy_manager {
                            let policies = pm.list_policies().await;
                            let _ = resp.send(policies);
                        } else {
                            let _ = resp.send(vec![]);
                        }
                    }
                    ComputeCommand::RemovePolicy { coop_id, resp } => {
                        if let Some(ref pm) = self.policy_manager {
                            let removed = pm.remove_policy(&coop_id).await;
                            let _ = resp.send(removed);
                        } else {
                            let _ = resp.send(None);
                        }
                    }
                    ComputeCommand::GetUsage {
                        coop_id,
                        member_did,
                        resp,
                    } => {
                        if let Some(ref pm) = self.policy_manager {
                            let usage_tracker = pm.usage_tracker();
                            match icn_identity::Did::from_str(&member_did) {
                                Ok(did) => {
                                    let result = usage_tracker.get_usage(&did, &coop_id).await;
                                    let _ = resp.send(result);
                                }
                                Err(_) => {
                                    let _ = resp.send(Err(ComputeError::InvalidInput(format!(
                                        "invalid DID: {member_did}"
                                    ))));
                                }
                            }
                        } else {
                            let _ = resp.send(Err(ComputeError::Internal(
                                "policy manager not available".into(),
                            )));
                        }
                    }
                    ComputeCommand::ListCoopUsage { coop_id, resp } => {
                        if let Some(ref pm) = self.policy_manager {
                            let usage_tracker = pm.usage_tracker();
                            let result = usage_tracker.list_coop_usage(&coop_id).await;
                            let _ = resp.send(result);
                        } else {
                            let _ = resp.send(Err(ComputeError::Internal(
                                "policy manager not available".into(),
                            )));
                        }
                    }
                    // Phase 18 Week 4: Dispute resolution commands
                    ComputeCommand::FileDispute {
                        task_hash,
                        executor,
                        challenger,
                        expected_result,
                        actual_result,
                        resp,
                    } => {
                        if let Some(ref dispute_system) = self.dispute_resolution {
                            let evidence = icn_ccl::DisputeEvidence {
                                task_hash,
                                claimed_result: actual_result.clone(),
                                reason: icn_ccl::DisputeReason::IncorrectResult {
                                    expected: expected_result,
                                    actual: actual_result,
                                },
                                additional_data: vec![],
                                filed_at: std::time::SystemTime::now(),
                            };

                            let executor_did: icn_identity::Did = match executor.parse() {
                                Ok(did) => did,
                                Err(_) => {
                                    let _ = resp.send(Err(ComputeError::InvalidInput(format!(
                                        "invalid executor DID: {executor}"
                                    ))));
                                    continue;
                                }
                            };

                            let challenger_did: icn_identity::Did = match challenger.parse() {
                                Ok(did) => did,
                                Err(_) => {
                                    let _ = resp.send(Err(ComputeError::InvalidInput(format!(
                                        "invalid challenger DID: {challenger}"
                                    ))));
                                    continue;
                                }
                            };

                            let mut system = dispute_system.write().await;
                            match system
                                .file_dispute(task_hash, executor_did, challenger_did, evidence)
                                .await
                            {
                                Ok(dispute_id) => {
                                    icn_obs::metrics::compute::disputes_filed_inc();
                                    tracing::info!(
                                        dispute_id = hex::encode(dispute_id),
                                        task_hash = hex::encode(task_hash),
                                        "Dispute filed successfully"
                                    );
                                    let _ = resp.send(Ok(dispute_id));
                                }
                                Err(e) => {
                                    tracing::warn!(
                                        task_hash = hex::encode(task_hash),
                                        error = %e,
                                        "Failed to file dispute"
                                    );
                                    let _ = resp.send(Err(ComputeError::Internal(e.to_string())));
                                }
                            }
                        } else {
                            let _ = resp.send(Err(ComputeError::Internal(
                                "dispute resolution not available".into(),
                            )));
                        }
                    }
                    ComputeCommand::GetDisputeStatus { dispute_id, resp } => {
                        if let Some(ref dispute_system) = self.dispute_resolution {
                            let system = dispute_system.read().await;
                            let status = system.get_dispute(&dispute_id).map(|d| d.status.clone());
                            let _ = resp.send(status);
                        } else {
                            let _ = resp.send(None);
                        }
                    }
                    ComputeCommand::TriggerTimeoutSweep { resp } => {
                        let result = Self::check_timeouts(
                            &self.task_manager,
                            &self.executor_registry,
                            &self.send_callback,
                            &self.scope_queue_depths,
                            &self.task_scope_map,
                            &self.pending_reservations,
                            &self.commons_release_callback,
                        )
                        .await;
                        let _ = resp.send(result);
                    }
                }
            }
        });

        ComputeHandle { tx }
    }

    /// Handle incoming compute message
    async fn handle_message(&self, msg: ComputeMessage) -> Result<(), ComputeError> {
        match msg {
            ComputeMessage::TaskSubmitted(task) => self.on_task_submitted(*task).await,
            ComputeMessage::TaskClaimed {
                task_hash,
                executor,
            } => self.on_task_claimed(task_hash, executor).await,
            ComputeMessage::TaskResult(result) => self.on_task_result(result).await,
            ComputeMessage::TaskCancelled {
                task_hash,
                submitter,
                reason,
                cancelled_at,
            } => {
                self.on_task_cancelled(task_hash, submitter, reason, cancelled_at)
                    .await
            }
            ComputeMessage::ExecutorAnnounce {
                executor,
                capabilities,
            } => self.on_executor_announce(executor, capabilities).await,
            ComputeMessage::PlacementRequest {
                task_hash,
                submitter,
                resource_profile,
                locality_hints,
                max_cost,
                requested_at,
                max_scope,
                cell_affinity,
                allowed_scopes,
            } => {
                self.on_placement_request(
                    task_hash,
                    submitter,
                    resource_profile,
                    locality_hints,
                    max_cost,
                    requested_at,
                    max_scope,
                    cell_affinity,
                    allowed_scopes,
                )
                .await
            }
            ComputeMessage::PlacementOffer {
                task_hash,
                executor,
                score,
                cost,
                estimated_start,
                offered_at,
            } => {
                self.on_placement_offer(
                    task_hash,
                    executor,
                    score,
                    cost,
                    estimated_start,
                    offered_at,
                )
                .await
            }
            ComputeMessage::NodeCapacityAnnounce {
                executor,
                capacity,
                cell_id,
                capacity_budget,
            } => {
                self.on_capacity_announce(executor, capacity, cell_id, capacity_budget)
                    .await
            }

            // Phase 16D: Checkpoint & Migration messages
            ComputeMessage::CheckpointAnnounce { checkpoint } => {
                self.on_checkpoint_announce(checkpoint).await
            }
            ComputeMessage::CheckpointQuery {
                actor_id,
                requester,
            } => self.on_checkpoint_query(actor_id, requester).await,
            ComputeMessage::CheckpointResponse {
                actor_id,
                checkpoint,
            } => self.on_checkpoint_response(actor_id, checkpoint).await,
            ComputeMessage::MigrationRequest {
                actor_id,
                from_executor,
                to_executor,
                checkpoint,
                reason,
            } => {
                self.on_migration_request(actor_id, from_executor, to_executor, checkpoint, reason)
                    .await
            }
            ComputeMessage::MigrationAccept {
                actor_id,
                to_executor,
            } => self.on_migration_accept(actor_id, to_executor).await,
            ComputeMessage::MigrationReject {
                actor_id,
                to_executor,
                reason,
            } => {
                self.on_migration_reject(actor_id, to_executor, reason)
                    .await
            }
            ComputeMessage::MigrationComplete {
                actor_id,
                from_executor,
                to_executor,
                final_checkpoint,
                duration_ms,
            } => {
                self.on_migration_complete(
                    actor_id,
                    from_executor,
                    to_executor,
                    final_checkpoint,
                    duration_ms,
                )
                .await
            }

            // Phase 21: Federation messages
            ComputeMessage::FederatedExecutorAnnounce {
                executor,
                cooperative_id,
                capabilities,
                attestation,
            } => {
                self.on_federated_executor_announce(
                    executor,
                    cooperative_id,
                    capabilities,
                    attestation,
                )
                .await
            }
            ComputeMessage::FederatedTaskRequest {
                task_hash,
                task,
                from_coop,
                to_coop,
                payment,
                requested_at,
            } => {
                self.on_federated_task_request(
                    task_hash,
                    *task,
                    from_coop,
                    to_coop,
                    payment,
                    requested_at,
                )
                .await
            }
            ComputeMessage::FederatedTaskResult {
                result,
                executor_coop,
                attestation_hash,
            } => {
                self.on_federated_task_result(result, executor_coop, attestation_hash)
                    .await
            }
        }
    }
}

#[cfg(test)]
mod tests;
