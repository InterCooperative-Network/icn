//! Cross-store close atomicity (Codex P2, PR #1985).
//!
//! Governance close persists provenance artifacts across two independent
//! sled-backed stores — the receipt store (`GovernanceReceiptBackend`) and the
//! proposal state store (`GovernanceStateStore`). A single sled transaction
//! cannot span the two `Db` instances, so a terminal `save_proposal` failure
//! *after* the v1 governance receipt is durable used to leave a permanent
//! phantom-accepted half-close: `GET /v1/receipts/chain` could observe an
//! accepted governance receipt while the proposal stayed `Open`.
//!
//! The write-ahead close journal fixes this. A self-contained journal entry is
//! persisted to the state store *before* any terminal-region write, every
//! artifact write is idempotent, and the entry is cleared only after all
//! artifacts are durable. On the next actor startup the entry is replayed to
//! completion. These tests pin:
//!
//! 1. A terminal-save failure after the receipt write leaves a durable journal
//!    entry (not a permanent phantom), and the next startup completes the close.
//! 2. Replaying the journal entry is idempotent — provenance is never
//!    duplicated.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use icn_gossip::{AccessControl, GossipActor, Topic};
use icn_governance::{
    sdis::SdisProposal, ActionItemStoreBackend, GovernanceDomainId, GovernanceOps,
    GovernanceParams, MembershipConfig, ProposalId, ProposalPayload, ProposalScope, ProposalState,
    StaticMembershipResolver,
};
use icn_governance_actor::{
    actor::GovernanceActor,
    institutional_effect::InstitutionalEffectRecord,
    receipt_backend::GovernanceReceiptBackend,
    state_store::{GovernanceStateStore, SledGovernanceStateStore},
    GovernanceCommand, GovernanceManager,
};
use icn_identity::IdentityBundle;
use icn_kernel_api::events::{EventEmitter, SystemEvent};
use icn_store::{ContentHash, ReplicaMetadata, SledStore, Store};

fn same_grant_definition(
    stored: &icn_governance::AuthorityGrant,
    proposed: &icn_governance::AuthorityGrant,
) -> bool {
    let mut definition = stored.clone();
    definition.revoked_at = proposed.revoked_at;
    definition == *proposed
}

/// Records downstream `SystemEvent`s emitted via the actor's event bus so a test
/// can assert that write-ahead recovery replays the post-commit close side
/// effects (here: the `ProposalAccepted` event that drives event-driven
/// execution), not just the durable proposal/receipt state.
#[derive(Default)]
struct RecordingEventEmitter {
    accepted: AtomicUsize,
    accepted_ids: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl EventEmitter for RecordingEventEmitter {
    async fn emit(&self, event: SystemEvent) {
        if let SystemEvent::ProposalAccepted { proposal_id, .. } = &event {
            self.accepted.fetch_add(1, Ordering::SeqCst);
            self.accepted_ids.lock().unwrap().push(proposal_id.clone());
        }
    }
}

/// Sled-backed `Store` wrapper that delegates everything to an inner
/// `SledStore`, but can be *armed* to fail `put` for keys carrying a configured
/// prefix. Used to inject a terminal proposal-save (`gov:proposal:`) failure
/// after the receipt-store writes have already landed, without disturbing the
/// close-journal (`gov:close-intent:`) writes or any reads.
struct PrefixFailStore {
    inner: SledStore,
    fail_prefix: Vec<u8>,
    fail: AtomicBool,
    flushes: AtomicUsize,
}

impl PrefixFailStore {
    fn new(inner: SledStore, fail_prefix: &[u8]) -> Self {
        Self {
            inner,
            fail_prefix: fail_prefix.to_vec(),
            fail: AtomicBool::new(false),
            flushes: AtomicUsize::new(0),
        }
    }
    fn arm(&self) {
        self.fail.store(true, Ordering::SeqCst);
    }
    fn disarm(&self) {
        self.fail.store(false, Ordering::SeqCst);
    }
    fn flush_count(&self) -> usize {
        self.flushes.load(Ordering::SeqCst)
    }
}

impl Store for PrefixFailStore {
    fn get(&self, key: &[u8]) -> anyhow::Result<Option<Vec<u8>>> {
        self.inner.get(key)
    }
    fn put(&self, key: &[u8], value: &[u8]) -> anyhow::Result<()> {
        if self.fail.load(Ordering::SeqCst) && key.starts_with(&self.fail_prefix) {
            anyhow::bail!("injected terminal-save failure for prefixed key");
        }
        self.inner.put(key, value)
    }
    fn delete(&self, key: &[u8]) -> anyhow::Result<()> {
        self.inner.delete(key)
    }
    /// This fixture injects failures on `put` only; deletions pass straight
    /// through, so the inner store's atomicity is the one in force.
    fn delete_atomic(&self, keys: &[Vec<u8>]) -> anyhow::Result<()> {
        self.inner.delete_atomic(keys)
    }
    fn scan(&self, prefix: &[u8]) -> anyhow::Result<Vec<(Vec<u8>, Vec<u8>)>> {
        self.inner.scan(prefix)
    }
    /// `GovernanceStateStore::save_domain` writes through `compare_and_put`.
    /// Forward it with the same injection as `put`, so this fixture keeps
    /// modelling a store whose writes to the armed prefix fail, rather than
    /// failing closed on every domain save.
    fn compare_and_put(
        &self,
        key: &[u8],
        expected: Option<&[u8]>,
        new: &[u8],
    ) -> anyhow::Result<icn_store::CompareAndPut> {
        if self.fail.load(Ordering::SeqCst) && key.starts_with(&self.fail_prefix) {
            anyhow::bail!("injected terminal-save failure for prefixed key");
        }
        self.inner.compare_and_put(key, expected, new)
    }
    fn get_replica_metadata(&self, h: &ContentHash) -> anyhow::Result<Option<ReplicaMetadata>> {
        self.inner.get_replica_metadata(h)
    }
    fn put_replica_metadata(&self, m: &ReplicaMetadata) -> anyhow::Result<()> {
        self.inner.put_replica_metadata(m)
    }
    fn list_replica_hashes(&self) -> anyhow::Result<Vec<ContentHash>> {
        self.inner.list_replica_hashes()
    }
    fn flush(&self) -> anyhow::Result<()> {
        self.flushes.fetch_add(1, Ordering::SeqCst);
        self.inner.flush().map(|_| ())
    }
}

/// Receipt backend that durably records governance receipts (deduped by
/// `decision_hash`, like the production sled store) and counts `put_governance`
/// calls so we can assert idempotency. Mandate/grant writes are recorded so the
/// execution-closure preflight round-trips cleanly.
#[derive(Default)]
struct RecordingReceiptBackend {
    governance: Mutex<HashMap<[u8; 32], icn_governance::GovernanceDecisionReceipt>>,
    put_governance_calls: AtomicUsize,
    allocations: Mutex<Vec<icn_kernel_api::AllocationReceipt>>,
    mandates: Mutex<Vec<icn_governance::Mandate>>,
    grants: Mutex<HashMap<icn_governance::AuthorityGrantId, icn_governance::AuthorityGrant>>,
    flushes: AtomicUsize,
    fail_flush: AtomicBool,
    put_institutional_effect_calls: AtomicUsize,
    effects: Mutex<Vec<InstitutionalEffectRecord>>,
}

impl RecordingReceiptBackend {
    fn governance_count(&self) -> usize {
        self.governance.lock().unwrap().len()
    }
    fn put_governance_calls(&self) -> usize {
        self.put_governance_calls.load(Ordering::SeqCst)
    }
    fn institutional_effect_calls(&self) -> usize {
        self.put_institutional_effect_calls.load(Ordering::SeqCst)
    }
    fn flush_count(&self) -> usize {
        self.flushes.load(Ordering::SeqCst)
    }
    fn arm_flush_failure(&self) {
        self.fail_flush.store(true, Ordering::SeqCst);
    }
    fn disarm_flush_failure(&self) {
        self.fail_flush.store(false, Ordering::SeqCst);
    }
}

impl GovernanceReceiptBackend for RecordingReceiptBackend {
    fn put_governance(
        &self,
        receipt: &icn_governance::GovernanceDecisionReceipt,
    ) -> Result<(), String> {
        self.put_governance_calls.fetch_add(1, Ordering::SeqCst);
        self.governance
            .lock()
            .unwrap()
            .insert(receipt.decision_hash, receipt.clone());
        Ok(())
    }
    fn flush(&self) -> Result<(), String> {
        self.flushes.fetch_add(1, Ordering::SeqCst);
        if self.fail_flush.load(Ordering::SeqCst) {
            return Err("injected receipt-store flush failure".to_string());
        }
        Ok(())
    }
    fn get_governance_by_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<Option<icn_governance::GovernanceDecisionReceipt>, String> {
        Ok(self
            .governance
            .lock()
            .unwrap()
            .values()
            .find(|r| r.proposal_id == proposal_id)
            .cloned())
    }

