//! Decision Executor — idempotent, persistent wrapper around EffectDispatcher.
//!
//! The `DecisionExecutor` sits between the governance event subscription and the
//! `EffectDispatcher`. It provides:
//!
//! 1. **Idempotency**: If a decision_hash has already reached a terminal status
//!    ([`ExecutionStatus::Confirmed`], [`ExecutionStatus::NotExecuted`],
//!    [`ExecutionStatus::PermanentlyFailed`]), the executor returns early.
//!    This prevents double-execution from replayed events.
//!
//! 2. **Execution logging**: Every decision's execution status is persisted to sled.
//!    This survives restarts and enables audit.
//!
//! 3. **Saga-ready structure**: The `ExecutionRecord` status machine
//!    (Pending → Executing → Confirmed / NotExecuted / Failed) is the foundation for future
//!    saga patterns (retry, compensation, dead-letter routing).
//!
//! # Architecture
//!
//! ```text
//! [App Layer]
//! GovernanceEvent → translate_payload_to_effects() → Vec<KernelEffect>
//!                                                          |
//!                                                          v
//! [DecisionExecutor]  ←── idempotency check (sled)
//!       |   record Pending
//!       |   record Executing
//!       v
//! [EffectDispatcher]  ←── existing execution path
//!       |
//!       v
//! [DecisionExecutor]  ←── record Confirmed / NotExecuted / Failed
//! ```
//!
//! # Aggregation contract (per-effect vs aggregate)
//!
//! - Each [`EffectResult`] row: `success` means that effect applied its kernel work; `not_executed`
//!   means the row is structurally non-executable (NoOp, Deferred, etc.) and is **not** a hard
//!   failure. `is_hard_failure()` ≡ `!success && !not_executed`.
//! - Persisted [`ExecutionRecord`] has a **single** [`ExecutionStatus`] for the whole decision:
//!   - Any hard-failure row → `Failed` (`retries` incremented).
//!   - Else if every row is `not_executed` (and non-empty) → `NotExecuted` (terminal, no retry bump).
//!   - Else → `Confirmed` (includes **mixed** `success` + `not_executed` batches: intentional).
//! - **NoOp-only** batches must **not** reach `Confirmed` via aggregation (they are all
//!   `not_executed`).

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use tokio::sync::Semaphore;
use tracing::{debug, error, info, warn};

use icn_kernel_api::effects::{ControlEffect, DispatchEvidenceSink, EffectResult, KernelEffect};
use icn_kernel_api::escrow::{EscrowStatus, EscrowStore};
use icn_kernel_api::execution::{
    ExecutionRecord, ExecutionStatus, ExecutionStore, ExecutionTruthSummary,
};

use super::effect_dispatcher::EffectDispatcher;

/// Maximum number of automatic retries before marking permanently failed.
const MAX_RETRIES: u32 = 3;
/// Maximum age of terminal records (seconds) to retain on startup.
pub const MAX_CONFIRMED_AGE_SECS: u64 = 30 * 24 * 60 * 60;
/// Maximum number of terminal records to retain after startup cleanup.
pub const MAX_CONFIRMED_COUNT: usize = 10_000;

/// Maximum number of concurrent decision executions (backpressure).
const MAX_CONCURRENT_EXECUTIONS: usize = 16;

/// Wraps `EffectDispatcher` with persistent idempotency and execution logging.
pub struct DecisionExecutor {
    dispatcher: Arc<EffectDispatcher>,
    store: Arc<dyn ExecutionStore>,
    escrow_store: Option<Arc<dyn EscrowStore>>,
    /// Bounded semaphore for backpressure on concurrent executions.
    concurrency_limit: Arc<Semaphore>,
    /// Per-decision in-process exclusion (M-C1 S2a); see [`Self::claim`].
    claims: Arc<std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
}

impl DecisionExecutor {
    /// Create a new DecisionExecutor.
    pub fn new(dispatcher: Arc<EffectDispatcher>, store: Arc<dyn ExecutionStore>) -> Self {
        Self {
            dispatcher,
            store,
            escrow_store: None,
            concurrency_limit: Arc::new(Semaphore::new(MAX_CONCURRENT_EXECUTIONS)),
            claims: Arc::default(),
        }
    }

    /// Attach escrow store for terminal remediation of stuck Releasing escrows.
    pub fn with_escrow_store(mut self, escrow_store: Arc<dyn EscrowStore>) -> Self {
        self.escrow_store = Some(escrow_store);
        self
    }

    /// Serialize executions of one decision within this process.
    ///
    /// The durable record cannot do this alone: a non-terminal `Executing`
    /// record is deliberately re-dispatched (crash recovery), so two
    /// in-process callers for one decision — the live effect callback and
    /// in-flight recovery — would both dispatch. The claim is keyed on the
    /// decision receipt id, which the live callback and a recovered record
    /// share (legacy receipt-keyed rows included). Distinct decisions that
    /// share a receipt id only serialize; nothing is skipped.
    async fn claim(&self, decision_receipt_id: &str) -> ExecutionClaim {
        let lock = {
            let mut claims = self.claims.lock().unwrap_or_else(|e| e.into_inner());
            claims
                .entry(decision_receipt_id.to_string())
                .or_default()
                .clone()
        };
        let guard = lock.clone().lock_owned().await;
        ExecutionClaim {
            claims: self.claims.clone(),
            key: decision_receipt_id.to_string(),
            lock,
            guard: Some(guard),
        }
    }

    /// Number of decisions currently holding or awaiting an execution claim.
    #[cfg(test)]
    fn claims_in_progress(&self) -> usize {
        self.claims.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Get a reference to the execution store.
    pub fn store(&self) -> &Arc<dyn ExecutionStore> {
        &self.store
    }

    /// Durably record an accepted decision's execution obligation (F1).
    ///
    /// The accepted-effects hand-off calls this **before** it returns. The
    /// governance actor clears the decision's close write-ahead journal entry
    /// once the accepted event has been emitted. From then on, the execution
    /// record is the decision's only recovery handle: `recover_in_flight`
    /// re-dispatches non-terminal records with stored effects. Without a
    /// durable record at that point, a process death before the spawned
    /// execution writes one loses the accepted decision.
    ///
    /// The obligation is a [`ExecutionStatus::Pending`] record under
    /// `decision_hash`, inserted only if no record exists there, so an
    /// existing (possibly terminal) record is never touched. `execute` adopts
    /// it like any non-terminal record. If a legacy receipt-keyed record
    /// already holds this decision (the rule `execute` uses to adopt that
    /// key), the obligation already exists and nothing is written.
    ///
    /// Returns `Ok(true)` when a new obligation was recorded.
    pub fn record_obligation(
        &self,
        effects: &[KernelEffect],
        decision_receipt_id: &str,
        decision_hash: &str,
        proposal_id: &str,
    ) -> Result<bool> {
        if decision_hash != decision_receipt_id {
            if let Some(legacy) = self.store.get(decision_receipt_id)? {
                if extract_decision_hash(&legacy.effects).as_deref() == Some(decision_hash) {
                    return Ok(false);
                }
            }
        }
        let record = ExecutionRecord::new_pending(
            decision_hash,
            proposal_id,
            decision_receipt_id,
            effects.to_vec(),
        );
        self.store.record_obligation(&record)
    }

    /// Recover in-flight executions from a prior crash.
    ///
    /// Scans the ExecutionStore for records in non-terminal states
    /// (Pending, Executing, Failed with retries remaining) and re-executes
    /// them using the stored effects.
    ///
    /// Call this once at startup, after constructing the executor.
    pub async fn recover_in_flight(&self) -> Result<RecoveryReport> {
        self.recover_in_flight_with(RecoveryOptions::default())
            .await
    }

    /// [`Self::recover_in_flight`] with explicit startup options.
    ///
    /// The supervisor runs this after governance evidence initialization
    /// (M-C1 S2a). Recovered executions write dispatch evidence through
    /// `options.sink`, because that boot's #1987 backfill has already run.
    /// With `options.defer_actor_control`, a record whose effects drive the
    /// governance actor's terminal transitions (veto / force-close) is left
    /// exactly as stored — not dispatched, no retry consumed — for a later
    /// boot whose evidence admits it.
    pub async fn recover_in_flight_with(&self, options: RecoveryOptions) -> Result<RecoveryReport> {
        // Log the store's status distribution before recovery begins
        match self.store.count_by_status() {
            Ok(counts) => {
                info!(
                    pending = counts.get(&ExecutionStatus::Pending).copied().unwrap_or(0),
                    executing = counts
                        .get(&ExecutionStatus::Executing)
                        .copied()
                        .unwrap_or(0),
                    failed = counts.get(&ExecutionStatus::Failed).copied().unwrap_or(0),
                    confirmed = counts
                        .get(&ExecutionStatus::Confirmed)
                        .copied()
                        .unwrap_or(0),
                    permanently_failed = counts
                        .get(&ExecutionStatus::PermanentlyFailed)
                        .copied()
                        .unwrap_or(0),
                    not_executed = counts
                        .get(&ExecutionStatus::NotExecuted)
                        .copied()
                        .unwrap_or(0),
                    "Recovery scan starting — execution store status distribution"
                );
            }
            Err(e) => {
                warn!(error = %e, "Could not read execution store counts before recovery");
            }
        }

        let mut report = RecoveryReport::default();

        // Collect records that need recovery
        let mut recoverable = Vec::new();

        for status in [
            ExecutionStatus::Executing,
            ExecutionStatus::Pending,
            ExecutionStatus::Failed,
        ] {
            let records = self.store.list_by_status(status)?;
            for record in records {
                if record.effects.is_empty() {
                    // Pre-existing record without stored effects — can't recover
                    warn!(
                        decision_hash = %record.decision_hash,
                        status = ?record.status,
                        "Cannot recover decision: no stored effects (pre-upgrade record)"
                    );
                    report.skipped_no_effects += 1;
                    continue;
                }

                if options.defer_actor_control && carries_actor_control(&record.effects) {
                    warn!(
                        decision_hash = %record.decision_hash,
                        status = ?record.status,
                        retries = record.retries,
                        "Deferring recovery of a veto/force-close decision: governance evidence \
                         does not admit terminal transitions"
                    );
                    report.deferred_actor_control += 1;
                    continue;
                }

                if record.status == ExecutionStatus::Failed && record.retries >= MAX_RETRIES {
                    // Exhausted retries — mark permanently failed
                    let mut rec = record;
                    rec.mark_permanently_failed("Max retries exceeded (recovery)");
                    if let Err(e) = self.store.put(&rec) {
                        warn!(
                            decision_hash = %rec.decision_hash,
                            error = %e,
                            "Failed to mark exhausted decision as PermanentlyFailed"
                        );
                    } else {
                        self.mark_related_escrows_failed(&rec, "max retries exceeded (recovery)");
                    }
                    report.skipped_max_retries += 1;
                    continue;
                }

                recoverable.push(record);
            }
        }

        if recoverable.is_empty() {
            debug!("No in-flight decisions to recover");
            return Ok(report);
        }

        info!(
            count = recoverable.len(),
            "Recovering in-flight decisions from prior crash"
        );

        for record in recoverable {
            let decision_hash = record.decision_hash.clone();
            let receipt_id = record.decision_receipt_id.clone();
            let proposal_id = record.proposal_id.clone();
            let effects = record.effects.clone();

            // S46 A1: record the effects actually dispatched (legacy-key adoption can
            // dispatch another row's admitted sequence), so evidence pairs effects[i]
            // with results[i].
            match self
                .execute_admitted(effects, &receipt_id, &decision_hash, &proposal_id)
                .await
            {
                Ok(AdmittedExecution {
                    effects: dispatched,
                    results,
                }) => {
                    if let Some(sink) = options.sink.as_ref() {
                        if !results.is_empty() {
                            sink.record_effects(
                                &receipt_id,
                                &dispatched,
                                &results,
                                unix_now_secs(),
                            );
                        }
                    }
                    if let Some(rec) = self.store.get(&decision_hash)? {
                        match rec.status {
                            ExecutionStatus::Confirmed => {
                                info!(
                                    decision_hash = %decision_hash,
                                    "Recovered decision: confirmed"
                                );
                                report.recovered_confirmed += 1;
                            }
                            ExecutionStatus::NotExecuted => {
                                info!(
                                    decision_hash = %decision_hash,
                                    "Recovered decision: not executed (terminal)"
                                );
                                report.recovered_not_executed += 1;
                            }
                            ExecutionStatus::Failed => {
                                warn!(
                                    decision_hash = %decision_hash,
                                    "Recovered decision: some effects failed"
                                );
                                report.recovered_failed += 1;
                            }
                            _ => {}
                        }
                    }
                }
                Err(e) => {
                    error!(
                        decision_hash = %decision_hash,
                        error = %e,
                        "Recovery failed for decision"
                    );
                    report.recovered_failed += 1;
                }
            }
        }

        info!(
            confirmed = report.recovered_confirmed,
            not_executed = report.recovered_not_executed,
            failed = report.recovered_failed,
            skipped_no_effects = report.skipped_no_effects,
            skipped_max_retries = report.skipped_max_retries,
            "Decision recovery complete"
        );

        Ok(report)
    }

    /// Best-effort startup cleanup of old terminal records.
    ///
    /// Deletes `Confirmed` and `PermanentlyFailed` records older than
    /// `MAX_CONFIRMED_AGE_SECS`. Then enforces `MAX_CONFIRMED_COUNT` cap by
    /// deleting oldest remaining terminal records.
    ///
    /// This method intentionally returns `Result` so callers can log and
    /// continue startup without aborting.
    pub fn cleanup_old_records(&self) -> Result<CleanupReport> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let cutoff = now.saturating_sub(MAX_CONFIRMED_AGE_SECS);

        let mut terminal = Vec::new();
        terminal.extend(self.store.list_by_status(ExecutionStatus::Confirmed)?);
        terminal.extend(self.store.list_by_status(ExecutionStatus::NotExecuted)?);
        terminal.extend(
            self.store
                .list_by_status(ExecutionStatus::PermanentlyFailed)?,
        );

        terminal.sort_by_key(|r| r.finished_at.unwrap_or(r.started_at));

        let mut report = CleanupReport::default();

        for record in &terminal {
            let finished = record.finished_at.unwrap_or(record.started_at);
            if finished < cutoff {
                self.store.delete(&record.decision_hash)?;
                report.deleted_old += 1;
            }
        }

        // Re-query after age-based pruning and enforce count cap.
        let mut terminal_after = Vec::new();
        terminal_after.extend(self.store.list_by_status(ExecutionStatus::Confirmed)?);
        terminal_after.extend(self.store.list_by_status(ExecutionStatus::NotExecuted)?);
        terminal_after.extend(
            self.store
                .list_by_status(ExecutionStatus::PermanentlyFailed)?,
        );
        terminal_after.sort_by_key(|r| r.finished_at.unwrap_or(r.started_at));

        if terminal_after.len() > MAX_CONFIRMED_COUNT {
            let excess = terminal_after.len() - MAX_CONFIRMED_COUNT;
            for record in terminal_after.iter().take(excess) {
                self.store.delete(&record.decision_hash)?;
                report.deleted_excess += 1;
            }
        }

        Ok(report)
    }

