//! GovernanceStateStore — typed storage abstraction for the GovernanceActor.
//!
//! This module decouples the actor from raw `icn_store::Store` byte operations.
//! The actor works entirely in domain terms; this module owns all key encoding
//! and serialization details.

use anyhow::Result;
use std::sync::Arc;

use icn_governance::member_vote_action::{verify_member_vote_action, VerifiedMemberVoteActionV1};
use icn_governance::subject_recognition::SubjectRecognitionV1;
use icn_governance::subject_vote_set::SubjectVoteSetV1;
use icn_governance::{
    ActorModelError, Delegation, DelegationId, DomainPolicyId, GovernanceDomain,
    GovernanceDomainId, HumanActorModel, InstitutionalDomain, Proposal, ProposalId,
    SemanticProposalCommitmentV1, SubjectAdmissionV1, Timestamp, Vote, VotingProcessSnapshotV1,
};
use icn_identity::{
    authority_log::{
        AuthorityBody, AuthorityStore, SignedAuthorityEvent, SubjectId, WitnessSignature,
    },
    device_authority::SignedDeviceAct,
    evidence_bundle::EvidenceBundle,
    subject_context::{ContextSalt, SubjectContextGenesisV1, SubjectContextKind},
    Did,
};
use icn_store::{CompareAndPut, Store};

use crate::close_journal::CloseJournalEntry;

// ---- Trait ----

/// State storage abstraction for the GovernanceActor.
///
/// The actor works in domain terms; the implementor handles serialization
/// and key encoding. This keeps raw byte-level concerns out of actor.rs.
pub trait GovernanceStateStore: Send + Sync {
    // --- Domains ---

    /// Load a domain by ID.
    fn get_domain(&self, id: &GovernanceDomainId) -> Result<Option<GovernanceDomain>>;

    /// Persist a domain (insert or overwrite), monotonic in the actor model:
    /// a stored `ContextSubjectV1` domain is never replaced by one that is not
    /// (`ActorModelError::ModeChangeRefused`). Implementations must make that
    /// check atomic with the write; an unreadable stored record is refused, and
    /// a backend that cannot do an atomic conditional write must fail rather
    /// than fall back to an unconditional overwrite. This binds callers of this
    /// trait only: it does not stop a raw `Store` write.
    fn save_domain(&self, domain: &GovernanceDomain) -> Result<()>;

    /// Return all domains in the store.
    fn list_domains(&self) -> Result<Vec<GovernanceDomain>>;

    // --- Proposals ---

    /// Load a proposal by ID.
    fn get_proposal(&self, id: &ProposalId) -> Result<Option<Proposal>>;

    /// Persist a proposal's next state.
    ///
    /// This is the update path. It refuses, against the exact bytes it would
    /// replace, two rewrites that no ordinary governance transition makes:
    ///
    /// - changing the stored proposal's `domain_id` (a proposal never moves
    ///   between governance domains), and
    /// - changing a proposal that is already closed (a closed proposal's
    ///   state is final; rewriting it with an equal value, as a close-journal
    ///   replay does, is accepted as idempotent).
    ///
    /// An absent row is written as given. New proposals are created through
    /// [`GovernanceStateStore::create_proposal`], which refuses an id that is
    /// already in use.
    fn save_proposal(&self, proposal: &Proposal) -> Result<()>;

    /// Persist a NEW proposal: an atomic create-if-absent.
    ///
    /// Refuses with [`ProposalWriteRefused::AlreadyExists`] when any row is
    /// already stored under the proposal's id, and leaves that row unchanged.
    /// The absence check and the write are one atomic step, so two concurrent
    /// creates of one id have exactly one winner.
    ///
    /// **Default impl FAILS CLOSED** (returns `Err`): a store that cannot make
    /// the check and the write atomic must not fall back to a read followed by
    /// an unconditional write, because that window is the overwrite this
    /// method exists to prevent.
    fn create_proposal(&self, proposal: &Proposal) -> Result<()> {
        anyhow::bail!(
            "Proposal '{}': this governance state store cannot create a proposal \
             atomically; refusing (fail closed)",
            proposal.id.0
        )
    }

    /// Return all proposals in the store.
    fn list_proposals(&self) -> Result<Vec<Proposal>>;

    // --- Subject-mode recognition, admission, and process snapshots ---

    /// Load a recognition only after re-verifying its persisted GEN-A genesis
    /// evidence. **Default impl FAILS CLOSED**.
    fn get_subject_recognition(
        &self,
        _domain_id: &GovernanceDomainId,
        _subject: &SubjectId,
    ) -> Result<Option<SubjectRecognitionV1>> {
        anyhow::bail!(
            "subject-recognition persistence not implemented by this GovernanceStateStore"
        )
    }

    /// Atomically create recognition evidence after verifying that `genesis`
    /// derives the exact recognition. Exact replay is idempotent; all other
    /// second writes are refused.
    fn create_subject_recognition(
        &self,
        _recognition: &SubjectRecognitionV1,
        _genesis: &SubjectContextGenesisV1,
    ) -> Result<()> {
        anyhow::bail!(
            "this GovernanceStateStore cannot create subject recognition atomically; refusing"
        )
    }

    /// Load the immutable admission fact for one Subject in one domain.
    ///
    /// **Default impl FAILS CLOSED**: absence and an unwired persistence
    /// boundary are different security states.
    fn get_subject_admission(
        &self,
        _domain_id: &GovernanceDomainId,
        _subject: &SubjectId,
    ) -> Result<Option<SubjectAdmissionV1>> {
        anyhow::bail!("subject-admission persistence not implemented by this GovernanceStateStore")
    }

    /// Atomically create an immutable Subject admission record.
    ///
    /// Matching durable recognition evidence must already exist. An exact
    /// replay is idempotent. A different record under the same `(domain,
    /// Subject)` key is refused. Implementations that cannot perform the
    /// create atomically must fail closed.
    fn create_subject_admission(&self, _admission: &SubjectAdmissionV1) -> Result<()> {
        anyhow::bail!(
            "this GovernanceStateStore cannot create a subject admission atomically; refusing"
        )
    }

    /// Load the immutable Subject-mode process snapshot for a proposal.
    ///
    /// **Default impl FAILS CLOSED** so callers cannot confuse an unwired
    /// backend with a missing snapshot.
    fn get_voting_process_snapshot(
        &self,
        _proposal_id: &ProposalId,
    ) -> Result<Option<VotingProcessSnapshotV1>> {
        anyhow::bail!(
            "voting-process snapshot persistence not implemented by this GovernanceStateStore"
        )
    }

    /// Atomically create an immutable Subject-mode process snapshot.
    ///
    /// An exact replay is idempotent. A different snapshot under the same
    /// proposal id is refused. Implementations that cannot perform the create
    /// atomically must fail closed.
    fn create_voting_process_snapshot(&self, _snapshot: &VotingProcessSnapshotV1) -> Result<()> {
        anyhow::bail!(
            "this GovernanceStateStore cannot create a voting-process snapshot atomically; refusing"
        )
    }

    /// Load one immutable Subject ballot only after re-admitting its retained
    /// N1 facts and re-verifying the device action against the stored process.
    fn get_subject_ballot(
        &self,
        _proposal_id: &ProposalId,
        _subject: &SubjectId,
    ) -> Result<Option<VerifiedMemberVoteActionV1>> {
        anyhow::bail!("subject-ballot persistence not implemented by this GovernanceStateStore")
    }

    /// Verify and atomically create one immutable Subject ballot slot.
    /// Exact action replay is idempotent; a distinct action in the same
    /// `(process_hash, SubjectId)` slot is refused.
    fn create_subject_ballot(
        &self,
        _proposal_id: &ProposalId,
        _signed: &SignedDeviceAct,
    ) -> Result<VerifiedMemberVoteActionV1> {
        anyhow::bail!(
            "this GovernanceStateStore cannot create a subject ballot atomically; refusing"
        )
    }

    /// Derive the current verified Subject vote set for one frozen process.
    /// This is a read-only tally and does not close the process.
    fn get_subject_vote_set(&self, _proposal_id: &ProposalId) -> Result<SubjectVoteSetV1> {
        anyhow::bail!("subject vote-set derivation not implemented by this GovernanceStateStore")
    }

    // --- Votes ---

    /// Load a single vote cast by `voter` on `proposal_id`.
    fn get_vote(&self, proposal_id: &ProposalId, voter: &Did) -> Result<Option<Vote>>;

    /// Persist a vote (insert or overwrite).
    fn save_vote(&self, proposal_id: &ProposalId, vote: &Vote) -> Result<()>;

    /// Return all votes for a given proposal.
    fn list_votes(&self, proposal_id: &ProposalId) -> Result<Vec<Vote>>;

    // --- Delegations ---

    /// Load a delegation by ID.
    fn get_delegation(&self, id: &DelegationId) -> Result<Option<Delegation>>;

    /// Persist a delegation (insert or overwrite).
    fn save_delegation(&self, delegation: &Delegation) -> Result<()>;

    /// Return all delegations in the store (unfiltered).
    fn list_all_delegations(&self) -> Result<Vec<(Vec<u8>, Vec<u8>)>>;

    /// Persist a delegation with an updated `revoked_at` field.
    fn save_revoked_delegation(&self, delegation: &Delegation, revoked_at: Timestamp)
        -> Result<()>;

    // --- Governance proofs ---

    /// Load the raw proof bytes for a closed proposal.
    fn get_proof_bytes(&self, proposal_id: &ProposalId) -> Result<Option<Vec<u8>>>;

    /// Persist raw proof bytes for a proposal.
    fn save_proof_bytes(&self, proposal_id: &ProposalId, proof: &[u8]) -> Result<()>;

    // --- Close journal (write-ahead log for cross-store-atomic close) ---

    /// Persist a write-ahead [`CloseJournalEntry`] recording an in-flight
    /// proposal close, keyed by the proposal id. Written before any
    /// terminal-region provenance write so a crash or terminal-save failure
    /// after a receipt is durable can be replayed to completion rather than
    /// left as a permanent phantom-accepted half-close. See
    /// [`crate::close_journal`].
    ///
    /// Default impl is a no-op so non-durable test stores opt out of
    /// write-ahead recovery without breaking; the sled-backed store overrides.
    fn save_close_intent(&self, _entry: &CloseJournalEntry) -> Result<()> {
        Ok(())
    }

    /// Delete the close-journal entry for a proposal once its close is fully
    /// durable. Idempotent: deleting a missing entry is `Ok(())`.
    fn delete_close_intent(&self, _proposal_id: &ProposalId) -> Result<()> {
        Ok(())
    }

    /// List all lingering close-journal entries, for replay on actor startup.
    /// Default impl returns an empty list (the store opts out of recovery).
    fn list_close_intents(&self) -> Result<Vec<CloseJournalEntry>> {
        Ok(vec![])
    }

    /// Fetch the close-journal entry for a specific proposal, if one is in
    /// flight. Lets the close handler detect a prior incomplete attempt and
    /// complete THAT entry rather than overwriting it with a fresh close (which
    /// would orphan the first attempt's already-durable append-only receipt).
    /// Default impl returns `None`.
    fn get_close_intent(&self, _proposal_id: &ProposalId) -> Result<Option<CloseJournalEntry>> {
        Ok(None)
    }

    /// Force buffered state-store writes durable (fsync).
    ///
    /// Default no-op; the sled-backed store overrides it. `save_close_intent`
    /// uses this so the write-ahead record is durable before the caller writes
    /// cross-store provenance artifacts.
    fn flush(&self) -> Result<()> {
        Ok(())
    }

    // --- Institutional domains (ADR-0083 persistence addendum, #2142) ---