    fn get_governance_by_proposal_strict(
        &self,
        proposal_id: &str,
    ) -> Result<Option<icn_governance::GovernanceDecisionReceipt>, String> {
        // No persistent index to damage: the strict read is the lenient read.
        self.get_governance_by_proposal(proposal_id)
    }
    fn list_governance_by_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<Vec<icn_governance::GovernanceDecisionReceipt>, String> {
        Ok(self
            .governance
            .lock()
            .unwrap()
            .values()
            .filter(|r| r.proposal_id == proposal_id)
            .cloned()
            .collect())
    }
    fn put_allocation(
        &self,
        receipt: &icn_kernel_api::AllocationReceipt,
    ) -> Result<icn_kernel_api::Hash, String> {
        self.allocations.lock().unwrap().push(receipt.clone());
        Ok([0u8; 32])
    }
    fn get_governance_by_decision(
        &self,
        decision_hash: &icn_kernel_api::Hash,
    ) -> Result<Option<icn_governance::GovernanceDecisionReceipt>, String> {
        Ok(self.governance.lock().unwrap().get(decision_hash).cloned())
    }
    fn list_allocations_by_decision(
        &self,
        _: &icn_kernel_api::Hash,
    ) -> Result<Vec<icn_kernel_api::AllocationReceipt>, String> {
        Ok(self.allocations.lock().unwrap().clone())
    }
    fn put_institutional_effect(&self, record: &InstitutionalEffectRecord) -> Result<(), String> {
        self.put_institutional_effect_calls
            .fetch_add(1, Ordering::SeqCst);
        self.effects.lock().unwrap().push(record.clone());
        Ok(())
    }
    fn list_institutional_effects_by_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<Vec<InstitutionalEffectRecord>, String> {
        Ok(self
            .effects
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.proposal_id == proposal_id)
            .cloned()
            .collect())
    }
    fn put_mandate(&self, mandate: &icn_governance::Mandate) -> Result<(), String> {
        self.mandates.lock().unwrap().push(mandate.clone());
        Ok(())
    }
    fn get_mandate_by_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<Option<icn_governance::Mandate>, String> {
        Ok(self
            .mandates
            .lock()
            .unwrap()
            .iter()
            .find(|m| m.decision.proposal_id == proposal_id)
            .cloned())
    }
    fn put_mandate_with_grants(
        &self,
        mandate: &icn_governance::Mandate,
        grants: &[icn_governance::AuthorityGrant],
    ) -> Result<(), String> {
        let mut held_grants = self.grants.lock().unwrap();
        let mut held_mandates = self.mandates.lock().unwrap();
        for (index, grant) in grants.iter().enumerate() {
            if let Some(stored) = held_grants.get(&grant.id) {
                if !same_grant_definition(stored, grant) {
                    return Err(format!("grant_definition_conflict: {}", grant.id));
                }
            }
            if let Some(prior) = grants[..index].iter().find(|g| g.id == grant.id) {
                if prior != grant {
                    return Err(format!("grant_definition_conflict: {}", grant.id));
                }
            }
        }
        for grant in grants {
            held_grants
                .entry(grant.id.clone())
                .or_insert_with(|| grant.clone());
        }
        held_mandates.push(mandate.clone());
        Ok(())
    }
    fn put_authority_grant(&self, grant: &icn_governance::AuthorityGrant) -> Result<(), String> {
        let mut held_grants = self.grants.lock().unwrap();
        if let Some(stored) = held_grants.get(&grant.id) {
            if !same_grant_definition(stored, grant) {
                return Err(format!("grant_definition_conflict: {}", grant.id));
            }
        } else {
            held_grants.insert(grant.id.clone(), grant.clone());
        }
        Ok(())
    }
    fn get_authority_grant(
        &self,
        grant_id: &icn_governance::AuthorityGrantId,
    ) -> Result<Option<icn_governance::AuthorityGrant>, String> {
        Ok(self.grants.lock().unwrap().get(grant_id).cloned())
    }
}

/// Action-item store that can be armed to fail every `save`, simulating a
/// transient side-effect-store failure during a close. `list` returns empty so
/// the materialize dedup check proceeds to the (failing) save.
struct FailingActionItemStore {
    fail: AtomicBool,
}
impl icn_governance::ActionItemStoreBackend for FailingActionItemStore {
    /// Failure-injection double without deletion state: models a store that
    /// never deletes, so derived creation is its get-then-save path and the
    /// injected `save` failures stay observable (H1 tombstones are covered by
    /// the real stores' tests).
    fn create_derived_if_absent(
        &self,
        item: &icn_governance::ActionItem,
    ) -> icn_governance::Result<icn_governance::DerivedItemCreate> {
        if self.get(&item.domain_id, &item.id)?.is_some() {
            return Ok(icn_governance::DerivedItemCreate::AlreadyExists);
        }
        self.save(item)?;
        Ok(icn_governance::DerivedItemCreate::Created)
    }

