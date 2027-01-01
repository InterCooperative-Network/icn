//! The same beneficiary, unit and amount have different meanings for an allocation
//! and a spend. Exercise the event-to-journal path, starting AFTER acceptance.
//! An injected event and permissive test oracle establish no voting authority.
use anyhow::Result;
use icn_core::services::LedgerServiceImpl;
use icn_core::supervisor::effect_dispatcher::EffectDispatcher;
use icn_core::supervisor::governance_executor::KernelGovernanceExecutor;
use icn_governance::proposal::{ProposalPayload, TreasuryProposalOperation};
use icn_governance_actor::create_effect_subscription;
use icn_identity::{Did, KeyPair};
use icn_kernel_api::authz::AllowAllOracle;
use icn_kernel_api::effects::{KernelEffect, TreasuryEffect};
use icn_kernel_api::events::SystemEvent;
use icn_kernel_api::protocol_params::StubParamStore;
use icn_ledger::types::ProvenanceRef;
use icn_ledger::Ledger;
use icn_store::SledStore;
use std::sync::{mpsc, Arc};
use tempfile::TempDir;
use tokio::sync::RwLock;

const DOMAIN: &str = "alpha-coop";
const UNIT: &str = "compute-hours";
const AMOUNT: i64 = 4;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn budget_funds_liability_but_only_spend_credits_beneficiary() -> Result<()> {
    let treasury = KeyPair::generate()?.did().clone();
    let beneficiary = KeyPair::generate()?.did().clone();
    // Golden destination for (alpha-coop, budget-access, compute-hours), computed
    // outside ICN using the v1 liability convention. Characterizes the existing
    // domain-keyed allocation, without endorsing a future account policy.
    let liability: Did = "did:icn:zDhfGLtNQBLhehjQmVY7ejMsd2s2MvpMNzpoP3XczQFRK".parse()?;
    assert_ne!(treasury, beneficiary);
    assert_ne!(treasury, liability);
    assert_ne!(beneficiary, liability);

    let allocation = ProposalPayload::Budget {
        amount: AMOUNT,
        recipient: beneficiary.clone(),
        currency: UNIT.into(),
        purpose: "access".into(),
    };
    let spend = ProposalPayload::Treasury {
        operation: TreasuryProposalOperation::Spend {
            treasury_did: treasury.clone(),
            amount: AMOUNT,
            currency: UNIT.into(),
            recipient: beneficiary.clone(),
            memo: "access".into(),
            nonce: 0,
        },
    };

    for (proposal, payload, destination) in [
        ("allocate", allocation, &liability),
        ("spend", spend, &beneficiary),
    ] {
        // Independent stores. A budget followed by a spend would be two bookings.
        let tmp = TempDir::new()?;
        let store = Arc::new(SledStore::open(tmp.path().join("ledger"))?);
        let ledger = Arc::new(RwLock::new(Ledger::new(store)?));
        let service = Arc::new(LedgerServiceImpl::new(
            ledger.clone(),
            Arc::new(AllowAllOracle::wildcard()),
            treasury.clone(),
        ));
        let executor =
            KernelGovernanceExecutor::new(Arc::new(StubParamStore)).with_ledger_service(service);
        let dispatcher = EffectDispatcher::new(Arc::new(executor));

        // The subscription translates synchronously. Await dispatch ourselves so
        // neither an elapsed sleep nor a spawned task can hide a failed write.
        let (tx, rx) = mpsc::channel();
        let subscription = create_effect_subscription(move |effects, receipt| {
            assert!(tx.send((effects, receipt)).is_ok());
        });
        let decision = format!("fixture-decision-{proposal}");
        subscription(SystemEvent::ProposalAccepted {
            proposal_id: proposal.into(),
            domain_id: DOMAIN.into(),
            payload: serde_json::to_value(&payload)?,
            decided_at: 1_700_000_000,
            canonical_payload_hash: Some("distinct-payload-reference".into()),
            governance_decision_hash: Some(decision.clone()),
        });
        let (effects, receipt) = rx.try_recv()?;
        assert!(rx.try_recv().is_err(), "duplicate dispatch for {proposal}");
        assert_eq!(receipt, format!("gov:{DOMAIN}:{proposal}:receipt"));
        match (proposal, effects.as_slice()) {
            (
                "allocate",
                [KernelEffect::Treasury(TreasuryEffect::CreateBudget { budget_id, .. })],
            ) => {
                assert_eq!(budget_id, "budget-access");
            }
            (
                "spend",
                [KernelEffect::Treasury(TreasuryEffect::Spend {
                    recipient_did,
                    budget_id: None,
                    ..
                })],
            ) => {
                assert_eq!(recipient_did, beneficiary.as_str());
            }
            _ => anyhow::bail!("unexpected effect for {proposal}"),
        }
        let results = dispatcher.execute_effects(effects, &receipt).await?;
        assert_eq!(results.len(), 1);
        assert!(
            results[0].success && !results[0].not_executed,
            "{proposal}: {}",
            results[0].message
        );

        let entries = ledger.read().await.get_all_entries()?;
        assert_eq!(entries.len(), 1, "{proposal}");
        let entry = &entries[0];
        assert!(matches!(
            &entry.provenance,
            ProvenanceRef::Governance { receipt_id, decision_hash }
                if receipt_id == &receipt && decision_hash == &decision
        ));
        assert_eq!(entry.accounts.len(), 2);
        let excluded = if proposal == "allocate" {
            &beneficiary
        } else {
            &liability
        };
        assert!(
            entry
                .accounts
                .iter()
                .all(|delta| &delta.account_id != excluded),
            "{proposal} also touched the other destination"
        );
        assert!(entry.accounts.iter().all(|a| a.currency == UNIT));
        assert!(
            entry.accounts.iter().any(|a| {
                a.account_id == treasury && a.debit == Some(AMOUNT) && a.credit.is_none()
            }),
            "missing exact treasury debit for {proposal}"
        );
        assert!(
            entry.accounts.iter().any(|a| {
                &a.account_id == destination && a.credit == Some(AMOUNT) && a.debit.is_none()
            }),
            "wrong credit account or amount for {proposal}"
        );
    }
    Ok(())
}