    /// Load the [`InstitutionalDomain`] authority record for `id`, if one has
    /// been declared. Keyed by the **existing** `GovernanceDomainId` and stored
    /// as a **separate sibling record** from `GovernanceDomain` (a distinct key
    /// space); it carries only the adopted `current_policy: DomainPolicyRef`
    /// pointer, never the `DomainPolicy` body (#1817).
    ///
    /// **Default impl FAILS CLOSED** (returns `Err`): a store that does not
    /// implement institutional-domain persistence must not masquerade as
    /// "no domain declared". Callers (declare / persisted-adopt) treat the error
    /// as a wiring fault, not as absence. The sled-backed store overrides this.
    fn get_institutional_domain(
        &self,
        _id: &GovernanceDomainId,
    ) -> Result<Option<InstitutionalDomain>> {
        anyhow::bail!(
            "institutional_domain persistence not implemented by this GovernanceStateStore"
        )
    }

    /// Persist an [`InstitutionalDomain`] authority record (insert or overwrite),
    /// keyed by its `domain_id`. **Default impl FAILS CLOSED** for the same
    /// reason as [`Self::get_institutional_domain`]; the sled-backed store
    /// overrides this.
    fn save_institutional_domain(&self, _domain: &InstitutionalDomain) -> Result<()> {
        anyhow::bail!(
            "institutional_domain persistence not implemented by this GovernanceStateStore"
        )
    }

    // --- DomainPolicy bodies (content-addressed; #2178, after #2142) ---

    /// Load the raw `DomainPolicy` body bytes whose blake3 hash is `id`, if a
    /// body has been persisted. `DomainPolicyId` is content-addressed
    /// (`DomainPolicyId::from_content`), so the key *is* the content hash; a
    /// stored body must re-hash to its key or the implementor MUST fail closed.
    ///
    /// `#2142` persists only the adopted `current_policy: DomainPolicyRef`
    /// pointer on the `InstitutionalDomain` record and drops the body after
    /// hashing; this seam lets an adopted ref be resolved back to the bytes that
    /// produced it. The adoption route is not yet wired to persist bodies, and
    /// the full CCL policy registry (#1817) remains future work.
    ///
    /// **Default impl FAILS CLOSED** (returns `Err`): a store that does not
    /// implement body persistence must not masquerade as "no body stored".
    /// The sled-backed store overrides this.
    fn get_domain_policy_body(&self, _id: &DomainPolicyId) -> Result<Option<Vec<u8>>> {
        anyhow::bail!("domain policy body storage is not implemented by this GovernanceStateStore")
    }

    /// Persist the raw `DomainPolicy` body `content` under its content-addressed
    /// `id`. The implementor MUST verify `DomainPolicyId::from_content(content)`
    /// equals `id` and fail closed on mismatch, so a body can never be filed
    /// under a key it does not hash to. Idempotent by construction (identical
    /// content → identical key). **Default impl FAILS CLOSED** for the same
    /// reason as [`Self::get_domain_policy_body`]; the sled-backed store
    /// overrides this.
    fn save_domain_policy_body(&self, _id: &DomainPolicyId, _content: &[u8]) -> Result<()> {
        anyhow::bail!("domain policy body storage is not implemented by this GovernanceStateStore")
    }
}

// ---- Key helpers ----

fn domain_key(id: &GovernanceDomainId) -> Vec<u8> {
    format!("gov:domain:{}", id.0).into_bytes()
}

fn domain_key_prefix() -> &'static [u8] {
    b"gov:domain:"
}

fn institutional_domain_key(id: &GovernanceDomainId) -> Vec<u8> {
    // Distinct key space from `gov:domain:` (GovernanceDomain) — the
    // InstitutionalDomain authority record is a sibling, not a replacement.
    format!("gov:institutional-domain:{}", id.0).into_bytes()
}

fn domain_policy_body_key(id: &DomainPolicyId) -> Vec<u8> {
    // Content-addressed key space, sibling to `gov:institutional-domain:`.
    // Keyed by the policy's content hash (`DomainPolicyId`, hex via Display),
    // not by a domain id — identical policy text dedupes across domains by
    // construction, and the key doubles as an integrity tag on read.
    format!("gov:domain-policy-body:{id}").into_bytes()
}

fn proposal_key(id: &ProposalId) -> Vec<u8> {
    format!("gov:proposal:{}", id.0).into_bytes()
}

fn proposal_key_prefix() -> &'static [u8] {
    b"gov:proposal:"
}

fn subject_admission_key(domain_id: &GovernanceDomainId, subject: &SubjectId) -> Vec<u8> {
    format!("gov:subject-admission:{}:{subject}", domain_id.0).into_bytes()
}

fn subject_recognition_key(domain_id: &GovernanceDomainId, subject: &SubjectId) -> Vec<u8> {
    format!("gov:subject-recognition:{}:{subject}", domain_id.0).into_bytes()
}

fn voting_process_snapshot_key(proposal_id: &ProposalId) -> Vec<u8> {
    format!("gov:voting-process:{}", proposal_id.0).into_bytes()
}

fn subject_ballot_key(process_hash: &[u8; 32], subject: &SubjectId) -> Vec<u8> {
    let mut key = Vec::with_capacity(22 + 32 + 32);
    key.extend_from_slice(b"gov:subject-ballot:v1:");
    key.extend_from_slice(process_hash);
    key.extend_from_slice(subject.as_bytes());
    key
}

fn vote_key(proposal_id: &ProposalId, voter: &Did) -> Vec<u8> {
    format!("gov:vote:{}:{}", proposal_id.0, voter).into_bytes()
}

fn vote_key_prefix(proposal_id: &ProposalId) -> Vec<u8> {
    format!("gov:vote:{}:", proposal_id.0).into_bytes()
}

fn delegation_key(id: &DelegationId) -> Vec<u8> {
    format!("gov:delegation:{}", id.0).into_bytes()
}

fn delegation_key_prefix() -> &'static [u8] {
    b"gov:delegation:"
}

fn proof_key(proposal_id: &ProposalId) -> Vec<u8> {
    format!("governance:proof:{}", proposal_id.0).into_bytes()
}

fn close_intent_key(id: &ProposalId) -> Vec<u8> {
    format!("gov:close-intent:{}", id.0).into_bytes()
}

fn close_intent_key_prefix() -> &'static [u8] {
    b"gov:close-intent:"
}

// ---- Utility ----

pub(crate) fn load_json<T: for<'a> serde::Deserialize<'a>>(
    store: &dyn Store,
    key: &[u8],
) -> Result<Option<T>> {
    match store.get(key)? {
        Some(v) => Ok(Some(serde_json::from_slice::<T>(&v)?)),
        None => Ok(None),
    }
}

/// Private durable wire for GEN-B recognition evidence.
///
/// `SubjectRecognitionV1` deliberately has no public serde/wire form. The
/// store persists its GEN-A proof bundle instead, then derives and verifies the
/// recognition again on every read.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredSubjectRecognitionWire {
    genesis_version: u16,
    context_kind: u8,
    context_id: String,
    context_salt: [u8; 32],
    inception_body_bytes: Vec<u8>,
    inception_witness: Vec<u8>,
    authorize_body_bytes: Vec<u8>,
    authorize_witness: Vec<u8>,
    recognition_hash: [u8; 32],
}

impl StoredSubjectRecognitionWire {
    fn verified(
        recognition: &SubjectRecognitionV1,
        genesis: &SubjectContextGenesisV1,
    ) -> Result<Self> {
        recognition.verify_against_genesis(genesis)?;
        Ok(Self {
            genesis_version: genesis.version,
            context_kind: genesis.context_kind.tag(),
            context_id: genesis.context_id.clone(),
            context_salt: *genesis.context_salt.as_bytes(),
            inception_body_bytes: genesis.inception_body_bytes.clone(),
            inception_witness: genesis.inception_witness.as_bytes().to_vec(),
            authorize_body_bytes: genesis.authorize_body_bytes.clone(),
            authorize_witness: genesis.authorize_witness.as_bytes().to_vec(),
            recognition_hash: *recognition.recognition_hash().as_bytes(),
        })
    }

    fn genesis(&self) -> Result<SubjectContextGenesisV1> {
        let inception_witness: [u8; 64] =
            self.inception_witness
                .clone()
                .try_into()
                .map_err(|v: Vec<u8>| {
                    anyhow::anyhow!(
                        "stored subject recognition has {}-byte inception witness, expected 64",
                        v.len()
                    )
                })?;
        let authorize_witness: [u8; 64] =
            self.authorize_witness
                .clone()
                .try_into()
                .map_err(|v: Vec<u8>| {
                    anyhow::anyhow!(
                        "stored subject recognition has {}-byte authorize witness, expected 64",
                        v.len()
                    )
                })?;
        Ok(SubjectContextGenesisV1 {
            version: self.genesis_version,
            context_kind: SubjectContextKind::GovernanceDomainV1,
            context_id: self.context_id.clone(),
            context_salt: ContextSalt::from_bytes(self.context_salt),
            inception_body_bytes: self.inception_body_bytes.clone(),
            inception_witness: WitnessSignature::from_bytes(inception_witness),
            authorize_body_bytes: self.authorize_body_bytes.clone(),
            authorize_witness: WitnessSignature::from_bytes(authorize_witness),
        })
    }

    fn derive(
        &self,
        domain_id: &GovernanceDomainId,
        subject: &SubjectId,
    ) -> Result<SubjectRecognitionV1> {
        if self.context_kind != SubjectContextKind::GovernanceDomainV1.tag() {
            anyhow::bail!(
                "stored subject recognition has unsupported context-kind tag {:#04x}",
                self.context_kind
            );
        }
        let genesis = self.genesis()?;
        let recognition = SubjectRecognitionV1::recognize_bootstrap_rehearsal(domain_id, &genesis)?;
        if recognition.subject() != subject {
            anyhow::bail!(
                "stored subject recognition derives subject {}, not key subject {}",
                recognition.subject(),
                subject
            );
        }
        if recognition.recognition_hash().as_bytes() != &self.recognition_hash {
            anyhow::bail!("stored subject recognition hash does not match its GEN-A evidence");
        }
        Ok(recognition)
    }

    fn authority_store(
        &self,
        domain_id: &GovernanceDomainId,
        subject: &SubjectId,
    ) -> Result<AuthorityStore> {
        self.derive(domain_id, subject)?;
        let genesis = self.genesis()?;
        let inception = AuthorityBody::decode(&genesis.inception_body_bytes)?;
        let authorize = AuthorityBody::decode(&genesis.authorize_body_bytes)?;
        let mut authority = AuthorityStore::new();
        authority.ingest(&SignedAuthorityEvent::new(
            inception,
            genesis.inception_witness,
        ))?;
        authority.ingest(&SignedAuthorityEvent::new(
            authorize,
            genesis.authorize_witness,
        ))?;
        Ok(authority)
    }
}

// ---- SledGovernanceStateStore ----

/// `icn_store::Store`-backed implementation of [`GovernanceStateStore`].
///
/// All key encoding is centralised here; the actor never constructs raw keys.
///
/// # No raw-handle accessor (#2864 A2)
///
/// A dependent crate holding this type cannot obtain the underlying
/// `dyn Store` from it: a raw handle would let it `put`/`delete` any key,
/// including a `gov:domain:*` record, without the monotonic check in
/// [`GovernanceStateStore::save_domain`]. The pair below guards that. The
/// control compiles; the `compile_fail` block differs from it only by the call
/// to the removed accessor, so it cannot pass for an unrelated reason.
///
/// ```
/// use icn_governance::GovernanceDomainId;
/// use icn_governance_actor::{GovernanceStateStore, SledGovernanceStateStore};
/// use icn_store::SledStore;
/// use std::sync::Arc;
///
/// let typed = SledGovernanceStateStore::new(Arc::new(SledStore::temporary().unwrap()));
/// let _ = typed.get_domain(&GovernanceDomainId::new("d")).unwrap();
/// ```
///
/// ```compile_fail
/// use icn_governance::GovernanceDomainId;
/// use icn_governance_actor::{GovernanceStateStore, SledGovernanceStateStore};
/// use icn_store::SledStore;
/// use std::sync::Arc;
///
/// let typed = SledGovernanceStateStore::new(Arc::new(SledStore::temporary().unwrap()));
/// let _ = typed.get_domain(&GovernanceDomainId::new("d")).unwrap();
/// let _raw = typed.as_store();
/// ```
pub struct SledGovernanceStateStore {
    store: Arc<dyn Store>,
}

