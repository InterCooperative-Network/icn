//! F1 / D-F1b: the close write-ahead journal entry of an accepted decision is
//! retired only once the decision's execution obligation is acknowledged as
//! durably recorded.
//!
//! The actor emits `ProposalAccepted` and, before this change, deleted the close
//! journal entry whatever happened to the emission. If the execution layer did
//! not record the obligation (no acknowledging subscriber, or recording failed),
//! the accepted decision was left with no recovery handle. These tests drive a
//! real `GovernanceActor` over sled and inspect the close journal directly.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use icn_gossip::{AccessControl, GossipActor, Topic};
use icn_governance::{
    sdis::SdisProposal, GovernanceDomainId, GovernanceOps, GovernanceParams, MembershipConfig,
    ProposalId, ProposalPayload, ProposalScope, StaticMembershipResolver, VoteChoice,
};
use icn_governance_actor::{
    actor::GovernanceActor, dispatch_evidence::EffectDispatchEvidence,
    institutional_effect::InstitutionalEffectRecord, manager::GovernanceManager,
    receipt_backend::GovernanceReceiptBackend, GovernanceCommand, GovernanceStateStore,
    SledGovernanceStateStore,
};
use icn_identity::IdentityBundle;
use icn_kernel_api::events::{EventEmitter, SystemEvent};
use icn_store::SledStore;

/// `EffectDispatchEvidence` writes. Other trait methods stub out because
/// this test never exercises them.
struct MemoryReceiptBackend {
    effects: Mutex<Vec<InstitutionalEffectRecord>>,
    evidence: Mutex<Vec<EffectDispatchEvidence>>,
}

impl MemoryReceiptBackend {
    fn new() -> Self {
        Self {
            effects: Mutex::new(vec![]),
            evidence: Mutex::new(vec![]),
        }
    }

    fn effects_for(&self, proposal_id: &str) -> Vec<InstitutionalEffectRecord> {
        self.effects
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.proposal_id == proposal_id)
            .cloned()
            .collect()
    }
}

impl GovernanceReceiptBackend for MemoryReceiptBackend {
    fn put_governance(&self, _: &icn_governance::GovernanceDecisionReceipt) -> Result<(), String> {
        Ok(())
    }
    fn get_governance_by_proposal(
        &self,
        _: &str,
    ) -> Result<Option<icn_governance::GovernanceDecisionReceipt>, String> {
        Ok(None)
    }
    fn get_governance_by_proposal_strict(
        &self,
        proposal_id: &str,
    ) -> Result<Option<icn_governance::GovernanceDecisionReceipt>, String> {
        // No persistent index to damage: the strict read is the lenient read.
        self.get_governance_by_proposal(proposal_id)
    }
    // Stores no governance receipts, so it holds none for any proposal.
    fn list_governance_by_proposal(
        &self,
        _: &str,
    ) -> Result<Vec<icn_governance::GovernanceDecisionReceipt>, String> {
        Ok(vec![])
    }
    fn put_allocation(
        &self,
        _: &icn_kernel_api::AllocationReceipt,
    ) -> Result<icn_kernel_api::Hash, String> {
        Ok([0u8; 32])
    }
    fn get_governance_by_decision(
        &self,
        _: &icn_kernel_api::Hash,
    ) -> Result<Option<icn_governance::GovernanceDecisionReceipt>, String> {
        Ok(None)
    }
    fn list_allocations_by_decision(
        &self,
        _: &icn_kernel_api::Hash,
    ) -> Result<Vec<icn_kernel_api::AllocationReceipt>, String> {
        Ok(vec![])
    }
    fn put_institutional_effect(&self, record: &InstitutionalEffectRecord) -> Result<(), String> {
        self.effects.lock().unwrap().push(record.clone());
        Ok(())
    }
    fn list_institutional_effects_by_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<Vec<InstitutionalEffectRecord>, String> {
        Ok(self.effects_for(proposal_id))
    }
    fn put_effect_dispatch_evidence(&self, ev: &EffectDispatchEvidence) -> Result<(), String> {
        self.evidence.lock().unwrap().push(ev.clone());
        Ok(())
    }
    fn list_effect_dispatch_evidence_by_record(
        &self,
        effect_record_id: &str,
    ) -> Result<Vec<EffectDispatchEvidence>, String> {
        Ok(self
            .evidence
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.effect_record_id == effect_record_id)
            .cloned()
            .collect())
    }
}

/// An emitter that implements only `emit`: it cannot acknowledge anything.
#[derive(Default)]
struct PlainEmitter {
    accepted: AtomicUsize,
}

