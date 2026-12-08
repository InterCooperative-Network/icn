//! In-memory producer accounting for accepted-decision execution (S46 A4).
//!
//! An accepted institutional decision reaches the kernel through a *producer*:
//! the live accepted-effects callback (actor/timer/RPC/HTTP close, and the
//! close-journal replay, which re-emits through the same callback), or the
//! startup in-flight recovery pass. Between the hand-off and a terminal
//! execution record the decision lives only in a detached task. Before this
//! module nothing observed that window: a task dropped at shutdown, an aborted
//! recovery pass, or a refused ambiguous record left no trace except a log line.
//!
//! [`ProducerAccounting`] makes every hand-off observable. Each hand-off yields
//! a [`ProducerHandoff`] that is either settled with exactly one
//! [`ProducerOutcome`] or, if dropped unsettled (task dropped, early return,
//! `?` propagation), settles itself as [`ProducerOutcome::Abandoned`]. So at
//! every instant
//!
//! ```text
//! handed_off_total == settled_total + in_flight
//! ```
//!
//! and an accepted decision cannot leave the kernel hand-off without either a
//! counted outcome or a visible in-flight entry.
//!
//! Scope (deliberately narrow):
//! - in-memory only: no persisted key, no format, no migration fence;
//! - counts, never refuses: it changes no execution decision;
//! - keyed on the opaque decision receipt id (the executor's claim key), not
//!   the decision hash, so a legacy receipt-keyed row and a hash-keyed live
//!   call for one decision are one in-flight entry;
//! - per executor instance, never global.
//!
//! It does NOT make an accepted decision durable. A process death loses these
//! counters together with the queued task; durable admission of the obligation
//! is #2993 (F1) and the K6/R3 admission work.
//!
//! Coverage and limits (S46 A4):
//! - **Executor hand-offs only.** It counts the two producers that reach
//!   [`DecisionExecutor`](super::decision_executor::DecisionExecutor): the
//!   accepted-effects callback and startup in-flight recovery. Producers that
//!   bypass the executor — detached gateway-hook tasks, scheduler ticks, direct
//!   RPC and officeholder writers — are NOT counted here; "every hand-off" above
//!   means every hand-off to this executor, not every producer in the system.
//! - **API-only counts.** The counts are readable only through this in-process
//!   Rust API ([`ProducerAccounting::snapshot`], [`ProducerAccounting::in_flight`],
//!   [`ProducerAccounting::in_flight_for`]). Metrics, RPC/health snapshots and a
//!   shutdown in-flight report are deferred to a follow-up; in a running daemon
//!   the only signal today is the `Abandoned` warning on drop.
//! - **No explicit capacity cap.** Memory is proportional to the unsettled
//!   hand-offs (one receipt id and counter per in-flight decision, plus fixed
//!   counter arrays); every entry has an RAII owner that removes it on settle or
//!   drop. Nothing refuses or sheds at a bound. The spawn queue beneath the
//!   callback is pre-existing and unbounded (it spawns before the semaphore);
//!   this module does not bound it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::decision_executor::{AdmittedExecution, AmbiguousLegacyExecutionRecord};

/// Which producer handed a decision to the executor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProducerKind {
    /// The live accepted-effects callback (every close route and the
    /// close-journal replay, which re-emits through it).
    EffectCallback,
    /// Startup recovery of a non-terminal execution record.
    InFlightRecovery,
}

impl ProducerKind {
    /// Every kind, in a stable order.
    pub const ALL: [ProducerKind; 2] =
        [ProducerKind::EffectCallback, ProducerKind::InFlightRecovery];

    fn index(self) -> usize {
        match self {
            ProducerKind::EffectCallback => 0,
            ProducerKind::InFlightRecovery => 1,
        }
    }
}