impl SledGovernanceStateStore {
    /// Wrap an existing `Arc<dyn Store>`.
    pub fn new(store: Arc<dyn Store>) -> Self {
        Self { store }
    }

    fn subject_authority(
        &self,
        domain_id: &GovernanceDomainId,
        subject: &SubjectId,
    ) -> Result<AuthorityStore> {
        let bytes = self
            .store
            .get(&subject_recognition_key(domain_id, subject))?
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "missing subject recognition for domain '{}' and subject {}",
                    domain_id.0,
                    subject
                )
            })?;
        let wire: StoredSubjectRecognitionWire = serde_json::from_slice(&bytes)?;
        wire.authority_store(domain_id, subject)
    }

    fn verified_subject_snapshot(
        &self,
        proposal_id: &ProposalId,
    ) -> Result<VotingProcessSnapshotV1> {
        let snapshot = self
            .get_voting_process_snapshot(proposal_id)?
            .ok_or_else(|| {
                anyhow::anyhow!("missing voting-process snapshot for '{proposal_id}'")
            })?;
        let domain = self.get_domain(snapshot.domain_id())?.ok_or_else(|| {
            anyhow::anyhow!(
                "missing governance domain '{}' for voting-process snapshot",
                snapshot.domain_id().0
            )
        })?;
        if domain.human_actor_model() != HumanActorModel::ContextSubjectV1 {
            anyhow::bail!(
                "governance domain '{}' is not ContextSubjectV1; refusing subject ballot",
                snapshot.domain_id().0
            );
        }
        let proposal = self.get_proposal(snapshot.proposal_id())?.ok_or_else(|| {
            anyhow::anyhow!(
                "missing proposal '{}' for voting-process snapshot",
                snapshot.proposal_id().0
            )
        })?;
        if proposal.domain_id != *snapshot.domain_id() {
            anyhow::bail!(
                "proposal '{}' belongs to domain '{}', not snapshot domain '{}'",
                snapshot.proposal_id().0,
                proposal.domain_id.0,
                snapshot.domain_id().0
            );
        }
        let commitment = SemanticProposalCommitmentV1::from_payload(&proposal.payload)?;
        if commitment.proposal_hash() != snapshot.proposal_commitment_hash()
            || commitment.ordered_effect_hashes() != snapshot.ordered_effect_hashes()
        {
            anyhow::bail!(
                "voting-process commitment does not match the stored proposal '{}'",
                snapshot.proposal_id().0
            );
        }
        for entry in snapshot.electorate() {
            let admission = self
                .get_subject_admission(snapshot.domain_id(), entry.subject())?
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "missing subject admission for domain '{}' and subject {}",
                        snapshot.domain_id().0,
                        entry.subject()
                    )
                })?;
            if admission.admission_hash() != entry.admission_hash()
                || admission.recognition_hash() != entry.recognition_hash()
            {
                anyhow::bail!(
                    "stored subject admission for {} does not match the frozen electorate",
                    entry.subject()
                );
            }
            let recognition = self
                .get_subject_recognition(snapshot.domain_id(), entry.subject())?
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "missing subject recognition for domain '{}' and subject {}",
                        snapshot.domain_id().0,
                        entry.subject()
                    )
                })?;
            if recognition.recognition_hash() != entry.recognition_hash() {
                anyhow::bail!(
                    "stored subject recognition for {} does not match the frozen electorate",
                    entry.subject()
                );
            }
        }
        Ok(snapshot)
    }

    fn verify_stored_subject_ballot(
        &self,
        snapshot: &VotingProcessSnapshotV1,
        expected_subject: &SubjectId,
        bytes: &[u8],
    ) -> Result<VerifiedMemberVoteActionV1> {
        let bundle = EvidenceBundle::decode(bytes)?;
        if bundle.subject() != *expected_subject {
            anyhow::bail!(
                "stored subject ballot names subject {}, not slot subject {}",
                bundle.subject(),
                expected_subject
            );
        }
        let authority = bundle.admit()?;
        Ok(verify_member_vote_action(
            bundle.act(),
            snapshot,
            &authority,
        )?)
    }

    /// Raw KV access to the inner store, for this module's own tests that
    /// corrupt a stored row on purpose.
    ///
    /// Test-only by design (#2864 A2). It used to be `pub` and name the gossip
    /// ingress as its motivating caller; that ingress no longer applies
    /// replicated state and holds no store handle at all (see
    /// `actor::observe_replicated_governance_message`), so the only remaining
    /// caller is a test. A public raw accessor would let any holder of this type
    /// bypass the monotonic check in `save_domain`.
    #[cfg(test)]
    pub(crate) fn as_store(&self) -> &dyn Store {
        self.store.as_ref()
    }
}

/// Upper bound on read→validate→compare-and-put rounds in `save_domain`.
///
/// Every lost round means another writer's write landed, so the system as a
/// whole makes progress; the bound only stops one caller from spinning forever
/// against a pathological writer. Exhaustion fails closed.
pub(crate) const SAVE_DOMAIN_MAX_ATTEMPTS: usize = 16;

/// Bound on `save_proposal` retries under concurrent writers; matches
/// [`SAVE_DOMAIN_MAX_ATTEMPTS`].
pub(crate) const SAVE_PROPOSAL_MAX_ATTEMPTS: usize = SAVE_DOMAIN_MAX_ATTEMPTS;

/// Why a proposal write was refused. Nothing is written when one is returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProposalWriteRefused {
    /// `create_proposal` found a row already stored under this id.
    AlreadyExists { proposal: String },
    /// The write would move the proposal to another governance domain.
    DomainChange {
        proposal: String,
        stored: String,
        requested: String,
    },
    /// The stored proposal is closed and the write would change it.
    ClosedIsFinal { proposal: String },
    /// The stored row cannot be decoded, so it cannot be shown to permit the
    /// write; it is refused, never overwritten.
    Unreadable { proposal: String, reason: String },
    /// Concurrent writers kept changing the row; the caller may retry.
    Contended { proposal: String },
    /// The write would change a field that is fixed when the proposal is created
    /// (see [`PROPOSAL_FIELDS_FIXED_AT_CREATION`]).
    ImmutableField {
        proposal: String,
        field: &'static str,
    },
    /// The write changes the state in a way no typed lifecycle command does (see
    /// [`permitted_state_change`]): a backward move, a skipped step that no command
    /// performs, or an in-place edit of the current state's fields.
    IllegalTransition {
        proposal: String,
        stored: &'static str,
        requested: &'static str,
    },
}

impl std::fmt::Display for ProposalWriteRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyExists { proposal } => write!(
                f,
                "Proposal '{proposal}' already exists; a proposal id cannot be reused"
            ),
            Self::DomainChange {
                proposal,
                stored,
                requested,
            } => write!(
                f,
                "Proposal '{proposal}' belongs to domain '{stored}'; refusing to move it to \
                 '{requested}'"
            ),
            Self::ClosedIsFinal { proposal } => write!(
                f,
                "Proposal '{proposal}' is closed and its state is final; refusing to rewrite it"
            ),
            Self::Unreadable { proposal, reason } => write!(
                f,
                "Proposal '{proposal}': stored record cannot be read ({reason}); refusing to \
                 overwrite it"
            ),
            Self::ImmutableField { proposal, field } => write!(
                f,
                "Proposal '{proposal}': `{field}` is fixed at creation; refusing to change it"
            ),
            Self::IllegalTransition {
                proposal,
                stored,
                requested,
            } => write!(
                f,
                "Proposal '{proposal}' is {stored}; no lifecycle command moves it to {requested}"
            ),
            Self::Contended { proposal } => write!(
                f,
                "Proposal '{proposal}': gave up saving after {SAVE_PROPOSAL_MAX_ATTEMPTS} \
                 attempts because concurrent writers kept changing the record"
            ),
        }
    }
}

impl std::error::Error for ProposalWriteRefused {}

/// Proposal field-transition matrix for the update path (`save_proposal`).
///
/// Derived from every production writer (S27 inventory): proposals are created by
/// `CreateProposal`, and every later write goes through one of the lifecycle methods on
/// `Proposal` (`start_deliberation`, `end_deliberation_and_open`, `force_end_deliberation`,
/// `open`, `close`, `cancel`, `veto`, `force_close`) or a close-journal replay. Those
/// change only `state` and `updated_at`. No writer edits a Draft's content: Draft editing
/// is not a supported operation, so there is nothing legitimate to preserve here. If it is
/// ever added, it must be its own typed transition, not a relaxation of this list.
///
/// | field | update path |
/// |---|---|
/// | `id`, `domain_id` | fixed (domain checked separately: `DomainChange`) |
/// | `proposer` | fixed (authorship) |
/// | `title`, `description`, `payload`, `scope`, `action_items_on_accept` | fixed (decision content) |
/// | `created_at` | fixed |
/// | `state` | forward only: Draft → Deliberation → Open → closed (closed is final) |
/// | `updated_at` | free |
pub const PROPOSAL_FIELDS_FIXED_AT_CREATION: [&str; 8] = [
    "id",
    "proposer",
    "title",
    "description",
    "payload",
    "scope",
    "action_items_on_accept",
    "created_at",
];

fn state_name(state: &icn_governance::ProposalState) -> &'static str {
    use icn_governance::ProposalState as S;
    match state {
        S::Draft => "Draft",
        S::Deliberation { .. } => "Deliberation",
        S::Open { .. } => "Open",
        S::Accepted { .. } => "Accepted",
        S::Rejected { .. } => "Rejected",
        S::NoQuorum { .. } => "NoQuorum",
        S::Cancelled { .. } => "Cancelled",
        S::Vetoed { .. } => "Vetoed",
        S::ForceClosed { .. } => "ForceClosed",
    }
}

/// The proposal state machine as the typed lifecycle commands implement it (each row is a
/// precondition in `icn_governance::Proposal`), not a phase ordering:
///
/// | from | to | command |
/// |---|---|---|
/// | Draft | Deliberation | `start_deliberation` |
/// | Draft | Open | `open` (skipping deliberation is a typed command) |
/// | Deliberation | Open | `end_deliberation_and_open`, `force_end_deliberation` |
/// | Open | any closed state | `close` |
/// | Draft, Deliberation, Open | Cancelled / Vetoed | `cancel` / `veto` |
/// | Deliberation, Open | ForceClosed | `force_close` |
///
/// An unchanged state (an `updated_at`-only rewrite or an idempotent replay) is permitted. No
/// writer edits the fields of the current state in place (S27 audit), so that is refused,
/// as is everything not in the table (for example Draft → Accepted, Open → Deliberation).
/// Closed states are final and handled before this (`ClosedIsFinal`).
pub fn permitted_state_change(
    from: &icn_governance::ProposalState,
    to: &icn_governance::ProposalState,
) -> bool {
    use icn_governance::ProposalState as S;
    if from == to {
        return true;
    }
    match (from, to) {
        (S::Draft, S::Deliberation { .. } | S::Open { .. }) => true,
        (S::Deliberation { .. }, S::Open { .. }) => true,
        (S::Open { .. }, t) if t.is_closed() => true,
        (
            S::Draft | S::Deliberation { .. } | S::Open { .. },
            S::Cancelled { .. } | S::Vetoed { .. },
        ) => true,
        (S::Deliberation { .. }, S::ForceClosed { .. }) => true,
        _ => false,
    }
}