#[async_trait::async_trait]
impl EventEmitter for PlainEmitter {
    async fn emit(&self, event: SystemEvent) {
        if matches!(event, SystemEvent::ProposalAccepted { .. }) {
            self.accepted.fetch_add(1, Ordering::SeqCst);
        }
    }
}

async fn gossip_with_governance_topic(
    did: icn_identity::Did,
) -> Arc<tokio::sync::RwLock<GossipActor>> {
    let gossip = GossipActor::spawn(did, None);
    gossip.write().await.create_topic(Topic::new(
        "governance:proposal".to_string(),
        AccessControl::Public,
    ));
    gossip
}

/// Spawn an actor over `store` with `emitter`, open and vote on one proposal,
/// and close it. Returns the handle and the proposal id.
async fn close_one(
    store: Arc<SledStore>,
    emitter: Arc<dyn EventEmitter>,
    backend: Arc<MemoryReceiptBackend>,
    choice: VoteChoice,
) -> (icn_governance_actor::GovernanceHandle, ProposalId) {
    let bundle = IdentityBundle::generate().expect("identity");
    let did = bundle.did().clone();
    let candidate = IdentityBundle::generate().expect("candidate").did().clone();
    let gossip = gossip_with_governance_topic(did.clone()).await;
    let handle = GovernanceActor::spawn(
        did.clone(),
        store,
        gossip,
        Arc::new(StaticMembershipResolver::new()),
        Some(emitter),
        None,
    )
    .await
    .expect("spawn");
    let manager = GovernanceManager::with_handle(
        Arc::new(handle.clone()) as Arc<dyn GovernanceOps + Send + Sync>
    );
    let domain = GovernanceDomainId("f1-ack-domain".to_string());
    manager
        .create_domain(
            domain.clone(),
            "F1 ack".to_string(),
            "cooperative_default".to_string(),
            GovernanceParams::new(50, 50, 3600),
            MembershipConfig::static_list(vec![did.clone()]),
        )
        .await
        .expect("create_domain");
    let id = manager
        .create_proposal(
            ProposalId("_ignored".to_string()),
            domain,
            did.clone(),
            "F1 ack".to_string(),
            "execution obligation acknowledgement".to_string(),
            ProposalPayload::Sdis {
                proposal: SdisProposal::AppointSteward {
                    candidate,
                    sponsors: vec![did.clone()],
                    region: "region-f1".to_string(),
                    bond_amount: 2_000,
                    term_length: 3600 * 24 * 30,
                },
            },
            ProposalScope::Local,
        )
        .await
        .expect("create_proposal");
    manager.open_proposal(id.clone(), 3600).await.expect("open");
    manager
        .cast_vote(id.clone(), did, choice, None)
        .await
        .expect("vote");
    handle.install_receipt_store(backend).await;
    handle.recover_incomplete_closes().await;
    handle
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await
        .expect("close");
    (handle, id)
}

fn close_intents(store: &Arc<SledStore>) -> usize {
    let state: Arc<dyn GovernanceStateStore> =
        Arc::new(SledGovernanceStateStore::new(store.clone()));
    state.list_close_intents().unwrap().len()
}

/// Fail-first: an emitter that cannot acknowledge must not let the close retire
/// its journal entry. Compiles against the pre-F1 API (only `emit`).
#[tokio::test(flavor = "current_thread")]
async fn accepted_close_keeps_journal_entry_without_acknowledgement() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(SledStore::open(tmp.path()).unwrap());
    let emitter = Arc::new(PlainEmitter::default());
    let (handle, _id) = close_one(
        store.clone(),
        emitter.clone(),
        Arc::new(MemoryReceiptBackend::new()),
        VoteChoice::For,
    )
    .await;
    assert_eq!(
        emitter.accepted.load(Ordering::SeqCst),
        1,
        "accepted was emitted"
    );
    assert_eq!(
        close_intents(&store),
        1,
        "F1: no subscriber acknowledged the execution obligation, so the close journal \
         entry must be kept as the decision's recovery handle"
    );
    handle.shutdown().await;
}

/// A rejected outcome carries no execution obligation: its entry is retired
/// without any acknowledgement.
#[tokio::test(flavor = "current_thread")]
async fn rejected_close_retires_journal_entry_without_acknowledgement() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(SledStore::open(tmp.path()).unwrap());
    let (handle, _id) = close_one(
        store.clone(),
        Arc::new(PlainEmitter::default()),
        Arc::new(MemoryReceiptBackend::new()),
        VoteChoice::Against,
    )
    .await;
    assert_eq!(close_intents(&store), 0);
    handle.shutdown().await;
}

/// An emitter that acknowledges every accepted event with a fixed result.
struct AckingEmitter {
    ack: icn_kernel_api::events::EmitAck,
    accepted: AtomicUsize,
}