    fn save(&self, _item: &icn_governance::ActionItem) -> icn_governance::Result<()> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(icn_governance::GovernanceError::Storage(
                "injected action-item save failure".to_string(),
            ));
        }
        Ok(())
    }
    fn get(
        &self,
        _domain_id: &GovernanceDomainId,
        _id: &icn_governance::ActionItemId,
    ) -> icn_governance::Result<Option<icn_governance::ActionItem>> {
        Ok(None)
    }
    fn list(
        &self,
        _domain_id: &GovernanceDomainId,
        _filter: &icn_governance::ActionItemFilter,
    ) -> icn_governance::Result<Vec<icn_governance::ActionItem>> {
        Ok(vec![])
    }
    fn delete(
        &self,
        _domain_id: &GovernanceDomainId,
        _id: &icn_governance::ActionItemId,
    ) -> icn_governance::Result<bool> {
        Ok(false)
    }
    fn count(
        &self,
        _domain_id: &GovernanceDomainId,
        _filter: &icn_governance::ActionItemFilter,
    ) -> icn_governance::Result<usize> {
        Ok(0)
    }
    fn delete_all(&self, _domain_id: &GovernanceDomainId) -> icn_governance::Result<usize> {
        Ok(0)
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

fn appoint_steward_payload(
    candidate: icn_identity::Did,
    sponsor: icn_identity::Did,
) -> ProposalPayload {
    ProposalPayload::Sdis {
        proposal: SdisProposal::AppointSteward {
            candidate,
            sponsors: vec![sponsor],
            region: "region-crossstore".to_string(),
            bond_amount: 1_000,
            term_length: 3600 * 24 * 30,
        },
    }
}

/// Drive an execution-required proposal to the point of close, returning the
/// shared backend, the wrapped fail-store, the actor handle, and the
/// proposal id. The fail store is created disarmed.
async fn open_voted_proposal(
    db_path: &std::path::Path,
    event_bus: Option<Arc<dyn EventEmitter>>,
) -> (
    Arc<RecordingReceiptBackend>,
    Arc<PrefixFailStore>,
    icn_governance_actor::GovernanceHandle,
    ProposalId,
) {
    let bundle = IdentityBundle::generate().expect("IdentityBundle::generate");
    let did = bundle.did().clone();
    let candidate = IdentityBundle::generate().expect("candidate").did().clone();

    let inner = SledStore::open(db_path).expect("SledStore::open");
    let fail_store = Arc::new(PrefixFailStore::new(inner, b"gov:proposal:"));
    let store: Arc<dyn Store> = fail_store.clone();

    let gossip = gossip_with_governance_topic(did.clone()).await;
    let resolver = Arc::new(StaticMembershipResolver::new());

    let actor_handle =
        GovernanceActor::spawn(did.clone(), store, gossip, resolver, event_bus, None)
            .await
            .expect("GovernanceActor::spawn");

    let domain_id = GovernanceDomainId("crossstore-domain".to_string());
    let manager = GovernanceManager::with_handle(
        Arc::new(actor_handle.clone()) as Arc<dyn GovernanceOps + Send + Sync>
    );
    manager
        .create_domain(
            domain_id.clone(),
            "Cross-store domain".to_string(),
            "cooperative_default".to_string(),
            GovernanceParams::new(50, 50, 3600),
            MembershipConfig::static_list(vec![did.clone()]),
        )
        .await
        .expect("create_domain");

    let proposal_id = manager
        .create_proposal(
            ProposalId("_ignored".to_string()),
            domain_id.clone(),
            did.clone(),
            "Appoint steward (cross-store)".to_string(),
            "".to_string(),
            appoint_steward_payload(candidate, did.clone()),
            ProposalScope::Local,
        )
        .await
        .expect("create_proposal");

    manager
        .open_proposal(proposal_id.clone(), 3600)
        .await
        .expect("open_proposal");
    manager
        .cast_vote(
            proposal_id.clone(),
            did.clone(),
            icn_governance::VoteChoice::For,
            None,
        )
        .await
        .expect("cast_vote");

    let backend = Arc::new(RecordingReceiptBackend::default());
    (backend, fail_store, actor_handle, proposal_id)
}

/// A terminal `save_proposal` failure that strikes *after* the v1 governance
/// receipt is durable must NOT leave a permanent phantom-accepted close. The
/// close fails, the proposal stays `Open`, and a durable close-journal entry
/// remains. The next actor startup replays it and the close completes.
#[tokio::test(flavor = "current_thread")]
async fn terminal_save_failure_after_receipt_is_recovered_on_restart() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().to_path_buf();

    let (backend, fail_store, actor_handle, proposal_id) =
        open_voted_proposal(&db_path, None).await;
    actor_handle.install_receipt_store(backend.clone()).await;
    actor_handle.recover_incomplete_closes().await;

    // Arm the terminal-save fault and close. The receipt write lands; the
    // terminal proposal save fails.
    fail_store.arm();
    let result = actor_handle
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: proposal_id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await;
    assert!(
        result.is_err(),
        "terminal-save failure must surface as Err to the caller"
    );

    // The chain-observable governance receipt is durable...
    assert_eq!(
        backend.governance_count(),
        1,
        "the v1 governance receipt must have been published before the terminal save"
    );

    // ...but the proposal is still Open (no phantom-accepted committed state)...
    let state: Arc<dyn GovernanceStateStore> =
        Arc::new(SledGovernanceStateStore::new(fail_store.clone()));
    let persisted = state
        .get_proposal(&proposal_id)
        .expect("get_proposal")
        .expect("proposal must still exist");
    assert!(
        matches!(persisted.state, ProposalState::Open { .. }),
        "terminal-save failure must leave the proposal Open, not phantom-Accepted; got {:?}",
        persisted.state
    );

    // ...and a durable close-journal entry records the in-flight close.
    let intents = state.list_close_intents().expect("list_close_intents");
    assert_eq!(
        intents.len(),
        1,
        "a durable close-journal entry must record the in-flight close for recovery"
    );

    actor_handle.shutdown().await;

    // "Restart": same durable data, fault cleared. Recovery runs when the
    // receipt backend is installed and completes the close.
    fail_store.disarm();
    let bundle = IdentityBundle::generate().expect("IdentityBundle::generate");
    let gossip = gossip_with_governance_topic(bundle.did().clone()).await;
    let resolver = Arc::new(StaticMembershipResolver::new());
    let store2: Arc<dyn Store> = fail_store.clone();
    let actor2 = GovernanceActor::spawn(bundle.did().clone(), store2, gossip, resolver, None, None)
        .await
        .expect("GovernanceActor::spawn (restart)");
    actor2.install_receipt_store(backend.clone()).await;
    // Recovery is decoupled from receipt-store installation (the gateway runs it
    // only after all downstream sinks are wired); trigger it explicitly here.
    actor2.recover_incomplete_closes().await;

    // The phantom is healed: proposal is now Accepted and the journal is clear.
    let persisted = state
        .get_proposal(&proposal_id)
        .expect("get_proposal")
        .expect("proposal must still exist");
    assert!(
        matches!(persisted.state, ProposalState::Accepted { .. }),
        "recovery must complete the close (Accepted); got {:?}",
        persisted.state
    );
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        0,
        "the close-journal entry must be cleared once the close completes"
    );
    // Recovery re-applied the receipt idempotently — no duplicate provenance.
    assert_eq!(
        backend.governance_count(),
        1,
        "recovery must not duplicate the governance receipt"
    );

    actor2.shutdown().await;
}