/// The single observable outcome of one hand-off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProducerOutcome {
    /// Dispatched; every effect executed or a mix of executed and
    /// structurally not-executed (terminal `Confirmed`).
    Confirmed,
    /// Dispatched; every effect structurally not executed (terminal `NotExecuted`).
    NotExecuted,
    /// Dispatched; at least one hard failure (record `Failed`, retry pending).
    Failed,
    /// Nothing dispatched: the decision was already terminal or deduplicated by a
    /// canonical terminal record. (Exhaustion is [`Self::Exhausted`].)
    NoDispatch,
    /// Refused: an ambiguous non-terminal record holds no admitted effects and
    /// needs operator reconciliation.
    Refused,
    /// The executor returned an error (store or dispatcher) before an outcome,
    /// or recovery could not persist an exhausted record's `PermanentlyFailed`
    /// status. Nothing was dispatched by this hand-off in the latter case.
    Errored,
    /// Recovery left an actor-control record untouched for a later boot.
    Deferred,
    /// Recovery skipped a non-terminal record with no stored effects.
    SkippedNoEffects,
    /// Nothing dispatched; the decision had exhausted its retries and its
    /// `PermanentlyFailed` record was persisted — by recovery or inside the
    /// executor alike. A failed write settles [`Self::Errored`] instead.
    Exhausted,
    /// The hand-off was dropped without an outcome: its task was dropped
    /// (runtime shutdown), its semaphore closed, or the producer returned early.
    Abandoned,
}

impl ProducerOutcome {
    /// Every outcome, in a stable order.
    pub const ALL: [ProducerOutcome; 10] = [
        ProducerOutcome::Confirmed,
        ProducerOutcome::NotExecuted,
        ProducerOutcome::Failed,
        ProducerOutcome::NoDispatch,
        ProducerOutcome::Refused,
        ProducerOutcome::Errored,
        ProducerOutcome::Deferred,
        ProducerOutcome::SkippedNoEffects,
        ProducerOutcome::Exhausted,
        ProducerOutcome::Abandoned,
    ];

    fn index(self) -> usize {
        match self {
            ProducerOutcome::Confirmed => 0,
            ProducerOutcome::NotExecuted => 1,
            ProducerOutcome::Failed => 2,
            ProducerOutcome::NoDispatch => 3,
            ProducerOutcome::Refused => 4,
            ProducerOutcome::Errored => 5,
            ProducerOutcome::Deferred => 6,
            ProducerOutcome::SkippedNoEffects => 7,
            ProducerOutcome::Exhausted => 8,
            ProducerOutcome::Abandoned => 9,
        }
    }

    /// Classify one `execute_admitted` result. Mirrors the executor's own
    /// terminal decision: any hard failure is `Failed`; all rows structurally
    /// not executed is `NotExecuted`; otherwise `Confirmed`. An exhausted
    /// decision whose `PermanentlyFailed` record persisted is `Exhausted`; any
    /// other empty dispatch is `NoDispatch`.
    pub fn of_execution(result: &anyhow::Result<AdmittedExecution>) -> Self {
        match result {
            Err(e) if e.downcast_ref::<AmbiguousLegacyExecutionRecord>().is_some() => {
                ProducerOutcome::Refused
            }
            Err(_) => ProducerOutcome::Errored,
            Ok(admitted) if admitted.permanently_failed => ProducerOutcome::Exhausted,
            Ok(admitted) if admitted.results.is_empty() => ProducerOutcome::NoDispatch,
            Ok(admitted) if admitted.results.iter().any(|r| r.is_hard_failure()) => {
                ProducerOutcome::Failed
            }
            Ok(admitted) if admitted.results.iter().all(|r| r.not_executed) => {
                ProducerOutcome::NotExecuted
            }
            Ok(_) => ProducerOutcome::Confirmed,
        }
    }
}

#[derive(Default)]
struct State {
    handed_off: [u64; ProducerKind::ALL.len()],
    settled: [u64; ProducerOutcome::ALL.len()],
    in_flight: HashMap<String, u32>,
}

/// Per-executor, in-memory accounting of producer hand-offs.
#[derive(Default)]
pub struct ProducerAccounting {
    state: Mutex<State>,
}

impl std::fmt::Debug for ProducerAccounting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProducerAccounting")
            .field("snapshot", &self.snapshot())
            .finish()
    }
}

