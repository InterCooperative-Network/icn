//! H1 (S35): an action item deliberately deleted after a governance close
//! materialized it must not be resurrected by a later replay of that close.
//!
//! Invariant: replaying an earlier operation must not undo a later authorized
//! state transition. With F1, an accepted close whose execution obligation is
//! not acknowledged keeps its write-ahead journal entry and is replayed on a
//! later startup; the replay re-runs action-item materialization, which creates
//! any deterministic item it does not find. These tests drive a real
//! `GovernanceActor` over sled with the production `SledActionItemStore`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use icn_gossip::{AccessControl, GossipActor, Topic};
use icn_governance::{
    sdis::SdisProposal, ActionItemFilter, ActionItemStoreBackend, GovernanceDomainId,
    GovernanceOps, GovernanceParams, MembershipConfig, ProposalId, ProposalPayload, ProposalScope,
    StaticMembershipResolver, VoteChoice,
};
use icn_governance_actor::{
    actor::GovernanceActor, dispatch_evidence::EffectDispatchEvidence,
    institutional_effect::InstitutionalEffectRecord, manager::GovernanceManager,
    receipt_backend::GovernanceReceiptBackend, GovernanceCommand, GovernanceStateStore,
    SledActionItemStore, SledGovernanceStateStore,
};
use icn_identity::IdentityBundle;
use icn_kernel_api::events::{EmitAck, EventEmitter, SystemEvent};
use icn_store::SledStore;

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

struct AckingEmitter {
    ack: EmitAck,
    accepted: AtomicUsize,
}

impl AckingEmitter {
    fn new(ack: EmitAck) -> Arc<Self> {
        Arc::new(Self {
            ack,
            accepted: AtomicUsize::new(0),
        })
    }
}

#[async_trait::async_trait]
impl EventEmitter for AckingEmitter {
    async fn emit(&self, _event: SystemEvent) {}
    async fn emit_acknowledged(&self, event: SystemEvent) -> EmitAck {
        if matches!(event, SystemEvent::ProposalAccepted { .. }) {
            self.accepted.fetch_add(1, Ordering::SeqCst);
        }
        self.ack.clone()
    }
}

async fn gossip(did: icn_identity::Did) -> Arc<tokio::sync::RwLock<GossipActor>> {
    let gossip = GossipActor::spawn(did, None);
    gossip.write().await.create_topic(Topic::new(
        "governance:proposal".to_string(),
        AccessControl::Public,
    ));
    gossip
}

struct Node {
    did: icn_identity::Did,
    store: Arc<SledStore>,
    items: Arc<SledActionItemStore>,
    backend: Arc<MemoryReceiptBackend>,
}

async fn spawn_actor(
    node: &Node,
    emitter: Arc<AckingEmitter>,
) -> icn_governance_actor::GovernanceHandle {
    let handle = GovernanceActor::spawn(
        node.did.clone(),
        node.store.clone(),
        gossip(node.did.clone()).await,
        Arc::new(StaticMembershipResolver::new()),
        Some(emitter as Arc<dyn EventEmitter>),
        None,
    )
    .await
    .expect("spawn")
    .with_action_item_store(node.items.clone());
    handle.install_receipt_store(node.backend.clone()).await;
    handle
}

fn domain() -> GovernanceDomainId {
    GovernanceDomainId("h1-domain".to_string())
}