    /// Best-effort remediation for escrows stuck in `Releasing` when a decision
    /// reaches terminal `PermanentlyFailed`.
    fn mark_related_escrows_failed(&self, record: &ExecutionRecord, reason: &str) {
        let Some(escrow_store) = &self.escrow_store else {
            return;
        };

        use icn_kernel_api::effects::TreasuryEffect;

        for effect in &record.effects {
            let KernelEffect::Treasury(TreasuryEffect::ReleaseEscrow {
                escrow_id,
                decision_hash,
                ..
            }) = effect
            else {
                continue;
            };

            if decision_hash != &record.decision_hash {
                continue;
            }

            match escrow_store.get(escrow_id) {
                Ok(Some(mut escrow)) => {
                    let is_stuck_for_decision = escrow.status == EscrowStatus::Releasing
                        && escrow.release_decision_hash.as_deref() == Some(decision_hash);
                    if !is_stuck_for_decision {
                        continue;
                    }

                    escrow.mark_failed(decision_hash, reason.to_string());
                    if let Err(e) = escrow_store.put(&escrow) {
                        warn!(
                            escrow_id = %escrow_id,
                            decision_hash = %decision_hash,
                            error = %e,
                            "Failed to persist terminal escrow failure state"
                        );
                    } else {
                        warn!(
                            escrow_id = %escrow_id,
                            decision_hash = %decision_hash,
                            "Escrow transitioned Releasing → Failed due to permanent decision failure"
                        );
                    }
                }
                Ok(None) => {
                    warn!(
                        escrow_id = %escrow_id,
                        decision_hash = %decision_hash,
                        "Escrow referenced by failed decision was not found"
                    );
                }
                Err(e) => {
                    warn!(
                        escrow_id = %escrow_id,
                        decision_hash = %decision_hash,
                        error = %e,
                        "Failed to read escrow for terminal remediation"
                    );
                }
            }
        }
    }

    /// Execute effects for a governance decision, with idempotency.
    ///
    /// # Arguments
    /// * `effects` - Pre-translated kernel effects
    /// * `decision_receipt_id` - Receipt ID for audit linkage
    /// * `decision_hash` - Canonical decision hash (idempotency key)
    /// * `proposal_id` - The originating proposal ID
    ///
    /// # Returns
    /// Effect results, or an empty vec if already executed.
    ///
    /// For a decision whose effect sequence was already admitted and persisted (a retry or a
    /// recovery of a nonterminal record), the persisted sequence is dispatched, never `effects`:
    /// a later translation is not a new act of authorization. Use [`Self::execute_admitted`] to
    /// learn which sequence was dispatched.
    ///
    /// # Errors
    /// Returns [`AmbiguousLegacyExecutionRecord`] (without dispatching or writing anything) when
    /// a nonterminal record exists for the decision but holds no admitted effects: such a record
    /// is a pre-effects legacy or corrupted row whose decision may already have executed, so it
    /// requires operator reconciliation through an authorized path rather than re-admission.
    pub async fn execute(
        &self,
        effects: Vec<KernelEffect>,
        decision_receipt_id: &str,
        decision_hash: &str,
        proposal_id: &str,
    ) -> Result<Vec<EffectResult>> {
        Ok(self
            .execute_admitted(effects, decision_receipt_id, decision_hash, proposal_id)
            .await?
            .results)
    }