/// Decide whether `next` may replace the stored proposal bytes `stored`.
fn check_proposal_overwrite(stored: &[u8], next: &Proposal) -> Result<()> {
    let existing: Proposal =
        serde_json::from_slice(stored).map_err(|e| ProposalWriteRefused::Unreadable {
            proposal: next.id.0.clone(),
            reason: e.to_string(),
        })?;
    if existing.domain_id != next.domain_id {
        return Err(ProposalWriteRefused::DomainChange {
            proposal: next.id.0.clone(),
            stored: existing.domain_id.0,
            requested: next.domain_id.0.clone(),
        }
        .into());
    }
    if existing.state.is_closed() && serde_json::to_value(&existing)? != serde_json::to_value(next)?
    {
        return Err(ProposalWriteRefused::ClosedIsFinal {
            proposal: next.id.0.clone(),
        }
        .into());
    }
    let (old, new) = (
        serde_json::to_value(&existing)?,
        serde_json::to_value(next)?,
    );
    for field in PROPOSAL_FIELDS_FIXED_AT_CREATION {
        if old.get(field) != new.get(field) {
            return Err(ProposalWriteRefused::ImmutableField {
                proposal: next.id.0.clone(),
                field,
            }
            .into());
        }
    }
    if !permitted_state_change(&existing.state, &next.state) {
        return Err(ProposalWriteRefused::IllegalTransition {
            proposal: next.id.0.clone(),
            stored: state_name(&existing.state),
            requested: state_name(&next.state),
        }
        .into());
    }
    Ok(())
}

impl GovernanceStateStore for SledGovernanceStateStore {
    // --- Domains ---

    fn get_domain(&self, id: &GovernanceDomainId) -> Result<Option<GovernanceDomain>> {
        load_json(self.store.as_ref(), &domain_key(id))
    }

    fn save_domain(&self, domain: &GovernanceDomain) -> Result<()> {
        // Refuse a mixed-actor-model domain at write time; it could not be
        // loaded back, so persisting it would poison `list_domains`.
        domain.check_actor_model_invariant()?;
        let id = GovernanceDomainId(domain.id.0.clone());
        let key = domain_key(&id);
        let new_bytes = serde_json::to_vec(domain)?;

        // Monotonic actor model: a stored `ContextSubjectV1` domain is never
        // replaced by a record that is not. The check is made against the exact
        // bytes that the write then replaces, by compare-and-put, so a second
        // writer landing between the read and the write turns into a conflict
        // that is re-read and re-validated, not into a lost update.
        for _ in 0..SAVE_DOMAIN_MAX_ATTEMPTS {
            let current = self.store.get(&key)?;
            if let Some(bytes) = current.as_deref() {
                // An unreadable record cannot be proven not to be a Subject
                // domain, so it is refused, never overwritten.
                let existing: GovernanceDomain = serde_json::from_slice(bytes).map_err(|e| {
                    anyhow::anyhow!(
                        "Domain '{}': stored record cannot be read ({e}); refusing to overwrite it",
                        id.0
                    )
                })?;
                if existing.human_actor_model() == HumanActorModel::ContextSubjectV1
                    && domain.human_actor_model() != HumanActorModel::ContextSubjectV1
                {
                    return Err(ActorModelError::ModeChangeRefused {
                        domain: id.0.clone(),
                    }
                    .into());
                }
            }
            match self
                .store
                .compare_and_put(&key, current.as_deref(), &new_bytes)?
            {
                CompareAndPut::Applied => return Ok(()),
                // Someone else wrote first. Re-read and re-validate.
                CompareAndPut::Conflict { .. } => continue,
            }
        }
        anyhow::bail!(
            "Domain '{}': gave up saving after {SAVE_DOMAIN_MAX_ATTEMPTS} attempts \
             because concurrent writers kept changing the record",
            id.0
        )
    }

    fn list_domains(&self) -> Result<Vec<GovernanceDomain>> {
        let rows = self.store.scan(domain_key_prefix())?;
        rows.into_iter()
            .map(|(_k, v)| Ok(serde_json::from_slice::<GovernanceDomain>(&v)?))
            .collect()
    }

    // --- Institutional domains ---

    fn get_institutional_domain(
        &self,
        id: &GovernanceDomainId,
    ) -> Result<Option<InstitutionalDomain>> {
        load_json(self.store.as_ref(), &institutional_domain_key(id))
    }

    fn save_institutional_domain(&self, domain: &InstitutionalDomain) -> Result<()> {
        self.store.put(
            &institutional_domain_key(&domain.domain_id),
            &serde_json::to_vec(domain)?,
        )
    }

    // --- DomainPolicy bodies ---

    fn get_domain_policy_body(&self, id: &DomainPolicyId) -> Result<Option<Vec<u8>>> {
        match self.store.get(&domain_policy_body_key(id))? {
            Some(bytes) => {
                // The key IS the content hash, so a stored body that no longer
                // re-hashes to its key is corruption. Fail closed rather than
                // hand back mismatched bytes.
                let actual = DomainPolicyId::from_content(&bytes);
                if &actual != id {
                    anyhow::bail!(
                        "domain policy body integrity check failed: body under {id} hashes to {actual}"
                    );
                }
                Ok(Some(bytes))
            }
            None => Ok(None),
        }
    }

    fn save_domain_policy_body(&self, id: &DomainPolicyId, content: &[u8]) -> Result<()> {
        // Refuse to file a body under a key it does not hash to, so the keyspace
        // stays an honest content address.
        let actual = DomainPolicyId::from_content(content);
        if &actual != id {
            anyhow::bail!(
                "domain policy body integrity check failed: content hashes to {actual}, not the claimed {id}"
            );
        }
        self.store.put(&domain_policy_body_key(id), content)
    }

    // --- Proposals ---

    fn get_proposal(&self, id: &ProposalId) -> Result<Option<Proposal>> {
        load_json(self.store.as_ref(), &proposal_key(id))
    }

    fn save_proposal(&self, proposal: &Proposal) -> Result<()> {
        let key = proposal_key(&proposal.id);
        let new_bytes = serde_json::to_vec(proposal)?;
        // The checks are made against the exact bytes the write replaces, by
        // compare-and-put: a writer landing between the read and the write
        // turns into a conflict that is re-read and re-checked.
        for _ in 0..SAVE_PROPOSAL_MAX_ATTEMPTS {
            let current = self.store.get(&key)?;
            if let Some(stored) = current.as_deref() {
                check_proposal_overwrite(stored, proposal)?;
            }
            match self
                .store
                .compare_and_put(&key, current.as_deref(), &new_bytes)?
            {
                CompareAndPut::Applied => return Ok(()),
                CompareAndPut::Conflict { .. } => continue,
            }
        }
        Err(ProposalWriteRefused::Contended {
            proposal: proposal.id.0.clone(),
        }
        .into())
    }

    fn create_proposal(&self, proposal: &Proposal) -> Result<()> {
        let key = proposal_key(&proposal.id);
        let bytes = serde_json::to_vec(proposal)?;
        match self.store.compare_and_put(&key, None, &bytes)? {
            CompareAndPut::Applied => Ok(()),
            CompareAndPut::Conflict { .. } => Err(ProposalWriteRefused::AlreadyExists {
                proposal: proposal.id.0.clone(),
            }
            .into()),
        }
    }

    fn list_proposals(&self) -> Result<Vec<Proposal>> {
        let rows = self.store.scan(proposal_key_prefix())?;
        rows.into_iter()
            .map(|(_k, v)| Ok(serde_json::from_slice::<Proposal>(&v)?))
            .collect()
    }

    // --- Subject-mode recognition, admission, and process snapshots ---

    fn get_subject_recognition(
        &self,
        domain_id: &GovernanceDomainId,
        subject: &SubjectId,
    ) -> Result<Option<SubjectRecognitionV1>> {
        let key = subject_recognition_key(domain_id, subject);
        match self.store.get(&key)? {
            Some(bytes) => {
                let wire: StoredSubjectRecognitionWire = serde_json::from_slice(&bytes)?;
                Ok(Some(wire.derive(domain_id, subject)?))
            }
            None => Ok(None),
        }
    }

    fn create_subject_recognition(
        &self,
        recognition: &SubjectRecognitionV1,
        genesis: &SubjectContextGenesisV1,
    ) -> Result<()> {
        let domain = self.get_domain(recognition.domain_id())?.ok_or_else(|| {
            anyhow::anyhow!(
                "missing governance domain '{}' for subject recognition",
                recognition.domain_id().0
            )
        })?;
        if domain.human_actor_model() != HumanActorModel::ContextSubjectV1 {
            anyhow::bail!(
                "governance domain '{}' is not ContextSubjectV1; refusing subject recognition",
                recognition.domain_id().0
            );
        }

        let wire = StoredSubjectRecognitionWire::verified(recognition, genesis)?;
        let bytes = serde_json::to_vec(&wire)?;
        let key = subject_recognition_key(recognition.domain_id(), recognition.subject());
        match self.store.compare_and_put(&key, None, &bytes)? {
            CompareAndPut::Applied => Ok(()),
            CompareAndPut::Conflict { current } if current.as_deref() == Some(bytes.as_slice()) => {
                Ok(())
            }
            CompareAndPut::Conflict { .. } => anyhow::bail!(
                "different subject recognition already exists for domain '{}' and subject {}",
                recognition.domain_id().0,
                recognition.subject()
            ),
        }
    }

    fn get_subject_admission(
        &self,
        domain_id: &GovernanceDomainId,
        subject: &SubjectId,
    ) -> Result<Option<SubjectAdmissionV1>> {
        load_json(
            self.store.as_ref(),
            &subject_admission_key(domain_id, subject),
        )
    }