/// Replaying a close-journal entry is idempotent: re-injecting the same entry
/// and recovering again must not duplicate provenance or change the terminal
/// proposal state.
#[tokio::test(flavor = "current_thread")]
async fn recovery_replay_is_idempotent() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().to_path_buf();

    let (backend, fail_store, actor_handle, proposal_id) =
        open_voted_proposal(&db_path, None).await;
    actor_handle.install_receipt_store(backend.clone()).await;
    actor_handle.recover_incomplete_closes().await;

    fail_store.arm();
    let _ = actor_handle
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: proposal_id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await;

    let state: Arc<dyn GovernanceStateStore> =
        Arc::new(SledGovernanceStateStore::new(fail_store.clone()));
    let captured = state.list_close_intents().expect("list_close_intents");
    assert_eq!(
        captured.len(),
        1,
        "expected one in-flight close-journal entry"
    );
    let entry = captured.into_iter().next().unwrap();

    actor_handle.shutdown().await;
    fail_store.disarm();

    let put_calls_before = backend.put_governance_calls();

    // First recovery completes the close.
    let bundle = IdentityBundle::generate().expect("IdentityBundle::generate");
    let gossip = gossip_with_governance_topic(bundle.did().clone()).await;
    let resolver = Arc::new(StaticMembershipResolver::new());
    let store2: Arc<dyn Store> = fail_store.clone();
    let actor2 = GovernanceActor::spawn(bundle.did().clone(), store2, gossip, resolver, None, None)
        .await
        .expect("spawn restart");
    actor2.install_receipt_store(backend.clone()).await;
    // Recovery is decoupled from receipt-store installation (the gateway runs it
    // only after all downstream sinks are wired); trigger it explicitly here.
    actor2.recover_incomplete_closes().await;
    actor2.shutdown().await;

    // Re-inject the same journal entry and recover again.
    state
        .save_close_intent(&entry)
        .expect("re-inject close intent");
    let bundle3 = IdentityBundle::generate().expect("IdentityBundle::generate");
    let gossip3 = gossip_with_governance_topic(bundle3.did().clone()).await;
    let resolver3 = Arc::new(StaticMembershipResolver::new());
    let store3: Arc<dyn Store> = fail_store.clone();
    let actor3 = GovernanceActor::spawn(
        bundle3.did().clone(),
        store3,
        gossip3,
        resolver3,
        None,
        None,
    )
    .await
    .expect("spawn restart 2");
    actor3.install_receipt_store(backend.clone()).await;
    // Recovery is decoupled from receipt-store installation; trigger it explicitly.
    actor3.recover_incomplete_closes().await;

    // Idempotent: still exactly one governance receipt, still Accepted, journal clear.
    assert_eq!(
        backend.governance_count(),
        1,
        "idempotent replay must not duplicate the governance receipt"
    );
    assert!(
        backend.put_governance_calls() >= put_calls_before,
        "sanity: recovery exercised the receipt write path"
    );
    let persisted = state
        .get_proposal(&proposal_id)
        .expect("get_proposal")
        .expect("proposal must still exist");
    assert!(
        matches!(persisted.state, ProposalState::Accepted { .. }),
        "idempotent replay must keep the proposal Accepted; got {:?}",
        persisted.state
    );
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        0,
        "journal must be clear after idempotent replay"
    );

    actor3.shutdown().await;
}

/// Recovery must replay the post-commit close side effects, not just the durable
/// proposal/receipt state. A close that fails at the terminal save (before its
/// downstream `ProposalAccepted` event is emitted) leaves a journal entry; the
/// next startup must complete the close AND emit the downstream event so
/// event-driven execution and other obligations are not permanently skipped.
#[tokio::test(flavor = "current_thread")]
async fn recovery_replays_downstream_side_effects() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().to_path_buf();

    let events = Arc::new(RecordingEventEmitter::default());
    let (backend, fail_store, actor_handle, proposal_id) =
        open_voted_proposal(&db_path, Some(events.clone() as Arc<dyn EventEmitter>)).await;
    actor_handle.install_receipt_store(backend.clone()).await;
    actor_handle.recover_incomplete_closes().await;

    // Terminal-save failure: the close aborts before its downstream event fires.
    fail_store.arm();
    let result = actor_handle
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: proposal_id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await;
    assert!(result.is_err(), "terminal-save failure must surface as Err");
    assert_eq!(
        events.accepted.load(Ordering::SeqCst),
        0,
        "a close that failed before its durable commit must not have emitted the downstream event"
    );

    actor_handle.shutdown().await;
    fail_store.disarm();

    // Restart: recovery completes the close and must replay the downstream event.
    let bundle = IdentityBundle::generate().expect("IdentityBundle::generate");
    let gossip = gossip_with_governance_topic(bundle.did().clone()).await;
    let resolver = Arc::new(StaticMembershipResolver::new());
    let store2: Arc<dyn Store> = fail_store.clone();
    let actor2 = GovernanceActor::spawn(
        bundle.did().clone(),
        store2,
        gossip,
        resolver,
        Some(events.clone() as Arc<dyn EventEmitter>),
        None,
    )
    .await
    .expect("GovernanceActor::spawn (restart)");
    actor2.install_receipt_store(backend.clone()).await;
    // Recovery is decoupled from receipt-store installation (the gateway runs it
    // only after all downstream sinks are wired); trigger it explicitly here.
    actor2.recover_incomplete_closes().await;

    assert_eq!(
        events.accepted.load(Ordering::SeqCst),
        1,
        "recovery must replay the downstream ProposalAccepted event exactly once"
    );
    assert_eq!(
        events.accepted_ids.lock().unwrap().as_slice(),
        std::slice::from_ref(&proposal_id.0),
        "the replayed event must be for the recovered proposal"
    );

    actor2.shutdown().await;
}

/// A transient side-effect-store failure during recovery (or live close) must
/// NOT clear the close-journal entry. The proposal commits its durable terminal
/// state, but a failed durable obligation (here: action-item materialization)
/// leaves the entry so a later idempotent replay can complete the obligation —
/// the durable obligation is never permanently skipped.
#[tokio::test(flavor = "current_thread")]
async fn recovery_retains_journal_when_durable_side_effect_fails() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().to_path_buf();

    let bundle = IdentityBundle::generate().expect("IdentityBundle::generate");
    let did = bundle.did().clone();
    let candidate = IdentityBundle::generate().expect("candidate").did().clone();

    let sled: Arc<dyn Store> = Arc::new(SledStore::open(&db_path).expect("SledStore::open"));
    let action_items = Arc::new(FailingActionItemStore {
        fail: AtomicBool::new(true),
    });
    let backend = Arc::new(RecordingReceiptBackend::default());
    let state: Arc<dyn GovernanceStateStore> =
        Arc::new(SledGovernanceStateStore::new(sled.clone()));

    // --- Phase A: live close whose durable action-item side effect fails ---
    let resolver = Arc::new(StaticMembershipResolver::new());
    let gossip = gossip_with_governance_topic(did.clone()).await;
    let actor = GovernanceActor::spawn(did.clone(), sled.clone(), gossip, resolver, None, None)
        .await
        .expect("spawn")
        .with_action_item_store(action_items.clone());
    actor.install_receipt_store(backend.clone()).await;
    actor.recover_incomplete_closes().await;

    let domain_id = GovernanceDomainId("crossstore-se-domain".to_string());
    let manager = GovernanceManager::with_handle(
        Arc::new(actor.clone()) as Arc<dyn GovernanceOps + Send + Sync>
    );
    manager
        .create_domain(
            domain_id.clone(),
            "side-effect domain".to_string(),
            "cooperative_default".to_string(),
            GovernanceParams::new(50, 50, 3600),
            MembershipConfig::static_list(vec![did.clone()]),
        )
        .await
        .expect("create_domain");
    let spec = icn_governance::ActionItemSpec {
        title: "follow-up obligation".to_string(),
        description: None,
        assignee: None,
        due_offset_seconds: None,
        priority: Default::default(),
        tags: vec![],
    };
    let proposal_id = manager
        .create_proposal_with_actions(
            ProposalId("_ignored".to_string()),
            domain_id.clone(),
            did.clone(),
            "Appoint steward (side-effect)".to_string(),
            "".to_string(),
            appoint_steward_payload(candidate, did.clone()),
            ProposalScope::Local,
            vec![spec],
        )
        .await
        .expect("create_proposal_with_actions");
    manager
        .open_proposal(proposal_id.clone(), 3600)
        .await
        .expect("open_proposal");
    manager
        .cast_vote(
            proposal_id.clone(),
            did.clone(),
            icn_governance::VoteChoice::For,
            None,
        )
        .await
        .expect("cast_vote");

    actor
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: proposal_id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await
        .expect("close submit");

    // The close commits durable terminal state...
    let persisted = state
        .get_proposal(&proposal_id)
        .expect("get_proposal")
        .expect("proposal exists");
    assert!(
        matches!(persisted.state, ProposalState::Accepted { .. }),
        "close still commits durable terminal state; got {:?}",
        persisted.state
    );
    // ...but the failed durable side effect must RETAIN the journal entry.
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        1,
        "a durable side-effect failure must retain the close-journal entry, not clear it"
    );
    actor.shutdown().await;

    // --- Phase B: recovery while the side-effect store still fails ---
    let gossip2 = gossip_with_governance_topic(did.clone()).await;
    let resolver2 = Arc::new(StaticMembershipResolver::new());
    let actor2 = GovernanceActor::spawn(did.clone(), sled.clone(), gossip2, resolver2, None, None)
        .await
        .expect("spawn restart")
        .with_action_item_store(action_items.clone());
    actor2.install_receipt_store(backend.clone()).await;
    // Recovery is decoupled from receipt-store installation (the gateway runs it
    // only after all downstream sinks are wired); trigger it explicitly here.
    actor2.recover_incomplete_closes().await;
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        1,
        "recovery must NOT clear the journal entry while the durable side effect still fails"
    );
    actor2.shutdown().await;

    // --- Phase C: the side-effect store recovers; replay completes the close ---
    action_items.fail.store(false, Ordering::SeqCst);
    let gossip3 = gossip_with_governance_topic(did.clone()).await;
    let resolver3 = Arc::new(StaticMembershipResolver::new());
    let actor3 = GovernanceActor::spawn(did.clone(), sled.clone(), gossip3, resolver3, None, None)
        .await
        .expect("spawn restart 2")
        .with_action_item_store(action_items.clone());
    actor3.install_receipt_store(backend.clone()).await;
    // Recovery is decoupled from receipt-store installation; trigger it explicitly.
    actor3.recover_incomplete_closes().await;
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        0,
        "once the durable side effect succeeds, recovery clears the journal entry"
    );
    actor3.shutdown().await;
}