/// Close one accepted proposal carrying one action item while the execution
/// obligation is NOT acknowledged, so the close keeps its journal entry.
async fn retained_close_with_one_item(node: &Node) -> ProposalId {
    let handle = spawn_actor(node, AckingEmitter::new(EmitAck::Failed("injected".into()))).await;
    handle.recover_incomplete_closes().await;
    let manager = GovernanceManager::with_handle(
        Arc::new(handle.clone()) as Arc<dyn GovernanceOps + Send + Sync>
    );
    manager
        .create_domain(
            domain(),
            "H1".to_string(),
            "cooperative_default".to_string(),
            GovernanceParams::new(50, 50, 3600),
            MembershipConfig::static_list(vec![node.did.clone()]),
        )
        .await
        .expect("create_domain");
    let candidate = IdentityBundle::generate().unwrap().did().clone();
    let id = manager
        .create_proposal_with_actions(
            ProposalId("_ignored".to_string()),
            domain(),
            node.did.clone(),
            "H1".to_string(),
            "".to_string(),
            ProposalPayload::Sdis {
                proposal: SdisProposal::AppointSteward {
                    candidate,
                    sponsors: vec![node.did.clone()],
                    region: "region-h1".to_string(),
                    bond_amount: 1_000,
                    term_length: 3600 * 24 * 30,
                },
            },
            ProposalScope::Local,
            vec![icn_governance::ActionItemSpec {
                title: "derived follow-up".to_string(),
                description: None,
                assignee: None,
                due_offset_seconds: None,
                priority: Default::default(),
                tags: vec![],
            }],
        )
        .await
        .expect("create_proposal_with_actions");
    manager.open_proposal(id.clone(), 3600).await.expect("open");
    manager
        .cast_vote(id.clone(), node.did.clone(), VoteChoice::For, None)
        .await
        .expect("vote");
    handle
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await
        .expect("close");
    assert_eq!(
        intents(node),
        1,
        "unacknowledged close keeps its journal entry"
    );
    handle.shutdown().await;
    id
}

fn intents(node: &Node) -> usize {
    let state: Arc<dyn GovernanceStateStore> =
        Arc::new(SledGovernanceStateStore::new(node.store.clone()));
    state.list_close_intents().unwrap().len()
}

fn items(node: &Node) -> usize {
    node.items
        .list(&domain(), &ActionItemFilter::default())
        .unwrap()
        .len()
}

fn new_node(dir: &std::path::Path) -> Node {
    Node {
        did: IdentityBundle::generate().unwrap().did().clone(),
        store: Arc::new(SledStore::open(dir.join("gov")).unwrap()),
        items: Arc::new(SledActionItemStore::new(Arc::new(
            sled::open(dir.join("items")).unwrap(),
        ))),
        backend: Arc::new(MemoryReceiptBackend::new()),
    }
}

/// Fail-first: delete the materialized item, then replay the retained close
/// (once still unacknowledged, once healthy). The deleted item must stay deleted.
#[tokio::test(flavor = "current_thread")]
async fn deleted_action_item_is_not_resurrected_by_close_replay() {
    let tmp = tempfile::tempdir().unwrap();
    let node = new_node(tmp.path());
    let _id = retained_close_with_one_item(&node).await;
    let listed = node
        .items
        .list(&domain(), &ActionItemFilter::default())
        .unwrap();
    assert_eq!(listed.len(), 1, "the close materialized the item");
    assert!(
        node.items.delete(&domain(), &listed[0].id).unwrap(),
        "authorized delete"
    );
    assert_eq!(items(&node), 0);

    // Replay while the obligation is still unacknowledged: entry kept, item stays deleted.
    let h = spawn_actor(&node, AckingEmitter::new(EmitAck::Failed("still".into()))).await;
    h.recover_incomplete_closes().await;
    assert_eq!(intents(&node), 1);
    assert_eq!(
        items(&node),
        0,
        "H1: replaying the close resurrected an action item that was deliberately deleted"
    );
    h.shutdown().await;

    // Healthy replay retires the entry; the item still stays deleted.
    let healthy = AckingEmitter::new(EmitAck::Recorded);
    let h = spawn_actor(&node, healthy.clone()).await;
    let report = h.recover_incomplete_closes().await;
    assert!(report.residual.is_empty(), "{report:?}");
    assert_eq!(
        healthy.accepted.load(Ordering::SeqCst),
        1,
        "replay re-emitted the acceptance"
    );
    assert_eq!(intents(&node), 0, "entry retired");
    assert_eq!(
        items(&node),
        0,
        "H1: deleted item resurrected by the final replay"
    );
    h.shutdown().await;
}

fn derived_item(domain: &GovernanceDomainId, id: uuid::Uuid) -> icn_governance::ActionItem {
    let mut item = icn_governance::ActionItem::new(
        domain.clone(),
        "derived".to_string(),
        IdentityBundle::generate().unwrap().did().clone(),
        1,
    );
    item.id = icn_governance::ActionItemId::from_uuid(id);
    item
}