    fn create_subject_admission(&self, admission: &SubjectAdmissionV1) -> Result<()> {
        let domain = self.get_domain(admission.domain_id())?.ok_or_else(|| {
            anyhow::anyhow!(
                "missing governance domain '{}' for subject admission",
                admission.domain_id().0
            )
        })?;
        if domain.human_actor_model() != HumanActorModel::ContextSubjectV1 {
            anyhow::bail!(
                "governance domain '{}' is not ContextSubjectV1; refusing subject admission",
                admission.domain_id().0
            );
        }

        let recognition = self
            .get_subject_recognition(admission.domain_id(), admission.subject())?
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "missing subject recognition for domain '{}' and subject {}",
                    admission.domain_id().0,
                    admission.subject()
                )
            })?;
        if recognition.recognition_hash() != admission.recognition_hash() {
            anyhow::bail!(
                "stored subject recognition for {} does not match the admission",
                admission.subject()
            );
        }

        let key = subject_admission_key(admission.domain_id(), admission.subject());
        let bytes = serde_json::to_vec(admission)?;
        match self.store.compare_and_put(&key, None, &bytes)? {
            CompareAndPut::Applied => Ok(()),
            CompareAndPut::Conflict { current } if current.as_deref() == Some(bytes.as_slice()) => {
                Ok(())
            }
            CompareAndPut::Conflict { .. } => anyhow::bail!(
                "different subject admission already exists for domain '{}' and subject {}",
                admission.domain_id().0,
                admission.subject()
            ),
        }
    }

    fn get_voting_process_snapshot(
        &self,
        proposal_id: &ProposalId,
    ) -> Result<Option<VotingProcessSnapshotV1>> {
        load_json(
            self.store.as_ref(),
            &voting_process_snapshot_key(proposal_id),
        )
    }

    fn create_voting_process_snapshot(&self, snapshot: &VotingProcessSnapshotV1) -> Result<()> {
        let domain = self.get_domain(snapshot.domain_id())?.ok_or_else(|| {
            anyhow::anyhow!(
                "missing governance domain '{}' for voting-process snapshot",
                snapshot.domain_id().0
            )
        })?;
        if domain.human_actor_model() != HumanActorModel::ContextSubjectV1 {
            anyhow::bail!(
                "governance domain '{}' is not ContextSubjectV1; refusing voting-process snapshot",
                snapshot.domain_id().0
            );
        }

        let proposal = self.get_proposal(snapshot.proposal_id())?.ok_or_else(|| {
            anyhow::anyhow!(
                "missing proposal '{}' for voting-process snapshot",
                snapshot.proposal_id().0
            )
        })?;
        if proposal.domain_id != *snapshot.domain_id() {
            anyhow::bail!(
                "proposal '{}' belongs to domain '{}', not snapshot domain '{}'",
                snapshot.proposal_id().0,
                proposal.domain_id.0,
                snapshot.domain_id().0
            );
        }

        let commitment = SemanticProposalCommitmentV1::from_payload(&proposal.payload)?;
        if commitment.proposal_hash() != snapshot.proposal_commitment_hash()
            || commitment.ordered_effect_hashes() != snapshot.ordered_effect_hashes()
        {
            anyhow::bail!(
                "voting-process commitment does not match the stored proposal '{}'",
                snapshot.proposal_id().0
            );
        }

        for entry in snapshot.electorate() {
            let stored = self
                .get_subject_admission(snapshot.domain_id(), entry.subject())?
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "missing subject admission for domain '{}' and subject {}",
                        snapshot.domain_id().0,
                        entry.subject()
                    )
                })?;
            if stored.admission_hash() != entry.admission_hash()
                || stored.recognition_hash() != entry.recognition_hash()
            {
                anyhow::bail!(
                    "stored subject admission for {} does not match the frozen electorate",
                    entry.subject()
                );
            }
        }

        let key = voting_process_snapshot_key(snapshot.proposal_id());
        let bytes = serde_json::to_vec(snapshot)?;
        match self.store.compare_and_put(&key, None, &bytes)? {
            CompareAndPut::Applied => Ok(()),
            CompareAndPut::Conflict { current } if current.as_deref() == Some(bytes.as_slice()) => {
                Ok(())
            }
            CompareAndPut::Conflict { .. } => anyhow::bail!(
                "different voting-process snapshot already exists for proposal '{}'",
                snapshot.proposal_id().0
            ),
        }
    }

    fn get_subject_ballot(
        &self,
        proposal_id: &ProposalId,
        subject: &SubjectId,
    ) -> Result<Option<VerifiedMemberVoteActionV1>> {
        let snapshot = self.verified_subject_snapshot(proposal_id)?;
        let key = subject_ballot_key(snapshot.process_hash(), subject);
        match self.store.get(&key)? {
            Some(bytes) => Ok(Some(
                self.verify_stored_subject_ballot(&snapshot, subject, &bytes)?,
            )),
            None => Ok(None),
        }
    }

    fn create_subject_ballot(
        &self,
        proposal_id: &ProposalId,
        signed: &SignedDeviceAct,
    ) -> Result<VerifiedMemberVoteActionV1> {
        let snapshot = self.verified_subject_snapshot(proposal_id)?;
        let authority = self.subject_authority(snapshot.domain_id(), &signed.act.subject)?;
        let verified = verify_member_vote_action(signed, &snapshot, &authority)?;
        let bundle = EvidenceBundle::assemble(&authority, signed)?;
        let bytes = bundle.canonical_bytes();
        let key = subject_ballot_key(verified.process_hash(), verified.subject());
        match self.store.compare_and_put(&key, None, &bytes)? {
            CompareAndPut::Applied => Ok(verified),
            CompareAndPut::Conflict { current } => {
                let current = current.ok_or_else(|| {
                    anyhow::anyhow!("subject-ballot compare-and-put conflict omitted current row")
                })?;
                let stored =
                    self.verify_stored_subject_ballot(&snapshot, verified.subject(), &current)?;
                if stored.action_id() == verified.action_id() {
                    Ok(stored)
                } else {
                    anyhow::bail!(
                        "different subject ballot already exists for process {} and subject {}",
                        hex::encode(verified.process_hash()),
                        verified.subject()
                    )
                }
            }
        }
    }

    fn get_subject_vote_set(&self, proposal_id: &ProposalId) -> Result<SubjectVoteSetV1> {
        let snapshot = self.verified_subject_snapshot(proposal_id)?;
        let mut verified = Vec::new();
        for entry in snapshot.electorate() {
            let key = subject_ballot_key(snapshot.process_hash(), entry.subject());
            if let Some(bytes) = self.store.get(&key)? {
                verified.push(self.verify_stored_subject_ballot(
                    &snapshot,
                    entry.subject(),
                    &bytes,
                )?);
            }
        }
        Ok(SubjectVoteSetV1::from_verified(&snapshot, verified)?)
    }

    // --- Votes ---

    fn get_vote(&self, proposal_id: &ProposalId, voter: &Did) -> Result<Option<Vote>> {
        load_json(self.store.as_ref(), &vote_key(proposal_id, voter))
    }

    fn save_vote(&self, proposal_id: &ProposalId, vote: &Vote) -> Result<()> {
        self.store.put(
            &vote_key(proposal_id, &vote.voter),
            &serde_json::to_vec(vote)?,
        )
    }

    fn list_votes(&self, proposal_id: &ProposalId) -> Result<Vec<Vote>> {
        let prefix = vote_key_prefix(proposal_id);
        let rows = self.store.scan(&prefix)?;
        rows.into_iter()
            .map(|(_k, v)| Ok(serde_json::from_slice::<Vote>(&v)?))
            .collect()
    }

    // --- Delegations ---

    fn get_delegation(&self, id: &DelegationId) -> Result<Option<Delegation>> {
        load_json(self.store.as_ref(), &delegation_key(id))
    }

    fn save_delegation(&self, delegation: &Delegation) -> Result<()> {
        self.store.put(
            &delegation_key(&delegation.id),
            &serde_json::to_vec(delegation)?,
        )
    }

    fn list_all_delegations(&self) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        self.store.scan(delegation_key_prefix())
    }

    fn save_revoked_delegation(
        &self,
        delegation: &Delegation,
        revoked_at: Timestamp,
    ) -> Result<()> {
        let mut d = delegation.clone();
        d.revoked_at = Some(revoked_at);
        self.store
            .put(&delegation_key(&d.id), &serde_json::to_vec(&d)?)
    }

    // --- Proofs ---

    fn get_proof_bytes(&self, proposal_id: &ProposalId) -> Result<Option<Vec<u8>>> {
        self.store.get(&proof_key(proposal_id))
    }

    fn save_proof_bytes(&self, proposal_id: &ProposalId, proof: &[u8]) -> Result<()> {
        self.store.put(&proof_key(proposal_id), proof)
    }

    // --- Close journal ---

    fn save_close_intent(&self, entry: &CloseJournalEntry) -> Result<()> {
        self.store.put(
            &close_intent_key(&entry.proposal.id),
            &entry.to_stored_bytes()?,
        )?;
        // Force the write-ahead record durable BEFORE the caller writes any
        // cross-store provenance artifact. `Store::put` only buffers the sled
        // insert; without this fsync a crash could persist a Db-A governance
        // receipt while losing the unflushed intent in Db-B, reviving the
        // phantom-accepted half-close the journal exists to prevent.
        self.store.flush()
    }

    fn delete_close_intent(&self, proposal_id: &ProposalId) -> Result<()> {
        self.store.delete(&close_intent_key(proposal_id))
    }

    fn flush(&self) -> Result<()> {
        self.store.flush()
    }

    fn list_close_intents(&self) -> Result<Vec<CloseJournalEntry>> {
        let rows = self.store.scan(close_intent_key_prefix())?;
        rows.into_iter()
            .map(|(_k, v)| CloseJournalEntry::from_stored_bytes(&v))
            .collect()
    }

    fn get_close_intent(&self, proposal_id: &ProposalId) -> Result<Option<CloseJournalEntry>> {
        match self.store.get(&close_intent_key(proposal_id))? {
            Some(bytes) => Ok(Some(CloseJournalEntry::from_stored_bytes(&bytes)?)),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use icn_governance::BootstrapEntityType;
    use icn_store::SledStore;

    fn temp_store() -> SledGovernanceStateStore {
        SledGovernanceStateStore::new(Arc::new(SledStore::temporary().expect("temp sled")))
    }

    #[test]
    fn institutional_domain_round_trips() {
        let store = temp_store();
        let id = GovernanceDomainId::new("coop-alpha");
        assert!(store.get_institutional_domain(&id).unwrap().is_none());

        let domain = InstitutionalDomain::declare(id.clone(), BootstrapEntityType::Cooperative);
        store.save_institutional_domain(&domain).unwrap();

        let loaded = store
            .get_institutional_domain(&id)
            .unwrap()
            .expect("present after save");
        assert_eq!(loaded, domain);

        // Distinct key space: the GovernanceDomain get for the same id is
        // unaffected by the institutional-domain write.
        assert!(store.get_domain(&id).unwrap().is_none());
    }

    /// A `GovernanceStateStore` that does NOT override the institutional-domain
    /// methods must hit the fail-closed defaults (`Err`), never silent
    /// `Ok`/`None`. All other (required) methods are unreachable in this test.
    struct NoInstitutionalDomainStore;

    impl GovernanceStateStore for NoInstitutionalDomainStore {
        fn get_domain(&self, _: &GovernanceDomainId) -> Result<Option<GovernanceDomain>> {
            unimplemented!()
        }
        fn save_domain(&self, _: &GovernanceDomain) -> Result<()> {
            unimplemented!()
        }
        fn list_domains(&self) -> Result<Vec<GovernanceDomain>> {
            unimplemented!()
        }
        fn get_proposal(&self, _: &ProposalId) -> Result<Option<Proposal>> {
            unimplemented!()
        }
        fn save_proposal(&self, _: &Proposal) -> Result<()> {
            unimplemented!()
        }
        fn list_proposals(&self) -> Result<Vec<Proposal>> {
            unimplemented!()
        }
        fn get_vote(&self, _: &ProposalId, _: &Did) -> Result<Option<Vote>> {
            unimplemented!()
        }
        fn save_vote(&self, _: &ProposalId, _: &Vote) -> Result<()> {
            unimplemented!()
        }
        fn list_votes(&self, _: &ProposalId) -> Result<Vec<Vote>> {
            unimplemented!()
        }
        fn get_delegation(&self, _: &DelegationId) -> Result<Option<Delegation>> {
            unimplemented!()
        }
        fn save_delegation(&self, _: &Delegation) -> Result<()> {
            unimplemented!()
        }
        fn list_all_delegations(&self) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
            unimplemented!()
        }
        fn save_revoked_delegation(&self, _: &Delegation, _: Timestamp) -> Result<()> {
            unimplemented!()
        }
        fn get_proof_bytes(&self, _: &ProposalId) -> Result<Option<Vec<u8>>> {
            unimplemented!()
        }
        fn save_proof_bytes(&self, _: &ProposalId, _: &[u8]) -> Result<()> {
            unimplemented!()
        }
    }

    #[test]
    fn default_institutional_domain_methods_fail_closed() {
        let store = NoInstitutionalDomainStore;
        let id = GovernanceDomainId::new("coop-alpha");
        assert!(
            store.get_institutional_domain(&id).is_err(),
            "default get must fail closed, not return Ok(None)"
        );
        let domain = InstitutionalDomain::declare(id, BootstrapEntityType::Cooperative);
        assert!(
            store.save_institutional_domain(&domain).is_err(),
            "default save must fail closed, not silently succeed"
        );
    }

    #[test]
    fn domain_policy_body_round_trips() {
        let store = temp_store();
        let content: &[u8] = b"charter: { quorum: 0.5 }";
        let id = DomainPolicyId::from_content(content);
        assert!(store.get_domain_policy_body(&id).unwrap().is_none());

        store.save_domain_policy_body(&id, content).unwrap();

        let loaded = store
            .get_domain_policy_body(&id)
            .unwrap()
            .expect("present after save");
        assert_eq!(loaded.as_slice(), content);
    }

    #[test]
    fn domain_policy_body_missing_returns_none() {
        let store = temp_store();
        let id = DomainPolicyId::from_content(b"never stored");
        assert!(store.get_domain_policy_body(&id).unwrap().is_none());
    }

    #[test]
    fn domain_policy_body_key_is_content_addressed() {
        // The key is derived from the content, so identical bytes land on the
        // same key (natural dedup) and re-saving is idempotent.
        let store = temp_store();
        let content: &[u8] = b"identical policy text";
        let id_a = DomainPolicyId::from_content(content);
        let id_b = DomainPolicyId::from_content(content);
        assert_eq!(id_a, id_b, "content addressing is deterministic");

        store.save_domain_policy_body(&id_a, content).unwrap();
        store.save_domain_policy_body(&id_b, content).unwrap();

        let loaded = store
            .get_domain_policy_body(&id_a)
            .unwrap()
            .expect("present after save");
        assert_eq!(loaded.as_slice(), content);
    }

    #[test]
    fn domain_policy_body_corrupted_fails_closed() {
        // A stored body whose bytes do not hash to its key is corruption; the
        // read must fail closed, never hand back mismatched bytes.
        let store = temp_store();
        let id = DomainPolicyId::from_content(b"the real policy");
        store
            .as_store()
            .put(&domain_policy_body_key(&id), b"tampered bytes")
            .unwrap();
        assert!(
            store.get_domain_policy_body(&id).is_err(),
            "stored body that does not re-hash to its key must fail closed"
        );
    }

    #[test]
    fn domain_policy_body_save_rejects_id_content_mismatch() {
        // A caller-supplied id that does not hash the content is rejected, so a
        // body can never be filed under a key it does not hash to.
        let store = temp_store();
        let wrong_id = DomainPolicyId::from_content(b"some other policy");
        assert!(
            store
                .save_domain_policy_body(&wrong_id, b"the actual policy")
                .is_err(),
            "saving content under an id it does not hash to must fail closed"
        );
        assert!(
            store.get_domain_policy_body(&wrong_id).unwrap().is_none(),
            "the rejected save must not have written anything"
        );
    }

    #[test]
    fn domain_policy_body_default_impl_fails_closed() {
        let store = NoInstitutionalDomainStore;
        let id = DomainPolicyId::from_content(b"anything");
        assert!(
            store.get_domain_policy_body(&id).is_err(),
            "default get must fail closed, not return Ok(None)"
        );
        assert!(
            store.save_domain_policy_body(&id, b"anything").is_err(),
            "default save must fail closed, not silently succeed"
        );
    }

    #[test]
    fn create_proposal_default_impl_fails_closed() {
        // Every other method of this store panics if reached, so a default that
        // fell back to `get_proposal` + `save_proposal` would fail this test.
        let store = NoInstitutionalDomainStore;
        let p = Proposal::new(
            GovernanceDomainId::new("d"),
            icn_identity::IdentityBundle::generate()
                .unwrap()
                .did()
                .clone(),
            "t".into(),
            "d".into(),
            icn_governance::ProposalPayload::Text { body: "b".into() },
        );
        assert!(store.create_proposal(&p).is_err());
    }
}