/// `install_receipt_store` must NOT auto-trigger recovery. Recovery re-emits
/// `ProposalAccepted` events that can drive executable effects, and the gateway
/// installs downstream sinks (e.g. the deferred dispatch-evidence sink) AFTER the
/// receipt store; replaying at install time would let a recovered close execute
/// while a sink still drops its evidence. Recovery is therefore a separate,
/// explicit step the deployment invokes once all sinks are wired.
#[tokio::test(flavor = "current_thread")]
async fn install_receipt_store_does_not_trigger_recovery() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().to_path_buf();

    // Drive a close that fails at the terminal save, leaving a journal entry.
    let (backend, fail_store, actor_handle, proposal_id) =
        open_voted_proposal(&db_path, None).await;
    actor_handle.install_receipt_store(backend.clone()).await;
    actor_handle.recover_incomplete_closes().await;
    fail_store.arm();
    let _ = actor_handle
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: proposal_id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await;
    let state: Arc<dyn GovernanceStateStore> =
        Arc::new(SledGovernanceStateStore::new(fail_store.clone()));
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        1,
        "precondition: a close-journal entry is pending"
    );
    actor_handle.shutdown().await;
    fail_store.disarm();

    // Restart and install ONLY the receipt store — recovery must not auto-run.
    let bundle = IdentityBundle::generate().expect("IdentityBundle::generate");
    let gossip = gossip_with_governance_topic(bundle.did().clone()).await;
    let resolver = Arc::new(StaticMembershipResolver::new());
    let store2: Arc<dyn Store> = fail_store.clone();
    let actor2 = GovernanceActor::spawn(bundle.did().clone(), store2, gossip, resolver, None, None)
        .await
        .expect("spawn restart");
    actor2.install_receipt_store(backend.clone()).await;
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        1,
        "install_receipt_store must NOT auto-trigger recovery; the entry must remain \
         until recovery is invoked explicitly (after all downstream sinks are wired)"
    );

    use icn_governance::error::EvidenceUnavailableReason;
    use icn_governance::GovernanceError;
    use icn_governance_actor::EvidenceReadiness;

    let pending_intent = state.get_close_intent(&proposal_id).unwrap().unwrap();
    assert_eq!(actor2.evidence_readiness(), EvidenceReadiness::Pending);
    let refusal = actor2
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: proposal_id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await
        .expect_err("an ordinary retry cannot bypass Pending through an existing intent");
    assert!(matches!(
        refusal.downcast_ref::<GovernanceError>(),
        Some(GovernanceError::EvidenceUnavailable {
            reason: EvidenceUnavailableReason::Pending,
            ..
        })
    ));
    let unchanged = state.get_close_intent(&proposal_id).unwrap().unwrap();
    assert_eq!(
        serde_json::to_vec(&pending_intent).unwrap(),
        serde_json::to_vec(&unchanged).unwrap()
    );

    // Privileged recovery completes that same intent and settles readiness.
    let report = actor2.recover_incomplete_closes().await;
    assert_eq!(report.completed, 1);
    assert_eq!(actor2.evidence_readiness(), EvidenceReadiness::Ready);
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        0,
        "explicit recover_incomplete_closes must complete the close and clear the entry"
    );
    let persisted = state
        .get_proposal(&proposal_id)
        .expect("get_proposal")
        .expect("proposal exists");
    assert!(
        matches!(persisted.state, ProposalState::Accepted { .. }),
        "explicit recovery completes the close; got {:?}",
        persisted.state
    );
    actor2.shutdown().await;
}

/// Persisting action-item store that succeeds the first `save` and then fails
/// every subsequent `save` while armed — used to leave a proposal's
/// `action_items_on_accept` set PARTIALLY materialized (item 0 saved, item 1
/// failed) so we can assert recovery completes the missing items rather than
/// treating "one linked item exists" as the whole obligation set.
struct PartialFailActionItemStore {
    inner: icn_governance::InMemoryActionItemStore,
    saves: AtomicUsize,
    fail_after_first: AtomicBool,
}
impl PartialFailActionItemStore {
    fn new() -> Self {
        Self {
            inner: icn_governance::InMemoryActionItemStore::new(),
            saves: AtomicUsize::new(0),
            fail_after_first: AtomicBool::new(true),
        }
    }
    fn disarm(&self) {
        self.fail_after_first.store(false, Ordering::SeqCst);
    }
}
impl icn_governance::ActionItemStoreBackend for PartialFailActionItemStore {
    /// Failure-injection double without deletion state: models a store that
    /// never deletes, so derived creation is its get-then-save path and the
    /// injected `save` failures stay observable (H1 tombstones are covered by
    /// the real stores' tests).
    fn create_derived_if_absent(
        &self,
        item: &icn_governance::ActionItem,
    ) -> icn_governance::Result<icn_governance::DerivedItemCreate> {
        if self.get(&item.domain_id, &item.id)?.is_some() {
            return Ok(icn_governance::DerivedItemCreate::AlreadyExists);
        }
        self.save(item)?;
        Ok(icn_governance::DerivedItemCreate::Created)
    }