/// The tombstone is durable: it survives closing and reopening the store, and a
/// replay after the restart still does not recreate the item.
#[tokio::test(flavor = "current_thread")]
async fn tombstone_survives_restart() {
    use icn_governance::DerivedItemCreate;
    let tmp = tempfile::tempdir().unwrap();
    let id = uuid::Uuid::from_u128(0x41);
    {
        let store =
            SledActionItemStore::new(Arc::new(sled::open(tmp.path().join("items")).unwrap()));
        let item = derived_item(&domain(), id);
        assert_eq!(
            store.create_derived_if_absent(&item).unwrap(),
            DerivedItemCreate::Created
        );
        assert!(store.delete(&domain(), &item.id).unwrap());
        store.flush().unwrap();
    }
    let reopened =
        SledActionItemStore::new(Arc::new(sled::open(tmp.path().join("items")).unwrap()));
    assert_eq!(
        reopened
            .create_derived_if_absent(&derived_item(&domain(), id))
            .unwrap(),
        DerivedItemCreate::Deleted,
        "the deletion survived the restart"
    );
    assert_eq!(
        reopened
            .list(&domain(), &ActionItemFilter::default())
            .unwrap()
            .len(),
        0
    );
}

/// A tombstone binds only to the deleted id: a distinct item in the same domain
/// and the derived items of another decision are created normally, and an item
/// that was never deleted is not affected.
#[tokio::test(flavor = "current_thread")]
async fn tombstone_does_not_affect_distinct_items() {
    use icn_governance::DerivedItemCreate;
    let tmp = tempfile::tempdir().unwrap();
    let store = SledActionItemStore::new(Arc::new(sled::open(tmp.path().join("items")).unwrap()));
    let deleted = derived_item(&domain(), uuid::Uuid::from_u128(1));
    store.create_derived_if_absent(&deleted).unwrap();
    assert!(store.delete(&domain(), &deleted.id).unwrap());

    let distinct = derived_item(&domain(), uuid::Uuid::from_u128(2));
    assert_eq!(
        store.create_derived_if_absent(&distinct).unwrap(),
        DerivedItemCreate::Created
    );
    assert_eq!(
        store.create_derived_if_absent(&distinct).unwrap(),
        DerivedItemCreate::AlreadyExists,
        "an existing item is left untouched"
    );
    let other_domain = GovernanceDomainId("h1-other".to_string());
    let same_uuid_elsewhere = derived_item(&other_domain, uuid::Uuid::from_u128(1));
    assert_eq!(
        store
            .create_derived_if_absent(&same_uuid_elsewhere)
            .unwrap(),
        DerivedItemCreate::Created,
        "the tombstone is scoped to its (domain, id)"
    );
    // A delete of an item that never existed records nothing.
    assert!(!store
        .delete(
            &domain(),
            &derived_item(&domain(), uuid::Uuid::from_u128(3)).id
        )
        .unwrap());
    assert_eq!(
        store
            .create_derived_if_absent(&derived_item(&domain(), uuid::Uuid::from_u128(3)))
            .unwrap(),
        DerivedItemCreate::Created
    );
    // Tombstones never appear in item listings.
    assert_eq!(
        store
            .list(&domain(), &ActionItemFilter::default())
            .unwrap()
            .len(),
        2
    );
}

/// delete_all tombstones every item it removes.
#[tokio::test(flavor = "current_thread")]
async fn delete_all_tombstones_every_removed_item() {
    use icn_governance::DerivedItemCreate;
    let tmp = tempfile::tempdir().unwrap();
    let store = SledActionItemStore::new(Arc::new(sled::open(tmp.path().join("items")).unwrap()));
    for n in 10..13u128 {
        store
            .create_derived_if_absent(&derived_item(&domain(), uuid::Uuid::from_u128(n)))
            .unwrap();
    }
    assert_eq!(store.delete_all(&domain()).unwrap(), 3);
    for n in 10..13u128 {
        assert_eq!(
            store
                .create_derived_if_absent(&derived_item(&domain(), uuid::Uuid::from_u128(n)))
                .unwrap(),
            DerivedItemCreate::Deleted
        );
    }
}

