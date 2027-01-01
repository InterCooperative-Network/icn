//! A funded envelope cannot be used as evidence of an option reservation.
//! A distinct child must fail closed, never charge the envelope again.
use anyhow::{ensure, Context, Result};
use icn_core::services::LedgerServiceImpl;
use icn_core::supervisor::effect_dispatcher::EffectDispatcher;
use icn_core::supervisor::governance_executor::KernelGovernanceExecutor;
use icn_governance::{AllocationOption, ProposalPayload};
use icn_governance_actor::translate_payload_to_effects;
use icn_identity::{Did, KeyPair};
use icn_kernel_api::authz::AllowAllOracle;
use icn_kernel_api::effects::{KernelEffect, TreasuryEffect};
use icn_kernel_api::protocol_params::StubParamStore;
use icn_ledger::types::ProvenanceRef;
use icn_ledger::Ledger;
use icn_store::SledStore;
use std::sync::Arc;
use tempfile::TempDir;
use tokio::sync::RwLock;

const RECEIPT: &str = "gov:alpha:round-1:receipt";
const DECISION: &str = "example-allocation-1";
const UNIT: &str = "compute-hours";

fn round(a: &Did, b: &Did) -> Result<Vec<KernelEffect>> {
    let option = |label: &str, recipient: &Did, requested_amount| AllocationOption {
        label: label.into(),
        description: format!("Example {label}"),
        recipient: recipient.clone(),
        requested_amount,
    };
    let payload = ProposalPayload::Allocation {
        pool_amount: 10,
        unit: UNIT.into(),
        purpose: "access".into(),
        options: vec![option("Room", a, 6), option("Print", b, 4)],
    };
    let effects = translate_payload_to_effects(&payload, RECEIPT, DECISION, "alpha", 1_700_000_000)
        .map_err(|e| anyhow::anyhow!("allocation translation failed {e:?}"))?;
    ensure!(effects.len() == 3);
    let KernelEffect::Treasury(TreasuryEffect::CreateBudget {
        budget_id,
        total_amount: 10,
        ..
    }) = &effects[0]
    else {
        anyhow::bail!("missing envelope");
    };
    for (effect, recipient, requested) in [(&effects[1], a, 6), (&effects[2], b, 4)] {
        assert!(
            matches!(effect, KernelEffect::Treasury(TreasuryEffect::Allocate {
            budget_id: id, recipient_did, amount, ..
        }) if id == budget_id && recipient_did == recipient.as_str() && *amount == requested)
        );
    }
    Ok(effects)
}

// Reopen both stores on every call. No budget projection, decision-level
// short circuit or signed governance acceptance is simulated here.
async fn dispatch(
    dir: &TempDir,
    treasury: &Did,
    effects: Vec<KernelEffect>,
    receipt: &str,
    amount: i64,
    expected_rows: usize,
    first_succeeds: bool,
) -> Result<String> {
    let store = Arc::new(SledStore::open(dir.path().join("ledger"))?);
    let index = Arc::new(SledStore::open(dir.path().join("receipt-index"))?);
    let ledger = Arc::new(RwLock::new(Ledger::new(store)?));
    let service = LedgerServiceImpl::new_with_receipt_index(
        ledger.clone(),
        Arc::new(AllowAllOracle::wildcard()),
        treasury.clone(),
        index,
    );
    let executor = KernelGovernanceExecutor::new(Arc::new(StubParamStore))
        .with_ledger_service(Arc::new(service));
    let dispatcher = EffectDispatcher::new(Arc::new(executor));
    let count = effects.len();
    let results = dispatcher.execute_effects(effects, receipt).await?;
    assert_eq!(results.len(), count);
    let mut entries = ledger.read().await.get_all_entries()?;
    assert_eq!(entries.len(), expected_rows);
    let entry = entries
        .iter_mut()
        .find(|entry| {
            matches!(
                &entry.provenance, ProvenanceRef::Governance {receipt_id, decision_hash}
                    if receipt_id == receipt && decision_hash == DECISION
            )
        })
        .context("no posting for receipt")?;
    let hash = entry.compute_hash()?.to_hex();
    assert_eq!(entry.accounts.len(), 2);
    assert!(entry.accounts.iter().all(|d| d.currency == UNIT));
    assert!(entry
        .accounts
        .iter()
        .any(|d| &d.account_id == treasury && d.debit == Some(amount)));
    assert!(entry
        .accounts
        .iter()
        .any(|d| &d.account_id != treasury && d.credit == Some(amount)));
    for (position, row) in results.into_iter().enumerate() {
        if position > 0 || !first_succeeds {
            assert!(
                !row.success && !row.not_executed,
                "conflict must be explicit"
            );
            assert!(
                row.message.contains("Receipt request mismatch"),
                "{}",
                row.message
            );
            assert!(row.ledger_entry_id.is_none() && row.state_change_hash.is_none());
            continue;
        }
        ensure!(row.success && !row.not_executed, "{}", row.message);
        assert_eq!(
            row.ledger_entry_id.context("missing journal reference")?,
            hash
        );
    }
    Ok(hash)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn allocation_children_cannot_claim_the_envelope_even_after_reopen() -> Result<()> {
    let treasury = KeyPair::generate()?.did().clone();
    let a = KeyPair::generate()?.did().clone();
    let b = KeyPair::generate()?.did().clone();
    assert!(a != b && treasury != a && treasury != b);
    for interrupted in [false, true] {
        let dir = TempDir::new()?;
        let mut first = round(&a, &b)?;
        if interrupted {
            // Simulate stopping after envelope funding, before either child.
            first.truncate(1);
        }
        // Only the 10-unit envelope can claim the funding receipt.
        let original = dispatch(&dir, &treasury, first, RECEIPT, 10, 1, true).await?;
        let replayed = dispatch(&dir, &treasury, round(&a, &b)?, RECEIPT, 10, 1, true).await?;
        assert_eq!(original, replayed);
    }
    Ok(())
}

// Diagnostic control only. Dispatch children in isolation, WITHOUT also
// funding the envelope. A receipt per effect on the full round would double
// the treasury debit. This is not a suggested production receipt scheme.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exact_retry_survives_but_distinct_child_cannot_claim_its_receipt() -> Result<()> {
    let treasury = KeyPair::generate()?.did().clone();
    let a = KeyPair::generate()?.did().clone();
    let b = KeyPair::generate()?.did().clone();
    let effects = round(&a, &b)?;
    let dir = TempDir::new()?;
    let first = || vec![effects[1].clone()];
    let second = || vec![effects[2].clone()];

    let original = dispatch(&dir, &treasury, first(), RECEIPT, 6, 1, true).await?;
    let retry = dispatch(&dir, &treasury, first(), RECEIPT, 6, 1, true).await?;
    assert_eq!(original, retry);
    // Changing just the option recipient leaves the budget account and amount
    // unchanged. Comparing the ledger deltas alone would miss this conflict.
    let changed = round(&b, &a)?;
    dispatch(
        &dir,
        &treasury,
        vec![changed[1].clone()],
        RECEIPT,
        6,
        1,
        false,
    )
    .await?;
    // The second option must also fail, with no new entry or receipt of its own.
    let aliased = dispatch(&dir, &treasury, second(), RECEIPT, 6, 1, false).await?;
    assert_eq!(original, aliased);
    let control = dispatch(&dir, &treasury, second(), "example-control", 4, 2, true).await?;
    assert_ne!(original, control);
    assert_eq!(
        original,
        dispatch(&dir, &treasury, first(), RECEIPT, 6, 2, true).await?
    );
    Ok(())
}