impl AckingEmitter {
    fn new(ack: icn_kernel_api::events::EmitAck) -> Self {
        Self {
            ack,
            accepted: AtomicUsize::new(0),
        }
    }
}

#[async_trait::async_trait]
impl EventEmitter for AckingEmitter {
    async fn emit(&self, _event: SystemEvent) {}

    async fn emit_acknowledged(&self, event: SystemEvent) -> icn_kernel_api::events::EmitAck {
        if matches!(event, SystemEvent::ProposalAccepted { .. }) {
            self.accepted.fetch_add(1, Ordering::SeqCst);
        }
        self.ack.clone()
    }
}

/// A recorded obligation retires the entry (no regression for the normal path).
#[tokio::test(flavor = "current_thread")]
async fn accepted_close_retires_journal_entry_once_obligation_recorded() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(SledStore::open(tmp.path()).unwrap());
    let (handle, _id) = close_one(
        store.clone(),
        Arc::new(AckingEmitter::new(
            icn_kernel_api::events::EmitAck::Recorded,
        )),
        Arc::new(MemoryReceiptBackend::new()),
        VoteChoice::For,
    )
    .await;
    assert_eq!(close_intents(&store), 0);
    handle.shutdown().await;
}

/// A failed obligation keeps the entry; after a restart with a healthy execution
/// layer, close recovery re-emits the acceptance, the obligation is recorded and
/// the entry is retired. The decision stays accepted throughout.
#[tokio::test(flavor = "current_thread")]
async fn failed_obligation_keeps_entry_and_restart_recovers_it() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(SledStore::open(tmp.path()).unwrap());
    let backend = Arc::new(MemoryReceiptBackend::new());
    let (handle, id) = close_one(
        store.clone(),
        Arc::new(AckingEmitter::new(icn_kernel_api::events::EmitAck::Failed(
            "injected: execution store unavailable".to_string(),
        ))),
        backend.clone(),
        VoteChoice::For,
    )
    .await;
    assert_eq!(
        close_intents(&store),
        1,
        "failed obligation keeps the entry"
    );
    let state: Arc<dyn GovernanceStateStore> =
        Arc::new(SledGovernanceStateStore::new(store.clone()));
    assert!(
        matches!(
            state.get_proposal(&id).unwrap().unwrap().state,
            icn_governance::ProposalState::Accepted { .. }
        ),
        "the decision remains accepted"
    );
    handle.shutdown().await;

    // Restart over the same store with an execution layer that records.
    let healthy = Arc::new(AckingEmitter::new(
        icn_kernel_api::events::EmitAck::Recorded,
    ));
    let did = IdentityBundle::generate().expect("identity").did().clone();
    let gossip = gossip_with_governance_topic(did.clone()).await;
    let restarted = GovernanceActor::spawn(
        did,
        store.clone(),
        gossip,
        Arc::new(StaticMembershipResolver::new()),
        Some(healthy.clone() as Arc<dyn EventEmitter>),
        None,
    )
    .await
    .expect("respawn");
    restarted.install_receipt_store(backend).await;
    let report = restarted.recover_incomplete_closes().await;
    assert_eq!(
        healthy.accepted.load(Ordering::SeqCst),
        1,
        "replay re-emits"
    );
    assert!(report.residual.is_empty(), "{report:?}");
    assert_eq!(close_intents(&store), 0, "entry retired once recorded");
    restarted.shutdown().await;
}

/// An accepted payload that cannot be deserialized must never pass as a
/// completed (or no-op) execution: the subscription acknowledges `Failed`, so
/// the close keeps its journal entry. Other events carry no obligation.
#[test]
fn undeserializable_accepted_payload_acknowledges_failed() {
    use icn_kernel_api::events::SubscriberAck;
    let called = Arc::new(AtomicUsize::new(0));
    let called_in = called.clone();
    let subscription =
        icn_governance_actor::create_acknowledged_effect_subscription(move |_effects, _receipt| {
            called_in.fetch_add(1, Ordering::SeqCst);
            SubscriberAck::Recorded
        });
    let ack = subscription(SystemEvent::ProposalAccepted {
        proposal_id: "p-bad".to_string(),
        domain_id: "d".to_string(),
        payload: serde_json::json!({"not": "a proposal payload"}),
        decided_at: 1,
        canonical_payload_hash: None,
        governance_decision_hash: None,
    });
    assert!(matches!(ack, SubscriberAck::Failed(_)), "{ack:?}");
    assert_eq!(called.load(Ordering::SeqCst), 0, "nothing was dispatched");
    assert_eq!(
        subscription(SystemEvent::ProposalRejected {
            proposal_id: "p".to_string(),
            domain_id: "d".to_string(),
            decided_at: 1,
        }),
        SubscriberAck::NotApplicable
    );
}