/// Test-only decorator for deterministic interleavings against a real sled.
#[cfg(test)]
pub(crate) mod test_support {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use icn_store::{
        CompareAndPut, CompareAndPutUnsupported, ContentHash, ReplicaMetadata, SledStore, Store,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    /// Called after every `get` of the armed key, with the underlying store and
    /// the 1-based count of such reads. The hook plays "another writer".
    pub type GetHook = Box<dyn Fn(&SledStore, usize) + Send + Sync>;

    pub struct HookStore {
        pub inner: SledStore,
        hook: Mutex<Option<(Vec<u8>, GetHook)>>,
        gets: AtomicUsize,
        /// `false` models a backend that does not override `compare_and_put`.
        forward_cas: bool,
    }

    impl HookStore {
        pub fn new(forward_cas: bool) -> Self {
            Self {
                inner: SledStore::temporary().expect("temp sled"),
                hook: Mutex::new(None),
                gets: AtomicUsize::new(0),
                forward_cas,
            }
        }
        pub fn arm(&self, key: Vec<u8>, hook: GetHook) {
            *self.hook.lock().unwrap() = Some((key, hook));
        }
        pub fn reads_of_armed_key(&self) -> usize {
            self.gets.load(Ordering::SeqCst)
        }
    }

    impl Store for HookStore {
        fn get(&self, key: &[u8]) -> anyhow::Result<Option<Vec<u8>>> {
            // The value is read BEFORE the hook runs, so the caller holds a
            // view that the hook then makes stale: a deterministic race.
            let seen = self.inner.get(key)?;
            if let Some((armed, hook)) = self.hook.lock().unwrap().as_ref() {
                if armed.as_slice() == key {
                    let n = self.gets.fetch_add(1, Ordering::SeqCst) + 1;
                    hook(&self.inner, n);
                }
            }
            Ok(seen)
        }
        fn put(&self, key: &[u8], value: &[u8]) -> anyhow::Result<()> {
            self.inner.put(key, value)
        }
        fn delete(&self, key: &[u8]) -> anyhow::Result<()> {
            self.inner.delete(key)
        }
        fn delete_atomic(&self, keys: &[Vec<u8>]) -> anyhow::Result<()> {
            self.inner.delete_atomic(keys)
        }
        fn scan(&self, prefix: &[u8]) -> anyhow::Result<Vec<(Vec<u8>, Vec<u8>)>> {
            self.inner.scan(prefix)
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
        fn compare_and_put(
            &self,
            key: &[u8],
            expected: Option<&[u8]>,
            new: &[u8],
        ) -> anyhow::Result<CompareAndPut> {
            if self.forward_cas {
                self.inner.compare_and_put(key, expected, new)
            } else {
                Err(CompareAndPutUnsupported.into())
            }
        }
    }
}

/// `save_domain` must never turn a persisted `ContextSubjectV1` domain back
/// into a legacy one, for any cooperating writer going through this API.
#[cfg(test)]
mod monotonic_domain_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::test_support::HookStore;
    use super::*;
    use icn_governance::{ActorModelError, GovernanceConfig, HumanActorModel, MembershipConfig};
    use icn_identity::IdentityBundle;
    use icn_store::{CompareAndPutUnsupported, Store};

    fn legacy(id: &str, name: &str) -> GovernanceDomain {
        let mut config = GovernanceConfig::cooperative_default();
        config.membership =
            MembershipConfig::static_list(vec![IdentityBundle::generate().unwrap().did().clone()]);
        GovernanceDomain::with_id(GovernanceDomainId::new(id), name.to_string(), config)
    }

    fn subject(id: &str) -> GovernanceDomain {
        let mut config = GovernanceConfig::cooperative_default();
        config.membership = MembershipConfig::static_list(vec![]);
        GovernanceDomain::with_id(GovernanceDomainId::new(id), id.to_string(), config)
            .with_human_actor_model(HumanActorModel::ContextSubjectV1)
            .unwrap()
    }

    fn key(id: &str) -> Vec<u8> {
        domain_key(&GovernanceDomainId::new(id))
    }

    fn typed(store: &Arc<HookStore>) -> SledGovernanceStateStore {
        SledGovernanceStateStore::new(store.clone())
    }

    fn stored(store: &HookStore, id: &str) -> Option<Vec<u8>> {
        store.inner.get(&key(id)).unwrap()
    }

    fn stored_model(store: &HookStore, id: &str) -> HumanActorModel {
        let bytes = stored(store, id).expect("record present");
        serde_json::from_slice::<GovernanceDomain>(&bytes)
            .unwrap()
            .human_actor_model()
    }

    fn assert_mode_change_refused(err: anyhow::Error) {
        assert!(
            matches!(
                err.downcast_ref::<ActorModelError>(),
                Some(ActorModelError::ModeChangeRefused { .. })
            ),
            "expected ModeChangeRefused, got: {err:#}"
        );
    }

    #[test]
    fn creating_an_absent_domain_succeeds_in_both_models() {
        let store = Arc::new(HookStore::new(true));
        let s = typed(&store);
        s.save_domain(&legacy("l", "l")).unwrap();
        s.save_domain(&subject("s")).unwrap();
        assert_eq!(
            stored_model(&store, "l"),
            HumanActorModel::LegacyPrincipalV0
        );
        assert_eq!(stored_model(&store, "s"), HumanActorModel::ContextSubjectV1);
    }

    #[test]
    fn legacy_serialization_and_replacement_are_unchanged() {
        let store = Arc::new(HookStore::new(true));
        let s = typed(&store);
        let first = legacy("d", "first");
        s.save_domain(&first).unwrap();
        let second = legacy("d", "second");
        s.save_domain(&second).unwrap();
        let bytes = stored(&store, "d").unwrap();
        assert_eq!(bytes, serde_json::to_vec(&second).unwrap());
        // The legacy wire form carries no actor-model field.
        assert!(!String::from_utf8(bytes)
            .unwrap()
            .contains("human_actor_model"));
    }

    #[test]
    fn subject_to_subject_update_and_legacy_to_subject_are_allowed_at_the_store() {
        let store = Arc::new(HookStore::new(true));
        let s = typed(&store);
        s.save_domain(&subject("s")).unwrap();
        s.save_domain(&subject("s")).unwrap();
        // Whether a legacy domain may become Subject-mode is the domain
        // builder's rule (no members may be dropped); the store only forbids
        // leaving Subject mode.
        s.save_domain(&legacy("l", "l")).unwrap();
        s.save_domain(&subject("l")).unwrap();
        assert_eq!(stored_model(&store, "l"), HumanActorModel::ContextSubjectV1);
    }

    #[test]
    fn subject_to_legacy_is_refused_and_leaves_the_record_byte_identical() {
        let store = Arc::new(HookStore::new(true));
        let s = typed(&store);
        s.save_domain(&subject("d")).unwrap();
        let before = stored(&store, "d").unwrap();
        assert_mode_change_refused(s.save_domain(&legacy("d", "evil")).unwrap_err());
        assert_eq!(stored(&store, "d").unwrap(), before);
    }

    /// The deterministic race. The legacy writer's first view of the key is
    /// "absent"; a second writer then persists a Subject domain; the legacy
    /// writer proceeds on its stale view. It must not win.
    #[test]
    fn stale_legacy_writer_cannot_overwrite_an_interleaved_subject_write() {
        let store = Arc::new(HookStore::new(true));
        let subject_bytes = serde_json::to_vec(&subject("d")).unwrap();
        let injected = subject_bytes.clone();
        store.arm(
            key("d"),
            Box::new(move |inner, n| {
                if n == 1 {
                    inner.put(&key("d"), &injected).unwrap();
                }
            }),
        );
        let err = typed(&store)
            .save_domain(&legacy("d", "stale"))
            .expect_err("a stale legacy write must not replace a Subject domain");
        assert_mode_change_refused(err);
        assert_eq!(stored(&store, "d").unwrap(), subject_bytes);
    }

    /// A conflict with a harmless concurrent write is retried against the
    /// freshly read record rather than failing or clobbering it blindly.
    #[test]
    fn a_conflicting_legacy_write_is_revalidated_and_then_applied() {
        let store = Arc::new(HookStore::new(true));
        let intruder = serde_json::to_vec(&legacy("d", "intruder")).unwrap();
        store.arm(
            key("d"),
            Box::new(move |inner, n| {
                if n == 1 {
                    inner.put(&key("d"), &intruder).unwrap();
                }
            }),
        );
        let mine = legacy("d", "mine");
        typed(&store).save_domain(&mine).unwrap();
        assert_eq!(
            stored(&store, "d").unwrap(),
            serde_json::to_vec(&mine).unwrap()
        );
        assert_eq!(store.reads_of_armed_key(), 2, "one stale read, one retry");
    }

