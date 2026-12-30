//! Synthetic direct spends, with no funded budget or vote. The translator
//! emits one spend at a time. Pairing them under one decision is a diagnostic
//! of the execution boundary, not an assertion that a proposal emits both.
use anyhow::{ensure, Context, Result};
use icn_core::services::LedgerServiceImpl;
use icn_core::supervisor::decision_executor::DecisionExecutor;
use icn_core::supervisor::effect_dispatcher::EffectDispatcher;
use icn_core::supervisor::execution_store::SledExecutionStore;
use icn_core::supervisor::governance_executor::KernelGovernanceExecutor;
use icn_governance::{ProposalPayload, TreasuryProposalOperation};
use icn_governance_actor::translate_payload_to_effects;
use icn_identity::Did;
use icn_kernel_api::effects::{EffectResult, KernelEffect, TreasuryEffect};
use icn_kernel_api::execution::{ExecutionRecord, ExecutionStatus, ExecutionStore};
use icn_kernel_api::protocol_params::StubParamStore;
use icn_kernel_api::{AllowAllOracle, LedgerService};
use icn_ledger::types::ProvenanceRef;
use icn_ledger::Ledger;
use icn_store::SledStore;
use std::sync::Arc;
use tempfile::TempDir;
use tokio::sync::RwLock;

const UNIT: &str = "compute-hours";
const DECISION: &str = "synthetic-spend-decision";
const PARENT: &str = "gov:alpha:pair:receipt";
const SIX: &str = "fixture:pair:0";
const FOUR: &str = "fixture:pair:1";

struct Case {
    dir: TempDir,
    treasury: Did,
    p: Did,
    q: Did,
    other: Did,
}

impl Case {
    fn new() -> Result<Self> {
        Ok(Self {
            dir: TempDir::new()?,
            treasury: "did:icn:zAKnL4NNf3DGWZJS6cPknBuEGnVsV4A4m5tgebLHaRSZ9".parse()?,
            p: "did:icn:zGyGKxMyg1p9SsHfm15MkNUu1u9TN2JtTspcdmrtGUdse".parse()?,
            q: "did:icn:z8eQZfY3RY75YwQ6MrFCHt9phbi3HGx1caFXE3291ow8t".parse()?,
            other: "did:icn:zDhfGLtNQBLhehjQmVY7ejMsd2s2MvpMNzpoP3XczQFRK".parse()?,
        })
    }

    fn spend(&self, payee: &Did, amount: i64, nonce: u64, id: &str) -> Result<KernelEffect> {
        let payload = ProposalPayload::Treasury {
            operation: TreasuryProposalOperation::Spend {
                treasury_did: self.treasury.clone(),
                recipient: payee.clone(),
                amount,
                currency: UNIT.into(),
                memo: "access".into(),
                nonce,
            },
        };
        let at = 1_700_000_000;
        let mut effects = translate_payload_to_effects(&payload, id, DECISION, "alpha", at)
            .map_err(|e| anyhow::anyhow!("spend translation: {e:?}"))?;
        ensure!(effects.len() == 1);
        let effect = effects.pop().context("missing spend")?;
        let KernelEffect::Treasury(TreasuryEffect::Spend {
            treasury_did,
            recipient_did,
            amount: value,
            currency,
            expected_nonce,
            decision_receipt_id,
            decision_hash,
            budget_id: None,
            ..
        }) = &effect
        else {
            anyhow::bail!("expected unbudgeted spend");
        };
        assert_eq!(treasury_did, self.treasury.as_str());
        assert_eq!(recipient_did, payee.as_str());
        assert_eq!((*value, *expected_nonce), (amount, nonce));
        assert_eq!(currency, UNIT);
        assert_eq!(decision_receipt_id, id);
        assert_eq!(decision_hash, DECISION);
        Ok(effect)
    }

    fn open(&self) -> Result<Run> {
        let open = |name: &str| SledStore::open(self.dir.path().join(name)).map(Arc::new);
        let ledger = Arc::new(RwLock::new(Ledger::new(open("ledger")?)?));
        let service = Arc::new(LedgerServiceImpl::new_with_receipt_index(
            ledger.clone(),
            Arc::new(AllowAllOracle::wildcard()),
            self.treasury.clone(),
            open("receipt-index")?,
        ));
        let kernel = KernelGovernanceExecutor::new(Arc::new(StubParamStore))
            .with_ledger_service(service.clone());
        let dispatcher = Arc::new(EffectDispatcher::new(Arc::new(kernel)));
        let store = Arc::new(SledExecutionStore::new(open("execution")?));
        let executor = DecisionExecutor::new(dispatcher.clone(), store.clone());
        Ok(Run {
            ledger,
            service,
            dispatcher,
            store,
            executor,
        })
    }
}

struct Run {
    ledger: Arc<RwLock<Ledger>>,
    service: Arc<LedgerServiceImpl>,
    dispatcher: Arc<EffectDispatcher>,
    store: Arc<SledExecutionStore<SledStore>>,
    executor: DecisionExecutor,
}

fn entry_id(row: &EffectResult, receipt: &str) -> Result<String> {
    ensure!(row.success && !row.not_executed, "{}", row.message);
    assert_eq!(row.effect_id, receipt);
    let id = row.ledger_entry_id.clone().context("missing journal id")?;
    assert_eq!(row.state_change_hash.as_ref(), Some(&id));
    Ok(id)
}

impl Run {
    async fn post(&self, effect: KernelEffect, receipt: &str) -> Result<String> {
        let batch = vec![effect];
        let rows = self.dispatcher.execute_effects(batch, receipt).await?;
        assert_eq!(rows.len(), 1);
        entry_id(&rows[0], receipt)
    }