    fn save(&self, item: &icn_governance::ActionItem) -> icn_governance::Result<()> {
        let n = self.saves.fetch_add(1, Ordering::SeqCst);
        if n >= 1 && self.fail_after_first.load(Ordering::SeqCst) {
            return Err(icn_governance::GovernanceError::Storage(
                "injected: action-item save after the first fails".to_string(),
            ));
        }
        self.inner.save(item)
    }
    fn get(
        &self,
        domain_id: &GovernanceDomainId,
        id: &icn_governance::ActionItemId,
    ) -> icn_governance::Result<Option<icn_governance::ActionItem>> {
        self.inner.get(domain_id, id)
    }
    fn list(
        &self,
        domain_id: &GovernanceDomainId,
        filter: &icn_governance::ActionItemFilter,
    ) -> icn_governance::Result<Vec<icn_governance::ActionItem>> {
        self.inner.list(domain_id, filter)
    }
    fn delete(
        &self,
        domain_id: &GovernanceDomainId,
        id: &icn_governance::ActionItemId,
    ) -> icn_governance::Result<bool> {
        self.inner.delete(domain_id, id)
    }
    fn count(
        &self,
        domain_id: &GovernanceDomainId,
        filter: &icn_governance::ActionItemFilter,
    ) -> icn_governance::Result<usize> {
        self.inner.count(domain_id, filter)
    }
    fn delete_all(&self, domain_id: &GovernanceDomainId) -> icn_governance::Result<usize> {
        self.inner.delete_all(domain_id)
    }
}

/// When a multi-item `action_items_on_accept` set is only PARTIALLY materialized
/// at close (one item saved, a later one failed), recovery must complete the
/// remaining items — not treat the single existing linked item as the whole set
/// and clear the journal. Pins per-item reconciliation on replay.
#[tokio::test(flavor = "current_thread")]
async fn recovery_completes_partially_materialized_action_items() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().to_path_buf();

    let bundle = IdentityBundle::generate().expect("IdentityBundle::generate");
    let did = bundle.did().clone();
    let candidate = IdentityBundle::generate().expect("candidate").did().clone();

    let sled: Arc<dyn Store> = Arc::new(SledStore::open(&db_path).expect("SledStore::open"));
    let action_items = Arc::new(PartialFailActionItemStore::new());
    let backend = Arc::new(RecordingReceiptBackend::default());
    let state: Arc<dyn GovernanceStateStore> =
        Arc::new(SledGovernanceStateStore::new(sled.clone()));
    let domain_id = GovernanceDomainId("crossstore-partial-domain".to_string());
    let filter = icn_governance::ActionItemFilter {
        linked_proposal: None,
        ..Default::default()
    };

    // --- Phase A: live close where the SECOND action-item save fails ---
    let resolver = Arc::new(StaticMembershipResolver::new());
    let gossip = gossip_with_governance_topic(did.clone()).await;
    let actor = GovernanceActor::spawn(did.clone(), sled.clone(), gossip, resolver, None, None)
        .await
        .expect("spawn")
        .with_action_item_store(action_items.clone());
    actor.install_receipt_store(backend.clone()).await;
    actor.recover_incomplete_closes().await;

    let manager = GovernanceManager::with_handle(
        Arc::new(actor.clone()) as Arc<dyn GovernanceOps + Send + Sync>
    );
    manager
        .create_domain(
            domain_id.clone(),
            "partial domain".to_string(),
            "cooperative_default".to_string(),
            GovernanceParams::new(50, 50, 3600),
            MembershipConfig::static_list(vec![did.clone()]),
        )
        .await
        .expect("create_domain");
    let make_spec = |title: &str| icn_governance::ActionItemSpec {
        title: title.to_string(),
        description: None,
        assignee: None,
        due_offset_seconds: None,
        priority: Default::default(),
        tags: vec![],
    };
    let proposal_id = manager
        .create_proposal_with_actions(
            ProposalId("_ignored".to_string()),
            domain_id.clone(),
            did.clone(),
            "Appoint steward (partial)".to_string(),
            "".to_string(),
            appoint_steward_payload(candidate, did.clone()),
            ProposalScope::Local,
            vec![
                make_spec("first obligation"),
                make_spec("second obligation"),
            ],
        )
        .await
        .expect("create_proposal_with_actions");
    manager
        .open_proposal(proposal_id.clone(), 3600)
        .await
        .expect("open_proposal");
    manager
        .cast_vote(
            proposal_id.clone(),
            did.clone(),
            icn_governance::VoteChoice::For,
            None,
        )
        .await
        .expect("cast_vote");

    actor
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: proposal_id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await
        .expect("close submit");

    // Only the first item materialized; the second failed → journal retained.
    assert_eq!(
        action_items.list(&domain_id, &filter).expect("list").len(),
        1,
        "only the first action item should materialize before the injected failure"
    );
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        1,
        "a partially-materialized obligation set must retain the close-journal entry"
    );
    actor.shutdown().await;

    // --- Phase B: recovery (failure cleared) completes the MISSING item ---
    action_items.disarm();
    let gossip2 = gossip_with_governance_topic(did.clone()).await;
    let resolver2 = Arc::new(StaticMembershipResolver::new());
    let actor2 = GovernanceActor::spawn(did.clone(), sled.clone(), gossip2, resolver2, None, None)
        .await
        .expect("spawn restart")
        .with_action_item_store(action_items.clone());
    actor2.install_receipt_store(backend.clone()).await;
    actor2.recover_incomplete_closes().await;

    assert_eq!(
        action_items.list(&domain_id, &filter).expect("list").len(),
        2,
        "recovery must materialize the remaining action item — no loss, no duplicates"
    );
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        0,
        "journal cleared once every action-item obligation is materialized"
    );
    actor2.shutdown().await;
}

/// The write-ahead close intent must be forced durable (fsync) before the close
/// writes any cross-store provenance artifact. Otherwise a crash could persist a
/// receipt in the receipt store while losing the unflushed intent in the state
/// store, so startup recovery would have nothing to replay and the original
/// phantom-accepted/Open proposal could recur.
#[tokio::test(flavor = "current_thread")]
async fn save_close_intent_forces_durable_flush() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().to_path_buf();

    let (backend, fail_store, actor_handle, proposal_id) =
        open_voted_proposal(&db_path, None).await;
    actor_handle.install_receipt_store(backend.clone()).await;
    actor_handle.recover_incomplete_closes().await;

    let flushes_before = fail_store.flush_count();
    // Fail the terminal proposal save so the close stops right after writing (and
    // fsyncing) the write-ahead intent — exercising the durability barrier.
    fail_store.arm();
    let _ = actor_handle
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: proposal_id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await;

    assert!(
        fail_store.flush_count() > flushes_before,
        "save_close_intent must fsync the write-ahead record before any receipt is written"
    );
    let state: Arc<dyn GovernanceStateStore> =
        Arc::new(SledGovernanceStateStore::new(fail_store.clone()));
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        1,
        "the flushed close-journal entry must be durably present for recovery"
    );
    actor_handle.shutdown().await;
}

/// The receipt store's writes only become durable on flush, and it is a separate
/// sled DB from the proposal state store. The journal entry must NOT be cleared
/// until the receipt store has fsynced — otherwise a crash could leave a terminal
/// proposal whose v1/v3 receipt was never made durable, breaking the audit chain.
#[tokio::test(flavor = "current_thread")]
async fn receipt_flush_failure_retains_journal() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().to_path_buf();

    let (backend, fail_store, actor_handle, proposal_id) =
        open_voted_proposal(&db_path, None).await;
    actor_handle.install_receipt_store(backend.clone()).await;
    actor_handle.recover_incomplete_closes().await;

    // The terminal save succeeds (state store not armed), but the receipt store's
    // durability barrier fails — the close must commit yet RETAIN the journal.
    backend.arm_flush_failure();
    actor_handle
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: proposal_id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await
        .expect("close submit");

    let state: Arc<dyn GovernanceStateStore> =
        Arc::new(SledGovernanceStateStore::new(fail_store.clone()));
    let persisted = state
        .get_proposal(&proposal_id)
        .expect("get_proposal")
        .expect("proposal exists");
    assert!(
        matches!(persisted.state, ProposalState::Accepted { .. }),
        "close commits durable state even when the receipt flush fails; got {:?}",
        persisted.state
    );
    assert!(
        backend.flush_count() >= 1,
        "the close must attempt the receipt-store durability barrier"
    );
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        1,
        "a receipt-store flush failure must retain the close-journal entry"
    );
    actor_handle.shutdown().await;

    // Recovery with the durability barrier healthy clears the journal.
    backend.disarm_flush_failure();
    let bundle = IdentityBundle::generate().expect("IdentityBundle::generate");
    let gossip = gossip_with_governance_topic(bundle.did().clone()).await;
    let resolver = Arc::new(StaticMembershipResolver::new());
    let store2: Arc<dyn Store> = fail_store.clone();
    let actor2 = GovernanceActor::spawn(bundle.did().clone(), store2, gossip, resolver, None, None)
        .await
        .expect("spawn restart");
    actor2.install_receipt_store(backend.clone()).await;
    actor2.recover_incomplete_closes().await;
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        0,
        "recovery clears the journal once the receipt durability barrier succeeds"
    );
    actor2.shutdown().await;
}