impl ProducerAccounting {
    /// Fresh, empty accounting.
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Record a hand-off of `decision_receipt_id` by `kind`. Call this
    /// synchronously, before the decision leaves the producer (e.g. before a
    /// spawn), and settle the returned guard exactly once.
    pub(crate) fn hand_off(
        self: &Arc<Self>,
        kind: ProducerKind,
        decision_receipt_id: &str,
    ) -> ProducerHandoff {
        {
            let mut state = self.lock();
            state.handed_off[kind.index()] = state.handed_off[kind.index()].saturating_add(1);
            let entry = state
                .in_flight
                .entry(decision_receipt_id.to_string())
                .or_insert(0);
            *entry = entry.saturating_add(1);
        }
        ProducerHandoff {
            accounting: self.clone(),
            kind,
            receipt_id: decision_receipt_id.to_string(),
            settled: false,
        }
    }

    fn settle(&self, receipt_id: &str, outcome: ProducerOutcome) {
        let mut state = self.lock();
        state.settled[outcome.index()] = state.settled[outcome.index()].saturating_add(1);
        let now_empty = match state.in_flight.get_mut(receipt_id) {
            Some(count) => {
                *count = count.saturating_sub(1);
                *count == 0
            }
            None => false,
        };
        if now_empty {
            state.in_flight.remove(receipt_id);
        }
    }

    /// Hand-offs not yet settled, across all decisions.
    pub fn in_flight(&self) -> u64 {
        self.lock().in_flight.values().map(|c| u64::from(*c)).sum()
    }

    /// Hand-offs of one decision receipt not yet settled.
    pub fn in_flight_for(&self, decision_receipt_id: &str) -> u32 {
        self.lock()
            .in_flight
            .get(decision_receipt_id)
            .copied()
            .unwrap_or(0)
    }

    /// A consistent point-in-time copy of every counter.
    pub fn snapshot(&self) -> ProducerAccountingSnapshot {
        let state = self.lock();
        ProducerAccountingSnapshot {
            handed_off: state.handed_off,
            settled: state.settled,
            in_flight: state.in_flight.values().map(|c| u64::from(*c)).sum(),
            in_flight_receipts: state.in_flight.len(),
        }
    }
}

/// A point-in-time copy of [`ProducerAccounting`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProducerAccountingSnapshot {
    handed_off: [u64; ProducerKind::ALL.len()],
    settled: [u64; ProducerOutcome::ALL.len()],
    in_flight: u64,
    in_flight_receipts: usize,
}

impl ProducerAccountingSnapshot {
    /// Hand-offs by `kind`.
    pub fn handed_off(&self, kind: ProducerKind) -> u64 {
        self.handed_off[kind.index()]
    }

    /// Hand-offs across every kind.
    pub fn handed_off_total(&self) -> u64 {
        self.handed_off.iter().sum()
    }

    /// Hand-offs settled with `outcome`.
    pub fn settled(&self, outcome: ProducerOutcome) -> u64 {
        self.settled[outcome.index()]
    }

    /// Hand-offs settled with any outcome.
    pub fn settled_total(&self) -> u64 {
        self.settled.iter().sum()
    }

    /// Hand-offs not yet settled.
    pub fn in_flight(&self) -> u64 {
        self.in_flight
    }

    /// Distinct decision receipts with an unsettled hand-off.
    pub fn in_flight_receipts(&self) -> usize {
        self.in_flight_receipts
    }

    /// The conservation law: every hand-off is settled or in flight.
    pub fn is_balanced(&self) -> bool {
        self.handed_off_total() == self.settled_total().saturating_add(self.in_flight)
    }
}

/// One unsettled hand-off. Settle it with [`ProducerHandoff::settle`]; if it is
/// dropped unsettled it records [`ProducerOutcome::Abandoned`].
#[must_use = "an unsettled hand-off records Abandoned when dropped"]
pub struct ProducerHandoff {
    accounting: Arc<ProducerAccounting>,
    kind: ProducerKind,
    receipt_id: String,
    settled: bool,
}

impl std::fmt::Debug for ProducerHandoff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProducerHandoff")
            .field("kind", &self.kind)
            .field("receipt_id", &self.receipt_id)
            .field("settled", &self.settled)
            .finish()
    }
}

impl ProducerHandoff {
    /// The producer that made this hand-off.
    pub fn kind(&self) -> ProducerKind {
        self.kind
    }

    /// Settle this hand-off with its single outcome.
    pub(crate) fn settle(mut self, outcome: ProducerOutcome) {
        self.settled = true;
        self.accounting.settle(&self.receipt_id, outcome);
    }
}