    async fn check(&self, case: &Case, first: (&str, &str), second: Option<&str>) -> Result<()> {
        let nonce = self
            .service
            .get_treasury_nonce(case.treasury.as_str())
            .map_err(anyhow::Error::msg)?;
        let mut expected = vec![(first.0, first.1, &case.p, 6)];
        if let Some(id) = second {
            assert_ne!(id, first.1);
            expected.push((FOUR, id, &case.q, 4));
        }
        assert_eq!(nonce, expected.len() as u64);
        let ledger = self.ledger.read().await;
        ledger.verify_integrity()?;
        assert_eq!(ledger.count_entries()?, expected.len());
        let (entries, count) = ledger.get_entries_by_decision_hash(DECISION, 0, 3)?;
        assert_eq!(count, expected.len());
        assert_eq!(entries.len(), count);
        for (receipt, id, payee, amount) in expected {
            let mut entry = entries
                .iter()
                .find(|e| {
                    matches!(&e.provenance, ProvenanceRef::Governance {
                        receipt_id, decision_hash
                    } if receipt_id == receipt && decision_hash == DECISION)
                })
                .context("no entry for decision and receipt")?
                .clone();
            let stored = entry.id.clone().context("no stored hash")?;
            assert_eq!(stored.to_hex(), id);
            assert_eq!(entry.compute_hash()?, stored);
            assert_eq!(entry.author, case.treasury);
            assert_eq!(entry.accounts.len(), 2);
            assert!(entry.accounts.iter().all(|a| a.currency == UNIT));
            assert!(entry.accounts.iter().any(|a| {
                a.account_id == case.treasury && a.debit == Some(amount) && a.credit.is_none()
            }));
            assert!(entry.accounts.iter().any(|a| {
                &a.account_id == payee && a.credit == Some(amount) && a.debit.is_none()
            }));
        }
        // AccountDelta::net_change uses debit minus credit.
        let q = if second.is_some() { 4 } else { 0 };
        assert_eq!(ledger.get_balance(&case.treasury, UNIT), 6 + q);
        assert_eq!(ledger.get_balance(&case.p, UNIT), -6);
        assert_eq!(ledger.get_balance(&case.q, UNIT), -q);
        assert_eq!(ledger.get_balance(&case.other, UNIT), 0);
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_reuses_first_spend_for_both_rows_under_one_parent() -> Result<()> {
    let case = Case::new()?;
    let a = case.spend(&case.p, 6, 0, SIX)?;
    let b = case.spend(&case.q, 4, 1, FOUR)?;
    let effects = vec![a.clone(), b];
    let first = {
        let run = case.open()?;
        // Seed the durable state at the boundary between the two calls.
        let mut record = ExecutionRecord::new_pending(DECISION, "pair", PARENT, effects.clone());
        record.mark_executing();
        run.store.put(&record)?;
        let first = run.post(a, PARENT).await?;
        run.check(&case, (PARENT, &first), None).await?;
        first
    };
    {
        let run = case.open()?;
        run.check(&case, (PARENT, &first), None).await?;
        let report = run.executor.recover_in_flight().await?;
        assert_eq!(report.total(), 1);
        assert_eq!(report.recovered_confirmed, 1);
        run.check(&case, (PARENT, &first), None).await?;
    }
    let run = case.open()?;
    let record = run.store.get(DECISION)?.context("missing decision")?;
    assert_eq!(record.status, ExecutionStatus::Confirmed);
    assert_eq!(record.effects, effects);
    assert_eq!(record.results.len(), 2);
    // Characterization of false success. Neither row proves a credit to Q.
    for row in &record.results {
        assert_eq!(entry_id(row, PARENT)?, first);
    }
    assert_eq!(record.ledger_entry_ids, [first.clone(), first.clone()]);
    let executor = &run.executor;
    let replay = executor.execute(effects, PARENT, DECISION, "pair").await?;
    assert!(replay.is_empty());
    run.check(&case, (PARENT, &first), None).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_spend_receipts_survive_reopen_but_payee_change_aliases() -> Result<()> {
    for changed_first in [false, true] {
        let case = Case::new()?;
        let a = case.spend(&case.p, 6, 0, SIX)?;
        let b = case.spend(&case.q, 4, 1, FOUR)?;
        let changed = case.spend(&case.other, 6, 0, SIX)?;
        let first = {
            let run = case.open()?;
            let first = run.post(a.clone(), SIX).await?;
            run.check(&case, (SIX, &first), None).await?;
            first
        };
        let second = {
            let run = case.open()?;
            run.check(&case, (SIX, &first), None).await?;
            // Try both orders, including conflict before any valid retry.
            // Today's wrong-payee success is a defect, never an authorization.
            let mut attempts = [a.clone(), changed.clone()];
            if changed_first {
                attempts.reverse();
            }
            for attempt in attempts {
                assert_eq!(run.post(attempt, SIX).await?, first);
                run.check(&case, (SIX, &first), None).await?;
            }
            let second = run.post(b.clone(), FOUR).await?;
            run.check(&case, (SIX, &first), Some(&second)).await?;
            second
        };
        let run = case.open()?;
        run.check(&case, (SIX, &first), Some(&second)).await?;
        assert_eq!(run.post(a.clone(), SIX).await?, first);
        assert_eq!(run.post(b.clone(), FOUR).await?, second);
        run.check(&case, (SIX, &first), Some(&second)).await?;
    }
    Ok(())
}