    /// As [`Self::execute`], returning the effect sequence actually dispatched alongside its
    /// results (`effects[i]` pairs with `results[i]`). Both are empty when nothing was
    /// dispatched (already terminal, deduplicated, or permanently failed).
    pub async fn execute_admitted(
        &self,
        effects: Vec<KernelEffect>,
        decision_receipt_id: &str,
        decision_hash: &str,
        proposal_id: &str,
    ) -> Result<AdmittedExecution> {
        // M-C1 S2a: one in-process execution per decision at a time, held across
        // key selection, the idempotency read, dispatch and the record write.
        let _claim = self.claim(decision_receipt_id).await;

        // Backward-compatibility across the #2094->#2096 upgrade window. Before
        // federation effects carried an extractable `decision_hash`, a
        // federation-only decision produced no hash, so the callback keyed its
        // `ExecutionRecord` under `decision_receipt_id`. Now that the propagated
        // federation hash is the primary idempotency key, a replay of that same
        // accepted event would key a fresh record under `decision_hash` and miss
        // the legacy receipt-keyed record — re-running a completed operation, or
        // orphaning an in-flight one and resetting its retry count.
        //
        // Adopt the legacy receipt key ONLY when the stored record is the *same*
        // decision — i.e. its own effects carry the same `decision_hash`. A
        // receipt id is not unique to one decision (distinct federation decisions
        // can share it; that is exactly the #2095 same-receipt/different-hash
        // case), so adopting on mere key existence would let one legacy row
        // collapse an unrelated decision. Matching on the stored effects' hash
        // ties adoption to decision identity. Read-only key selection — no record
        // migration — and a no-op when the key never moved (empty-hash fallback
        // sets `decision_hash == decision_receipt_id`; treasury was always
        // hash-keyed, so no receipt-keyed record exists for it).
        //
        // When BOTH rows exist for the same decision (reachable only if a node
        // ran an intermediate hash-keying build before this compat fix landed),
        // the canonical hash-keyed record wins if it is already terminal: never
        // re-dispatch under a stale legacy row when the canonical decision is done.
        let canonical_is_terminal = self
            .store
            .get(decision_hash)?
            .map(|r| r.is_terminal())
            .unwrap_or(false);
        let decision_hash: &str = if decision_hash != decision_receipt_id && !canonical_is_terminal
        {
            match self.store.get(decision_receipt_id)? {
                Some(legacy)
                    if extract_decision_hash(&legacy.effects).as_deref() == Some(decision_hash) =>
                {
                    decision_receipt_id
                }
                _ => decision_hash,
            }
        } else {
            decision_hash
        };

        // Recovery-path canonical-terminal guard. The shadow above keys on the
        // INPUT decision_hash; on the startup recovery path (`recover_in_flight`)
        // a legacy receipt-keyed row is re-executed under its stored key, which
        // equals the receipt id (`decision_hash == decision_receipt_id`), so the
        // shadow is skipped. If that row's stored effects carry a federation
        // decision_hash whose canonical record is already terminal, the canonical
        // record still wins — dedupe instead of re-dispatching the stale row.
        if decision_hash == decision_receipt_id {
            if let Some(canonical_hash) = extract_decision_hash(&effects) {
                if canonical_hash != decision_receipt_id
                    && self
                        .store
                        .get(&canonical_hash)?
                        .map(|r| r.is_terminal())
                        .unwrap_or(false)
                {
                    debug!(
                        decision_hash = %canonical_hash,
                        receipt_id = %decision_receipt_id,
                        "Canonical terminal record exists for recovered legacy row, skipping"
                    );
                    return Ok(AdmittedExecution::default());
                }
            }
        }

        // 1. Idempotency check
        if let Some(existing) = self.store.get(decision_hash)? {
            if existing.is_terminal() {
                debug!(
                    decision_hash = %decision_hash,
                    status = ?existing.status,
                    "Decision already executed (idempotency check), skipping"
                );
                return Ok(AdmittedExecution::default());
            }

            // If it's in Executing state, another execution may be in progress
            // or a prior attempt crashed. For the skeleton, we log and proceed.
            if existing.status == ExecutionStatus::Executing {
                warn!(
                    decision_hash = %decision_hash,
                    "Decision in Executing state (possible crash recovery), re-executing"
                );
            }

            // If it's in Failed state, check retry limit
            if existing.status == ExecutionStatus::Failed && existing.retries >= MAX_RETRIES {
                warn!(
                    decision_hash = %decision_hash,
                    receipt_id = %decision_receipt_id,
                    retries = existing.retries,
                    status_before = ?ExecutionStatus::Failed,
                    status_after = ?ExecutionStatus::PermanentlyFailed,
                    "Decision state transition: Failed → PermanentlyFailed (max retries)"
                );
                let mut record = existing;
                record.mark_permanently_failed("Max retries exceeded");
                self.store.put(&record)?;
                self.mark_related_escrows_failed(&record, "max retries exceeded");
                return Ok(AdmittedExecution::default());
            }
        }

        // 2. Preserve existing record if present (retains retry count and the
        //    admitted effect sequence), otherwise create a new Pending record.
        //
        // S46 A1: once a decision's ordered effect sequence has been admitted and
        // persisted, a retry or recovery dispatches THAT sequence. A later translation
        // of the same decision is not a new act of institutional authorization, so it
        // never replaces the stored effects and is never dispatched.
        //
        // A nonterminal row that holds NO effects is ambiguous, not unadmitted: since
        // 4ecb6d6ce every production row stores its admitted effects (the close path never
        // executes an empty batch; recovery skips such rows), so an empty sequence means a
        // pre-effects legacy row or a corrupted/raw-written one (`effects` is
        // `serde(default)`), whose decision may already have executed. Re-dispatching it with
        // a fresh translation would silently re-admit the decision, so it is refused and left
        // untouched for operator reconciliation, exactly as recovery already skips it.
        let (mut record, status_before) = if let Some(existing) = self.store.get(decision_hash)? {
            if !existing.is_terminal() {
                let prev = existing.status;
                let rec = existing;
                if rec.effects.is_empty() {
                    error!(
                        decision_hash = %decision_hash,
                        receipt_id = %decision_receipt_id,
                        status = ?prev,
                        offered_effects = effects.len(),
                        "Refusing re-dispatch: the existing nonterminal execution record holds no \
                         admitted effect sequence (legacy or corrupted row); operator \
                         reconciliation required"
                    );
                    return Err(AmbiguousLegacyExecutionRecord {
                        decision_hash: decision_hash.to_string(),
                    }
                    .into());
                }
                if rec.effects != effects {
                    warn!(
                        decision_hash = %decision_hash,
                        receipt_id = %decision_receipt_id,
                        admitted_effects = rec.effects.len(),
                        offered_effects = effects.len(),
                        "Re-dispatch offered a translation that differs from the admitted effects; \
                         dispatching the admitted sequence"
                    );
                }
                (rec, Some(prev))
            } else {
                // Terminal records were already caught by idempotency check above,
                // but handle defensively.
                (
                    ExecutionRecord::new_pending(
                        decision_hash,
                        proposal_id,
                        decision_receipt_id,
                        effects.clone(),
                    ),
                    None,
                )
            }
        } else {
            (
                ExecutionRecord::new_pending(
                    decision_hash,
                    proposal_id,
                    decision_receipt_id,
                    effects.clone(),
                ),
                None,
            )
        };
        record.status = ExecutionStatus::Pending;
        self.store.put(&record)?;
        // The sequence this attempt dispatches: the admitted one for an existing record,
        // the given one for a genuinely new decision (now persisted as admitted).
        let dispatched = record.effects.clone();

        // 3. Transition to Executing
        record.mark_executing();
        self.store.put(&record)?;

        info!(
            decision_hash = %decision_hash,
            proposal_id = %proposal_id,
            receipt_id = %decision_receipt_id,
            effect_count = dispatched.len(),
            attempt = record.retries + 1,
            status_before = ?status_before.unwrap_or(ExecutionStatus::Pending),
            status_after = ?ExecutionStatus::Executing,
            "Decision state transition: → Executing"
        );

        // 4. Delegate to EffectDispatcher
        let results = match self
            .dispatcher
            .execute_effects(dispatched.clone(), decision_receipt_id)
            .await
        {
            Ok(results) => results,
            Err(e) => {
                error!(
                    decision_hash = %decision_hash,
                    receipt_id = %decision_receipt_id,
                    attempt = record.retries + 1,
                    status_before = ?ExecutionStatus::Executing,
                    status_after = ?ExecutionStatus::Failed,
                    error = %e,
                    "Decision state transition: Executing → Failed (dispatcher error)"
                );
                record.mark_failed(e.to_string());
                self.store.put(&record)?;
                return Err(e);
            }
        };

        // 5. Check results and record outcome
        let hard_failure_messages: Vec<String> = results
            .iter()
            .filter(|r| r.is_hard_failure())
            .map(|r| r.message.clone())
            .collect();

        let total_effects = results.len();
        let not_executed_effects = results.iter().filter(|r| r.not_executed).count();
        let hard_failed_effects = results.iter().filter(|r| r.is_hard_failure()).count();
        let executed_effects = total_effects
            .saturating_sub(not_executed_effects)
            .saturating_sub(hard_failed_effects);
        let execution_complete =
            total_effects > 0 && not_executed_effects == 0 && hard_failed_effects == 0;
        record.truth_summary = Some(ExecutionTruthSummary {
            total_effects,
            executed_effects,
            not_executed_effects,
            hard_failed_effects,
            execution_complete,
        });

        // Issue #1987: persist the per-effect results alongside the stored
        // effects so a post-crash dispatch-evidence backfill can re-derive
        // `EffectDispatchEvidence` from the durable `(effects, results)` pair
        // without re-executing. Set once here (before the terminal-status
        // branching below) so every terminal outcome — Confirmed, NotExecuted,
        // or Failed — carries the results the dispatch-evidence sink consumes.
        record.set_results(results.clone());

        let all_non_executable = !results.is_empty() && results.iter().all(|r| r.not_executed);
        let mixed_non_executable =
            results.iter().any(|r| r.success) && results.iter().any(|r| r.not_executed);

        if !hard_failure_messages.is_empty() {
            let error_msg = hard_failure_messages.join("; ");

            warn!(
                decision_hash = %decision_hash,
                receipt_id = %decision_receipt_id,
                attempt = record.retries,
                status_before = ?ExecutionStatus::Executing,
                status_after = ?ExecutionStatus::Failed,
                failures = ?hard_failure_messages,
                "Decision state transition: Executing → Failed"
            );

            record.mark_failed(error_msg);
            self.store.put(&record)?;
        } else if all_non_executable {
            let note = results
                .iter()
                .map(|r| r.message.as_str())
                .collect::<Vec<_>>()
                .join("; ");

            info!(
                decision_hash = %decision_hash,
                receipt_id = %decision_receipt_id,
                result_count = results.len(),
                attempt = record.retries + 1,
                status_before = ?ExecutionStatus::Executing,
                status_after = ?ExecutionStatus::NotExecuted,
                "Decision state transition: Executing → NotExecuted"
            );

            record.mark_not_executed(note);
            self.store.put(&record)?;
        } else {
            let ledger_entry_ids: Vec<String> = results
                .iter()
                .filter_map(|r| r.ledger_entry_id.clone())
                .collect();
            let state_change_hashes: Vec<String> = results
                .iter()
                .filter_map(|r| r.state_change_hash.clone())
                .collect();
            record.mark_confirmed(ledger_entry_ids, state_change_hashes);
            if mixed_non_executable {
                let mixed_count = results.iter().filter(|r| r.not_executed).count();
                let total = results.len();
                let note = format!(
                    "Confirmed with partial execution: {mixed_count}/{total} effect(s) were not executed"
                );
                record.error = Some(note.clone());
                warn!(
                    decision_hash = %decision_hash,
                    receipt_id = %decision_receipt_id,
                    mixed_not_executed = mixed_count,
                    total_effects = total,
                    note = %note,
                    "Decision confirmed with mixed executable/non-executable effect rows"
                );
            } else {
                record.error = None;
            }
            self.store.put(&record)?;

            info!(
                decision_hash = %decision_hash,
                receipt_id = %decision_receipt_id,
                result_count = results.len(),
                attempt = record.retries + 1,
                status_before = ?ExecutionStatus::Executing,
                status_after = ?ExecutionStatus::Confirmed,
                "Decision state transition: Executing → Confirmed"
            );
        }

        Ok(AdmittedExecution {
            effects: dispatched,
            results,
        })
    }