/// Concurrent delete and derived create of the same existing item: whatever
/// the interleaving, once the delete has removed the item it stays removed.
#[test]
fn concurrent_delete_and_derived_create_never_resurrect() {
    use icn_governance::DerivedItemCreate;
    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(SledActionItemStore::new(Arc::new(
        sled::open(tmp.path().join("items")).unwrap(),
    )));
    for n in 0..200u128 {
        let id = uuid::Uuid::from_u128(1_000 + n);
        assert_eq!(
            store
                .create_derived_if_absent(&derived_item(&domain(), id))
                .unwrap(),
            DerivedItemCreate::Created
        );
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let (s1, b1) = (store.clone(), barrier.clone());
        let deleter = std::thread::spawn(move || {
            b1.wait();
            s1.delete(&domain(), &icn_governance::ActionItemId::from_uuid(id))
                .unwrap()
        });
        let (s2, b2) = (store.clone(), barrier.clone());
        let creator = std::thread::spawn(move || {
            b2.wait();
            s2.create_derived_if_absent(&derived_item(&domain(), id))
                .unwrap()
        });
        let deleted = deleter.join().unwrap();
        let created = creator.join().unwrap();
        assert!(deleted, "the item existed, so the delete removed it");
        assert_ne!(
            created,
            DerivedItemCreate::Created,
            "never a second creation"
        );
        assert!(
            store
                .get(&domain(), &icn_governance::ActionItemId::from_uuid(id))
                .unwrap()
                .is_none(),
            "iteration {n}: a deleted item was resurrected"
        );
    }
}

/// A store that cannot establish deletion state (the trait default) fails
/// closed: materialization is a durable-obligation failure, so the close keeps
/// its journal entry instead of recreating anything.
#[tokio::test(flavor = "current_thread")]
async fn store_without_deletion_state_fails_closed() {
    struct NoTombstones(icn_governance::InMemoryActionItemStore);
    impl ActionItemStoreBackend for NoTombstones {
        fn save(&self, i: &icn_governance::ActionItem) -> icn_governance::Result<()> {
            self.0.save(i)
        }
        fn get(
            &self,
            d: &GovernanceDomainId,
            id: &icn_governance::ActionItemId,
        ) -> icn_governance::Result<Option<icn_governance::ActionItem>> {
            self.0.get(d, id)
        }
        fn list(
            &self,
            d: &GovernanceDomainId,
            f: &ActionItemFilter,
        ) -> icn_governance::Result<Vec<icn_governance::ActionItem>> {
            self.0.list(d, f)
        }
        fn delete(
            &self,
            d: &GovernanceDomainId,
            id: &icn_governance::ActionItemId,
        ) -> icn_governance::Result<bool> {
            self.0.delete(d, id)
        }
        fn count(
            &self,
            d: &GovernanceDomainId,
            f: &ActionItemFilter,
        ) -> icn_governance::Result<usize> {
            self.0.count(d, f)
        }
        fn delete_all(&self, d: &GovernanceDomainId) -> icn_governance::Result<usize> {
            self.0.delete_all(d)
        }
    }
    let store = NoTombstones(icn_governance::InMemoryActionItemStore::new());
    assert!(store
        .create_derived_if_absent(&derived_item(&domain(), uuid::Uuid::from_u128(7)))
        .is_err());
}

/// The in-memory store (tests and dev) has the same deletion semantics.
#[test]
fn in_memory_store_honours_tombstones() {
    use icn_governance::DerivedItemCreate;
    let store = icn_governance::InMemoryActionItemStore::new();
    let item = derived_item(&domain(), uuid::Uuid::from_u128(0x77));
    assert_eq!(
        store.create_derived_if_absent(&item).unwrap(),
        DerivedItemCreate::Created
    );
    assert_eq!(
        store.create_derived_if_absent(&item).unwrap(),
        DerivedItemCreate::AlreadyExists
    );
    assert!(store.delete(&domain(), &item.id).unwrap());
    assert_eq!(
        store.create_derived_if_absent(&item).unwrap(),
        DerivedItemCreate::Deleted
    );
    let other = derived_item(&domain(), uuid::Uuid::from_u128(0x78));
    store.create_derived_if_absent(&other).unwrap();
    assert_eq!(store.delete_all(&domain()).unwrap(), 1);
    assert_eq!(
        store.create_derived_if_absent(&other).unwrap(),
        DerivedItemCreate::Deleted
    );
}