impl Drop for ProducerHandoff {
    fn drop(&mut self) {
        if !self.settled {
            self.settled = true;
            tracing::warn!(
                receipt_id = %self.receipt_id,
                producer = ?self.kind,
                "Accepted-decision hand-off dropped without an outcome (abandoned)"
            );
            self.accounting
                .settle(&self.receipt_id, ProducerOutcome::Abandoned);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use icn_kernel_api::effects::EffectResult;

    fn result(success: bool, not_executed: bool) -> EffectResult {
        EffectResult {
            effect_id: "e".to_string(),
            success,
            message: String::new(),
            state_change_hash: None,
            ledger_entry_id: None,
            not_executed,
            receipt_ref: None,
            outcome: None,
        }
    }

    fn ok(results: Vec<EffectResult>) -> anyhow::Result<AdmittedExecution> {
        Ok(AdmittedExecution {
            effects: Vec::new(),
            results,
            permanently_failed: false,
        })
    }

    #[test]
    fn dropped_handoff_settles_abandoned_and_balances() {
        let acc = Arc::new(ProducerAccounting::new());
        let h = acc.hand_off(ProducerKind::EffectCallback, "r1");
        assert_eq!(acc.in_flight_for("r1"), 1);
        assert!(acc.snapshot().is_balanced());
        drop(h);
        let s = acc.snapshot();
        assert_eq!(s.settled(ProducerOutcome::Abandoned), 1);
        assert_eq!(s.in_flight(), 0);
        assert_eq!(s.in_flight_receipts(), 0);
        assert!(s.is_balanced());
    }

    #[test]
    fn settled_handoff_records_exactly_one_outcome() {
        let acc = Arc::new(ProducerAccounting::new());
        let a = acc.hand_off(ProducerKind::EffectCallback, "r1");
        let b = acc.hand_off(ProducerKind::InFlightRecovery, "r1");
        assert_eq!(acc.in_flight_for("r1"), 2);
        a.settle(ProducerOutcome::Confirmed);
        assert_eq!(acc.in_flight_for("r1"), 1);
        b.settle(ProducerOutcome::NoDispatch);
        let s = acc.snapshot();
        assert_eq!(s.handed_off(ProducerKind::EffectCallback), 1);
        assert_eq!(s.handed_off(ProducerKind::InFlightRecovery), 1);
        assert_eq!(s.settled(ProducerOutcome::Confirmed), 1);
        assert_eq!(s.settled(ProducerOutcome::NoDispatch), 1);
        assert_eq!(s.settled(ProducerOutcome::Abandoned), 0);
        assert_eq!(s.in_flight_receipts(), 0);
        assert!(s.is_balanced());
    }

    #[test]
    fn execution_results_classify_like_the_executor() {
        assert_eq!(
            ProducerOutcome::of_execution(&ok(vec![])),
            ProducerOutcome::NoDispatch
        );
        let exhausted: anyhow::Result<AdmittedExecution> = Ok(AdmittedExecution {
            permanently_failed: true,
            ..AdmittedExecution::default()
        });
        assert_eq!(
            ProducerOutcome::of_execution(&exhausted),
            ProducerOutcome::Exhausted
        );
        assert_eq!(
            ProducerOutcome::of_execution(&ok(vec![result(true, false)])),
            ProducerOutcome::Confirmed
        );
        assert_eq!(
            ProducerOutcome::of_execution(&ok(vec![result(true, false), result(false, true)])),
            ProducerOutcome::Confirmed
        );
        assert_eq!(
            ProducerOutcome::of_execution(&ok(vec![result(false, true)])),
            ProducerOutcome::NotExecuted
        );
        assert_eq!(
            ProducerOutcome::of_execution(&ok(vec![result(true, false), result(false, false)])),
            ProducerOutcome::Failed
        );
        let refused: anyhow::Result<AdmittedExecution> = Err(AmbiguousLegacyExecutionRecord {
            decision_hash: "h".to_string(),
        }
        .into());
        assert_eq!(
            ProducerOutcome::of_execution(&refused),
            ProducerOutcome::Refused
        );
        let errored: anyhow::Result<AdmittedExecution> = Err(anyhow::anyhow!("store down"));
        assert_eq!(
            ProducerOutcome::of_execution(&errored),
            ProducerOutcome::Errored
        );
    }
}