    /// Query execution status for a decision hash.
    pub fn get_status(&self, decision_hash: &str) -> Result<Option<ExecutionRecord>> {
        self.store.get(decision_hash)
    }

    /// List all records with a given status.
    pub fn list_by_status(&self, status: ExecutionStatus) -> Result<Vec<ExecutionRecord>> {
        self.store.list_by_status(status)
    }
}

/// Holds one decision's execution claim; releases it, and drops the map
/// entry when no other caller holds or awaits it, on drop.
struct ExecutionClaim {
    claims: Arc<std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    key: String,
    lock: Arc<tokio::sync::Mutex<()>>,
    guard: Option<tokio::sync::OwnedMutexGuard<()>>,
}

impl Drop for ExecutionClaim {
    fn drop(&mut self) {
        self.guard.take();
        let mut claims = self.claims.lock().unwrap_or_else(|e| e.into_inner());
        // The map and this claim hold the only references: no other caller
        // holds or awaits the lock, and none can obtain it without the map.
        if Arc::strong_count(&self.lock) == 2 {
            claims.remove(&self.key);
        }
    }
}

/// Whether a stored batch drives the governance actor's terminal
/// transitions (veto / force-close), which need established evidence.
fn carries_actor_control(effects: &[KernelEffect]) -> bool {
    effects.iter().any(|e| {
        matches!(
            e,
            KernelEffect::Control(
                ControlEffect::VetoProposal { .. } | ControlEffect::ForceCloseProposal { .. }
            )
        )
    })
}

fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A nonterminal execution record exists for the decision but holds no admitted effect sequence
/// (a pre-effects legacy row or a corrupted one). Re-dispatch is refused and the row is left
/// untouched: its decision may already have executed, so dispatching a fresh translation would
/// re-admit it. Detect with `err.downcast_ref::<AmbiguousLegacyExecutionRecord>()`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("execution record {decision_hash} is nonterminal but holds no admitted effects; refusing re-dispatch")]
pub struct AmbiguousLegacyExecutionRecord {
    /// The record's key.
    pub decision_hash: String,
}

/// What one [`DecisionExecutor::execute_admitted`] call dispatched: the effect sequence (for a
/// retry, the admitted persisted sequence) and its per-effect results, index-aligned.
#[derive(Debug, Default, Clone)]
pub struct AdmittedExecution {
    /// The effects actually dispatched.
    pub effects: Vec<KernelEffect>,
    /// One result per dispatched effect.
    pub results: Vec<EffectResult>,
}

/// Options for [`DecisionExecutor::recover_in_flight_with`].
#[derive(Default)]
pub struct RecoveryOptions {
    /// Leave records carrying actor-bound control effects untouched.
    pub defer_actor_control: bool,
    /// Dispatch-evidence sink for recovered executions.
    pub sink: Option<Arc<dyn DispatchEvidenceSink>>,
}

/// Report from startup recovery scan.
#[derive(Debug, Default)]
pub struct RecoveryReport {
    /// Decisions that were re-executed and confirmed.
    pub recovered_confirmed: usize,
    /// Decisions that were re-executed and completed as structurally not executed.
    pub recovered_not_executed: usize,
    /// Decisions that were re-executed but failed again.
    pub recovered_failed: usize,
    /// Decisions skipped because they have no stored effects (pre-upgrade records).
    pub skipped_no_effects: usize,
    /// Decisions skipped because they exhausted retry limits.
    pub skipped_max_retries: usize,
    /// Records left untouched because they carry actor-bound control effects
    /// and governance evidence did not admit them.
    pub deferred_actor_control: usize,
}

impl RecoveryReport {
    /// Total decisions processed during recovery.
    pub fn total(&self) -> usize {
        self.recovered_confirmed
            + self.recovered_not_executed
            + self.recovered_failed
            + self.skipped_no_effects
            + self.skipped_max_retries
            + self.deferred_actor_control
    }
}

/// Report from startup retention cleanup.
#[derive(Debug, Default)]
pub struct CleanupReport {
    /// Number of terminal records deleted for exceeding age threshold.
    pub deleted_old: usize,
    /// Number of terminal records deleted to enforce count threshold.
    pub deleted_excess: usize,
}

/// Create an effect executor callback that routes through the DecisionExecutor.
///
/// The callback acquires a semaphore permit (backpressure) before spawning
/// the execution task. If the semaphore is full, the task waits until a
/// slot opens, preventing unbounded concurrent executions.
pub fn create_decision_executor_callback(
    executor: Arc<DecisionExecutor>,
) -> Arc<dyn Fn(Vec<KernelEffect>, String) + Send + Sync> {
    create_decision_executor_callback_with_sink(executor, None)
}

/// Variant of [`create_decision_executor_callback`] that also invokes an
/// app-layer [`DispatchEvidenceSink`] after execution completes.
///
/// When `sink` is `Some`, the sink is called with the effects actually
/// dispatched (for a retry of an admitted decision, the admitted persisted
/// sequence, not the offered translation) and their per-effect results once
/// the executor has finished. The sink call is best-effort and runs on the same spawned
/// task; failures in the sink do not affect execution recording.
///
/// This is the seam that closes the actor-path dispatch-evidence gap:
/// any acceptance (actor- or gateway-originated) that flows through the
/// effect subscription now passes through the sink, so durable evidence
/// is observable by the same code path regardless of entry point.
pub fn create_decision_executor_callback_with_sink(
    executor: Arc<DecisionExecutor>,
    sink: Option<Arc<dyn DispatchEvidenceSink>>,
) -> Arc<dyn Fn(Vec<KernelEffect>, String) + Send + Sync> {
    let acknowledging = create_decision_executor_ack_callback_with_sink(executor, sink);
    Arc::new(move |effects, decision_receipt_id| {
        acknowledging(effects, decision_receipt_id);
    })
}

/// Acknowledging variant of [`create_decision_executor_callback_with_sink`]
/// (F1). Returns [`SubscriberAck::Recorded`] once the decision's execution
/// obligation is on stable storage, [`SubscriberAck::Failed`] when it could not
/// be recorded, and [`SubscriberAck::NotApplicable`] for an empty batch. The
/// governance actor keeps its close journal entry unless the obligation is
/// acknowledged.
pub fn create_decision_executor_ack_callback_with_sink(
    executor: Arc<DecisionExecutor>,
    sink: Option<Arc<dyn DispatchEvidenceSink>>,
) -> Arc<dyn Fn(Vec<KernelEffect>, String) -> icn_kernel_api::events::SubscriberAck + Send + Sync> {
    use icn_kernel_api::events::SubscriberAck;
    // Gap C: capture the runtime active at construction — the daemon's main
    // MULTI-THREADED runtime (`icnd` is `#[tokio::main]`). This callback is
    // invoked from the gateway HTTP proposal-close path, which runs on an
    // Actix worker's CURRENT-THREAD runtime. The ledger service's sync→async
    // bridge (`tokio::task::block_in_place`) panics there
    // ("can call blocking only when running on the multi-threaded runtime"),
    // leaving the accepted decision's execution record stuck `Executing` with
    // no terminal outcome or journal entry. Spawning the execution onto the
    // captured multi-thread handle runs the executor + ledger in a valid
    // context with their semantics unchanged. Falls back to `tokio::spawn`
    // when constructed outside a runtime (e.g. unit tests), preserving prior
    // behavior.
    let runtime_handle = tokio::runtime::Handle::try_current().ok();
    Arc::new(move |effects, decision_receipt_id| {
        if effects.is_empty() {
            debug!(
                receipt_id = %decision_receipt_id,
                "No effects to execute (empty batch)"
            );
            return SubscriberAck::NotApplicable;
        }

        let executor = executor.clone();
        let sink = sink.clone();
        let semaphore = executor.concurrency_limit.clone();
        let effect_count = effects.len();

        // Extract decision_hash from first effect that carries one.
        // Treasury and some other effects embed decision_hash.
        let decision_hash =
            extract_decision_hash(&effects).unwrap_or_else(|| decision_receipt_id.clone());

        // Use receipt_id as proposal_id fallback — the app layer should
        // pass a richer context once the bridge is fully wired.
        let proposal_id = decision_receipt_id.clone();

        // F1: the execution obligation must be durable before this hand-off
        // returns, because the governance actor clears its close journal as
        // soon as the accepted event has been emitted.
        let ack = match executor.record_obligation(
            &effects,
            &decision_receipt_id,
            &decision_hash,
            &proposal_id,
        ) {
            Ok(_) => SubscriberAck::Recorded,
            Err(e) => {
                error!(
                    decision_hash = %decision_hash,
                    receipt_id = %decision_receipt_id,
                    error = %e,
                    "Could not durably record the execution obligation; a process death \
                     before this execution records it would lose the accepted decision"
                );
                icn_obs::metrics::supervisor::error_inc("execution_obligation_unrecorded");
                SubscriberAck::Failed(format!("execution obligation not recorded: {e}"))
            }
        };

        let execution = async move {
            // Backpressure: wait for a slot before executing.
            // Track wait time to detect saturation.
            let wait_start = std::time::Instant::now();
            let _permit = match semaphore.acquire().await {
                Ok(permit) => {
                    let waited = wait_start.elapsed();
                    if waited > std::time::Duration::from_millis(100) {
                        warn!(
                            decision_hash = %decision_hash,
                            waited_ms = waited.as_millis() as u64,
                            "Semaphore saturation: decision waited for execution slot"
                        );
                    }
                    permit
                }
                Err(_) => {
                    error!(
                        decision_hash = %decision_hash,
                        "Semaphore closed — executor shutting down"
                    );
                    return;
                }
            };

            // S46 A1: the sink receives the effects actually dispatched (for a
            // retry, the admitted sequence), so evidence pairs effects[i] with results[i].
            let exec_result = executor
                .execute_admitted(effects, &decision_receipt_id, &decision_hash, &proposal_id)
                .await;

            // Drop the permit before invoking the sink so any
            // storage/network work the sink performs does not cap
            // decision-execution concurrency. The sink is best-effort
            // and must never block new decisions.
            drop(_permit);

            match exec_result {
                Ok(AdmittedExecution {
                    effects: dispatched,
                    results,
                }) => {
                    let success_count = results.iter().filter(|r| r.success).count();
                    info!(
                        receipt_id = %decision_receipt_id,
                        decision_hash = %decision_hash,
                        total = results.len(),
                        success = success_count,
                        "Decision execution complete"
                    );
                    if let Some(sink) = sink.as_ref() {
                        if !results.is_empty() {
                            let recorded_at = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs())
                                .unwrap_or(0);
                            sink.record_effects(
                                &decision_receipt_id,
                                &dispatched,
                                &results,
                                recorded_at,
                            );
                        }
                    }
                }
                Err(e) => {
                    error!(
                        receipt_id = %decision_receipt_id,
                        decision_hash = %decision_hash,
                        effect_count = effect_count,
                        error = %e,
                        "Decision execution failed"
                    );
                }
            }
        };

        // Gap C: run the accepted execution on the captured multi-threaded
        // runtime when available (so the ledger's `block_in_place` bridge is
        // valid even though this callback fires on an Actix current-thread
        // worker). Outside a runtime (tests), fall back to `tokio::spawn`.
        match runtime_handle.as_ref() {
            Some(handle) => {
                handle.spawn(execution);
            }
            None => {
                tokio::spawn(execution);
            }
        }
        ack
    })
}