    /// A writer that keeps winning exhausts the bound, which fails closed.
    #[test]
    fn retry_exhaustion_fails_closed_without_overwriting() {
        let store = Arc::new(HookStore::new(true));
        store.arm(
            key("d"),
            Box::new(|inner, n| {
                let other = serde_json::to_vec(&legacy("d", &format!("w{n}"))).unwrap();
                inner.put(&key("d"), &other).unwrap();
            }),
        );
        let err = typed(&store)
            .save_domain(&legacy("d", "mine"))
            .expect_err("must give up");
        assert!(format!("{err:#}").contains("concurrent"), "{err:#}");
        assert_eq!(store.reads_of_armed_key(), SAVE_DOMAIN_MAX_ATTEMPTS);
        let last = format!("w{SAVE_DOMAIN_MAX_ATTEMPTS}");
        let kept: GovernanceDomain = serde_json::from_slice(&stored(&store, "d").unwrap()).unwrap();
        assert_eq!(kept.name, last, "the writer's own record must not land");
    }

    #[test]
    fn an_unreadable_existing_record_is_refused_not_overwritten() {
        let store = Arc::new(HookStore::new(true));
        store.inner.put(&key("d"), b"\xff not a domain").unwrap();
        let err = typed(&store).save_domain(&legacy("d", "x")).unwrap_err();
        assert!(format!("{err:#}").contains("cannot be read"), "{err:#}");
        assert_eq!(stored(&store, "d").unwrap(), b"\xff not a domain".to_vec());
    }

    #[test]
    fn a_backend_without_atomic_compare_and_put_fails_closed_and_writes_nothing() {
        let store = Arc::new(HookStore::new(false));
        let err = typed(&store).save_domain(&legacy("d", "x")).unwrap_err();
        assert!(
            err.downcast_ref::<CompareAndPutUnsupported>().is_some(),
            "{err:#}"
        );
        assert!(stored(&store, "d").is_none());
    }

    /// Real threads, real sled, no hooks. Whatever the interleaving, a Subject
    /// write that returned Ok must still be what is stored at the end.
    #[test]
    fn concurrent_subject_and_legacy_writers_never_regress_the_mode() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Barrier;
        for round in 0..40 {
            let store = Arc::new(HookStore::new(true));
            let gate = Arc::new(Barrier::new(8));
            let subject_ok = Arc::new(AtomicBool::new(false));
            let handles: Vec<_> = (0..8)
                .map(|i| {
                    let (store, gate, subject_ok) =
                        (store.clone(), gate.clone(), subject_ok.clone());
                    std::thread::spawn(move || {
                        let s = typed(&store);
                        gate.wait();
                        if i % 2 == 0 {
                            if s.save_domain(&subject("d")).is_ok() {
                                subject_ok.store(true, Ordering::SeqCst);
                            }
                        } else {
                            let _ = s.save_domain(&legacy("d", &format!("l{i}")));
                        }
                    })
                })
                .collect();
            for h in handles {
                h.join().unwrap();
            }
            if subject_ok.load(Ordering::SeqCst) {
                assert_eq!(
                    stored_model(&store, "d"),
                    HumanActorModel::ContextSubjectV1,
                    "round {round}: a successful Subject write was lost to a legacy writer"
                );
            }
        }
    }

    /// KNOWN LIMITATION, pinned so it is not mistaken for protection: the
    /// invariant lives in `save_domain`. A raw `Store::delete` of the key (as
    /// any code holding the raw store could do) followed by a save is a
    /// "create", which is allowed. `GovernanceStateStore` has no delete.
    #[test]
    fn raw_store_delete_then_recreate_bypasses_the_typed_invariant() {
        let store = Arc::new(HookStore::new(true));
        let s = typed(&store);
        s.save_domain(&subject("d")).unwrap();
        store.inner.delete(&key("d")).unwrap();
        s.save_domain(&legacy("d", "recreated")).unwrap();
        assert_eq!(
            stored_model(&store, "d"),
            HumanActorModel::LegacyPrincipalV0
        );
    }
}