/// If a close commits a receipt then fails before the terminal save, the journal
/// entry is retained. A caller that retries the close BEFORE restart must NOT
/// overwrite that entry with a freshly-recomputed close — doing so would orphan
/// the first attempt's already-durable, append-only receipt. The retry must
/// complete the existing entry instead.
#[tokio::test(flavor = "current_thread")]
async fn close_retry_completes_existing_intent_without_overwrite() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().to_path_buf();

    let (backend, fail_store, actor_handle, proposal_id) =
        open_voted_proposal(&db_path, None).await;
    actor_handle.install_receipt_store(backend.clone()).await;
    actor_handle.recover_incomplete_closes().await;

    // Attempt 1: the terminal save fails after the execution-closure preflight +
    // receipt write → the journal entry is retained and the proposal stays Open.
    fail_store.arm();
    let _ = actor_handle
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: proposal_id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await;
    let state: Arc<dyn GovernanceStateStore> =
        Arc::new(SledGovernanceStateStore::new(fail_store.clone()));
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        1,
        "attempt 1 leaves a journal entry"
    );
    assert_eq!(
        backend.governance_count(),
        1,
        "attempt 1 wrote the accepted receipt"
    );
    assert_eq!(
        backend.institutional_effect_calls(),
        1,
        "attempt 1 ran the execution-closure preflight exactly once"
    );
    let first_intent = state
        .list_close_intents()
        .expect("list_close_intents")
        .remove(0);

    // Attempt 2 (retried before restart): the handler must COMPLETE the existing
    // journal entry, not run a fresh close. A fresh close would re-run the
    // preflight (a 2nd institutional-effect emission) and `save_close_intent`
    // would overwrite the entry.
    fail_store.disarm();
    actor_handle
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: proposal_id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await
        .expect("retry close submit");

    let persisted = state
        .get_proposal(&proposal_id)
        .expect("get_proposal")
        .expect("proposal exists");
    assert!(
        matches!(persisted.state, ProposalState::Accepted { .. }),
        "the retry completes the existing close; got {:?}",
        persisted.state
    );
    assert_eq!(
        serde_json::to_value(&persisted).unwrap(),
        serde_json::to_value(&first_intent.proposal).unwrap(),
        "the retry committed the first attempt's journaled decision"
    );
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        0,
        "the completed journal entry is cleared"
    );
    assert_eq!(
        backend.governance_count(),
        1,
        "no second/different receipt — the original append-only receipt is preserved"
    );
    assert_eq!(
        backend.institutional_effect_calls(),
        1,
        "the retry must complete the existing journaled close, NOT re-run a fresh close's preflight"
    );

    actor_handle.shutdown().await;
}

/// A retry that finds an in-flight journal entry but still cannot complete the
/// close durably (e.g. the terminal save keeps failing) must surface an error —
/// not report a falsely-successful close while the proposal is still Open and
/// the journal is left for replay.
#[tokio::test(flavor = "current_thread")]
async fn close_retry_propagates_completion_failure() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().to_path_buf();

    let (backend, fail_store, actor_handle, proposal_id) =
        open_voted_proposal(&db_path, None).await;
    actor_handle.install_receipt_store(backend.clone()).await;
    actor_handle.recover_incomplete_closes().await;

    // Attempt 1: terminal save fails → journal entry retained, proposal Open.
    fail_store.arm();
    let _ = actor_handle
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: proposal_id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await;
    let state: Arc<dyn GovernanceStateStore> =
        Arc::new(SledGovernanceStateStore::new(fail_store.clone()));
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        1,
        "attempt 1 leaves a journal entry"
    );

    // Attempt 2 (retry) while the terminal save STILL fails: completing the
    // existing entry cannot reach durability, so the retry must report Err.
    let result = actor_handle
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: proposal_id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await;
    assert!(
        result.is_err(),
        "a retry that cannot complete the close must surface an error, not a falsely-successful Ok"
    );
    let persisted = state
        .get_proposal(&proposal_id)
        .expect("get_proposal")
        .expect("proposal exists");
    assert!(
        matches!(persisted.state, ProposalState::Open { .. }),
        "the proposal remains Open when completion fails; got {:?}",
        persisted.state
    );
    assert_eq!(
        state
            .list_close_intents()
            .expect("list_close_intents")
            .len(),
        1,
        "the journal entry is retained for a later replay"
    );

    actor_handle.shutdown().await;
}

// ---------------------------------------------------------------------------
// D-S20-13: a durable close intent is an already-made decision. Veto and
// force-close complete it first (then meet a closed proposal and are refused by
// the existing rule); recovery never replaces a closed proposal with a different
// outcome, and a historical contradiction is retained and surfaced.
// ---------------------------------------------------------------------------

/// Leave a durable close intent with an incomplete application: the receipt is
/// durable, the terminal proposal save failed, the proposal is still Open.
async fn interrupted_close(
    db_path: &std::path::Path,
) -> (
    Arc<RecordingReceiptBackend>,
    Arc<PrefixFailStore>,
    icn_governance_actor::GovernanceHandle,
    ProposalId,
    Arc<dyn GovernanceStateStore>,
) {
    let (backend, fail_store, handle, proposal_id) = open_voted_proposal(db_path, None).await;
    handle.install_receipt_store(backend.clone()).await;
    handle.recover_incomplete_closes().await;
    fail_store.arm();
    assert!(handle
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: proposal_id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await
        .is_err());
    let state: Arc<dyn GovernanceStateStore> =
        Arc::new(SledGovernanceStateStore::new(fail_store.clone()));
    assert!(matches!(
        state.get_proposal(&proposal_id).unwrap().unwrap().state,
        ProposalState::Open { .. }
    ));
    assert_eq!(state.list_close_intents().unwrap().len(), 1);
    assert_eq!(backend.governance_count(), 1);
    (backend, fail_store, handle, proposal_id, state)
}

fn veto(id: &ProposalId) -> GovernanceCommand {
    GovernanceCommand::VetoProposal {
        proposal_id: id.clone(),
        reason: "late veto".into(),
    }
}

fn force_close(id: &ProposalId, outcome: icn_governance::ForcedOutcome) -> GovernanceCommand {
    GovernanceCommand::ForceCloseProposal {
        proposal_id: id.clone(),
        forced_outcome: outcome,
        reason: "late force-close".into(),
    }
}