/// Extract the governance `decision_hash` to use as the executor idempotency
/// key, taking it from the first *supported* effect variant (scanning in order)
/// that carries a non-empty hash.
///
/// "Supported" is a deliberately narrow allow-list, not every variant that has
/// a `decision_hash` field: only `TreasuryEffect::{Spend, CreateBudget,
/// ReleaseEscrow}` and `FederationEffect::{SettleClearing, TerminateClearing,
/// RevokeVouch}` (the latter carried since #2093/#2094). Other variants and
/// effect families that also embed `decision_hash` (e.g. the remaining Treasury
/// variants, or Membership effects) are intentionally not consulted here;
/// widening the allow-list is a deliberate change, not an oversight. Empty/legacy
/// hashes are skipped so the caller falls back to `decision_receipt_id`,
/// preserving backward compatibility for pre-#2094 serialized effects.
fn extract_decision_hash(effects: &[KernelEffect]) -> Option<String> {
    use icn_kernel_api::effects::{FederationEffect, TreasuryEffect};
    for effect in effects {
        let decision_hash = match effect {
            KernelEffect::Treasury(
                TreasuryEffect::Spend { decision_hash, .. }
                | TreasuryEffect::CreateBudget { decision_hash, .. }
                | TreasuryEffect::ReleaseEscrow { decision_hash, .. },
            ) => decision_hash,
            KernelEffect::Federation(
                FederationEffect::SettleClearing { decision_hash, .. }
                | FederationEffect::TerminateClearing { decision_hash, .. }
                | FederationEffect::RevokeVouch { decision_hash, .. },
            ) => decision_hash,
            _ => continue,
        };
        if !decision_hash.is_empty() {
            return Some(decision_hash.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use icn_kernel_api::effects::{
        EffectResult, FederationEffect, KernelEffect, ResourceEffect, TreasuryEffect,
    };
    use icn_kernel_api::escrow::{EscrowRecord, EscrowStatus, EscrowStore};
    use icn_kernel_api::execution::ExecutionRecord;
    use icn_kernel_api::services::{LedgerEvent, TreasuryEntryRequest, TreasuryEntryResult};
    use icn_kernel_api::{AllowAllOracle, Did, LedgerService, PolicyOracle};
    use std::collections::HashMap;
    use std::sync::RwLock;

    /// Regression guard: per-effect row semantics the [`DecisionExecutor`] aggregation assumes.
    fn assert_per_effect_row_contract(r: &EffectResult) {
        assert!(
            !(r.success && r.not_executed),
            "per-effect contract: success and not_executed are mutually exclusive: {:?}",
            r
        );
        if r.not_executed {
            assert!(
                r.ledger_entry_id.is_none(),
                "per-effect contract: not_executed must not set ledger_entry_id: {:?}",
                r
            );
            assert!(
                r.state_change_hash.is_none(),
                "per-effect contract: not_executed must not set state_change_hash: {:?}",
                r
            );
        }
    }

    /// In-memory execution store for testing.
    struct MemoryExecutionStore {
        records: RwLock<HashMap<String, ExecutionRecord>>,
    }

    impl MemoryExecutionStore {
        fn new() -> Self {
            Self {
                records: RwLock::new(HashMap::new()),
            }
        }
    }

    impl ExecutionStore for MemoryExecutionStore {
        fn get(&self, decision_hash: &str) -> Result<Option<ExecutionRecord>> {
            Ok(self
                .records
                .read()
                .map_err(|e| anyhow::anyhow!("lock: {e}"))?
                .get(decision_hash)
                .cloned())
        }

        fn put(&self, record: &ExecutionRecord) -> Result<()> {
            self.records
                .write()
                .map_err(|e| anyhow::anyhow!("lock: {e}"))?
                .insert(record.decision_hash.clone(), record.clone());
            Ok(())
        }

        fn delete(&self, decision_hash: &str) -> Result<()> {
            self.records
                .write()
                .map_err(|e| anyhow::anyhow!("lock: {e}"))?
                .remove(decision_hash);
            Ok(())
        }

        fn list_by_status(&self, status: ExecutionStatus) -> Result<Vec<ExecutionRecord>> {
            Ok(self
                .records
                .read()
                .map_err(|e| anyhow::anyhow!("lock: {e}"))?
                .values()
                .filter(|r| r.status == status)
                .cloned()
                .collect())
        }

        fn count_by_status(&self) -> Result<HashMap<ExecutionStatus, usize>> {
            let mut counts = HashMap::new();
            for record in self
                .records
                .read()
                .map_err(|e| anyhow::anyhow!("lock: {e}"))?
                .values()
            {
                *counts.entry(record.status).or_insert(0) += 1;
            }
            Ok(counts)
        }
    }

    /// In-memory escrow store for testing terminal remediation behavior.
    struct MemoryEscrowStore {
        records: RwLock<HashMap<String, EscrowRecord>>,
    }

    impl MemoryEscrowStore {
        fn new() -> Self {
            Self {
                records: RwLock::new(HashMap::new()),
            }
        }
    }

    impl EscrowStore for MemoryEscrowStore {
        fn get(&self, escrow_id: &str) -> Result<Option<EscrowRecord>> {
            Ok(self
                .records
                .read()
                .map_err(|e| anyhow::anyhow!("lock: {e}"))?
                .get(escrow_id)
                .cloned())
        }

        fn put(&self, record: &EscrowRecord) -> Result<()> {
            self.records
                .write()
                .map_err(|e| anyhow::anyhow!("lock: {e}"))?
                .insert(record.escrow_id.clone(), record.clone());
            Ok(())
        }

        fn list_by_scope(&self, scope_id: &str) -> Result<Vec<EscrowRecord>> {
            Ok(self
                .records
                .read()
                .map_err(|e| anyhow::anyhow!("lock: {e}"))?
                .values()
                .filter(|r| r.scope_id == scope_id)
                .cloned()
                .collect())
        }
    }

    /// Test-only `LedgerService` that accepts treasury writes without pulling in the ledger crate
    /// (meaning-firewall ratchet counts qualified ledger paths in icn-core `src/`).
    struct StubTreasuryLedgerService {
        oracle: Arc<dyn PolicyOracle>,
    }

    impl LedgerService for StubTreasuryLedgerService {
        fn oracle(&self) -> Arc<dyn PolicyOracle> {
            self.oracle.clone()
        }

        fn balance(&self, _account: &Did, _currency: &str) -> i64 {
            0
        }

        fn credit_limit(&self, _account: &Did, _currency: &str) -> i64 {
            0
        }

        fn record_event(&self, _event: LedgerEvent) {}

        fn submit_treasury_entry(
            &self,
            entry: TreasuryEntryRequest,
        ) -> Result<TreasuryEntryResult, String> {
            Ok(TreasuryEntryResult {
                entry_hash: "0000000000000000000000000000000000000000000000000000000000000001"
                    .to_string(),
                decision_receipt_id: entry.decision_receipt_id,
                decision_hash: entry.decision_hash,
            })
        }

        fn get_treasury_nonce(&self, _treasury_id: &str) -> Result<u64, String> {
            Ok(0)
        }
    }

    /// Helper: create a DecisionExecutor with in-memory stores and no ledger-backed treasury.
    fn make_test_executor() -> (Arc<DecisionExecutor>, Arc<MemoryExecutionStore>) {
        use icn_kernel_api::protocol_params::*;

        let param_store = Arc::new(StubParamStore);
        let kernel_executor =
            Arc::new(super::super::governance_executor::KernelGovernanceExecutor::new(param_store));
        let dispatcher = Arc::new(EffectDispatcher::new(kernel_executor));
        let exec_store = Arc::new(MemoryExecutionStore::new());

        let decision_executor = Arc::new(DecisionExecutor::new(dispatcher, exec_store.clone()));

        (decision_executor, exec_store)
    }

    /// Same as [`make_test_executor`] but with a stub `LedgerService` so treasury spend can confirm.
    fn make_test_executor_with_stub_ledger() -> (Arc<DecisionExecutor>, Arc<MemoryExecutionStore>) {
        use icn_kernel_api::protocol_params::StubParamStore;

        let oracle = Arc::new(AllowAllOracle::wildcard());
        let ledger_service: Arc<dyn LedgerService> = Arc::new(StubTreasuryLedgerService {
            oracle: oracle.clone(),
        });
        let param_store = Arc::new(StubParamStore);
        let kernel_executor = Arc::new(
            super::super::governance_executor::KernelGovernanceExecutor::new(param_store)
                .with_ledger_service(ledger_service),
        );
        let dispatcher = Arc::new(EffectDispatcher::new(kernel_executor));
        let exec_store = Arc::new(MemoryExecutionStore::new());
        let decision_executor = Arc::new(DecisionExecutor::new(dispatcher, exec_store.clone()));
        (decision_executor, exec_store)
    }

    fn make_test_executor_with_escrow() -> (
        Arc<DecisionExecutor>,
        Arc<MemoryExecutionStore>,
        Arc<MemoryEscrowStore>,
    ) {
        use icn_kernel_api::protocol_params::*;

        let param_store = Arc::new(StubParamStore);
        let kernel_executor =
            Arc::new(super::super::governance_executor::KernelGovernanceExecutor::new(param_store));
        let dispatcher = Arc::new(EffectDispatcher::new(kernel_executor));
        let exec_store = Arc::new(MemoryExecutionStore::new());
        let escrow_store = Arc::new(MemoryEscrowStore::new());

        let decision_executor = Arc::new(
            DecisionExecutor::new(dispatcher, exec_store.clone())
                .with_escrow_store(escrow_store.clone()),
        );

        (decision_executor, exec_store, escrow_store)
    }

    #[tokio::test]
    async fn test_execute_records_status() {
        let (executor, store) = make_test_executor();

        let effects = vec![KernelEffect::NoOp {
            reason: "test".to_string(),
        }];

        let results = executor
            .execute(effects, "receipt-1", "hash-1", "proposal-1")
            .await
            .unwrap();

        assert_eq!(results.len(), 1);
        assert!(
            !results[0].success,
            "NoOp must not report success when nothing was executed"
        );
        assert!(
            results[0]
                .message
                .contains("no executable kernel effect (not executed)"),
            "expected honest NoOp message, got {:?}",
            results[0].message
        );
        assert!(results[0].not_executed);
        assert_per_effect_row_contract(&results[0]);

        // Verify record was persisted as NotExecuted (terminal, not retryable failure)
        let record = store.get("hash-1").unwrap().unwrap();
        assert_eq!(record.status, ExecutionStatus::NotExecuted);
        assert_ne!(
            record.status,
            ExecutionStatus::Confirmed,
            "contract: NoOp-only batch must not aggregate to Confirmed"
        );
        assert!(record.is_terminal());
        assert_eq!(record.proposal_id, "proposal-1");
        assert!(record.finished_at.is_some());
        assert_eq!(record.retries, 0);
    }

    #[tokio::test]
    async fn test_idempotency_skips_confirmed() {
        let (executor, store) = make_test_executor();

        // Terminal Confirmed records must not re-execute (idempotency).
        // NoOp alone no longer reaches Confirmed, so seed Confirmed directly.
        let mut record = ExecutionRecord::new_pending(
            "hash-1",
            "proposal-1",
            "receipt-1",
            vec![KernelEffect::NoOp {
                reason: "seed".to_string(),
            }],
        );
        record.mark_executing();
        record.mark_confirmed(vec![], vec![]);
        store.put(&record).unwrap();

        let effects2 = vec![KernelEffect::NoOp {
            reason: "duplicate".to_string(),
        }];
        let results2 = executor
            .execute(effects2, "receipt-1", "hash-1", "proposal-1")
            .await
            .unwrap();
        assert!(
            results2.is_empty(),
            "Duplicate execution should return empty when already Confirmed"
        );

        let record = store.get("hash-1").unwrap().unwrap();
        assert_eq!(record.status, ExecutionStatus::Confirmed);
    }

    #[tokio::test]
    async fn test_idempotency_skips_permanently_failed() {
        let (executor, store) = make_test_executor();

        // Manually insert a permanently failed record
        let mut record = ExecutionRecord::new_pending("hash-pf", "p-1", "r-1", vec![]);
        record.mark_permanently_failed("Non-recoverable");
        store.put(&record).unwrap();

        // Attempt execution — should be skipped
        let effects = vec![KernelEffect::NoOp {
            reason: "retry".to_string(),
        }];
        let results = executor
            .execute(effects, "r-1", "hash-pf", "p-1")
            .await
            .unwrap();
        assert!(results.is_empty());
    }

    #[tokio::test]
    async fn test_idempotency_skips_not_executed() {
        let (executor, store) = make_test_executor();

        let mut record = ExecutionRecord::new_pending(
            "hash-nx",
            "p-nx",
            "r-nx",
            vec![KernelEffect::NoOp {
                reason: "seed".to_string(),
            }],
        );
        record.mark_executing();
        record.mark_not_executed("seed terminal");
        store.put(&record).unwrap();

        let results = executor
            .execute(
                vec![KernelEffect::NoOp {
                    reason: "replay".to_string(),
                }],
                "r-nx",
                "hash-nx",
                "p-nx",
            )
            .await
            .unwrap();
        assert!(results.is_empty(), "terminal NotExecuted must not re-run");
    }

    #[tokio::test]
    async fn test_treasury_effect_with_decision_hash() {
        let (executor, store) = make_test_executor_with_stub_ledger();

        let effects = vec![KernelEffect::Treasury(TreasuryEffect::Spend {
            treasury_did: "did:icn:zAKnL4NNf3DGWZJS6cPknBuEGnVsV4A4m5tgebLHaRSZ9".to_string(),
            recipient_did: "did:icn:zGyGKxMyg1p9SsHfm15MkNUu1u9TN2JtTspcdmrtGUdse".to_string(),
            amount: 500,
            currency: "HOURS".to_string(),
            memo: "Test".to_string(),
            budget_id: None,
            expected_nonce: 0,
            decision_receipt_id: "receipt-t1".to_string(),
            decision_hash: "sha256:treasury-hash-1".to_string(),
        })];

        let results = executor
            .execute(
                effects,
                "receipt-t1",
                "sha256:treasury-hash-1",
                "proposal-t1",
            )
            .await
            .unwrap();

        assert_eq!(results.len(), 1);
        assert!(results[0].success);
        assert_per_effect_row_contract(&results[0]);

        let record = store.get("sha256:treasury-hash-1").unwrap().unwrap();
        assert_eq!(record.status, ExecutionStatus::Confirmed);
    }

    #[tokio::test]
    async fn test_extract_decision_hash_from_effects() {
        let effects = vec![
            KernelEffect::NoOp {
                reason: "first".to_string(),
            },
            KernelEffect::Treasury(TreasuryEffect::Spend {
                treasury_did: "t".to_string(),
                recipient_did: "r".to_string(),
                amount: 100,
                currency: "ICN".to_string(),
                memo: "m".to_string(),
                budget_id: None,
                expected_nonce: 0,
                decision_receipt_id: "r1".to_string(),
                decision_hash: "extracted-hash".to_string(),
            }),
        ];

        assert_eq!(
            extract_decision_hash(&effects),
            Some("extracted-hash".to_string())
        );

        // No treasury effects → None
        let no_hash = vec![KernelEffect::NoOp {
            reason: "only".to_string(),
        }];
        assert_eq!(extract_decision_hash(&no_hash), None);
    }

    // ---- #2095: federation effects carry decision_hash since #2094 -----------
    // The executor idempotency key must reflect the propagated federation
    // decision_hash, not fall back to decision_receipt_id for federation-only
    // batches. Empty/legacy hashes still yield None (receipt-id fallback).

    #[test]
    fn test_extract_decision_hash_federation_terminate_clearing() {
        let effects = vec![KernelEffect::Federation(
            FederationEffect::TerminateClearing {
                initiating_coop_did: "coop-a".to_string(),
                partner_coop_did: "coop-b".to_string(),
                reason: "governance terminate".to_string(),
                decision_hash: "sha256:fed-terminate-1".to_string(),
            },
        )];
        assert_eq!(
            extract_decision_hash(&effects),
            Some("sha256:fed-terminate-1".to_string())
        );

        // Empty/legacy hash → None (caller falls back to decision_receipt_id).
        let legacy = vec![KernelEffect::Federation(
            FederationEffect::TerminateClearing {
                initiating_coop_did: "coop-a".to_string(),
                partner_coop_did: "coop-b".to_string(),
                reason: "legacy".to_string(),
                decision_hash: String::new(),
            },
        )];
        assert_eq!(extract_decision_hash(&legacy), None);
    }

    #[test]
    fn test_extract_decision_hash_federation_revoke_vouch() {
        let effects = vec![KernelEffect::Federation(FederationEffect::RevokeVouch {
            revoker_did: "coop-a".to_string(),
            target_coop_did: "coop-b".to_string(),
            reason: "governance revoke".to_string(),
            decision_hash: "sha256:fed-revoke-1".to_string(),
        })];
        assert_eq!(
            extract_decision_hash(&effects),
            Some("sha256:fed-revoke-1".to_string())
        );

        let legacy = vec![KernelEffect::Federation(FederationEffect::RevokeVouch {
            revoker_did: "coop-a".to_string(),
            target_coop_did: "coop-b".to_string(),
            reason: "legacy".to_string(),
            decision_hash: String::new(),
        })];
        assert_eq!(extract_decision_hash(&legacy), None);
    }

    #[test]
    fn test_extract_decision_hash_federation_settle_clearing() {
        let effects = vec![KernelEffect::Federation(FederationEffect::SettleClearing {
            agreement_id: "agreement-1".to_string(),
            currency: "HOURS".to_string(),
            decision_receipt_id: "receipt-1".to_string(),
            decision_hash: "sha256:fed-settle-1".to_string(),
        })];
        assert_eq!(
            extract_decision_hash(&effects),
            Some("sha256:fed-settle-1".to_string())
        );

        let legacy = vec![KernelEffect::Federation(FederationEffect::SettleClearing {
            agreement_id: "agreement-1".to_string(),
            currency: "HOURS".to_string(),
            decision_receipt_id: "receipt-1".to_string(),
            decision_hash: String::new(),
        })];
        assert_eq!(extract_decision_hash(&legacy), None);
    }

    /// Same federation decision → same key (dedupe-preserving); distinct
    /// federation decisions → distinct keys (no false dedupe). This underpins
    /// the executor-level replay-safety behavior.
    #[test]
    fn test_extract_decision_hash_federation_distinct_and_deterministic() {
        let mk = |hash: &str| {
            vec![KernelEffect::Federation(
                FederationEffect::TerminateClearing {
                    initiating_coop_did: "coop-a".to_string(),
                    partner_coop_did: "coop-b".to_string(),
                    reason: "r".to_string(),
                    decision_hash: hash.to_string(),
                },
            )]
        };
        assert_eq!(
            extract_decision_hash(&mk("sha256:fed-x")),
            extract_decision_hash(&mk("sha256:fed-x")),
            "identical federation decision_hash must produce the same idempotency key"
        );
        assert_ne!(
            extract_decision_hash(&mk("sha256:fed-a")),
            extract_decision_hash(&mk("sha256:fed-b")),
            "distinct federation decision_hash must produce distinct idempotency keys"
        );
    }

    /// Treasury extraction is unchanged and retains precedence within a mixed
    /// batch (first non-empty hash wins, scanning in order); a federation-only
    /// batch — the #2095 gap — now yields the federation hash instead of None.
    #[test]
    fn test_extract_decision_hash_treasury_precedence_unchanged() {
        let treasury_first = vec![
            KernelEffect::Treasury(TreasuryEffect::Spend {
                treasury_did: "t".to_string(),
                recipient_did: "r".to_string(),
                amount: 1,
                currency: "ICN".to_string(),
                memo: "m".to_string(),
                budget_id: None,
                expected_nonce: 0,
                decision_receipt_id: "rid".to_string(),
                decision_hash: "sha256:treasury-first".to_string(),
            }),
            KernelEffect::Federation(FederationEffect::TerminateClearing {
                initiating_coop_did: "coop-a".to_string(),
                partner_coop_did: "coop-b".to_string(),
                reason: "r".to_string(),
                decision_hash: "sha256:fed-second".to_string(),
            }),
        ];
        assert_eq!(
            extract_decision_hash(&treasury_first),
            Some("sha256:treasury-first".to_string())
        );

        let federation_only = vec![KernelEffect::Federation(
            FederationEffect::TerminateClearing {
                initiating_coop_did: "coop-a".to_string(),
                partner_coop_did: "coop-b".to_string(),
                reason: "r".to_string(),
                decision_hash: "sha256:fed-only".to_string(),
            },
        )];
        assert_eq!(
            extract_decision_hash(&federation_only),
            Some("sha256:fed-only".to_string())
        );
    }

    #[tokio::test]
    async fn test_different_decisions_execute_independently() {
        let (executor, store) = make_test_executor();

        // Decision A
        executor
            .execute(
                vec![KernelEffect::NoOp { reason: "a".into() }],
                "r-a",
                "hash-a",
                "p-a",
            )
            .await
            .unwrap();

        // Decision B
        executor
            .execute(
                vec![KernelEffect::NoOp { reason: "b".into() }],
                "r-b",
                "hash-b",
                "p-b",
            )
            .await
            .unwrap();

        // Both should be independently recorded as NotExecuted (NoOp is not execution)
        let a = store.get("hash-a").unwrap().unwrap();
        let b = store.get("hash-b").unwrap().unwrap();
        assert_eq!(a.status, ExecutionStatus::NotExecuted);
        assert_eq!(b.status, ExecutionStatus::NotExecuted);
        assert_ne!(a.proposal_id, b.proposal_id);
    }

    #[tokio::test]
    async fn test_exec_record_retention_cleanup_old_records_but_keeps_recent() {
        let (executor, store) = make_test_executor();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();

        let mut old_confirmed = ExecutionRecord::new_pending("old-c", "p-old", "r-old", vec![]);
        old_confirmed.status = ExecutionStatus::Confirmed;
        old_confirmed.started_at = now.saturating_sub(MAX_CONFIRMED_AGE_SECS + 100);
        old_confirmed.finished_at = Some(now.saturating_sub(MAX_CONFIRMED_AGE_SECS + 100));
        store.put(&old_confirmed).unwrap();

        let mut recent_confirmed = ExecutionRecord::new_pending("new-c", "p-new", "r-new", vec![]);
        recent_confirmed.status = ExecutionStatus::Confirmed;
        recent_confirmed.started_at = now.saturating_sub(60);
        recent_confirmed.finished_at = Some(now.saturating_sub(60));
        store.put(&recent_confirmed).unwrap();

        let report = executor.cleanup_old_records().unwrap();
        assert_eq!(report.deleted_old, 1);
        assert!(store.get("old-c").unwrap().is_none());
        assert!(store.get("new-c").unwrap().is_some());
    }

    #[tokio::test]
    async fn test_permanent_failure_marks_releasing_escrow_failed() {
        let (executor, exec_store, escrow_store) = make_test_executor_with_escrow();

        let decision_hash = "sha256:escrow-fail-hash";
        let escrow_id = "escrow-fail-1";

        let mut escrow = EscrowRecord::new_locked(
            escrow_id,
            "coop-alpha",
            "did:treasury",
            "did:beneficiary",
            1000,
            "HOURS",
        );
        escrow.begin_release(decision_hash).unwrap();
        escrow_store.put(&escrow).unwrap();

        let mut failed_record = ExecutionRecord::new_pending(
            decision_hash,
            "proposal-escrow-fail",
            "receipt-escrow-fail",
            vec![KernelEffect::Treasury(TreasuryEffect::ReleaseEscrow {
                escrow_id: escrow_id.to_string(),
                treasury_did: "did:treasury".to_string(),
                beneficiary_did: "did:beneficiary".to_string(),
                amount: 1000,
                currency: "HOURS".to_string(),
                decision_receipt_id: "receipt-escrow-fail".to_string(),
                decision_hash: decision_hash.to_string(),
            })],
        );
        failed_record.status = ExecutionStatus::Failed;
        failed_record.retries = MAX_RETRIES;
        failed_record.error = Some("insufficient funds".to_string());
        exec_store.put(&failed_record).unwrap();

        let results = executor
            .execute(
                vec![KernelEffect::NoOp {
                    reason: "ignored".to_string(),
                }],
                "receipt-escrow-fail",
                decision_hash,
                "proposal-escrow-fail",
            )
            .await
            .unwrap();
        assert!(results.is_empty());

        let updated_record = exec_store.get(decision_hash).unwrap().unwrap();
        assert_eq!(updated_record.status, ExecutionStatus::PermanentlyFailed);

        let updated_escrow = escrow_store.get(escrow_id).unwrap().unwrap();
        assert_eq!(updated_escrow.status, EscrowStatus::Failed);
        assert_eq!(
            updated_escrow.failed_decision_hash.as_deref(),
            Some(decision_hash)
        );
        assert!(updated_escrow
            .failed_reason
            .as_deref()
            .unwrap_or_default()
            .contains("max retries exceeded"));
    }

    /// When at least one effect reports `success` and there are no hard failures
    /// (`!success && !not_executed`), aggregation uses the `Confirmed` branch even if another
    /// effect is `not_executed`. Per-effect results remain truthful; the persisted
    /// [`ExecutionRecord`] does not encode per-effect outcomes.
    #[tokio::test]
    async fn test_aggregate_confirmed_when_mixed_success_and_not_executed() {
        let (executor, store) = make_test_executor_with_stub_ledger();

        let decision_hash = "sha256:mixed-aggregate-1";
        let effects = vec![
            KernelEffect::NoOp {
                reason: "not executable".to_string(),
            },
            KernelEffect::Treasury(TreasuryEffect::Spend {
                treasury_did: "did:icn:zAKnL4NNf3DGWZJS6cPknBuEGnVsV4A4m5tgebLHaRSZ9".to_string(),
                recipient_did: "did:icn:zGyGKxMyg1p9SsHfm15MkNUu1u9TN2JtTspcdmrtGUdse".to_string(),
                amount: 10,
                currency: "HOURS".to_string(),
                memo: "mixed batch".to_string(),
                budget_id: None,
                expected_nonce: 0,
                decision_receipt_id: "receipt-mixed-1".to_string(),
                decision_hash: decision_hash.to_string(),
            }),
        ];

        let results = executor
            .execute(
                effects,
                "receipt-mixed-1",
                decision_hash,
                "proposal-mixed-1",
            )
            .await
            .unwrap();

        assert_eq!(results.len(), 2);
        assert!(results[0].not_executed && !results[0].success);
        assert!(results[1].success && !results[1].not_executed);
        for r in &results {
            assert_per_effect_row_contract(r);
        }

        let record = store.get(decision_hash).unwrap().unwrap();
        assert_eq!(record.status, ExecutionStatus::Confirmed);
        assert!(
            record
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("partial execution"),
            "mixed execution should preserve explicit partial note in record.error"
        );
    }

    #[tokio::test]
    async fn test_deferred_treasury_outcome_persists_not_executed() {
        // Ledger is wired (production-shaped); `TreasuryEffect::Allocate` maps to a
        // `TreasuryOperation` without `decision_hash`, so `KernelTreasuryExecutor` returns
        // `ExecutionOutcome::Deferred` — not the "no ledger" branch.
        let (executor, exec_store) = make_test_executor_with_stub_ledger();

        let decision_hash = "sha256:deferred-proof-1";
        let effects = vec![KernelEffect::Treasury(TreasuryEffect::Allocate {
            treasury_did: "did:icn:treasury".to_string(),
            budget_id: "budget-defer-proof".to_string(),
            recipient_did: "did:icn:member-test".to_string(),
            amount: 100,
            currency: "HOURS".to_string(),
            // Empty decision_hash → None in TreasuryOperation → Deferred path.
            // This test verifies that effects without provenance defer correctly.
            decision_hash: String::new(),
        })];

        let results = executor
            .execute(
                effects,
                "receipt-defer-1",
                decision_hash,
                "proposal-defer-1",
            )
            .await
            .unwrap();

        assert_eq!(results.len(), 1);
        assert!(!results[0].success);
        assert!(results[0].not_executed);
        assert!(
            results[0].message.contains("Deferred:"),
            "expected Deferred prefix in message, got {:?}",
            results[0].message
        );
        assert!(
            results[0].message.contains("decision_hash"),
            "expected production defer path (missing provenance), got {:?}",
            results[0].message
        );
        assert_per_effect_row_contract(&results[0]);

        let record = exec_store.get(decision_hash).unwrap().unwrap();
        assert_eq!(record.status, ExecutionStatus::NotExecuted);
        assert_eq!(record.retries, 0);
        assert!(
            record.error.as_deref().unwrap_or("").contains("Deferred:"),
            "persisted note should mention Deferred, got {:?}",
            record.error
        );
    }

    #[tokio::test]
    async fn contract_noop_only_batch_never_aggregates_to_confirmed() {
        let (executor, store) = make_test_executor();

        let results = executor
            .execute(
                vec![KernelEffect::NoOp {
                    reason: "contract".into(),
                }],
                "receipt-contract-noop",
                "hash-contract-noop-only",
                "proposal-contract-noop",
            )
            .await
            .unwrap();

        assert_eq!(results.len(), 1);
        assert_per_effect_row_contract(&results[0]);

        let record = store.get("hash-contract-noop-only").unwrap().unwrap();
        assert_eq!(record.status, ExecutionStatus::NotExecuted);
        assert_ne!(
            record.status,
            ExecutionStatus::Confirmed,
            "contract: NoOp-only batch must not aggregate to Confirmed"
        );
        assert!(record.is_terminal());
        assert_eq!(record.retries, 0);
    }

    #[tokio::test]
    async fn contract_hard_failure_row_aggregates_to_failed_and_increments_retries() {
        let (executor, store) = make_test_executor();

        let decision_hash = "sha256:contract-resource-hard-fail";
        let effects = vec![KernelEffect::Resource(ResourceEffect::GrantAccess {
            grantee_did: "did:icn:g".into(),
            resource_type: "rt".into(),
            access_model_hash: "mh".into(),
        })];

        let results = executor
            .execute(effects, "receipt-rf", decision_hash, "proposal-rf")
            .await
            .unwrap();

        assert_eq!(results.len(), 1);
        assert!(results[0].is_hard_failure());
        assert_per_effect_row_contract(&results[0]);

        let record = store.get(decision_hash).unwrap().unwrap();
        assert_eq!(record.status, ExecutionStatus::Failed);
        assert_eq!(record.retries, 1);
        assert!(!record.is_terminal());
    }

    // ---- M-C1 S2a: in-flight recovery ordering (exclusion, sink, deferral) ----

    use icn_kernel_api::effects::ControlEffect;
    use icn_kernel_api::services::{
        ControlService, ForceCloseProposalRequest, ForceCloseProposalResult, VetoProposalRequest,
        VetoProposalResult,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Counts control calls; each call reports entry, then blocks until released.
    struct GatedControlService {
        calls: AtomicUsize,
        entered: tokio::sync::mpsc::UnboundedSender<usize>,
        released: std::sync::Mutex<bool>,
        release_cv: std::sync::Condvar,
    }

    impl GatedControlService {
        fn new(open: bool) -> (Arc<Self>, tokio::sync::mpsc::UnboundedReceiver<usize>) {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let svc = Arc::new(Self {
                calls: AtomicUsize::new(0),
                entered: tx,
                released: std::sync::Mutex::new(open),
                release_cv: std::sync::Condvar::new(),
            });
            (svc, rx)
        }

        fn release(&self) {
            *self.released.lock().unwrap_or_else(|e| e.into_inner()) = true;
            self.release_cv.notify_all();
        }

        fn enter(&self) {
            let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = self.entered.send(n);
            let guard = self.released.lock().unwrap_or_else(|e| e.into_inner());
            // Bounded: a broken test must not hang the suite.
            let _ = self.release_cv.wait_timeout_while(
                guard,
                std::time::Duration::from_secs(10),
                |open| !*open,
            );
        }
    }

    impl ControlService for GatedControlService {
        fn veto_proposal(&self, _r: VetoProposalRequest) -> Result<VetoProposalResult> {
            self.enter();
            Ok(VetoProposalResult {
                success: true,
                message: "vetoed".into(),
                state_change_hash: Some("h".into()),
                vetoed_at: 0,
            })
        }
        fn force_close_proposal(
            &self,
            _r: ForceCloseProposalRequest,
        ) -> Result<ForceCloseProposalResult> {
            self.enter();
            Ok(ForceCloseProposalResult {
                success: true,
                message: "closed".into(),
                state_change_hash: Some("h".into()),
                final_outcome: "rejected".into(),
                closed_at: 0,
            })
        }
        fn can_veto(&self, _t: &str, _d: &str) -> bool {
            true
        }
        fn can_force_close(&self, _t: &str, _d: &str) -> bool {
            true
        }
    }

    #[derive(Default)]
    struct RecordingSink {
        calls: std::sync::Mutex<Vec<(String, usize)>>,
    }

    impl DispatchEvidenceSink for RecordingSink {
        fn record_effects(
            &self,
            decision_receipt_id: &str,
            _effects: &[KernelEffect],
            results: &[EffectResult],
            _recorded_at: u64,
        ) {
            self.calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((decision_receipt_id.to_string(), results.len()));
        }
    }

    fn make_control_executor(
        svc: Arc<GatedControlService>,
    ) -> (Arc<DecisionExecutor>, Arc<MemoryExecutionStore>) {
        use icn_kernel_api::protocol_params::StubParamStore;
        let kernel_executor = Arc::new(
            super::super::governance_executor::KernelGovernanceExecutor::new(Arc::new(
                StubParamStore,
            ))
            .with_control_service(svc),
        );
        let dispatcher = Arc::new(EffectDispatcher::new(kernel_executor));
        let exec_store = Arc::new(MemoryExecutionStore::new());
        let decision_executor = Arc::new(DecisionExecutor::new(dispatcher, exec_store.clone()));
        (decision_executor, exec_store)
    }

    fn veto(target: &str) -> Vec<KernelEffect> {
        vec![KernelEffect::Control(ControlEffect::VetoProposal {
            target_proposal_id: target.into(),
            veto_reason: "s2a".into(),
        })]
    }

    fn seed(store: &MemoryExecutionStore, hash: &str, effects: Vec<KernelEffect>, failed: bool) {
        let mut rec =
            ExecutionRecord::new_pending(hash, format!("p-{hash}"), format!("r-{hash}"), effects);
        rec.mark_executing();
        if failed {
            rec.mark_failed("prior attempt");
        }
        store.put(&rec).unwrap();
    }

    /// T1: a live execution and a recovery of the SAME decision must not both
    /// dispatch. Without per-decision exclusion the second caller sees the
    /// non-terminal `Executing` record and dispatches again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_execution_of_one_decision_dispatches_once() {
        let (svc, mut entered) = GatedControlService::new(false);
        let (executor, store) = make_control_executor(svc.clone());

        let first = {
            let ex = executor.clone();
            tokio::spawn(async move { ex.execute(veto("p-1"), "receipt-1", "hash-1", "p-1").await })
        };
        let n = tokio::time::timeout(std::time::Duration::from_secs(5), entered.recv())
            .await
            .expect("first dispatch must start");
        assert_eq!(n, Some(1));

        let second = {
            let ex = executor.clone();
            tokio::spawn(async move { ex.execute(veto("p-1"), "receipt-1", "hash-1", "p-1").await })
        };
        // Non-vacuity bound: an unguarded second caller reaches dispatch within
        // milliseconds; 2 s of silence means it is excluded.
        let again = tokio::time::timeout(std::time::Duration::from_secs(2), entered.recv()).await;
        assert!(
            again.is_err(),
            "second dispatch of the same decision while the first was in flight: {again:?}"
        );

        svc.release();
        first.await.unwrap().unwrap();
        second.await.unwrap().unwrap();
        assert_eq!(
            svc.calls.load(Ordering::SeqCst),
            1,
            "veto dispatched exactly once"
        );
        assert_eq!(
            store.get("hash-1").unwrap().unwrap().status,
            ExecutionStatus::Confirmed
        );
        assert_eq!(executor.claims_in_progress(), 0, "claims are released");
    }

    /// T2: a recovered execution writes dispatch evidence through the sink,
    /// because it now runs after the boot's #1987 backfill.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn recovered_execution_records_dispatch_evidence() {
        let (svc, _entered) = GatedControlService::new(true);
        let (executor, store) = make_control_executor(svc.clone());
        seed(&store, "hash-s", veto("p-s"), false);
        let sink = Arc::new(RecordingSink::default());

        let report = executor
            .recover_in_flight_with(RecoveryOptions {
                defer_actor_control: false,
                sink: Some(sink.clone()),
            })
            .await
            .unwrap();

        assert_eq!(report.recovered_confirmed, 1);
        assert_eq!(svc.calls.load(Ordering::SeqCst), 1);
        let calls = sink.calls.lock().unwrap().clone();
        assert_eq!(calls, vec![("r-hash-s".to_string(), 1)]);
    }

    /// T3: when evidence does not admit terminal transitions, records carrying
    /// veto/force-close are left exactly as they were (no dispatch, no retry
    /// consumed); other records still recover.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn deferred_recovery_leaves_actor_control_records_untouched() {
        let (svc, _entered) = GatedControlService::new(true);
        let (executor, store) = make_control_executor(svc.clone());
        seed(&store, "hash-v", veto("p-v"), true);
        seed(
            &store,
            "hash-f",
            vec![KernelEffect::Control(ControlEffect::ForceCloseProposal {
                target_proposal_id: "p-f".into(),
                close_reason: "s2a".into(),
            })],
            false,
        );
        seed(
            &store,
            "hash-n",
            vec![KernelEffect::NoOp {
                reason: "plain".into(),
            }],
            false,
        );
        let before_v = store.get("hash-v").unwrap().unwrap();
        let before_f = store.get("hash-f").unwrap().unwrap();

        let report = executor
            .recover_in_flight_with(RecoveryOptions {
                defer_actor_control: true,
                sink: None,
            })
            .await
            .unwrap();

        assert_eq!(svc.calls.load(Ordering::SeqCst), 0, "no control dispatch");
        assert_eq!(report.deferred_actor_control, 2);
        let after_v = store.get("hash-v").unwrap().unwrap();
        let after_f = store.get("hash-f").unwrap().unwrap();
        assert_eq!(
            (after_v.status, after_v.retries),
            (before_v.status, before_v.retries)
        );
        assert_eq!(
            (after_f.status, after_f.retries),
            (before_f.status, before_f.retries)
        );
        assert!(
            store.get("hash-n").unwrap().unwrap().is_terminal(),
            "non-control recovered"
        );
        assert_eq!(report.recovered_not_executed, 1);

        // Control: the same records DO dispatch once deferral is lifted.
        let report = executor
            .recover_in_flight_with(RecoveryOptions::default())
            .await
            .unwrap();
        assert_eq!(report.deferred_actor_control, 0);
        assert_eq!(svc.calls.load(Ordering::SeqCst), 2);
    }

    /// Even an exhausted retry budget must not turn a control record into a
    /// permanent failure while governance evidence is unavailable.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn deferred_exhausted_control_record_preserves_status_and_retries() {
        let (svc, _entered) = GatedControlService::new(true);
        let (executor, store) = make_control_executor(svc.clone());
        seed(&store, "hash-exhausted", veto("p-exhausted"), true);
        let mut before = store.get("hash-exhausted").unwrap().unwrap();
        before.retries = MAX_RETRIES;
        store.put(&before).unwrap();

        let report = executor
            .recover_in_flight_with(RecoveryOptions {
                defer_actor_control: true,
                sink: None,
            })
            .await
            .unwrap();

        let after = store.get("hash-exhausted").unwrap().unwrap();
        assert_eq!(report.deferred_actor_control, 1);
        assert_eq!(report.skipped_max_retries, 0);
        assert_eq!(after.status, before.status);
        assert_eq!(after.retries, before.retries);
        assert_eq!(svc.calls.load(Ordering::SeqCst), 0);
    }
}