/// Proposal identity: a proposal id is created once, never reused to overwrite
/// a row; a stored proposal never changes domain; a closed proposal is final.
#[cfg(test)]
mod proposal_identity_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::test_support::HookStore;
    use super::*;
    use icn_governance::{ProposalOutcome, ProposalPayload, ProposalState};
    use icn_identity::IdentityBundle;
    use icn_store::SledStore;

    fn proposal(domain: &str, id: &str, title: &str) -> Proposal {
        let mut p = Proposal::new(
            GovernanceDomainId::new(domain),
            IdentityBundle::generate().unwrap().did().clone(),
            title.to_string(),
            "d".to_string(),
            ProposalPayload::Text { body: "b".into() },
        );
        p.id = ProposalId(id.to_string());
        p
    }

    fn raw(store: &dyn Store, id: &str) -> Option<Vec<u8>> {
        store
            .get(&proposal_key(&ProposalId(id.to_string())))
            .unwrap()
    }

    fn refusal(e: anyhow::Error) -> ProposalWriteRefused {
        e.downcast::<ProposalWriteRefused>()
            .expect("a typed ProposalWriteRefused")
    }

    fn sled() -> (Arc<SledStore>, SledGovernanceStateStore) {
        let inner = Arc::new(SledStore::temporary().unwrap());
        let state = SledGovernanceStateStore::new(inner.clone());
        (inner, state)
    }

    #[test]
    fn create_writes_a_new_proposal() {
        let (_, state) = sled();
        let p = proposal("d1", "p1", "first");
        state.create_proposal(&p).unwrap();
        let got = state.get_proposal(&p.id).unwrap().unwrap();
        assert_eq!(got.title, "first");
        assert_eq!(got.domain_id, GovernanceDomainId::new("d1"));
    }

    #[test]
    fn create_refuses_a_reused_id_and_leaves_the_row_byte_identical() {
        let (inner, state) = sled();
        state
            .create_proposal(&proposal("d1", "p1", "first"))
            .unwrap();
        let before = raw(inner.as_ref(), "p1").unwrap();

        let err = state
            .create_proposal(&proposal("d1", "p1", "second"))
            .unwrap_err();
        assert_eq!(
            refusal(err),
            ProposalWriteRefused::AlreadyExists {
                proposal: "p1".into()
            }
        );
        assert_eq!(raw(inner.as_ref(), "p1").unwrap(), before);
    }

    #[test]
    fn create_refuses_a_reused_id_from_another_domain() {
        let (inner, state) = sled();
        state
            .create_proposal(&proposal("d1", "p1", "first"))
            .unwrap();
        let before = raw(inner.as_ref(), "p1").unwrap();

        let err = state
            .create_proposal(&proposal("d2", "p1", "hijack"))
            .unwrap_err();
        assert!(matches!(
            refusal(err),
            ProposalWriteRefused::AlreadyExists { .. }
        ));
        assert_eq!(raw(inner.as_ref(), "p1").unwrap(), before);
        assert_eq!(
            state
                .get_proposal(&ProposalId("p1".into()))
                .unwrap()
                .unwrap()
                .domain_id,
            GovernanceDomainId::new("d1")
        );
    }

    #[test]
    fn create_refuses_to_replace_a_closed_proposal_with_a_fresh_draft() {
        let (inner, state) = sled();
        let mut p = proposal("d1", "p1", "decided");
        p.veto("stop".into()).unwrap();
        state.save_proposal(&p).unwrap();
        let before = raw(inner.as_ref(), "p1").unwrap();

        let err = state
            .create_proposal(&proposal("d1", "p1", "fresh draft"))
            .unwrap_err();
        assert!(matches!(
            refusal(err),
            ProposalWriteRefused::AlreadyExists { .. }
        ));
        assert_eq!(raw(inner.as_ref(), "p1").unwrap(), before);
    }

    #[test]
    fn concurrent_creates_of_one_id_have_exactly_one_winner() {
        let (inner, state) = sled();
        let state = Arc::new(state);
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let state = state.clone();
                std::thread::spawn(move || {
                    let p = proposal(&format!("d{i}"), "p1", &format!("t{i}"));
                    state.create_proposal(&p).map(|()| i)
                })
            })
            .collect();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        let winners: Vec<usize> = results
            .iter()
            .filter_map(|r| r.as_ref().ok().copied())
            .collect();
        assert_eq!(winners.len(), 1, "exactly one create may win: {results:?}");
        for r in results {
            if let Err(e) = r {
                assert!(matches!(
                    refusal(e),
                    ProposalWriteRefused::AlreadyExists { .. }
                ));
            }
        }
        let stored = state
            .get_proposal(&ProposalId("p1".into()))
            .unwrap()
            .unwrap();
        let w = winners[0];
        assert_eq!(stored.title, format!("t{w}"));
        assert_eq!(stored.domain_id, GovernanceDomainId::new(format!("d{w}")));
        assert!(raw(inner.as_ref(), "p1").is_some());
    }

    #[test]
    fn a_refused_create_survives_restart_unchanged() {
        let tmp = tempfile::tempdir().unwrap();
        let before;
        {
            let inner = Arc::new(SledStore::open(tmp.path()).unwrap());
            let state = SledGovernanceStateStore::new(inner.clone());
            state
                .create_proposal(&proposal("d1", "p1", "first"))
                .unwrap();
            assert!(state.create_proposal(&proposal("d2", "p1", "x")).is_err());
            inner.flush().unwrap();
            before = raw(inner.as_ref(), "p1").unwrap();
        }
        let inner = Arc::new(SledStore::open(tmp.path()).unwrap());
        let state = SledGovernanceStateStore::new(inner.clone());
        assert_eq!(raw(inner.as_ref(), "p1").unwrap(), before);
        assert!(matches!(
            refusal(
                state
                    .create_proposal(&proposal("d1", "p1", "again"))
                    .unwrap_err()
            ),
            ProposalWriteRefused::AlreadyExists { .. }
        ));
        assert_eq!(raw(inner.as_ref(), "p1").unwrap(), before);
    }

    #[test]
    fn create_on_a_store_without_atomic_compare_fails_closed_and_writes_nothing() {
        let inner = Arc::new(HookStore::new(false));
        let state = SledGovernanceStateStore::new(inner.clone());
        assert!(state.create_proposal(&proposal("d1", "p1", "t")).is_err());
        assert!(raw(&inner.inner, "p1").is_none());
    }

    #[test]
    fn save_refuses_a_domain_change_and_leaves_the_row_unchanged() {
        let (inner, state) = sled();
        state.create_proposal(&proposal("d1", "p1", "t")).unwrap();
        let before = raw(inner.as_ref(), "p1").unwrap();

        let mut moved = state
            .get_proposal(&ProposalId("p1".into()))
            .unwrap()
            .unwrap();
        moved.domain_id = GovernanceDomainId::new("d2");
        assert_eq!(
            refusal(state.save_proposal(&moved).unwrap_err()),
            ProposalWriteRefused::DomainChange {
                proposal: "p1".into(),
                stored: "d1".into(),
                requested: "d2".into(),
            }
        );
        assert_eq!(raw(inner.as_ref(), "p1").unwrap(), before);
    }

    #[test]
    fn every_fixed_field_is_present_in_the_stored_form() {
        // The matrix compares serialized fields by name; a renamed or skipped field would
        // make its check vacuous, so prove each name resolves.
        let v = serde_json::to_value(proposal("d1", "p1", "t")).unwrap();
        for field in PROPOSAL_FIELDS_FIXED_AT_CREATION {
            assert!(v.get(field).is_some(), "`{field}` not in the stored form");
        }
    }

    #[test]
    fn save_refuses_replacing_any_field_fixed_at_creation() {
        type Edit = fn(&mut Proposal);
        let edits: [(&str, Edit); 7] = [
            ("proposer", |p| {
                p.proposer = IdentityBundle::generate().unwrap().did().clone()
            }),
            ("title", |p| p.title = "other".into()),
            ("description", |p| p.description = "other".into()),
            ("payload", |p| {
                p.payload = ProposalPayload::Text {
                    body: "other".into(),
                }
            }),
            ("scope", |p| {
                p.scope = icn_governance::ProposalScope::Federation("f".into())
            }),
            ("action_items_on_accept", |p| {
                p.action_items_on_accept = vec![icn_governance::ActionItemSpec {
                    title: "x".into(),
                    description: None,
                    assignee: None,
                    due_offset_seconds: None,
                    priority: Default::default(),
                    tags: vec![],
                }]
            }),
            ("created_at", |p| p.created_at += 1),
        ];
        for (field, edit) in edits {
            let (inner, state) = sled();
            let mut p = proposal("d1", "p1", "t");
            state.create_proposal(&p).unwrap();
            let before = raw(inner.as_ref(), "p1").unwrap();
            // Carried on an otherwise legitimate transition, so only the edit is wrong.
            p.open(3600).unwrap();
            edit(&mut p);
            assert_eq!(
                refusal(state.save_proposal(&p).unwrap_err()),
                ProposalWriteRefused::ImmutableField {
                    proposal: "p1".into(),
                    field,
                },
                "{field}"
            );
            assert_eq!(raw(inner.as_ref(), "p1").unwrap(), before, "{field}");
        }
    }

    #[test]
    fn save_refuses_moving_a_proposal_back_to_an_earlier_phase() {
        let (inner, state) = sled();
        let mut p = proposal("d1", "p1", "t");
        state.create_proposal(&p).unwrap();
        let draft = p.clone();
        p.start_deliberation(60).unwrap();
        state.save_proposal(&p).unwrap();
        let deliberating = p.clone();
        p.force_end_deliberation(60).unwrap();
        state.save_proposal(&p).unwrap();
        let before = raw(inner.as_ref(), "p1").unwrap();
        for (earlier, stored, requested) in [
            (&deliberating, "Open", "Deliberation"),
            (&draft, "Open", "Draft"),
        ] {
            let mut back = earlier.clone();
            back.updated_at = p.updated_at;
            assert_eq!(
                refusal(state.save_proposal(&back).unwrap_err()),
                ProposalWriteRefused::IllegalTransition {
                    proposal: "p1".into(),
                    stored,
                    requested,
                }
            );
        }
        assert_eq!(raw(inner.as_ref(), "p1").unwrap(), before);
        // Same-phase rewrites (an idempotent replay, an `updated_at` bump) remain allowed.
        p.updated_at += 1;
        state.save_proposal(&p).unwrap();
    }

    /// Every proposal state reachable through the typed lifecycle commands, paired with the
    /// state it came from. Drives the real `Proposal` methods, so the table in
    /// `permitted_state_change` is checked against the commands rather than restated.
    fn command_transitions() -> Vec<(ProposalState, ProposalState)> {
        type Cmd = fn(&mut Proposal) -> anyhow::Result<()>;
        let cmds: [Cmd; 8] = [
            |p| p.start_deliberation(60),
            |p| p.open(60),
            |p| p.force_end_deliberation(60),
            |p| p.close(ProposalState::Rejected { closed_at: 1 }),
            |p| p.close(ProposalState::NoQuorum { closed_at: 1 }),
            |p| p.cancel(),
            |p| p.veto("r".into()),
            |p| p.force_close(ProposalOutcome::Accepted, "r".into()),
        ];
        let mut starts = vec![proposal("d1", "p", "t")];
        let mut d = proposal("d1", "p", "t");
        d.start_deliberation(60).unwrap();
        starts.push(d.clone());
        d.force_end_deliberation(60).unwrap();
        starts.push(d);
        let mut out = Vec::new();
        for start in &starts {
            for cmd in cmds {
                let mut q = start.clone();
                if cmd(&mut q).is_ok() {
                    out.push((start.state.clone(), q.state));
                }
            }
        }
        out
    }

    #[test]
    fn every_typed_lifecycle_command_is_a_permitted_state_change() {
        let transitions = command_transitions();
        assert!(transitions.len() >= 12, "{}", transitions.len());
        for (from, to) in transitions {
            assert!(
                permitted_state_change(&from, &to),
                "{} -> {} is made by a command but refused",
                state_name(&from),
                state_name(&to)
            );
        }
    }

    #[test]
    fn save_refuses_transitions_no_command_makes() {
        use ProposalState as S;
        let draft = S::Draft;
        let delib = S::Deliberation {
            started_at: 1,
            ends_at: 2,
        };
        let open = S::Open {
            opened_at: 1,
            closes_at: 2,
        };
        let refused = [
            (draft.clone(), S::Accepted { closed_at: 1 }),
            (draft.clone(), S::NoQuorum { closed_at: 1 }),
            (delib.clone(), S::Rejected { closed_at: 1 }),
            (delib.clone(), S::Accepted { closed_at: 1 }),
            (open.clone(), delib.clone()),
            (open.clone(), draft.clone()),
            (delib.clone(), draft.clone()),
            // An in-place edit of the current state's fields (e.g. extending a vote).
            (
                open.clone(),
                S::Open {
                    opened_at: 1,
                    closes_at: 99,
                },
            ),
        ];
        for (from, to) in refused {
            assert!(
                !permitted_state_change(&from, &to),
                "{} -> {} must be refused",
                state_name(&from),
                state_name(&to)
            );
            let (inner, state) = sled();
            let mut p = proposal("d1", "p1", "t");
            p.state = from.clone();
            // Seed the row directly in the `from` state (it is the stored precondition).
            inner
                .put(&proposal_key(&p.id), &serde_json::to_vec(&p).unwrap())
                .unwrap();
            let before = raw(inner.as_ref(), "p1").unwrap();
            let mut next = p.clone();
            next.state = to.clone();
            assert!(matches!(
                refusal(state.save_proposal(&next).unwrap_err()),
                ProposalWriteRefused::IllegalTransition { .. }
            ));
            assert_eq!(raw(inner.as_ref(), "p1").unwrap(), before);
        }
        // The legitimate skip: Draft -> Open (the `open` command) is permitted.
        assert!(permitted_state_change(&draft, &open));
    }

    #[test]
    fn save_keeps_ordinary_transitions() {
        let (_, state) = sled();
        let mut p = proposal("d1", "p1", "t");
        state.create_proposal(&p).unwrap();
        p.open(3600).unwrap();
        state.save_proposal(&p).unwrap();
        p.force_close(ProposalOutcome::Accepted, "r".into())
            .unwrap();
        state.save_proposal(&p).unwrap();
        assert!(state
            .get_proposal(&p.id)
            .unwrap()
            .unwrap()
            .state
            .is_closed());
    }

    #[test]
    fn save_of_an_absent_row_still_writes_it() {
        let (_, state) = sled();
        let p = proposal("d1", "p1", "t");
        state.save_proposal(&p).unwrap();
        assert!(state.get_proposal(&p.id).unwrap().is_some());
    }

    #[test]
    fn a_closed_proposal_is_final_but_an_identical_replay_is_accepted() {
        let (inner, state) = sled();
        let mut p = proposal("d1", "p1", "t");
        p.open(3600).unwrap();
        p.force_close(ProposalOutcome::Accepted, "r".into())
            .unwrap();
        state.save_proposal(&p).unwrap();
        let before = raw(inner.as_ref(), "p1").unwrap();

        // Idempotent replay of the same terminal value (close-journal recovery).
        state.save_proposal(&p).unwrap();
        assert_eq!(raw(inner.as_ref(), "p1").unwrap(), before);

        // A different terminal outcome over a closed row is refused.
        let mut other = p.clone();
        other.state = icn_governance::ProposalState::Vetoed {
            vetoed_at: 1,
            reason: "late".into(),
        };
        assert!(matches!(
            refusal(state.save_proposal(&other).unwrap_err()),
            ProposalWriteRefused::ClosedIsFinal { .. }
        ));
        // So is reopening it.
        let mut reopened = p.clone();
        reopened.state = icn_governance::ProposalState::Draft;
        assert!(matches!(
            refusal(state.save_proposal(&reopened).unwrap_err()),
            ProposalWriteRefused::ClosedIsFinal { .. }
        ));
        assert_eq!(raw(inner.as_ref(), "p1").unwrap(), before);
    }

    #[test]
    fn a_closed_proposal_keeps_its_metadata_too_not_only_its_state() {
        // The whole closed value is final, not just `state`: a rewrite that keeps
        // the terminal state but changes any other field is refused.
        let (inner, state) = sled();
        let mut p = proposal("d1", "p1", "decided");
        p.veto("stop".into()).unwrap();
        state.save_proposal(&p).unwrap();
        let before = raw(inner.as_ref(), "p1").unwrap();

        let mut retitled = p.clone();
        retitled.title = "rewritten after the decision".into();
        assert!(matches!(
            refusal(state.save_proposal(&retitled).unwrap_err()),
            ProposalWriteRefused::ClosedIsFinal { .. }
        ));
        let mut repayloaded = p.clone();
        repayloaded.payload = ProposalPayload::Text {
            body: "other".into(),
        };
        assert!(matches!(
            refusal(state.save_proposal(&repayloaded).unwrap_err()),
            ProposalWriteRefused::ClosedIsFinal { .. }
        ));
        assert_eq!(raw(inner.as_ref(), "p1").unwrap(), before);
    }

    #[test]
    fn save_rechecks_against_a_row_that_changed_after_its_read() {
        // Another writer closes the proposal between save's read and its
        // compare-and-put. The stale write must not land; the re-read sees the
        // closed row and refuses.
        let store = Arc::new(HookStore::new(true));
        let state = SledGovernanceStateStore::new(store.clone());
        let mut p = proposal("d1", "p1", "t");
        state.create_proposal(&p).unwrap();

        let mut vetoed = p.clone();
        vetoed.veto("raced".into()).unwrap();
        let vetoed_bytes = serde_json::to_vec(&vetoed).unwrap();
        store.arm(
            proposal_key(&p.id),
            Box::new(move |inner, n| {
                if n == 1 {
                    inner
                        .put(&proposal_key(&ProposalId("p1".into())), &vetoed_bytes)
                        .unwrap();
                }
            }),
        );

        p.open(3600).unwrap();
        assert!(matches!(
            refusal(state.save_proposal(&p).unwrap_err()),
            ProposalWriteRefused::ClosedIsFinal { .. }
        ));
        assert_eq!(
            store.reads_of_armed_key(),
            2,
            "the conflict must force a re-read"
        );
        assert!(matches!(
            state.get_proposal(&p.id).unwrap().unwrap().state,
            icn_governance::ProposalState::Vetoed { .. }
        ));
    }

    #[test]
    fn save_refuses_to_overwrite_an_unreadable_row() {
        let (inner, state) = sled();
        inner
            .put(&proposal_key(&ProposalId("p1".into())), b"not json")
            .unwrap();
        assert!(matches!(
            refusal(state.save_proposal(&proposal("d1", "p1", "t")).unwrap_err()),
            ProposalWriteRefused::Unreadable { .. }
        ));
        assert_eq!(raw(inner.as_ref(), "p1").unwrap(), b"not json".to_vec());
    }

    #[test]
    fn save_gives_up_with_contended_when_the_row_never_settles() {
        let store = Arc::new(HookStore::new(true));
        let state = SledGovernanceStateStore::new(store.clone());
        let mut p = proposal("d1", "p1", "t");
        state.create_proposal(&p).unwrap();
        // A legitimate concurrent writer: same proposal, only `updated_at` churns (every
        // other field is fixed at creation, so churning those would be refused instead).
        let base = p.clone();
        store.arm(
            proposal_key(&p.id),
            Box::new(move |inner, n| {
                let mut q = base.clone();
                q.updated_at = n as u64;
                inner
                    .put(
                        &proposal_key(&ProposalId("p1".into())),
                        &serde_json::to_vec(&q).unwrap(),
                    )
                    .unwrap();
            }),
        );
        p.open(3600).unwrap();
        assert!(matches!(
            refusal(state.save_proposal(&p).unwrap_err()),
            ProposalWriteRefused::Contended { .. }
        ));
        assert_eq!(store.reads_of_armed_key(), SAVE_PROPOSAL_MAX_ATTEMPTS);
    }
}