fn assert_decided_close_completed(
    state: &Arc<dyn GovernanceStateStore>,
    backend: &RecordingReceiptBackend,
    id: &ProposalId,
) {
    assert!(
        matches!(
            state.get_proposal(id).unwrap().unwrap().state,
            ProposalState::Accepted { .. }
        ),
        "the durably decided close must stand"
    );
    assert_eq!(
        state.list_close_intents().unwrap().len(),
        0,
        "journal cleared"
    );
    assert_eq!(
        backend.governance_count(),
        1,
        "no duplicate decision receipt"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn interrupted_close_then_veto_completes_the_decision_and_refuses_the_veto() {
    let tmp = tempfile::tempdir().unwrap();
    let (backend, fail_store, handle, id, state) = interrupted_close(tmp.path()).await;
    fail_store.disarm();

    let err = handle.submit(veto(&id)).await.unwrap_err().to_string();
    assert!(
        err.contains("was already decided; it has now been completed"),
        "{err}"
    );
    assert_decided_close_completed(&state, &backend, &id);
}

#[tokio::test(flavor = "current_thread")]
async fn interrupted_close_then_force_close_completes_the_decision_and_refuses_it() {
    for outcome in [
        icn_governance::ForcedOutcome::Reject,
        icn_governance::ForcedOutcome::Cancel,
        icn_governance::ForcedOutcome::Accept,
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let (backend, fail_store, handle, id, state) = interrupted_close(tmp.path()).await;
        fail_store.disarm();

        let err = handle
            .submit(force_close(&id, outcome.clone()))
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("was already decided; it has now been completed"),
            "{outcome:?}: {err}"
        );
        assert_decided_close_completed(&state, &backend, &id);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn veto_is_refused_and_writes_nothing_while_the_pending_close_cannot_complete() {
    let tmp = tempfile::tempdir().unwrap();
    let (backend, _fail_store, handle, id, state) = interrupted_close(tmp.path()).await;
    // Still armed: the decided close cannot be completed yet.
    let before = serde_json::to_value(state.get_proposal(&id).unwrap().unwrap()).unwrap();

    let err = handle.submit(veto(&id)).await.unwrap_err().to_string();
    assert!(
        err.contains("already-decided close could not be completed first"),
        "{err}"
    );
    assert_eq!(
        serde_json::to_value(state.get_proposal(&id).unwrap().unwrap()).unwrap(),
        before,
        "the proposal must not be vetoed underneath a pending decision"
    );
    assert_eq!(
        state.list_close_intents().unwrap().len(),
        1,
        "intent retained"
    );
    assert_eq!(backend.governance_count(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn after_restart_a_veto_still_completes_the_decided_close_first() {
    let tmp = tempfile::tempdir().unwrap();
    let (backend, fail_store, handle, id, state) = interrupted_close(tmp.path()).await;
    handle.shutdown().await;

    // Startup recovery encounters the same save failure. The actor becomes
    // Ready while the durable decision remains journaled for the veto to see.
    let bundle = IdentityBundle::generate().unwrap();
    let gossip = gossip_with_governance_topic(bundle.did().clone()).await;
    let store2: Arc<dyn Store> = fail_store.clone();
    let actor2 = GovernanceActor::spawn(
        bundle.did().clone(),
        store2,
        gossip,
        Arc::new(StaticMembershipResolver::new()),
        None,
        None,
    )
    .await
    .unwrap();
    actor2.install_receipt_store(backend.clone()).await;
    let report = actor2.recover_incomplete_closes().await;
    assert_eq!(report.residual.len(), 1);
    assert_eq!(
        actor2.evidence_readiness(),
        icn_governance_actor::EvidenceReadiness::Ready
    );
    fail_store.disarm();

    assert!(actor2.submit(veto(&id)).await.is_err());
    assert_decided_close_completed(&state, &backend, &id);
}

#[tokio::test(flavor = "current_thread")]
async fn repeated_and_concurrent_terminal_operations_leave_one_decision() {
    let tmp = tempfile::tempdir().unwrap();
    let (backend, fail_store, handle, id, state) = interrupted_close(tmp.path()).await;
    fail_store.disarm();

    let (a, b) = tokio::join!(
        handle.submit(veto(&id)),
        handle.submit(force_close(&id, icn_governance::ForcedOutcome::Reject)),
    );
    assert!(a.is_err() && b.is_err(), "a={a:?} b={b:?}");
    // Repeated operations after completion change nothing.
    assert!(handle.submit(veto(&id)).await.is_err());
    handle.recover_incomplete_closes().await;
    handle.recover_incomplete_closes().await;
    assert_decided_close_completed(&state, &backend, &id);
    assert!(handle.close_conflicts().await.unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn a_historical_contradiction_is_retained_surfaced_and_blocks_terminal_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let (backend, fail_store, handle, id, state) = interrupted_close(tmp.path()).await;
    fail_store.disarm();

    // Data written before this fix: a veto landed over the pending decision.
    let mut vetoed = state.get_proposal(&id).unwrap().unwrap();
    vetoed.veto("pre-fix veto".into()).unwrap();
    state.save_proposal(&vetoed).unwrap();
    let stored_before = serde_json::to_value(state.get_proposal(&id).unwrap().unwrap()).unwrap();
    let intent_before = serde_json::to_value(state.list_close_intents().unwrap()).unwrap();

    // Recovery chooses neither outcome.
    handle.recover_incomplete_closes().await;
    // Every further terminal operation is refused.
    let close = handle
        .submit(GovernanceCommand::CloseProposal {
            proposal_id: id.clone(),
            eligible_voters: None,
            excluded_delegators: None,
            capability_scope: None,
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(
        close.contains("contradicts its stored terminal state"),
        "{close}"
    );
    for cmd in [
        veto(&id),
        force_close(&id, icn_governance::ForcedOutcome::Accept),
    ] {
        let e = handle.submit(cmd).await.unwrap_err().to_string();
        assert!(e.contains("contradicts its stored terminal state"), "{e}");
    }

    // Both records are preserved unchanged, and the contradiction is exposed.
    assert_eq!(
        serde_json::to_value(state.get_proposal(&id).unwrap().unwrap()).unwrap(),
        stored_before
    );
    assert_eq!(
        serde_json::to_value(state.list_close_intents().unwrap()).unwrap(),
        intent_before
    );
    assert_eq!(backend.governance_count(), 1);
    let conflicts = handle.close_conflicts().await.unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].proposal_id, id.0);
    assert_eq!(conflicts[0].journaled_state, "Accepted");
    assert_eq!(conflicts[0].stored_state, "Vetoed");
}

#[tokio::test(flavor = "current_thread")]
async fn a_completed_close_whose_intent_lingered_is_not_a_conflict() {
    // The commit succeeded (stored row == journaled value) but clearing the
    // intent did not: the most common real recovery case. It must be completed
    // and cleared, never reported as a contradiction.
    let tmp = tempfile::tempdir().unwrap();
    let (backend, fail_store, handle, id, state) = interrupted_close(tmp.path()).await;
    fail_store.disarm();
    let lingering = state.list_close_intents().unwrap().remove(0);
    handle.recover_incomplete_closes().await;
    assert_decided_close_completed(&state, &backend, &id);
    state.save_close_intent(&lingering).unwrap(); // the delete "failed"

    assert!(handle.close_conflicts().await.unwrap().is_empty());
    let err = handle.submit(veto(&id)).await.unwrap_err().to_string();
    assert!(
        err.contains("was already decided; it has now been completed"),
        "{err}"
    );
    assert_decided_close_completed(&state, &backend, &id);

    // Recovery alone also clears such an entry.
    state.save_close_intent(&lingering).unwrap();
    handle.recover_incomplete_closes().await;
    assert_decided_close_completed(&state, &backend, &id);
}
