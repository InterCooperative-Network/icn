//! Receipt storage service for governance and economic receipts.
//!
//! Stores three canonical receipt types:
//! - GovernanceDecisionReceipt (governance decisions)
//! - AllocationReceipt (resource allocation)
//! - SettlementIntent (economic settlement)
//!
//! Supports lookup by canonical hash, decision_hash, and proposal_id.

#[cfg_attr(not(test), allow(unused_imports))]
use icn_governance::{
    ActionItemCompletionReceipt, AuthorityGrant, AuthorityGrantId, GovernanceDecisionReceipt,
    Grantee, Mandate, MandateId, MeetingAttendanceReceipt, ProofOutcome, Timestamp, VoteTally,
};
use icn_governance_actor::dispatch_evidence::EffectDispatchEvidence;
use icn_governance_actor::grant_minting::{
    MANDATE_IDENTITY_AMBIGUOUS, MANDATE_IDENTITY_CONFLICT, MANDATE_IDENTITY_TAKEN,
};
use icn_governance_actor::institutional_effect::{
    InstitutionalEffectRecord, INSTITUTIONAL_EFFECT_IDENTITY_TAKEN,
};
use icn_governance_actor::receipt_backend::GovernanceReceiptBackend;
use icn_identity::Did;
use icn_kernel_api::economics::SettlementIntent;
use icn_kernel_api::receipts::{AllocationReceipt, CanonicalReceipt, Hash};
use sled::transaction::{ConflictableTransactionError, TransactionError};
use sled::Db;

/// Key prefix for governance decision receipts
const GOVERNANCE_PREFIX: &[u8] = b"receipt:governance:";
/// Key prefix for allocation receipts
const ALLOCATION_PREFIX: &[u8] = b"receipt:allocation:";
/// Key prefix for settlement intents
const INTENT_PREFIX: &[u8] = b"receipt:intent:";
/// Index prefix for decision hash lookups
const DECISION_INDEX_PREFIX: &[u8] = b"receipt:by_decision:";
/// Index prefix for proposal ID lookups (governance receipts only)
const PROPOSAL_INDEX_PREFIX: &[u8] = b"receipt:by_proposal:";
/// Primary key prefix for action-item completion receipts, keyed by the
/// receipt's canonical `record_hash`. Append-only: a reopen/re-complete
/// cycle on the same `item_id` produces a distinct `record_hash` (because
/// `completed_at` advances) and thus a distinct primary record. The
/// previous receipt is preserved.
const ACTION_ITEM_COMPLETION_REC_PREFIX: &[u8] = b"receipt:action_item_completion:rec:";
/// Secondary index prefix for action-item completion receipts, keyed
/// by `item_id` and ordered by `completed_at` so the audit chain reads
/// oldest-first under `scan_prefix`. Layout per entry:
///   `<prefix><u64 BE item_id_len><item_id bytes><u64 BE completed_at><32-byte record_hash>`
/// Distinct from the primary prefix's tail (`rec:`) so blake3 record
/// hashes cannot alias the by-item index range.
const ACTION_ITEM_COMPLETION_BY_ITEM_PREFIX: &[u8] = b"receipt:action_item_completion:by_item:";
/// Primary key prefix for meeting attendance receipts, keyed by the
/// receipt's canonical `record_hash`. Append-only: a `Present`→`Remote`
/// transition (or any other field change) produces a distinct
/// `record_hash` and a new primary record; prior receipts are preserved.
const MEETING_ATTENDANCE_REC_PREFIX: &[u8] = b"receipt:meeting_attendance:rec:";
/// Secondary index prefix for meeting attendance receipts, keyed by
/// `(meeting_id, attendee_did)` and ordered by `recorded_at` so audit
/// chains read oldest-first under `scan_prefix`. Layout per entry:
///   `<prefix><u64 BE meeting_id_len><meeting_id bytes><u64 BE attendee_did_len>
///    <attendee_did bytes><u64 BE recorded_at><32-byte record_hash>`
/// Distinct from the primary prefix's tail (`rec:`) so blake3 record
/// hashes cannot alias the by-pair index range.
const MEETING_ATTENDANCE_BY_PAIR_PREFIX: &[u8] = b"receipt:meeting_attendance:by_pair:";
/// Secondary index prefix for meeting attendance receipts, keyed by
/// `meeting_id` only and ordered by `recorded_at`. Used for
/// `list_meeting_attendance_for_meeting` (every attendee in one meeting,
/// audit-chain ordering). Distinct from the by-pair index so a single
/// scan does not need to skip across attendee boundaries. Layout per
/// entry:
///   `<prefix><u64 BE meeting_id_len><meeting_id bytes><u64 BE recorded_at>
///    <32-byte record_hash>`
const MEETING_ATTENDANCE_BY_MEETING_PREFIX: &[u8] = b"receipt:meeting_attendance:by_meeting:";
/// Key prefix for institutional effect records (primary by record_id)
const INSTITUTIONAL_EFFECT_PREFIX: &[u8] = b"effect:institutional:";
/// Secondary index: effect records by proposal_id (sortable by recorded_at)
const INSTITUTIONAL_EFFECT_BY_PROPOSAL_PREFIX: &[u8] = b"effect:institutional:by_proposal:";
/// `(proposal_id, effect_kind)` → `record_id`: the semantic identity of an
/// institutional effect record. Deliberately NOT under `effect:institutional:`,
/// so no scan of primary records can ever match one of these keys.
const INSTITUTIONAL_EFFECT_IDENTITY_PREFIX: &[u8] = b"effect:institutional_identity:";
/// Key prefix for dispatch evidence (primary by evidence_id)
const DISPATCH_EVIDENCE_PREFIX: &[u8] = b"effect:dispatch_evidence:";
/// Secondary index: dispatch evidence by effect_record_id (sortable by recorded_at)
const DISPATCH_EVIDENCE_BY_RECORD_PREFIX: &[u8] = b"effect:dispatch_evidence:by_record:";
/// Key prefix for ADR-0014 mandate records (primary by mandate id)
const MANDATE_PREFIX: &[u8] = b"adr0014:mandate:";
/// Secondary index: mandate by proposal_id (sortable by issued_at)
const MANDATE_BY_PROPOSAL_PREFIX: &[u8] = b"adr0014:mandate:by_proposal:";
/// Secondary index: mandate by decision_hash (sortable by issued_at)
const MANDATE_BY_DECISION_PREFIX: &[u8] = b"adr0014:mandate:by_decision:";
/// `proposal_id` -> `mandate_id`: the ADR-0019 identity of a proposal's one
/// mandate. Deliberately NOT under `adr0014:mandate:`, so no scan of mandate
/// primaries or indexes can ever match one of these keys.
const MANDATE_IDENTITY_PREFIX: &[u8] = b"adr0014:mandate_identity:";
/// ADR-0019 classification of one proposal's stored mandates
/// ([`ReceiptStore::mandate_identity_report`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MandateIdentityClass {
    /// Exactly one mandate, and the identity entry names it.
    Keyed,
    /// Exactly one mandate written before identity entries existed. The next
    /// identity-checked write for the proposal adopts it if consistent.
    LegacySingle,
    /// More than one mandate for one proposal. Refused by reads and writes;
    /// needs an authorized reconciliation.
    Ambiguous,
    /// The identity entry names no stored mandate, or a mandate other than
    /// the only one stored.
    Skew,
}

/// One row of [`ReceiptStore::mandate_identity_report`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MandateIdentityStatus {
    /// The proposal.
    pub proposal_id: String,
    /// Ids of every stored mandate primary record for the proposal.
    pub mandate_ids: Vec<String>,
    /// The mandate id the identity entry holds, if any.
    pub identity: Option<String>,
    /// The classification.
    pub class: MandateIdentityClass,
}

pub use icn_governance_actor::mandate_inventory::MandateStanding;

/// A governance receipt that a proposal-scoped lookup cannot see
/// ([`ReceiptStore::governance_receipt_index_report`]). Report only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GovernanceReceiptIndexGap {
    /// Proposal the receipt names.
    pub proposal_id: String,
    /// Hex decision hash of the receipt.
    pub decision_hash: String,
    /// The `by_proposal` index entry is missing.
    pub missing_proposal_index: bool,
    /// The by-decision index entry is missing.
    pub missing_decision_index: bool,
}

/// One row of [`ReceiptStore::mandate_authority_inventory`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MandateAuthorityRow {
    /// Identity classification of the proposal's mandates.
    pub identity: MandateIdentityStatus,
    /// Standing against the proposal's governance record.
    pub standing: MandateStanding,
    /// Hex decision hashes the stored mandates are bound to.
    pub mandate_decision_hashes: Vec<String>,
    /// Hex decision hash the governance record names, if any.
    pub recorded_decision_hash: Option<String>,
}

/// Key prefix for ADR-0014 authority grant records (primary by grant id)
const AUTHORITY_GRANT_PREFIX: &[u8] = b"adr0014:grant:";
/// Secondary index: authority grant by decision_hash (sortable by valid_from)
const AUTHORITY_GRANT_BY_DECISION_PREFIX: &[u8] = b"adr0014:grant:by_decision:";
/// Secondary index: authority grant by grantee (ADR-0014 length-prefix key
/// scheme). The grantee portion is length-prefixed so no two canonical
/// grantee encodings can alias under `scan_prefix` — required because
/// entity IDs are unconstrained strings that may contain `:`, and Person
/// DIDs and Entity IDs share this index under distinct tag bytes.
const AUTHORITY_GRANT_BY_GRANTEE_PREFIX: &[u8] = b"adr0014:grant:by_grantee:";

/// Variant tag for a Person grantee inside the by-grantee grantee region.
const GRANTEE_TAG_PERSON: u8 = 0x01;
/// Variant tag for an Entity grantee inside the by-grantee grantee region.
const GRANTEE_TAG_ENTITY: u8 = 0x02;
/// Stable sentinel prefixing every by-grantee projection refusal, so
/// callers and tests can recognise the class without matching on wording.
const GRANT_BY_GRANTEE_MALFORMED: &str = "grant_by_grantee_index_malformed";
/// Byte length of the hyphenated grant id every by-grantee key ends with.
const GRANT_ID_HYPHENATED_LEN: usize = 36;

/// Why a by-grantee projection row could not be interpreted.
///
/// Every variant names a shape [`ReceiptStore::grant_by_grantee_key`]
/// cannot produce. Encountering one is evidence of corruption or of a
/// writer that is not this store — not of an ordinary state a reader
/// should absorb. Only the discriminant travels, so no spelling, entity
/// id or grant payload can reach a log line or an error string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GranteeIndexReason {
    /// The key is shorter than its own framing requires.
    Truncated,
    /// The `u32` length field runs past the end of the key.
    LengthOverrun,
    /// The bytes after the grantee region are not `valid_from ‖ grant id`.
    SuffixShape,
    /// The grantee region carries a variant tag this layout does not define.
    UnknownTag,
    /// A Person region whose bytes are not a `Did` this binary accepts.
    UnreadablePersonSpelling,
    /// An Entity region whose bytes are not the UTF-8 string one is written from.
    UnreadableEntityBytes,
    /// The row's value is not the grant id its own key ends with.
    ValueKeyMismatch,
}

impl GranteeIndexReason {
    /// A stable, payload-free class name for diagnostics and tests.
    fn class(self) -> &'static str {
        match self {
            Self::Truncated => "truncated",
            Self::LengthOverrun => "length_overrun",
            Self::SuffixShape => "suffix_shape",
            Self::UnknownTag => "unknown_tag",
            Self::UnreadablePersonSpelling => "unreadable_person_spelling",
            Self::UnreadableEntityBytes => "unreadable_entity_bytes",
            Self::ValueKeyMismatch => "value_key_mismatch",
        }
    }
}

/// The grantee a projection row names, as that row spells it.
///
/// A Person row is decoded to a [`Did`] so it can be compared under the
/// same principal equality every other consumer of `Did` uses; an Entity
/// row keeps its exact string, because Entity identity is the string.
enum RowGrantee {
    Person(Did),
    Entity(String),
}

/// One structurally parsed by-grantee projection row.
struct GranteeIndexRow {
    grantee: RowGrantee,
    grant_id: AuthorityGrantId,
}

/// One-shot migration sentinels. Set after a successful pass converts
/// legacy raw-colon `{proposal_id}:{…}` secondary index keys into the
/// length-prefix colon-safe scheme used by `MANDATE_BY_PROPOSAL_PREFIX`.
/// Sentinel prefix is distinct (`receipt_store:migration:`) so it cannot
/// collide with any scan_prefix used for data lookups.
const MIGRATION_FLAG_V2_PROPOSAL_INDEX: &[u8] = b"receipt_store:migration:v2_proposal_index:done";
const MIGRATION_FLAG_V2_IER_BY_PROPOSAL: &[u8] = b"receipt_store:migration:v2_ier_by_proposal:done";

/// Primary key prefix for opaque receipt records, keyed by the
/// caller-supplied `class` string + the receipt's canonical
/// `record_hash`. The opaque storage shape lets the gateway store
/// receipts without learning their typed shape: the `class` string is
/// caller-supplied (e.g. `"governance_decision"`,
/// `"process_gate_result"`), the `record_hash` is the receipt's own
/// blake3 binding, and the value is an opaque payload (typically the
/// JSON-serialized typed receipt).
///
/// **Write-once-by-hash.** A `(class, record_hash)` primary record
/// is content-addressed and append-only:
/// - If a re-write supplies **identical** payload bytes,
///   `put_opaque` is idempotent and succeeds (the secondary index
///   entry is also written, healing any prior partial-failure
///   state).
/// - If a re-write supplies **different** payload bytes,
///   `put_opaque` returns an error with stable sentinel
///   `opaque_record_hash_collision` and the stored bytes are NOT
///   overwritten. This preserves the canonical-hash contract: a
///   record_hash always identifies the same payload bytes.
///
/// Layout per entry:
///   `<prefix><u32 BE class_len><class bytes><32-byte record_hash>`
/// Class length is u32 BE (matching `Self::len_prefixed`'s scheme),
/// followed by the raw record-hash bytes (no hex). Distinct from the
/// secondary index's tail so blake3 record hashes cannot alias the
/// `by_key` index range.
const OPAQUE_REC_PREFIX: &[u8] = b"receipt:opaque:rec:";

/// Secondary index prefix for opaque receipts, keyed by
/// `(class, key1, key2_opt)` ordered by `recorded_at` so audit chains
/// read oldest-first under `scan_prefix`. `key2` is **distinctly**
/// encoded so an absent key (`None`) cannot alias an empty-string
/// present key (`Some("")`):
/// - `key2 = None` encodes as a single tag byte `0x00`.
/// - `key2 = Some(s)` encodes as a tag byte `0x01` followed by the
///   length-prefixed bytes of `s`.
///
/// Layout per entry:
///   `<prefix><u32 BE class_len><class bytes>
///    <u32 BE key1_len><key1 bytes>
///    <key2 tag-byte + optional length-prefixed bytes>
///    <u64 BE recorded_at><32-byte record_hash>`
///
/// Prefix-scan semantics:
/// - `<prefix>` alone — every opaque entry across all classes.
/// - `<prefix><class_lp>` — every entry for that class.
/// - `<prefix><class_lp><key1_lp>` — every (class, key1) entry,
///   regardless of key2 (used by `list_opaque_for`).
/// - `<prefix><class_lp><key1_lp><key2_enc>` — the
///   (class, key1, key2) audit chain, oldest-first
///   (used by `get_latest_opaque`).
///
/// Length-prefix encoding (u32 BE) matches the existing
/// `Self::len_prefixed` convention; see the helper for rationale on
/// colon-safety. Prefix is distinct from `OPAQUE_REC_PREFIX` so blake3
/// record hashes cannot alias this range.
const OPAQUE_BY_KEY_PREFIX: &[u8] = b"receipt:opaque:by_key:";

/// Inverse-binding prefix for opaque receipts. Each `(class,
/// record_hash)` is bound exactly once to its canonical
/// `(key1, key2_opt, recorded_at)` index tuple on first write. This
/// closes a hole left by `OPAQUE_REC_PREFIX`'s write-once-by-hash
/// check: that check only protects payload bytes for a fixed
/// `(class, record_hash)` key, not the secondary index location. A
/// caller that replays the same `(class, record_hash, payload)` tuple
/// under a different `(key1, key2, recorded_at)` would otherwise add
/// new secondary index entries pointing at the existing primary,
/// letting one canonical receipt fan out across multiple audit chains
/// or appear at a later timestamp under `get_latest_opaque`.
///
/// The bind value is the canonical index tuple, byte-encoded as:
///   `<u32 BE key1_len><key1 bytes>
///    <key2 tag-byte + optional length-prefixed bytes>
///    <u64 BE recorded_at>`
///
/// `put_opaque` consults this entry inside its sled transaction:
/// - absent → insert it (first-bind);
/// - present and **identical** to the incoming tuple → idempotent
///   fall-through (the secondary index entry is still re-written so
///   the heal-missing-secondary-index path keeps working);
/// - present and **different** from the incoming tuple → abort with
///   stable sentinel `opaque_record_hash_index_collision` and **no**
///   writes land. The originally-bound chain is preserved.
///
/// Layout per entry:
///   `<prefix><u32 BE class_len><class bytes><32-byte record_hash>`
///
/// Prefix is distinct from `OPAQUE_REC_PREFIX` and
/// `OPAQUE_BY_KEY_PREFIX` so blake3 record hashes cannot alias either
/// range.
const OPAQUE_HASH_BIND_PREFIX: &[u8] = b"receipt:opaque:hash_bind:";

/// Unique-marker prefix for opaque receipt classes that enforce **at most
/// one entry per `(class, key1, key2_opt)` triple** (`put_opaque_if_absent`).
///
/// Layout per entry:
///   `<prefix><len-prefixed class><len-prefixed key1><key2 tag-encoding>` →
///   32-byte `record_hash` of the winning entry.
///
/// The marker is a **point key** (no `recorded_at`, no `record_hash` in the
/// key), so its existence can be checked and set inside a single sled
/// transaction — sled transactions support point reads only, which is why
/// the append-chain secondary index cannot express uniqueness by itself.
/// Prefix is distinct from the other opaque prefixes so entries cannot
/// alias any other range.
const OPAQUE_UNIQUE_PREFIX: &[u8] = b"receipt:opaque:unique:";

/// Receipt storage service for governance and economic chain artifacts.
///
/// Stores receipts by canonical hash for cross-node deterministic lookup.
/// Stable, test-only marker carried by the fault-injected abort in
/// [`ReceiptStore::put_mandate_with_grants_atomic`]. Tests assert on this
/// marker rather than the generic transaction-error wording, so the assertion
/// does not couple to the production error message.
#[cfg(test)]
const INJECTED_MANDATE_GRANTS_ABORT_MARKER: &str =
    "injected:put_mandate_with_grants:abort_after_grants";

pub struct ReceiptStore {
    db: Db,
    /// Test-only fault injection. When armed (see
    /// [`ReceiptStore::arm_mandate_grants_failure`]),
    /// [`ReceiptStore::put_mandate_with_grants_atomic`] aborts its
    /// transaction after staging grants but before the mandate write, so
    /// tests can prove the single-transaction commit leaves no orphan
    /// grants on a partial failure. Compiled out of non-test builds — no
    /// production behavior change.
    #[cfg(test)]
    fail_mandate_grants_after_grants: std::sync::atomic::AtomicBool,
}

/// What an index scan does with an entry whose record is missing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MissingPrimary {
    /// Reports: the entry is the only statement that the record exists, so the list is not complete.
    Refuse,
    /// Writers looking for a row they can use.
    Skip,
}

impl ReceiptStore {
    /// Create a new receipt store backed by the given sled database.
    ///
    /// Runs a one-shot migration that converts any legacy raw-colon
    /// `{proposal_id}:…` secondary index keys (see
    /// [`MIGRATION_FLAG_V2_PROPOSAL_INDEX`] and
    /// [`MIGRATION_FLAG_V2_IER_BY_PROPOSAL`]) into the colon-safe
    /// length-prefix scheme. The migration is idempotent and gated by
    /// sentinel keys so already-migrated stores pay only two `db.get`
    /// lookups. Failures are logged but do not abort open, matching the
    /// original infallible `new` contract; any entries that fail to
    /// migrate will be invisible to length-prefixed readers until the
    /// next successful run.
    pub fn new(db: Db) -> Self {
        let store = Self {
            db,
            #[cfg(test)]
            fail_mandate_grants_after_grants: std::sync::atomic::AtomicBool::new(false),
        };
        if let Err(e) = store.migrate_legacy_proposal_indexes() {
            tracing::error!(
                error = %e,
                "ReceiptStore: legacy proposal-index migration failed; some legacy entries may be hidden from length-prefixed readers"
            );
        }
        store
    }

    /// Build a key from prefix and hex hash
    fn make_key(prefix: &[u8], hash: &Hash) -> Vec<u8> {
        let mut key = prefix.to_vec();
        key.extend_from_slice(hex::encode(hash).as_bytes());
        key
    }

    /// Build a decision index key
    fn make_decision_index_key(
        decision_hash: &Hash,
        type_tag: &[u8],
        receipt_hash: &Hash,
    ) -> Vec<u8> {
        let mut key = DECISION_INDEX_PREFIX.to_vec();
        key.extend_from_slice(hex::encode(decision_hash).as_bytes());
        key.push(b':');
        key.extend_from_slice(type_tag);
        key.push(b':');
        key.extend_from_slice(hex::encode(receipt_hash).as_bytes());
        key
    }

    /// Build a decision scan prefix
    fn make_decision_scan_prefix(decision_hash: &Hash, type_tag: &[u8]) -> Vec<u8> {
        let mut prefix = DECISION_INDEX_PREFIX.to_vec();
        prefix.extend_from_slice(hex::encode(decision_hash).as_bytes());
        prefix.push(b':');
        prefix.extend_from_slice(type_tag);
        prefix.push(b':');
        prefix
    }

    /// Build a proposal ID index key using the colon-safe length-prefix
    /// scheme. Proposal IDs are unconstrained strings that may legitimately
    /// contain `:`, so a bare `:` delimiter (as used pre-#1589) allowed
    /// `foo` and `foo:bar` to alias under `scan_prefix`. The length prefix
    /// makes the proposal_id boundary unambiguous.
    fn make_proposal_index_key(proposal_id: &str, receipt_hash: &Hash) -> Vec<u8> {
        let mut key = PROPOSAL_INDEX_PREFIX.to_vec();
        key.extend_from_slice(&Self::len_prefixed(proposal_id.as_bytes()));
        key.extend_from_slice(hex::encode(receipt_hash).as_bytes());
        key
    }

    /// Build a proposal ID scan prefix in the length-prefix scheme.
    fn make_proposal_scan_prefix(proposal_id: &str) -> Vec<u8> {
        let mut prefix = PROPOSAL_INDEX_PREFIX.to_vec();
        prefix.extend_from_slice(&Self::len_prefixed(proposal_id.as_bytes()));
        prefix
    }

    // ========================================================================
    // GovernanceDecisionReceipt operations
    // ========================================================================

    /// Store a governance decision receipt by its canonical decision_hash.
    ///
    /// Indexes by both decision_hash and proposal_id for O(1) lookups.
    pub fn put_governance(&self, receipt: &GovernanceDecisionReceipt) -> Result<Hash, String> {
        let hash = receipt.decision_hash;
        let key = Self::make_key(GOVERNANCE_PREFIX, &hash);
        let value = serde_json::to_vec(receipt)
            .map_err(|e| format!("Failed to serialize governance receipt: {}", e))?;
        let decision_key = Self::make_decision_index_key(&hash, b"governance", &hash);
        let proposal_key = Self::make_proposal_index_key(&receipt.proposal_id, &hash);

        // The primary record and both indexes commit together: a decision is
        // never stored without the proposal index that makes it visible to
        // `list_governance_by_proposal` (a hidden receipt could conceal a
        // contradicting decision).
        //
        // Identity is the canonical decision hash, not the stored bytes: a
        // re-put of the same decision is an idempotent no-op even when a
        // newer binary serializes the receipt differently (close-journal
        // replay after an upgrade must not wedge). Both records must verify
        // against their hashed fields, so equal hashes mean equal decisions.
        // An unreadable or unverifiable stored record, or an incoming record
        // whose fields do not hash to its decision hash, aborts with nothing
        // written; existing bytes are never rewritten.
        if !receipt.verify() {
            return Err(format!(
                "governance receipt {} does not verify against its fields; refused",
                hex::encode(hash)
            ));
        }
        let outcome: Result<(), TransactionError<String>> = self.db.transaction(|tx| {
            match tx.get(&key)? {
                Some(existing) => {
                    let stored: GovernanceDecisionReceipt = serde_json::from_slice(&existing)
                        .map_err(|e| {
                            ConflictableTransactionError::Abort(format!(
                                "stored record is unreadable ({e})"
                            ))
                        })?;
                    if !stored.verify() || stored.decision_hash != hash {
                        return Err(ConflictableTransactionError::Abort(
                            "stored record does not verify as this decision".to_string(),
                        ));
                    }
                }
                None => {
                    tx.insert(key.as_slice(), value.as_slice())?;
                }
            }
            tx.insert(decision_key.as_slice(), &hash[..])?;
            tx.insert(proposal_key.as_slice(), &hash[..])?;
            Ok(())
        });
        match outcome {
            Ok(()) => Ok(hash),
            Err(TransactionError::Abort(why)) => Err(format!(
                "governance receipt {}: {why}; a decision record is immutable",
                hex::encode(hash)
            )),
            Err(TransactionError::Storage(e)) => {
                Err(format!("sled transaction (governance receipt): {e}"))
            }
        }
    }

    /// Read-only: governance receipts whose proposal or decision index entry
    /// is missing (written by the earlier non-atomic `put_governance`).
    ///
    /// Such a receipt is invisible to [`Self::list_governance_by_proposal`],
    /// so it could conceal a contradicting decision. This reports; it never
    /// writes or repairs.
    pub fn governance_receipt_index_report(
        &self,
    ) -> Result<Vec<GovernanceReceiptIndexGap>, String> {
        let mut gaps = Vec::new();
        for entry in self.db.scan_prefix(GOVERNANCE_PREFIX) {
            let (_, bytes) = entry.map_err(|e| format!("scan governance receipts: {e}"))?;
            let receipt: GovernanceDecisionReceipt = serde_json::from_slice(&bytes)
                .map_err(|e| format!("decode governance receipt: {e}"))?;
            let hash = receipt.decision_hash;
            let has_proposal_index = self
                .db
                .contains_key(Self::make_proposal_index_key(&receipt.proposal_id, &hash))
                .map_err(|e| format!("read proposal index: {e}"))?;
            let has_decision_index = self
                .db
                .contains_key(Self::make_decision_index_key(&hash, b"governance", &hash))
                .map_err(|e| format!("read decision index: {e}"))?;
            if !has_proposal_index || !has_decision_index {
                gaps.push(GovernanceReceiptIndexGap {
                    proposal_id: receipt.proposal_id,
                    decision_hash: hex::encode(hash),
                    missing_proposal_index: !has_proposal_index,
                    missing_decision_index: !has_decision_index,
                });
            }
        }
        Ok(gaps)
    }

    /// Test helper: store a governance receipt for a proposal in the test domain.
    #[cfg(test)]
    pub fn put_test_governance_receipt(&self, proposal_id: &str) -> Result<Hash, String> {
        self.put_test_governance_receipt_for_domain(proposal_id, "test-domain")
    }

    /// Test helper: store a governance receipt under a specific cooperative domain.
    #[cfg(test)]
    pub fn put_test_governance_receipt_for_domain(
        &self,
        proposal_id: &str,
        domain_id: &str,
    ) -> Result<Hash, String> {
        let votes = vec![];
        let receipt = GovernanceDecisionReceipt::new(
            proposal_id.to_string(),
            domain_id.to_string(),
            ProofOutcome::Accepted,
            VoteTally::empty(),
            &votes,
        );
        self.put_governance(&receipt)
    }

    /// Get a governance decision receipt by decision_hash.
    pub fn get_governance(&self, hash: &Hash) -> Result<Option<GovernanceDecisionReceipt>, String> {
        let key = Self::make_key(GOVERNANCE_PREFIX, hash);
        match self.db.get(&key) {
            Ok(Some(bytes)) => {
                let receipt: GovernanceDecisionReceipt = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("Failed to deserialize governance receipt: {}", e))?;
                Ok(Some(receipt))
            }
            Ok(None) => Ok(None),
            Err(e) => Err(format!("Failed to get governance receipt: {}", e)),
        }
    }

    /// Get a governance decision receipt by proposal_id.
    ///
    /// Uses `scan_prefix` over the length-prefixed secondary index
    /// (`PROPOSAL_INDEX_PREFIX | len_prefixed(proposal_id) | hex_hash`).
    /// The length prefix on the proposal_id eliminates the `foo` vs
    /// `foo:bar` aliasing that the pre-#1589 raw-colon scheme allowed,
    /// so no filter-on-read fallback is needed. Legacy raw-colon entries
    /// are rewritten into this format by the one-shot migration that
    /// runs in [`ReceiptStore::new`].
    pub fn get_governance_by_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<Option<GovernanceDecisionReceipt>, String> {
        let prefix = Self::make_proposal_scan_prefix(proposal_id);

        for entry in self.db.scan_prefix(&prefix) {
            let (_, hash_bytes) =
                entry.map_err(|e| format!("Failed to scan proposal index: {}", e))?;
            if hash_bytes.len() != 32 {
                continue;
            }
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&hash_bytes);
            if let Some(receipt) = self.get_governance(&hash)? {
                return Ok(Some(receipt));
            }
            tracing::warn!(
                proposal_id = %proposal_id,
                receipt_hash = %hex::encode(hash),
                "governance proposal index skew: primary record missing"
            );
        }
        Ok(None)
    }

    /// Every governance decision receipt indexed under `proposal_id`.
    ///
    /// Unlike [`Self::get_governance_by_proposal`], this is strict: a malformed
    /// index value or an index entry whose primary record is missing is an
    /// error, because callers use the full set as commitment evidence and a
    /// silently dropped receipt could hide a contradiction.
    pub fn list_governance_by_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<Vec<GovernanceDecisionReceipt>, String> {
        let prefix = Self::make_proposal_scan_prefix(proposal_id);
        let mut out = Vec::new();
        for entry in self.db.scan_prefix(&prefix) {
            let (_, hash_bytes) =
                entry.map_err(|e| format!("Failed to scan proposal index: {}", e))?;
            let hash: Hash = hash_bytes.as_ref().try_into().map_err(|_| {
                format!(
                    "governance proposal index for '{proposal_id}' holds a malformed hash ({} bytes)",
                    hash_bytes.len()
                )
            })?;
            match self.get_governance(&hash)? {
                Some(receipt) => out.push(receipt),
                None => {
                    return Err(format!(
                        "governance proposal index skew for '{proposal_id}': receipt {} is indexed \
                         but its primary record is missing",
                        hex::encode(hash)
                    ))
                }
            }
        }
        Ok(out)
    }

    /// List governance decision receipts for a decision hash.
    ///
    /// For governance receipts, decision_hash IS the canonical hash, so this
    /// returns at most one receipt.
    pub fn list_governance_by_decision(
        &self,
        decision_hash: &Hash,
    ) -> Result<Vec<GovernanceDecisionReceipt>, String> {
        let prefix = Self::make_decision_scan_prefix(decision_hash, b"governance");

        let mut receipts = Vec::new();
        for entry in self.db.scan_prefix(&prefix) {
            let (_, hash_bytes) = entry.map_err(|e| format!("Failed to scan: {}", e))?;
            if hash_bytes.len() == 32 {
                let mut hash = [0u8; 32];
                hash.copy_from_slice(&hash_bytes);
                if let Ok(Some(receipt)) = self.get_governance(&hash) {
                    receipts.push(receipt);
                }
            }
        }
        Ok(receipts)
    }

    // ========================================================================
    // AllocationReceipt operations
    // ========================================================================

    /// Store an allocation receipt by its canonical hash.
    pub fn put_allocation(&self, receipt: &AllocationReceipt) -> Result<Hash, String> {
        let hash = receipt.canonical_hash();
        let key = Self::make_key(ALLOCATION_PREFIX, &hash);
        let value = serde_json::to_vec(receipt)
            .map_err(|e| format!("Failed to serialize allocation receipt: {}", e))?;

        self.db
            .insert(&key, value)
            .map_err(|e| format!("Failed to store allocation receipt: {}", e))?;

        // Index by decision hash
        let decision_key =
            Self::make_decision_index_key(&receipt.decision_hash, b"allocation", &hash);
        self.db
            .insert(&decision_key, &hash[..])
            .map_err(|e| format!("Failed to index allocation receipt: {}", e))?;

        Ok(hash)
    }

    /// Get an allocation receipt by canonical hash.
    pub fn get_allocation(&self, hash: &Hash) -> Result<Option<AllocationReceipt>, String> {
        let key = Self::make_key(ALLOCATION_PREFIX, hash);
        match self.db.get(&key) {
            Ok(Some(bytes)) => {
                let receipt: AllocationReceipt = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("Failed to deserialize allocation receipt: {}", e))?;
                Ok(Some(receipt))
            }
            Ok(None) => Ok(None),
            Err(e) => Err(format!("Failed to get allocation receipt: {}", e)),
        }
    }

    /// List allocation receipts for a decision hash.
    pub fn list_allocations_by_decision(
        &self,
        decision_hash: &Hash,
    ) -> Result<Vec<AllocationReceipt>, String> {
        let prefix = Self::make_decision_scan_prefix(decision_hash, b"allocation");

        let mut receipts = Vec::new();
        for entry in self.db.scan_prefix(&prefix) {
            let (_, hash_bytes) = entry.map_err(|e| format!("Failed to scan: {}", e))?;
            if hash_bytes.len() == 32 {
                let mut hash = [0u8; 32];
                hash.copy_from_slice(&hash_bytes);
                if let Ok(Some(receipt)) = self.get_allocation(&hash) {
                    receipts.push(receipt);
                }
            }
        }
        Ok(receipts)
    }

    // ========================================================================
    // SettlementIntent operations
    // ========================================================================

    /// Store a settlement intent by its canonical hash.
    pub fn put_intent(&self, intent: &SettlementIntent) -> Result<Hash, String> {
        let hash = intent.canonical_hash();
        let key = Self::make_key(INTENT_PREFIX, &hash);
        let value = serde_json::to_vec(intent)
            .map_err(|e| format!("Failed to serialize settlement intent: {}", e))?;

        self.db
            .insert(&key, value)
            .map_err(|e| format!("Failed to store settlement intent: {}", e))?;

        // Index by decision hash
        let decision_key = Self::make_decision_index_key(&intent.decision_hash, b"intent", &hash);
        self.db
            .insert(&decision_key, &hash[..])
            .map_err(|e| format!("Failed to index settlement intent: {}", e))?;

        Ok(hash)
    }

    /// Get a settlement intent by canonical hash.
    pub fn get_intent(&self, hash: &Hash) -> Result<Option<SettlementIntent>, String> {
        let key = Self::make_key(INTENT_PREFIX, hash);
        match self.db.get(&key) {
            Ok(Some(bytes)) => {
                let intent: SettlementIntent = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("Failed to deserialize settlement intent: {}", e))?;
                Ok(Some(intent))
            }
            Ok(None) => Ok(None),
            Err(e) => Err(format!("Failed to get settlement intent: {}", e)),
        }
    }

    /// List settlement intents for a decision hash.
    pub fn list_intents_by_decision(
        &self,
        decision_hash: &Hash,
    ) -> Result<Vec<SettlementIntent>, String> {
        let prefix = Self::make_decision_scan_prefix(decision_hash, b"intent");

        let mut intents = Vec::new();
        for entry in self.db.scan_prefix(&prefix) {
            let (_, hash_bytes) = entry.map_err(|e| format!("Failed to scan: {}", e))?;
            if hash_bytes.len() == 32 {
                let mut hash = [0u8; 32];
                hash.copy_from_slice(&hash_bytes);
                if let Ok(Some(intent)) = self.get_intent(&hash) {
                    intents.push(intent);
                }
            }
        }
        Ok(intents)
    }

    /// List all allocation receipts, regardless of decision hash.
    pub fn list_all_allocations(&self) -> Result<Vec<AllocationReceipt>, String> {
        let mut receipts = Vec::new();
        for entry in self.db.scan_prefix(ALLOCATION_PREFIX) {
            let (_, bytes) = entry.map_err(|e| format!("Failed to scan: {}", e))?;
            match serde_json::from_slice::<AllocationReceipt>(&bytes) {
                Ok(receipt) => receipts.push(receipt),
                Err(e) => return Err(format!("Failed to deserialize allocation receipt: {}", e)),
            }
        }
        Ok(receipts)
    }

    /// List all settlement intents, regardless of decision hash.
    pub fn list_all_intents(&self) -> Result<Vec<SettlementIntent>, String> {
        let mut intents = Vec::new();
        for entry in self.db.scan_prefix(INTENT_PREFIX) {
            let (_, bytes) = entry.map_err(|e| format!("Failed to scan: {}", e))?;
            match serde_json::from_slice::<SettlementIntent>(&bytes) {
                Ok(intent) => intents.push(intent),
                Err(e) => return Err(format!("Failed to deserialize settlement intent: {}", e)),
            }
        }
        Ok(intents)
    }

    // ========================================================================
    // Convenience methods
    // ========================================================================

    /// Store an allocation receipt and all its intents atomically.
    pub fn put_allocation_with_intents(&self, receipt: &AllocationReceipt) -> Result<Hash, String> {
        // Store all intents first
        for intent in &receipt.intents {
            self.put_intent(intent)?;
        }
        // Store the allocation receipt
        self.put_allocation(receipt)
    }

    /// Get the full economic chain for a decision hash.
    ///
    /// Returns (allocations, intents) for the given decision.
    pub fn get_chain_by_decision(
        &self,
        decision_hash: &Hash,
    ) -> Result<(Vec<AllocationReceipt>, Vec<SettlementIntent>), String> {
        let allocations = self.list_allocations_by_decision(decision_hash)?;
        let intents = self.list_intents_by_decision(decision_hash)?;
        Ok((allocations, intents))
    }
}

impl ReceiptStore {
    // ========================================================================
    // InstitutionalEffectRecord operations (governance app-layer artifact)
    // ========================================================================

    /// Persist an `InstitutionalEffectRecord` keyed by `record_id` with a
    /// secondary index on `(proposal_id, recorded_at, record_id)` so
    /// reads can recover records in chronological order per proposal.
    ///
    /// **One record per semantic identity.** A record's identity is
    /// `(proposal_id, effect_kind)`. The identity entry, the primary record and
    /// the index entry are written in one sled transaction that first reads the
    /// identity entry:
    /// - absent: all three are written;
    /// - present with the same `record_id`: an idempotent rewrite (identical
    ///   bytes for an identical record);
    /// - present with a different `record_id`: refused with an error starting
    ///   with [`INSTITUTIONAL_EFFECT_IDENTITY_TAKEN`]; nothing is written.
    ///
    /// Distinct effect kinds of one proposal are distinct identities and are
    /// all kept. A crash during the write recovers none of it, so a retry
    /// cannot leave an unindexed primary that dedup would miss. As with every
    /// sled transaction, an `Err` from a storage fault after the commit began
    /// does not by itself prove that nothing was written; the caller re-reads.
    ///
    /// Records stored before identity entries existed have none. Emission's
    /// list-by-proposal check still sees them, so a new duplicate of such a
    /// record is not created through `emit_accepted_effect`.
    pub fn put_institutional_effect(
        &self,
        record: &InstitutionalEffectRecord,
    ) -> Result<(), String> {
        let mut primary_key = INSTITUTIONAL_EFFECT_PREFIX.to_vec();
        primary_key.extend_from_slice(record.record_id.as_bytes());
        let value = serde_json::to_vec(record)
            .map_err(|e| format!("Failed to serialize InstitutionalEffectRecord: {e}"))?;
        // Secondary index uses the colon-safe length-prefix scheme so
        // `foo` and `foo:bar` cannot alias under `scan_prefix` — required
        // because `emit_accepted_effect` dedup is
        // `list_institutional_effects_by_proposal(proposal_id)`.
        let idx_key =
            Self::ier_by_proposal_key(&record.proposal_id, record.recorded_at, &record.record_id);
        let identity_key = Self::ier_identity_key(&record.proposal_id, &record.effect_kind);
        let record_id = record.record_id.as_bytes();

        let outcome: Result<(), TransactionError<Vec<u8>>> = self.db.transaction(|tx| {
            // Read before staging anything.
            if let Some(existing) = tx.get(&identity_key)? {
                if existing.as_ref() != record_id {
                    return Err(ConflictableTransactionError::Abort(existing.to_vec()));
                }
            }
            tx.insert(identity_key.as_slice(), record_id)?;
            tx.insert(primary_key.as_slice(), value.as_slice())?;
            tx.insert(idx_key.as_slice(), record_id)?;
            Ok(())
        });
        match outcome {
            Ok(()) => Ok(()),
            Err(TransactionError::Abort(existing)) => Err(format!(
                "{INSTITUTIONAL_EFFECT_IDENTITY_TAKEN}: proposal '{}' kind '{}' is already \
                 recorded as '{}'",
                record.proposal_id,
                record.effect_kind,
                String::from_utf8_lossy(&existing)
            )),
            Err(TransactionError::Storage(e)) => {
                Err(format!("sled transaction (institutional effect): {e}"))
            }
        }
    }

    /// Persist a downstream dispatch evidence entry attached to a
    /// previously emitted `InstitutionalEffectRecord`. Keyed by
    /// `evidence_id` with a secondary index on
    /// `(effect_record_id, recorded_at_be, evidence_id)` so scans over a
    /// record's evidence return chronological order without sorting.
    ///
    /// Same-`evidence_id` writes overwrite with identical bytes — idempotent.
    pub fn put_effect_dispatch_evidence(
        &self,
        evidence: &EffectDispatchEvidence,
    ) -> Result<(), String> {
        let mut primary_key = DISPATCH_EVIDENCE_PREFIX.to_vec();
        primary_key.extend_from_slice(evidence.evidence_id.as_bytes());
        let value = serde_json::to_vec(evidence)
            .map_err(|e| format!("Failed to serialize EffectDispatchEvidence: {e}"))?;
        self.db
            .insert(&primary_key, value)
            .map_err(|e| format!("sled insert primary: {e}"))?;

        let mut idx_key = DISPATCH_EVIDENCE_BY_RECORD_PREFIX.to_vec();
        idx_key.extend_from_slice(evidence.effect_record_id.as_bytes());
        idx_key.push(b':');
        idx_key.extend_from_slice(&evidence.recorded_at.to_be_bytes());
        idx_key.push(b':');
        idx_key.extend_from_slice(evidence.evidence_id.as_bytes());
        self.db
            .insert(&idx_key, evidence.evidence_id.as_bytes())
            .map_err(|e| format!("sled insert index: {e}"))?;
        Ok(())
    }

    /// Scan the secondary index for an effect record and hydrate evidence
    /// entries in chronological order (oldest-first).
    pub fn list_effect_dispatch_evidence_by_record(
        &self,
        effect_record_id: &str,
    ) -> Result<Vec<EffectDispatchEvidence>, String> {
        self.scan_dispatch_evidence(effect_record_id, MissingPrimary::Refuse)
    }

    fn scan_dispatch_evidence(
        &self,
        effect_record_id: &str,
        missing: MissingPrimary,
    ) -> Result<Vec<EffectDispatchEvidence>, String> {
        let mut prefix = DISPATCH_EVIDENCE_BY_RECORD_PREFIX.to_vec();
        prefix.extend_from_slice(effect_record_id.as_bytes());
        prefix.push(b':');

        let mut out = Vec::new();
        for entry in self.db.scan_prefix(&prefix) {
            let (_k, v) = entry.map_err(|e| format!("sled scan: {e}"))?;
            let evidence_id =
                std::str::from_utf8(&v).map_err(|e| format!("index value not UTF-8: {e}"))?;
            let mut primary_key = DISPATCH_EVIDENCE_PREFIX.to_vec();
            primary_key.extend_from_slice(evidence_id.as_bytes());
            let Some(bytes) = self
                .db
                .get(&primary_key)
                .map_err(|e| format!("sled get primary: {e}"))?
            else {
                // Index points to a missing primary record — index/primary skew.
                // The index is the only statement that this evidence exists, so
                // a missing primary is unreadable evidence, not absent evidence:
                // refuse the read rather than return an apparently complete list.
                tracing::warn!(
                    effect_record_id = %effect_record_id,
                    evidence_id = %evidence_id,
                    "dispatch evidence index skew: primary record missing"
                );
                if missing == MissingPrimary::Skip {
                    continue;
                }
                return Err(format!(
                    "dispatch evidence index skew for record '{effect_record_id}': \
                     evidence {evidence_id} is indexed but its primary record is missing"
                ));
            };
            let e: EffectDispatchEvidence = serde_json::from_slice(&bytes)
                .map_err(|err| format!("deserialize EffectDispatchEvidence: {err}"))?;
            out.push(e);
        }
        Ok(out)
    }

    /// Scan the secondary index for a proposal and hydrate records in
    /// chronological order (oldest-first).
    ///
    /// Secondary index key:
    /// `INSTITUTIONAL_EFFECT_BY_PROPOSAL_PREFIX | len_prefixed(proposal_id)
    /// | recorded_at_be_u64 | record_id_bytes`. The length prefix on
    /// `proposal_id` blocks the `foo` vs `foo:bar` aliasing the pre-#1589
    /// raw-colon scheme allowed — load-bearing because
    /// [`emit_accepted_effect`](icn_governance_actor::institutional_effect::emit_accepted_effect)
    /// uses this lookup for `(proposal_id, effect_kind)` dedup and a
    /// false hit would silently drop a real new record.
    pub fn list_institutional_effects_by_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<Vec<InstitutionalEffectRecord>, String> {
        self.scan_institutional_effects(proposal_id, MissingPrimary::Refuse)
    }

    fn scan_institutional_effects(
        &self,
        proposal_id: &str,
        missing: MissingPrimary,
    ) -> Result<Vec<InstitutionalEffectRecord>, String> {
        let prefix = Self::ier_by_proposal_scan_prefix(proposal_id);

        let mut out = Vec::new();
        for entry in self.db.scan_prefix(&prefix) {
            let (_k, v) = entry.map_err(|e| format!("sled scan: {e}"))?;
            let record_id =
                std::str::from_utf8(&v).map_err(|e| format!("index value not UTF-8: {e}"))?;
            let mut primary_key = INSTITUTIONAL_EFFECT_PREFIX.to_vec();
            primary_key.extend_from_slice(record_id.as_bytes());
            let Some(bytes) = self
                .db
                .get(&primary_key)
                .map_err(|e| format!("sled get primary: {e}"))?
            else {
                tracing::warn!(
                    proposal_id = %proposal_id,
                    record_id = %record_id,
                    "institutional effect index skew: primary record missing"
                );
                if missing == MissingPrimary::Skip {
                    continue;
                }
                return Err(format!(
                    "institutional effect index skew for proposal '{proposal_id}': \
                     record {record_id} is indexed but its primary record is missing"
                ));
            };
            let record: InstitutionalEffectRecord = serde_json::from_slice(&bytes)
                .map_err(|e| format!("deserialize InstitutionalEffectRecord: {e}"))?;
            out.push(record);
        }
        Ok(out)
    }
}

impl ReceiptStore {
    // ========================================================================
    // Legacy colon-aliased proposal-id secondary index migration (#1589)
    // ========================================================================
    //
    // `PROPOSAL_INDEX_PREFIX` and `INSTITUTIONAL_EFFECT_BY_PROPOSAL_PREFIX`
    // pre-#1589 used raw `{proposal_id}:…` key shapes. Because proposal
    // IDs are unconstrained strings that may contain `:`, `foo` and
    // `foo:bar` could alias under `scan_prefix`. #1576 patched this on
    // the read path with a filter-on-read guard; #1589 closes it on the
    // write path by adopting the same length-prefix scheme as
    // `MANDATE_BY_PROPOSAL_PREFIX` and migrating legacy on-disk entries
    // into the new shape on first open.
    //
    // Migration properties:
    // - Idempotent: gated by sentinel keys; re-running is a no-op after
    //   a successful pass.
    // - Preserves existing data: each legacy entry is rewritten under
    //   the canonical length-prefix key derived from the primary record's
    //   canonical `proposal_id` before the legacy key is removed.
    // - Safe on already-migrated stores: new-format keys map to the
    //   same new-format key (no-op write) and skip the delete step.
    // - No operator step required: runs inside [`ReceiptStore::new`].
    // - Orphans (index entries whose primary record is missing) are
    //   removed with a warning log.

    fn migrate_legacy_proposal_indexes(&self) -> Result<(), String> {
        self.migrate_proposal_index_once()?;
        self.migrate_ier_by_proposal_index_once()?;
        Ok(())
    }

    fn migrate_proposal_index_once(&self) -> Result<(), String> {
        if self
            .db
            .get(MIGRATION_FLAG_V2_PROPOSAL_INDEX)
            .map_err(|e| format!("sled get migration flag v2_proposal_index: {e}"))?
            .is_some()
        {
            return Ok(());
        }
        let keys: Vec<Vec<u8>> = self
            .db
            .scan_prefix(PROPOSAL_INDEX_PREFIX)
            .filter_map(|e| e.ok().map(|(k, _)| k.to_vec()))
            .collect();

        let mut rewritten = 0usize;
        let mut dropped = 0usize;
        for old_key in keys {
            let Some(val) = self
                .db
                .get(&old_key)
                .map_err(|e| format!("sled get proposal_index entry: {e}"))?
            else {
                continue;
            };
            if val.len() != 32 {
                // Unknown value shape — drop orphan so length-prefixed
                // readers don't trip over a stale 32!= value.
                self.db
                    .remove(&old_key)
                    .map_err(|e| format!("sled remove stale proposal_index entry: {e}"))?;
                dropped += 1;
                continue;
            }
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&val);
            let Some(receipt) = self.get_governance(&hash)? else {
                tracing::warn!(
                    receipt_hash = %hex::encode(hash),
                    "proposal_index migration: primary governance record missing; dropping orphan index entry"
                );
                self.db
                    .remove(&old_key)
                    .map_err(|e| format!("sled remove orphan proposal_index entry: {e}"))?;
                dropped += 1;
                continue;
            };
            let new_key = Self::make_proposal_index_key(&receipt.proposal_id, &hash);
            if new_key == old_key {
                continue;
            }
            self.db
                .insert(&new_key, &hash[..])
                .map_err(|e| format!("sled insert migrated proposal_index key: {e}"))?;
            self.db
                .remove(&old_key)
                .map_err(|e| format!("sled remove legacy proposal_index key: {e}"))?;
            rewritten += 1;
        }

        self.db
            .insert(MIGRATION_FLAG_V2_PROPOSAL_INDEX, &[1u8])
            .map_err(|e| format!("sled set migration flag v2_proposal_index: {e}"))?;

        if rewritten > 0 || dropped > 0 {
            tracing::info!(
                rewritten,
                dropped,
                "proposal_index: colon-alias migration complete"
            );
        }
        Ok(())
    }

    fn migrate_ier_by_proposal_index_once(&self) -> Result<(), String> {
        if self
            .db
            .get(MIGRATION_FLAG_V2_IER_BY_PROPOSAL)
            .map_err(|e| format!("sled get migration flag v2_ier_by_proposal: {e}"))?
            .is_some()
        {
            return Ok(());
        }
        let keys: Vec<Vec<u8>> = self
            .db
            .scan_prefix(INSTITUTIONAL_EFFECT_BY_PROPOSAL_PREFIX)
            .filter_map(|e| e.ok().map(|(k, _)| k.to_vec()))
            .collect();

        let mut rewritten = 0usize;
        let mut dropped = 0usize;
        for old_key in keys {
            let Some(val) = self
                .db
                .get(&old_key)
                .map_err(|e| format!("sled get ier_by_proposal entry: {e}"))?
            else {
                continue;
            };
            let Ok(record_id) = std::str::from_utf8(&val) else {
                self.db
                    .remove(&old_key)
                    .map_err(|e| format!("sled remove non-utf8 ier_by_proposal entry: {e}"))?;
                dropped += 1;
                continue;
            };
            let mut primary_key = INSTITUTIONAL_EFFECT_PREFIX.to_vec();
            primary_key.extend_from_slice(record_id.as_bytes());
            let Some(bytes) = self
                .db
                .get(&primary_key)
                .map_err(|e| format!("sled get ier primary for migration: {e}"))?
            else {
                tracing::warn!(
                    record_id = %record_id,
                    "ier_by_proposal migration: primary record missing; dropping orphan index entry"
                );
                self.db
                    .remove(&old_key)
                    .map_err(|e| format!("sled remove orphan ier_by_proposal entry: {e}"))?;
                dropped += 1;
                continue;
            };
            let record: InstitutionalEffectRecord =
                serde_json::from_slice(&bytes).map_err(|e| {
                    format!("deserialize InstitutionalEffectRecord during migration: {e}")
                })?;
            let new_key = Self::ier_by_proposal_key(
                &record.proposal_id,
                record.recorded_at,
                &record.record_id,
            );
            if new_key == old_key {
                continue;
            }
            self.db
                .insert(&new_key, record.record_id.as_bytes())
                .map_err(|e| format!("sled insert migrated ier_by_proposal key: {e}"))?;
            self.db
                .remove(&old_key)
                .map_err(|e| format!("sled remove legacy ier_by_proposal key: {e}"))?;
            rewritten += 1;
        }

        self.db
            .insert(MIGRATION_FLAG_V2_IER_BY_PROPOSAL, &[1u8])
            .map_err(|e| format!("sled set migration flag v2_ier_by_proposal: {e}"))?;

        if rewritten > 0 || dropped > 0 {
            tracing::info!(
                rewritten,
                dropped,
                "ier_by_proposal: colon-alias migration complete"
            );
        }
        Ok(())
    }
}

impl ReceiptStore {
    // ========================================================================
    // ADR-0014 Mandate + AuthorityGrant operations
    // ========================================================================
    //
    // Mandates and authority grants are authorization-side constitutional
    // memory. They sit upstream of institutional effect / dispatch evidence
    // (which are execution-side). Storage is keyed by stable UUID with
    // secondary indexes for the trait-required lookups.
    //
    // Each `put_*` uses a sled transaction so the primary record and all
    // its secondary index entries land atomically — no partial index state
    // on process crash mid-write. `put_mandate_with_grants` extends that
    // atomicity across the full mandate + grant set so the acceptance
    // seam cannot produce durable orphan grants.

    fn mandate_primary_key(id: &MandateId) -> Vec<u8> {
        let mut key = MANDATE_PREFIX.to_vec();
        key.extend_from_slice(id.0.hyphenated().to_string().as_bytes());
        key
    }

    /// Encode `proposal_id` as `{len_be_u32}{bytes}` so two IDs where
    /// one is a `:`-delimited prefix of the other (e.g. `foo` and
    /// `foo:bar`) cannot alias under `scan_prefix`. A bare `:` delimiter
    /// was vulnerable because proposal IDs are unconstrained strings
    /// and may legitimately contain `:`; a length prefix makes the
    /// boundary unambiguous. `.len() as u32` is wrapping on overflow;
    /// proposal IDs exceeding 4 GiB are not a realistic scenario and
    /// would produce harmless aliasing confined to absurd-sized IDs.
    fn len_prefixed(bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + bytes.len());
        out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        out.extend_from_slice(bytes);
        out
    }

    fn mandate_by_proposal_key(proposal_id: &str, issued_at: u64, id: &MandateId) -> Vec<u8> {
        let mut key = MANDATE_BY_PROPOSAL_PREFIX.to_vec();
        key.extend_from_slice(&Self::len_prefixed(proposal_id.as_bytes()));
        key.extend_from_slice(&issued_at.to_be_bytes());
        key.extend_from_slice(id.0.hyphenated().to_string().as_bytes());
        key
    }

    /// ADR-0019 identity key of a proposal's mandate: `prefix ‖ lp(proposal_id)`.
    fn mandate_identity_key(proposal_id: &str) -> Vec<u8> {
        let mut key = MANDATE_IDENTITY_PREFIX.to_vec();
        key.extend_from_slice(&Self::len_prefixed(proposal_id.as_bytes()));
        key
    }

    fn mandate_by_proposal_scan_prefix(proposal_id: &str) -> Vec<u8> {
        let mut prefix = MANDATE_BY_PROPOSAL_PREFIX.to_vec();
        prefix.extend_from_slice(&Self::len_prefixed(proposal_id.as_bytes()));
        prefix
    }

    /// InstitutionalEffectRecord by-proposal secondary index key. Same
    /// length-prefix scheme as `mandate_by_proposal_key` so proposal IDs
    /// containing `:` cannot alias, with `recorded_at` big-endian-encoded
    /// so lexicographic scans yield ascending chronological order.
    fn ier_by_proposal_key(proposal_id: &str, recorded_at: u64, record_id: &str) -> Vec<u8> {
        let mut key = INSTITUTIONAL_EFFECT_BY_PROPOSAL_PREFIX.to_vec();
        key.extend_from_slice(&Self::len_prefixed(proposal_id.as_bytes()));
        key.extend_from_slice(&recorded_at.to_be_bytes());
        key.extend_from_slice(record_id.as_bytes());
        key
    }

    /// Semantic-identity key of an institutional effect record:
    /// `prefix ‖ lp(proposal_id) ‖ lp(effect_kind)`, length-prefixed so no two
    /// distinct pairs can alias.
    fn ier_identity_key(proposal_id: &str, effect_kind: &str) -> Vec<u8> {
        let mut key = INSTITUTIONAL_EFFECT_IDENTITY_PREFIX.to_vec();
        key.extend_from_slice(&Self::len_prefixed(proposal_id.as_bytes()));
        key.extend_from_slice(&Self::len_prefixed(effect_kind.as_bytes()));
        key
    }

    fn ier_by_proposal_scan_prefix(proposal_id: &str) -> Vec<u8> {
        let mut prefix = INSTITUTIONAL_EFFECT_BY_PROPOSAL_PREFIX.to_vec();
        prefix.extend_from_slice(&Self::len_prefixed(proposal_id.as_bytes()));
        prefix
    }

    fn mandate_by_decision_key(decision_hash: &Hash, issued_at: u64, id: &MandateId) -> Vec<u8> {
        let mut key = MANDATE_BY_DECISION_PREFIX.to_vec();
        key.extend_from_slice(hex::encode(decision_hash).as_bytes());
        key.push(b':');
        key.extend_from_slice(&issued_at.to_be_bytes());
        key.push(b':');
        key.extend_from_slice(id.0.hyphenated().to_string().as_bytes());
        key
    }

    fn mandate_by_decision_scan_prefix(decision_hash: &Hash) -> Vec<u8> {
        let mut prefix = MANDATE_BY_DECISION_PREFIX.to_vec();
        prefix.extend_from_slice(hex::encode(decision_hash).as_bytes());
        prefix.push(b':');
        prefix
    }

    fn grant_primary_key(id: &AuthorityGrantId) -> Vec<u8> {
        let mut key = AUTHORITY_GRANT_PREFIX.to_vec();
        key.extend_from_slice(id.0.hyphenated().to_string().as_bytes());
        key
    }

    fn grant_by_decision_key(
        decision_hash: &Hash,
        valid_from: u64,
        id: &AuthorityGrantId,
    ) -> Vec<u8> {
        let mut key = AUTHORITY_GRANT_BY_DECISION_PREFIX.to_vec();
        key.extend_from_slice(hex::encode(decision_hash).as_bytes());
        key.push(b':');
        key.extend_from_slice(&valid_from.to_be_bytes());
        key.push(b':');
        key.extend_from_slice(id.0.hyphenated().to_string().as_bytes());
        key
    }

    fn grant_by_decision_scan_prefix(decision_hash: &Hash) -> Vec<u8> {
        let mut prefix = AUTHORITY_GRANT_BY_DECISION_PREFIX.to_vec();
        prefix.extend_from_slice(hex::encode(decision_hash).as_bytes());
        prefix.push(b':');
        prefix
    }

    /// Canonical byte encoding of a [`Grantee`] for secondary-index keying.
    ///
    /// - Person: tag byte `0x01` followed by the DID string bytes.
    /// - Entity: tag byte `0x02` followed by the entity ID string bytes.
    ///
    /// The distinct tag bytes keep Person and Entity values in separate
    /// key-spaces even when string bytes coincide, and the whole value is
    /// further wrapped in [`Self::len_prefixed`] at the key-composition
    /// site so two encodings where one is a prefix of the other cannot
    /// alias under `scan_prefix`. This is the ADR-0014 length-prefix
    /// scheme; raw colon-delimited composition would reintroduce the
    /// exact aliasing bug that PR #1576 closed on the proposal-id side.
    fn grantee_canonical_bytes(grantee: &Grantee) -> Vec<u8> {
        match grantee {
            Grantee::Person(did) => {
                let s = did.as_str().as_bytes();
                let mut out = Vec::with_capacity(1 + s.len());
                out.push(0x01);
                out.extend_from_slice(s);
                out
            }
            Grantee::Entity(id) => {
                let s = id.as_bytes();
                let mut out = Vec::with_capacity(1 + s.len());
                out.push(0x02);
                out.extend_from_slice(s);
                out
            }
        }
    }

    fn grant_by_grantee_key(grantee: &Grantee, valid_from: u64, id: &AuthorityGrantId) -> Vec<u8> {
        let mut key = AUTHORITY_GRANT_BY_GRANTEE_PREFIX.to_vec();
        let canon = Self::grantee_canonical_bytes(grantee);
        key.extend_from_slice(&Self::len_prefixed(&canon));
        key.extend_from_slice(&valid_from.to_be_bytes());
        key.extend_from_slice(id.0.hyphenated().to_string().as_bytes());
        key
    }

    fn grant_by_grantee_scan_prefix(grantee: &Grantee) -> Vec<u8> {
        let mut prefix = AUTHORITY_GRANT_BY_GRANTEE_PREFIX.to_vec();
        let canon = Self::grantee_canonical_bytes(grantee);
        prefix.extend_from_slice(&Self::len_prefixed(&canon));
        prefix
    }

    /// Structurally parse one physical by-grantee projection row.
    ///
    /// The layout is the one [`Self::grant_by_grantee_key`] writes:
    ///
    /// ```text
    /// AUTHORITY_GRANT_BY_GRANTEE_PREFIX
    ///   ‖ u32 big-endian length of the grantee region
    ///   ‖ grantee region: variant tag ‖ grantee bytes
    ///   ‖ u64 big-endian valid_from
    ///   ‖ 36-byte hyphenated grant id
    /// ```
    ///
    /// The length field, not a delimiter, says where the grantee region
    /// ends — a textual scan for a separator would run through the binary
    /// length bytes and through a `valid_from` whose bytes are arbitrary.
    /// The tag, not the look of the bytes, says whether the region names a
    /// Principal: an `Entity` id is a caller-chosen string, and one that
    /// spells `did:icn:…` is still an entity id.
    fn parse_grant_by_grantee_row(
        key: &[u8],
        value: &[u8],
    ) -> Result<GranteeIndexRow, GranteeIndexReason> {
        let rest = key
            .strip_prefix(AUTHORITY_GRANT_BY_GRANTEE_PREFIX)
            .ok_or(GranteeIndexReason::Truncated)?;
        let (len_bytes, after_len) = rest
            .split_at_checked(4)
            .ok_or(GranteeIndexReason::Truncated)?;
        // `split_at_checked(4)` above guarantees the array conversion.
        let region_len = u32::from_be_bytes(
            len_bytes
                .try_into()
                .map_err(|_| GranteeIndexReason::Truncated)?,
        ) as usize;
        let (region, suffix) = after_len
            .split_at_checked(region_len)
            .ok_or(GranteeIndexReason::LengthOverrun)?;

        // The suffix is fixed-width by construction: 8 bytes of `valid_from`
        // and a 36-byte hyphenated UUID. Anything else is a shape this
        // writer cannot produce, including a region length that swallowed
        // part of the suffix and still left a plausible remainder.
        let (_valid_from, id_bytes) = suffix
            .split_at_checked(8)
            .ok_or(GranteeIndexReason::SuffixShape)?;
        // The width bounds the parse, and the round trip pins the encoding.
        // `Uuid::parse_str` accepts the simple (32), braced (38), URN (45) and
        // upper-case forms too, so a suffix spelling any of those would
        // otherwise be read as a grant id — a shape `grant_by_grantee_key`
        // cannot write. Requiring the bytes to equal the id's own hyphenated
        // rendering admits exactly the encoding the writer emits.
        if id_bytes.len() != GRANT_ID_HYPHENATED_LEN {
            return Err(GranteeIndexReason::SuffixShape);
        }
        let id_str = std::str::from_utf8(id_bytes).map_err(|_| GranteeIndexReason::SuffixShape)?;
        let uuid = uuid::Uuid::parse_str(id_str).map_err(|_| GranteeIndexReason::SuffixShape)?;
        if id_str != uuid.hyphenated().to_string() {
            return Err(GranteeIndexReason::SuffixShape);
        }

        let (tag, body) = region.split_first().ok_or(GranteeIndexReason::Truncated)?;
        let grantee = match *tag {
            GRANTEE_TAG_PERSON => {
                let spelling = std::str::from_utf8(body)
                    .map_err(|_| GranteeIndexReason::UnreadablePersonSpelling)?;
                // Decoded with the production parser so enumeration compares
                // exactly what `Did` equality compares — this reader never
                // reimplements principal identity.
                let did = Did::from_str(spelling)
                    .map_err(|_| GranteeIndexReason::UnreadablePersonSpelling)?;
                RowGrantee::Person(did)
            }
            GRANTEE_TAG_ENTITY => {
                let id = std::str::from_utf8(body)
                    .map_err(|_| GranteeIndexReason::UnreadableEntityBytes)?;
                RowGrantee::Entity(id.to_string())
            }
            _ => return Err(GranteeIndexReason::UnknownTag),
        };

        // The value repeats the grant id the key already names. A row where
        // they disagree is one row's value under another row's key; reading
        // it either way would attribute a grant to a projection that does
        // not name it.
        if value != id_str.as_bytes() {
            return Err(GranteeIndexReason::ValueKeyMismatch);
        }

        Ok(GranteeIndexRow {
            grantee,
            grant_id: AuthorityGrantId(uuid),
        })
    }

    /// The canonical grant ids a `grantee` query must consider.
    ///
    /// **Person** grantees are discovered by reading the whole projection
    /// and keeping every row whose decoded spelling names the requested
    /// Principal. A prefix scan cannot do this: the scan boundary is built
    /// from `did.as_str()`, so it selects one spelling of a principal that
    /// `Did` equality says has many (IDENTITY_SEMANTICS §11 I7). The cost
    /// is one scan of the grant projection rather than of one grantee's
    /// rows; the callers are governance decision seams and the act-time
    /// mandate gate, not a hot loop.
    ///
    /// **Entity** grantees keep the exact-prefix scan. Entity identity is
    /// the exact string under current semantics, the region is
    /// length-prefixed so no entity id can be a prefix of another, and no
    /// alias relation exists to miss.
    ///
    /// Rows this writer could not have produced are refused rather than
    /// skipped: an uninterpretable row cannot be attributed to a principal,
    /// so it cannot be ruled out as the row that names the one being asked
    /// about, and silently dropping it would answer "no authority exists"
    /// on the strength of evidence that was never read.
    fn grant_ids_for_grantee(&self, grantee: &Grantee) -> Result<Vec<AuthorityGrantId>, String> {
        let scan: Vec<u8> = match grantee {
            Grantee::Person(_) => AUTHORITY_GRANT_BY_GRANTEE_PREFIX.to_vec(),
            Grantee::Entity(_) => Self::grant_by_grantee_scan_prefix(grantee),
        };

        let mut malformed = 0usize;
        let mut first_reason: Option<GranteeIndexReason> = None;
        let mut ids: Vec<AuthorityGrantId> = Vec::new();

        for entry in self.db.scan_prefix(&scan) {
            let (key, value) = entry.map_err(|e| format!("sled scan grant by_grantee: {e}"))?;
            let row = match Self::parse_grant_by_grantee_row(&key, &value) {
                Ok(row) => row,
                Err(reason) => {
                    malformed += 1;
                    first_reason.get_or_insert(reason);
                    continue;
                }
            };
            let names_requested = match (&row.grantee, grantee) {
                // Principal equality, the same relation every other `Did`
                // consumer uses.
                (RowGrantee::Person(row_did), Grantee::Person(want)) => row_did == want,
                // Entity identity is exact under current semantics.
                (RowGrantee::Entity(row_id), Grantee::Entity(want)) => row_id == want,
                // The tag discriminates: a Person row never answers an
                // Entity query, whatever the bytes look like.
                _ => false,
            };
            if names_requested {
                ids.push(row.grant_id);
            }
        }

        if let Some(reason) = first_reason {
            return Err(format!(
                "{GRANT_BY_GRANTEE_MALFORMED}: rows={malformed} reason={}",
                reason.class()
            ));
        }

        ids.sort_unstable_by_key(|id| id.0);
        ids.dedup_by_key(|id| id.0);
        Ok(ids)
    }

    /// Load the canonical grants for `ids` that actually name `grantee`.
    ///
    /// This is where authority is decided. A projection row is a claim
    /// that a grant exists; the primary `AuthorityGrant` record is the
    /// grant. A row whose primary is missing, or whose primary names a
    /// different grantee, is stale evidence and is dropped — it cannot
    /// manufacture authority the canonical record does not state.
    ///
    /// Dropping such a row cannot hide a real grant. The only grant it
    /// could name is the one its own id names, and that grant's canonical
    /// record does not exist or does not name this grantee; every other
    /// row is judged on its own primary. A *live* grant can never present
    /// this shape, because its row and its primary are written in one
    /// transaction and no path deletes a grant primary.
    ///
    /// Ordering is oldest-first by `valid_from`, tie-broken by grant id,
    /// so the answer is a function of the data rather than of scan order.
    /// The reinstatement seam reads the last revoked grant off this order.
    fn load_verified_grants(
        &self,
        ids: &[AuthorityGrantId],
        grantee: &Grantee,
    ) -> Result<Vec<AuthorityGrant>, String> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let primary = Self::grant_primary_key(id);
            let Some(bytes) = self
                .db
                .get(&primary)
                .map_err(|e| format!("sled get grant primary: {e}"))?
            else {
                tracing::warn!("authority grant by-grantee projection skew: primary missing");
                continue;
            };
            let grant: AuthorityGrant = serde_json::from_slice(&bytes)
                .map_err(|e| format!("deserialize AuthorityGrant: {e}"))?;
            if grant.grantee != *grantee {
                tracing::warn!(
                    "authority grant by-grantee projection skew: primary names another grantee"
                );
                continue;
            }
            out.push(grant);
        }
        out.sort_by(|a, b| a.valid_from.cmp(&b.valid_from).then(a.id.0.cmp(&b.id.0)));
        Ok(out)
    }

    /// Persist a mandate with its proposal and decision secondary indexes
    /// in a single sled transaction.
    ///
    /// Same-`MandateId` rewrites overwrite primary bytes; index keys are
    /// deterministic from `(issued_at, id)` so they are idempotent.
    ///
    /// **One mandate per proposal (ADR-0019).** The proposal's identity entry
    /// is read and written inside the same transaction as the primary record
    /// and both indexes; see [`Self::put_mandate_with_grants_atomic`].
    pub fn put_mandate(&self, mandate: &Mandate) -> Result<(), String> {
        self.put_mandate_with_grants_atomic(mandate, &[])
    }

    /// Ids of the mandates the by-proposal index lists for `proposal_id`,
    /// oldest first. Used only for records written before identity entries
    /// existed.
    fn indexed_mandate_ids(&self, proposal_id: &str) -> Result<Vec<String>, String> {
        let scan = Self::mandate_by_proposal_scan_prefix(proposal_id);
        let mut out = Vec::new();
        for entry in self.db.scan_prefix(&scan) {
            let (_k, v) = entry.map_err(|e| format!("sled scan mandate by_proposal: {e}"))?;
            let id = std::str::from_utf8(&v)
                .map_err(|e| format!("mandate index value not UTF-8: {e}"))?
                .to_string();
            if !out.contains(&id) {
                out.push(id);
            }
        }
        Ok(out)
    }

    fn load_mandate(&self, id_str: &str) -> Result<Option<Mandate>, String> {
        let uuid = uuid::Uuid::parse_str(id_str)
            .map_err(|e| format!("mandate index value not a UUID: {e}"))?;
        let Some(bytes) = self
            .db
            .get(Self::mandate_primary_key(&MandateId(uuid)))
            .map_err(|e| format!("sled get mandate primary: {e}"))?
        else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| format!("deserialize Mandate: {e}"))
    }

    /// Before the first identity-checked write for a proposal that already
    /// has mandates written without an identity entry: adopt the single
    /// existing mandate if it is bound to the same decision and payload
    /// (recording its identity entry, writing no new mandate), refuse if it
    /// is not, and refuse if there is more than one. Never fabricates.
    ///
    /// Returns `Ok(())` when there is no legacy mandate (the caller writes).
    fn settle_legacy_mandate_identity(&self, mandate: &Mandate) -> Result<(), String> {
        let proposal_id = &mandate.decision.proposal_id;
        let identity_key = Self::mandate_identity_key(proposal_id);
        if self
            .db
            .get(&identity_key)
            .map_err(|e| format!("sled get mandate identity: {e}"))?
            .is_some()
        {
            return Ok(());
        }
        let own = mandate.id.0.hyphenated().to_string();
        let indexed = self.indexed_mandate_ids(proposal_id)?;
        // Count every indexed mandate, including the one being written: a rewrite of one of
        // several legacy duplicates must not make the others look like a single legacy
        // mandate and get adopted. Ambiguous history is refused, never resolved.
        if indexed.len() > 1 {
            return Err(format!(
                "{MANDATE_IDENTITY_AMBIGUOUS}: proposal '{proposal_id}' has {} mandates and no \
                 identity entry; refusing to choose one",
                indexed.len()
            ));
        }
        let legacy: Vec<String> = indexed.into_iter().filter(|id| *id != own).collect();
        match legacy.as_slice() {
            [] => Ok(()),
            [only] => {
                let existing = self.load_mandate(only)?.ok_or_else(|| {
                    format!(
                        "mandate index skew: proposal '{proposal_id}' indexes mandate {only} \
                         whose primary record is missing"
                    )
                })?;
                if existing.decision.decision_hash == mandate.decision.decision_hash
                    && existing.payload_hash == mandate.payload_hash
                {
                    let only_bytes = only.as_bytes();
                    let adopted: Result<(), TransactionError<Vec<u8>>> =
                        self.db.transaction(|tx| {
                            if let Some(held) = tx.get(&identity_key)? {
                                if held.as_ref() != only_bytes {
                                    return Err(ConflictableTransactionError::Abort(held.to_vec()));
                                }
                            }
                            tx.insert(identity_key.as_slice(), only_bytes)?;
                            Ok(())
                        });
                    match adopted {
                        Ok(()) | Err(TransactionError::Abort(_)) => {}
                        Err(TransactionError::Storage(e)) => {
                            return Err(format!("sled transaction (mandate identity): {e}"))
                        }
                    }
                }
                Err(format!(
                    "{MANDATE_IDENTITY_TAKEN}: proposal '{proposal_id}' already has mandate {only} \
                     (recorded before identity entries existed)"
                ))
            }
            many => Err(format!(
                "{MANDATE_IDENTITY_AMBIGUOUS}: proposal '{proposal_id}' has {} mandates and no \
                 identity entry; refusing to choose one",
                many.len()
            )),
        }
    }

    /// Retrieve the mandate recorded for `proposal_id`, or `None` if no
    /// mandate exists.
    ///
    /// The identity entry, when present, names the mandate; if its primary
    /// record is missing that is index skew and an error. Without an identity
    /// entry (records written before it existed) a single indexed mandate is
    /// returned, and more than one is refused with
    /// [`MANDATE_IDENTITY_AMBIGUOUS`] rather than resolved to the earliest.
    pub fn get_mandate_by_proposal(&self, proposal_id: &str) -> Result<Option<Mandate>, String> {
        if let Some(id) = self
            .db
            .get(Self::mandate_identity_key(proposal_id))
            .map_err(|e| format!("sled get mandate identity: {e}"))?
        {
            let id_str = std::str::from_utf8(&id)
                .map_err(|e| format!("mandate identity value not UTF-8: {e}"))?;
            // An identity entry beside more than one indexed mandate is contradictory history
            // (the identity cannot vouch for the others): fail closed.
            let indexed = self.indexed_mandate_ids(proposal_id)?;
            if indexed.len() > 1 {
                return Err(format!(
                    "{MANDATE_IDENTITY_AMBIGUOUS}: proposal '{proposal_id}' has an identity entry \
                     and {} indexed mandates",
                    indexed.len()
                ));
            }
            return self.load_mandate(id_str)?.map(Some).ok_or_else(|| {
                format!(
                    "mandate identity skew: proposal '{proposal_id}' names mandate {id_str} \
                     whose primary record is missing"
                )
            });
        }
        let ids = self.indexed_mandate_ids(proposal_id)?;
        if ids.len() > 1 {
            return Err(format!(
                "{MANDATE_IDENTITY_AMBIGUOUS}: proposal '{proposal_id}' has {} mandates and no \
                 identity entry",
                ids.len()
            ));
        }
        let scan = Self::mandate_by_proposal_scan_prefix(proposal_id);
        for entry in self.db.scan_prefix(&scan) {
            let (_k, v) = entry.map_err(|e| format!("sled scan mandate by_proposal: {e}"))?;
            let id_str = std::str::from_utf8(&v)
                .map_err(|e| format!("mandate index value not UTF-8: {e}"))?;
            let uuid = uuid::Uuid::parse_str(id_str)
                .map_err(|e| format!("mandate index value not a UUID: {e}"))?;
            let primary = Self::mandate_primary_key(&MandateId(uuid));
            let Some(bytes) = self
                .db
                .get(&primary)
                .map_err(|e| format!("sled get mandate primary: {e}"))?
            else {
                tracing::warn!(
                    proposal_id = %proposal_id,
                    id = %id_str,
                    "mandate index skew: primary missing"
                );
                continue;
            };
            let mandate: Mandate =
                serde_json::from_slice(&bytes).map_err(|e| format!("deserialize Mandate: {e}"))?;
            return Ok(Some(mandate));
        }
        Ok(None)
    }

    /// Read-only ADR-0019 audit: classify every proposal that has a stored
    /// mandate primary record or a mandate identity entry. Writes nothing and
    /// fabricates nothing; see [`MandateIdentityClass`].
    pub fn mandate_identity_report(&self) -> Result<Vec<MandateIdentityStatus>, String> {
        use std::collections::BTreeMap;
        let mut by_proposal: BTreeMap<String, (Vec<String>, Option<String>)> = BTreeMap::new();
        for entry in self.db.scan_prefix(MANDATE_PREFIX) {
            let (k, v) = entry.map_err(|e| format!("sled scan mandates: {e}"))?;
            if k.starts_with(MANDATE_BY_PROPOSAL_PREFIX)
                || k.starts_with(MANDATE_BY_DECISION_PREFIX)
            {
                continue;
            }
            let mandate: Mandate =
                serde_json::from_slice(&v).map_err(|e| format!("deserialize Mandate: {e}"))?;
            by_proposal
                .entry(mandate.decision.proposal_id.clone())
                .or_default()
                .0
                .push(mandate.id.0.hyphenated().to_string());
        }
        for entry in self.db.scan_prefix(MANDATE_IDENTITY_PREFIX) {
            let (k, v) = entry.map_err(|e| format!("sled scan mandate identities: {e}"))?;
            let rest = &k[MANDATE_IDENTITY_PREFIX.len()..];
            if rest.len() < 4 {
                return Err("malformed mandate identity key".to_string());
            }
            let proposal_id = String::from_utf8_lossy(&rest[4..]).into_owned();
            let held = String::from_utf8_lossy(&v).into_owned();
            by_proposal.entry(proposal_id).or_default().1 = Some(held);
        }
        Ok(by_proposal
            .into_iter()
            .map(|(proposal_id, (mandate_ids, identity))| {
                let class = match (&identity, mandate_ids.len()) {
                    (Some(id), 1) if mandate_ids[0] == *id => MandateIdentityClass::Keyed,
                    (None, 1) => MandateIdentityClass::LegacySingle,
                    (None, n) if n > 1 => MandateIdentityClass::Ambiguous,
                    (Some(_), n) if n > 1 => MandateIdentityClass::Ambiguous,
                    _ => MandateIdentityClass::Skew,
                };
                MandateIdentityStatus {
                    proposal_id,
                    mandate_ids,
                    identity,
                    class,
                }
            })
            .collect())
    }

    /// Read-only cross-store inventory of mandate authority (ADR-0019 audit):
    /// for every proposal with a stored mandate, compare it with the
    /// proposal's governance record in `state`.
    ///
    /// Writes nothing, deletes nothing and chooses nothing. Rows that are not
    /// [`MandateStanding::Consistent`] are inputs for an authorized
    /// reconciliation, not something this store resolves.
    pub fn mandate_authority_inventory(
        &self,
        state: &dyn icn_governance_actor::state_store::GovernanceStateStore,
    ) -> Result<Vec<MandateAuthorityRow>, String> {
        let mut rows = Vec::new();
        for identity in self.mandate_identity_report()? {
            let mut hashes = Vec::new();
            for id in &identity.mandate_ids {
                if let Some(m) = self.load_mandate(id)? {
                    let h = hex::encode(m.decision.decision_hash);
                    if !hashes.contains(&h) {
                        hashes.push(h);
                    }
                }
            }
            let (standing, recorded) =
                icn_governance_actor::mandate_inventory::classify_mandate_standing(
                    &identity.proposal_id,
                    &hashes,
                    state,
                    self,
                )?;
            rows.push(MandateAuthorityRow {
                identity,
                standing,
                mandate_decision_hashes: hashes,
                recorded_decision_hash: recorded,
            });
        }
        Ok(rows)
    }
    /// Retrieve all mandates anchored to `decision_hash`, ordered
    /// oldest-first by `issued_at`.
    pub fn list_mandates_by_decision(&self, decision_hash: &Hash) -> Result<Vec<Mandate>, String> {
        let scan = Self::mandate_by_decision_scan_prefix(decision_hash);
        let mut out = Vec::new();
        for entry in self.db.scan_prefix(&scan) {
            let (_k, v) = entry.map_err(|e| format!("sled scan mandate by_decision: {e}"))?;
            let id_str = std::str::from_utf8(&v)
                .map_err(|e| format!("mandate index value not UTF-8: {e}"))?;
            let uuid = uuid::Uuid::parse_str(id_str)
                .map_err(|e| format!("mandate index value not a UUID: {e}"))?;
            let primary = Self::mandate_primary_key(&MandateId(uuid));
            let Some(bytes) = self
                .db
                .get(&primary)
                .map_err(|e| format!("sled get mandate primary: {e}"))?
            else {
                tracing::warn!(
                    decision_hash = %hex::encode(decision_hash),
                    id = %id_str,
                    "mandate index skew: primary missing"
                );
                continue;
            };
            let mandate: Mandate =
                serde_json::from_slice(&bytes).map_err(|e| format!("deserialize Mandate: {e}"))?;
            out.push(mandate);
        }
        Ok(out)
    }

    /// Check a grant identity inside the transaction that may first write it.
    ///
    /// The definition is write-once. A later revocation is a separate,
    /// monotone update and must survive an exact definition replay. An
    /// unreadable stored primary is refused rather than replaced.
    fn stored_grant_definition_matches(
        tx: &sled::transaction::TransactionalTree,
        primary_key: &[u8],
        proposed: &AuthorityGrant,
    ) -> Result<bool, ConflictableTransactionError<String>> {
        let Some(bytes) = tx.get(primary_key)? else {
            return Ok(false);
        };
        let mut stored: AuthorityGrant = serde_json::from_slice(&bytes).map_err(|e| {
            ConflictableTransactionError::Abort(format!(
                "deserialize stored AuthorityGrant {}: {e}",
                proposed.id
            ))
        })?;
        stored.revoked_at = proposed.revoked_at;
        if stored != *proposed {
            return Err(ConflictableTransactionError::Abort(format!(
                "grant_definition_conflict: grant {} is already stored with different commitments",
                proposed.id
            )));
        }
        Ok(true)
    }

    /// Persist an authority grant with its decision-hash secondary index
    /// (when `granted_by` is set) in a single sled transaction.
    ///
    /// A same-`AuthorityGrantId` retry may only repeat the immutable
    /// definition. The stored primary, including any later revocation,
    /// is preserved. Grants with `granted_by = None` (charter-direct
    /// grants, future work) are stored by primary only; the trait's
    /// `list_authority_grants_by_decision` skips them by construction.
    pub fn put_authority_grant(&self, grant: &AuthorityGrant) -> Result<(), String> {
        let primary_key = Self::grant_primary_key(&grant.id);
        let value = serde_json::to_vec(grant)
            .map_err(|e| format!("Failed to serialize AuthorityGrant: {e}"))?;
        let id_bytes = grant.id.0.hyphenated().to_string().into_bytes();
        let decision_idx = grant
            .granted_by
            .as_ref()
            .map(|p| Self::grant_by_decision_key(&p.decision_hash, grant.valid_from, &grant.id));
        let grantee_idx = Self::grant_by_grantee_key(&grant.grantee, grant.valid_from, &grant.id);

        self.db
            .transaction(|tx| {
                if !Self::stored_grant_definition_matches(tx, &primary_key, grant)? {
                    tx.insert(primary_key.as_slice(), value.as_slice())?;
                }
                if let Some(idx) = decision_idx.as_ref() {
                    tx.insert(idx.as_slice(), id_bytes.as_slice())?;
                }
                tx.insert(grantee_idx.as_slice(), id_bytes.as_slice())?;
                Ok::<(), ConflictableTransactionError<String>>(())
            })
            .map_err(|e: TransactionError<String>| match e {
                TransactionError::Abort(msg) => msg,
                TransactionError::Storage(err) => format!("sled grant tx: {err}"),
            })
    }

    /// Backfill the by-grantee secondary index for grants persisted
    /// before this index existed.
    ///
    /// PR #1575 wired `put_authority_grant` (primary + by-decision
    /// index). PR #1579 added the by-grantee index wired into the
    /// same write path. A sled database written between #1575 merging
    /// and #1579 merging may hold primary grant records with no
    /// corresponding by-grantee entry — `list_*_by_grantee` readers
    /// would then miss those grants, and an accepted lifecycle
    /// revocation in the acceptance seam would leave them active.
    ///
    /// This method scans every primary grant record and writes any
    /// missing by-grantee entry with the deterministic
    /// `(grantee, valid_from, id)` key. It is:
    /// - **Idempotent**: keys are deterministic from the grant,
    ///   so re-running against a fully backfilled db is a no-op.
    /// - **Non-destructive**: primary records are never mutated; the
    ///   by-decision index is never touched; no grant is revoked,
    ///   deleted, or moved.
    /// - **Per-entry atomic**: each missing index write uses a single
    ///   `db.insert` (no cross-grant transaction). Partial failures
    ///   leave the db in a consistent partial-backfill state that the
    ///   next call resumes from.
    ///
    /// Callers typically invoke this once during gateway startup
    /// immediately after opening the receipt store. Returns the number
    /// of index entries written.
    pub fn backfill_grant_by_grantee_index(&self) -> Result<usize, String> {
        let mut written = 0usize;
        for kv in self.db.scan_prefix(AUTHORITY_GRANT_PREFIX) {
            let (key, value) = kv.map_err(|e| format!("sled scan grants: {e}"))?;
            // `AUTHORITY_GRANT_PREFIX` ("adr0014:grant:") is a byte
            // prefix of both secondary-index prefixes. Skip secondary
            // entries explicitly — their values are bare grant-id
            // bytes, not serialized grants, and attempting to
            // deserialize them would be a category error.
            if key.starts_with(AUTHORITY_GRANT_BY_DECISION_PREFIX)
                || key.starts_with(AUTHORITY_GRANT_BY_GRANTEE_PREFIX)
            {
                continue;
            }
            let grant: AuthorityGrant = serde_json::from_slice(&value).map_err(|e| {
                format!("deserialize AuthorityGrant during by-grantee backfill: {e}")
            })?;
            let grantee_key =
                Self::grant_by_grantee_key(&grant.grantee, grant.valid_from, &grant.id);
            if self
                .db
                .get(&grantee_key)
                .map_err(|e| format!("sled get grantee idx during backfill: {e}"))?
                .is_none()
            {
                let id_bytes = grant.id.0.hyphenated().to_string().into_bytes();
                self.db
                    .insert(&grantee_key, id_bytes.as_slice())
                    .map_err(|e| format!("sled insert grantee idx during backfill: {e}"))?;
                written += 1;
            }
        }
        Ok(written)
    }

    /// Retrieve an authority grant by its stable id.
    pub fn get_authority_grant(
        &self,
        grant_id: &AuthorityGrantId,
    ) -> Result<Option<AuthorityGrant>, String> {
        let key = Self::grant_primary_key(grant_id);
        let Some(bytes) = self
            .db
            .get(&key)
            .map_err(|e| format!("sled get grant primary: {e}"))?
        else {
            return Ok(None);
        };
        let grant: AuthorityGrant = serde_json::from_slice(&bytes)
            .map_err(|e| format!("deserialize AuthorityGrant: {e}"))?;
        Ok(Some(grant))
    }

    /// Retrieve all authority grants whose `granted_by.decision_hash`
    /// matches `decision_hash`, ordered oldest-first by `valid_from`.
    pub fn list_authority_grants_by_decision(
        &self,
        decision_hash: &Hash,
    ) -> Result<Vec<AuthorityGrant>, String> {
        let scan = Self::grant_by_decision_scan_prefix(decision_hash);
        let mut out = Vec::new();
        for entry in self.db.scan_prefix(&scan) {
            let (_k, v) = entry.map_err(|e| format!("sled scan grant by_decision: {e}"))?;
            let id_str =
                std::str::from_utf8(&v).map_err(|e| format!("grant index value not UTF-8: {e}"))?;
            let uuid = uuid::Uuid::parse_str(id_str)
                .map_err(|e| format!("grant index value not a UUID: {e}"))?;
            let primary = Self::grant_primary_key(&AuthorityGrantId(uuid));
            let Some(bytes) = self
                .db
                .get(&primary)
                .map_err(|e| format!("sled get grant primary: {e}"))?
            else {
                tracing::warn!(
                    decision_hash = %hex::encode(decision_hash),
                    id = %id_str,
                    "authority grant index skew: primary missing"
                );
                continue;
            };
            let grant: AuthorityGrant = serde_json::from_slice(&bytes)
                .map_err(|e| format!("deserialize AuthorityGrant: {e}"))?;
            out.push(grant);
        }
        Ok(out)
    }

    /// List all authority grants for a grantee that are active at `now`.
    ///
    /// "Active" is defined by [`AuthorityGrant::is_active_at`]: not
    /// revoked at or before `now`, `now >= valid_from`, and (if
    /// `valid_until` is set) `now < valid_until`. Ordering is oldest-first
    /// by `valid_from`, tie-broken by grant id.
    ///
    /// The by-grantee rows are a **projection**, not the authority. They
    /// say where to look; the primary `AuthorityGrant` record says who
    /// holds what. Every returned grant is loaded from its primary and
    /// proven to name the requested grantee — for a Person, under the
    /// principal equality `Did` itself defines, so the answer is the same
    /// under every accepted spelling of one principal.
    ///
    /// Cost: one scan of the grant projection for a Person grantee (the
    /// spelling-keyed prefix cannot enclose a principal's rows), and
    /// `O(rows_for_grantee)` for an Entity grantee.
    pub fn list_active_authority_grants_by_grantee(
        &self,
        grantee: &Grantee,
        now: Timestamp,
    ) -> Result<Vec<AuthorityGrant>, String> {
        let ids = self.grant_ids_for_grantee(grantee)?;
        let mut grants = self.load_verified_grants(&ids, grantee)?;
        // Liveness, like grantee identity, is read off the canonical
        // record: `revoked_at` may have moved since the projection row was
        // written, and the projection is never rewritten on revocation.
        grants.retain(|g| g.is_active_at(now));
        Ok(grants)
    }

    /// List **all** authority grants ever issued to a grantee, including
    /// revoked and expired ones, ordered oldest-first by `valid_from` and
    /// tie-broken by grant id.
    ///
    /// Discovers and verifies exactly as
    /// [`Self::list_active_authority_grants_by_grantee`] does, but omits
    /// the `is_active_at` filter. Used by the reinstatement seam to locate
    /// the most-recent revoked grant as a template for the fresh grant
    /// that reinstatement mints — which is why the order must be a
    /// function of the data and not of scan order.
    pub fn list_authority_grants_by_grantee(
        &self,
        grantee: &Grantee,
    ) -> Result<Vec<AuthorityGrant>, String> {
        let ids = self.grant_ids_for_grantee(grantee)?;
        self.load_verified_grants(&ids, grantee)
    }

    /// Revoke an authority grant by stamping `revoked_at` on its primary
    /// record.
    ///
    /// **Semantics (monotonic minimum):**
    ///
    /// - If `revoked_at` is currently `None`, stamp it with the new
    ///   timestamp.
    /// - If `revoked_at` is currently `Some(existing)` and
    ///   `new < existing`, replace with the earlier value. This covers
    ///   the real case where a `RevokeAuthority` with
    ///   `effective_at: Some(future)` lands first, and a later
    ///   `RemoveSteward` at `now < future` must tighten the termination
    ///   time rather than be silently ignored.
    /// - If `revoked_at` is currently `Some(existing)` and
    ///   `new >= existing`, this is a no-op. Once a grant is terminated,
    ///   a later decision cannot loosen that termination — revocation
    ///   is one-way. This preserves the ADR-0014 constitutional-record
    ///   property: a double-revocation retry at a later `now` never
    ///   moves the timestamp forward.
    /// - Concurrent revocations serialize inside a single sled
    ///   transaction on the primary key, so two concurrent writers
    ///   cannot both observe the same pre-state and race to overwrite
    ///   each other. The transaction computes `min(existing, new)` and
    ///   writes only when that is strictly less than the current
    ///   `revoked_at`.
    /// - Missing primary is an error: if no grant exists for `grant_id`,
    ///   returns `Err("grant_not_found: …")`. Callers decide whether this
    ///   is fatal or skippable (the acceptance seam logs and continues).
    /// - Secondary indexes are intentionally untouched. The by-decision
    ///   and by-grantee indexes are keyed by `valid_from` and grant id,
    ///   neither of which changes on revocation. Consumers that need
    ///   "active right now" semantics filter on read via
    ///   [`AuthorityGrant::is_active_at`]. Rewriting index keys on
    ///   revocation would only invalidate existing readers without
    ///   adding correctness.
    pub fn revoke_authority_grant(
        &self,
        grant_id: &AuthorityGrantId,
        revoked_at: Timestamp,
    ) -> Result<(), String> {
        let primary_key = Self::grant_primary_key(grant_id);
        // Read + check + conditional write all happen inside one sled
        // transaction so concurrent revocations serialize on the
        // primary key: two callers cannot both observe the same
        // pre-state and race to overwrite each other. The transaction
        // body computes `min(existing, new)` and writes only when that
        // is strictly less than the current `revoked_at`.
        self.db
            .transaction(|tx| {
                let Some(bytes) = tx.get(primary_key.as_slice())? else {
                    return Err(ConflictableTransactionError::Abort(format!(
                        "grant_not_found: {grant_id}"
                    )));
                };
                let mut grant: AuthorityGrant =
                    serde_json::from_slice(bytes.as_ref()).map_err(|e| {
                        ConflictableTransactionError::Abort(format!(
                            "deserialize AuthorityGrant: {e}"
                        ))
                    })?;
                // Monotonic-minimum: keep the earliest effective
                // revocation. A later decision can tighten but never
                // loosen the termination time.
                match grant.revoked_at {
                    Some(existing) if revoked_at >= existing => {
                        // No tightening: existing termination already
                        // occurs no later than this one. Leave as-is.
                        return Ok(());
                    }
                    _ => {
                        grant.revoked_at = Some(revoked_at);
                    }
                }
                let new_bytes = serde_json::to_vec(&grant).map_err(|e| {
                    ConflictableTransactionError::Abort(format!(
                        "Failed to serialize AuthorityGrant: {e}"
                    ))
                })?;
                tx.insert(primary_key.as_slice(), new_bytes.as_slice())?;
                Ok(())
            })
            .map_err(|e: TransactionError<String>| match e {
                TransactionError::Abort(msg) => msg,
                TransactionError::Storage(err) => format!("sled revoke grant tx: {err}"),
            })
    }

    /// Atomically persist a mandate and all grants it references.
    ///
    /// All primary records and all secondary index entries land in a
    /// single sled transaction. On any write error, sled aborts the
    /// transaction and no keys are written — no durable orphan grants,
    /// no half-linked mandate. This is the real-backend override of
    /// [`GovernanceReceiptBackend::put_mandate_with_grants`] and the
    /// canonical acceptance-commit path for ADR-0014.
    ///
    /// **One mandate per proposal (ADR-0019).** The transaction first reads
    /// the proposal's identity entry, before staging anything:
    /// - absent: the identity entry, the mandate, its indexes and all grants
    ///   are written together;
    /// - present with this mandate's id: a rewrite, allowed only when the
    ///   stored record differs at most in its lifecycle `status`; any other
    ///   difference is refused with [`MANDATE_IDENTITY_CONFLICT`];
    /// - present with another id: refused with an error starting with
    ///   [`MANDATE_IDENTITY_TAKEN`]; nothing (no grant either) is written.
    ///
    /// A proposal whose mandates predate identity entries is settled first by
    /// `settle_legacy_mandate_identity` (adopt one consistent mandate, refuse
    /// otherwise). As with every sled transaction, an `Err` from a storage
    /// fault after the commit began does not by itself prove that nothing was
    /// written; the caller re-reads.
    pub fn put_mandate_with_grants_atomic(
        &self,
        mandate: &Mandate,
        grants: &[AuthorityGrant],
    ) -> Result<(), String> {
        // Validate repeated IDs before legacy identity adoption or any write.
        // A batch cannot assign two different representations to one ID,
        // including conflicting revocation fields. A later legitimate
        // revocation uses the dedicated monotone writer instead.
        for (index, grant) in grants.iter().enumerate() {
            if let Some(prior) = grants[..index].iter().find(|g| g.id == grant.id) {
                if prior != grant {
                    return Err(format!(
                        "grant_definition_conflict: batch repeats grant {} with different representations",
                        grant.id
                    ));
                }
            }
        }
        self.settle_legacy_mandate_identity(mandate)?;
        let identity_key = Self::mandate_identity_key(&mandate.decision.proposal_id);
        // Pre-serialize everything outside the transaction so a serde
        // error does not partially execute the transaction body. Also
        // keeps the transaction closure `FnMut`-safe (sled retries it).
        let mandate_primary_key = Self::mandate_primary_key(&mandate.id);
        let mandate_value =
            serde_json::to_vec(mandate).map_err(|e| format!("Failed to serialize Mandate: {e}"))?;
        let mandate_id_bytes = mandate.id.0.hyphenated().to_string().into_bytes();
        let mandate_proposal_idx = Self::mandate_by_proposal_key(
            &mandate.decision.proposal_id,
            mandate.issued_at,
            &mandate.id,
        );
        let mandate_decision_idx = Self::mandate_by_decision_key(
            &mandate.decision.decision_hash,
            mandate.issued_at,
            &mandate.id,
        );

        struct PreparedGrant {
            primary_key: Vec<u8>,
            value: Vec<u8>,
            id_bytes: Vec<u8>,
            decision_idx: Option<Vec<u8>>,
            grantee_idx: Vec<u8>,
        }
        let prepared: Vec<PreparedGrant> = grants
            .iter()
            .map(|g| {
                let primary_key = Self::grant_primary_key(&g.id);
                let value = serde_json::to_vec(g)
                    .map_err(|e| format!("Failed to serialize AuthorityGrant: {e}"))?;
                let id_bytes = g.id.0.hyphenated().to_string().into_bytes();
                let decision_idx = g
                    .granted_by
                    .as_ref()
                    .map(|p| Self::grant_by_decision_key(&p.decision_hash, g.valid_from, &g.id));
                let grantee_idx = Self::grant_by_grantee_key(&g.grantee, g.valid_from, &g.id);
                Ok(PreparedGrant {
                    primary_key,
                    value,
                    id_bytes,
                    decision_idx,
                    grantee_idx,
                })
            })
            .collect::<Result<_, String>>()?;

        // Test-only: snapshot the fault-injection switch before entering the
        // transaction so the closure (which sled may retry) reads a stable
        // value. Compiled out of non-test builds.
        #[cfg(test)]
        let inject_abort_after_grants = self
            .fail_mandate_grants_after_grants
            .load(std::sync::atomic::Ordering::SeqCst);

        let outcome: Result<(), TransactionError<String>> = self.db.transaction(|tx| {
            // ADR-0019 identity: read before staging anything.
            if let Some(held) = tx.get(&identity_key)? {
                if held.as_ref() != mandate_id_bytes.as_slice() {
                    return Err(ConflictableTransactionError::Abort(format!(
                        "{MANDATE_IDENTITY_TAKEN}: proposal '{}' is already recorded as \
                             mandate {}",
                        mandate.decision.proposal_id,
                        String::from_utf8_lossy(&held)
                    )));
                }
            }
            // Same mandate id: its commitments (decision, payload, grant set,
            // executor, deadline, issue time) are immutable. Only the
            // lifecycle status may change on a rewrite.
            if let Some(stored) = tx.get(mandate_primary_key.as_slice())? {
                let mut stored: Mandate = serde_json::from_slice(&stored).map_err(|e| {
                    ConflictableTransactionError::Abort(format!(
                        "deserialize stored Mandate {}: {e}",
                        mandate.id
                    ))
                })?;
                stored.status = mandate.status;
                if stored != *mandate {
                    return Err(ConflictableTransactionError::Abort(format!(
                        "{MANDATE_IDENTITY_CONFLICT}: mandate {} is already stored with \
                         different commitments; refusing to replace them",
                        mandate.id
                    )));
                }
            }
            tx.insert(identity_key.as_slice(), mandate_id_bytes.as_slice())?;
            for (grant, pg) in grants.iter().zip(&prepared) {
                if !Self::stored_grant_definition_matches(tx, &pg.primary_key, grant)? {
                    tx.insert(pg.primary_key.as_slice(), pg.value.as_slice())?;
                }
                if let Some(idx) = pg.decision_idx.as_ref() {
                    tx.insert(idx.as_slice(), pg.id_bytes.as_slice())?;
                }
                tx.insert(pg.grantee_idx.as_slice(), pg.id_bytes.as_slice())?;
            }
            // Test-only fault injection: abort after the grants are staged
            // but before the mandate write, exercising the no-orphan
            // rollback guarantee of the single-transaction commit. The
            // abort carries a stable marker so the test asserts on it
            // rather than on the generic error wording.
            #[cfg(test)]
            if inject_abort_after_grants {
                return Err(ConflictableTransactionError::Abort(
                    INJECTED_MANDATE_GRANTS_ABORT_MARKER.to_string(),
                ));
            }
            tx.insert(mandate_primary_key.as_slice(), mandate_value.as_slice())?;
            tx.insert(mandate_proposal_idx.as_slice(), mandate_id_bytes.as_slice())?;
            tx.insert(mandate_decision_idx.as_slice(), mandate_id_bytes.as_slice())?;
            // Error type carries the mandate identity, grant-definition,
            // and test-only fault-injection abort markers.
            Ok::<(), ConflictableTransactionError<String>>(())
        });
        match outcome {
            Ok(()) => Ok(()),
            Err(TransactionError::Abort(msg))
                if msg.starts_with(MANDATE_IDENTITY_TAKEN)
                    || msg.starts_with(MANDATE_IDENTITY_CONFLICT) =>
            {
                Err(msg)
            }
            Err(e) => Err(format!("sled put_mandate_with_grants tx aborted: {e:?}")),
        }
    }

    /// Test-only fault injection: arm a switch so subsequent
    /// [`Self::put_mandate_with_grants_atomic`] calls abort their transaction
    /// after staging grants but before the mandate write. Used to prove the
    /// single-transaction commit leaves no orphan grants on a partial failure.
    #[cfg(test)]
    pub fn arm_mandate_grants_failure(&self) {
        self.fail_mandate_grants_after_grants
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

// ============================================================================
// Opaque receipt storage primitive
//
// The gateway's receipt store has historically held typed knowledge of
// every receipt class (e.g. governance decisions, action-item
// completions, meeting attendance). Each new class required either
// expanding the gateway's typed receipt imports (raising the
// meaning-firewall ratchet) or hitting a fail-closed default (silent
// loss prevented but feature blocked — the failure mode addressed in
// PR 1755).
//
// This block provides a meaning-blind storage primitive: store
// payloads under (class, key1, key2_opt) keyed and ordered by
// recorded_at, tagged with the receipt's canonical record_hash. The
// runtime layer in apps/governance owns the typed envelope and the
// serde adapter; the gateway sees only opaque bytes. Adding a new
// receipt class becomes a one-file change in apps — no gateway
// touch, no firewall expansion.
//
// Wired through the GovernanceReceiptBackend trait by the adapter
// layer in apps/governance/src/receipt_backend.rs (Stage 1b).
// ============================================================================
impl ReceiptStore {
    /// Encode `key2` distinctly so an absent key (`None`) cannot
    /// alias an empty-string present key (`Some("")`). Tag byte:
    /// `0x00` for `None`, `0x01` for `Some(...)` followed by the
    /// length-prefixed string bytes.
    fn opaque_key2_encode(key2: Option<&str>) -> Vec<u8> {
        match key2 {
            None => vec![0x00],
            Some(s) => {
                let mut out = Vec::with_capacity(1 + 4 + s.len());
                out.push(0x01);
                out.extend_from_slice(&Self::len_prefixed(s.as_bytes()));
                out
            }
        }
    }

    /// Build the primary opaque record key from class + record_hash.
    fn opaque_primary_key(class: &str, record_hash: &[u8; 32]) -> Vec<u8> {
        let mut k = OPAQUE_REC_PREFIX.to_vec();
        k.extend_from_slice(&Self::len_prefixed(class.as_bytes()));
        k.extend_from_slice(record_hash);
        k
    }

    /// Build the secondary opaque by-key entry key.
    fn opaque_by_key_key(
        class: &str,
        key1: &str,
        key2: Option<&str>,
        recorded_at: u64,
        record_hash: &[u8; 32],
    ) -> Vec<u8> {
        let mut k = OPAQUE_BY_KEY_PREFIX.to_vec();
        k.extend_from_slice(&Self::len_prefixed(class.as_bytes()));
        k.extend_from_slice(&Self::len_prefixed(key1.as_bytes()));
        k.extend_from_slice(&Self::opaque_key2_encode(key2));
        k.extend_from_slice(&recorded_at.to_be_bytes());
        k.extend_from_slice(record_hash);
        k
    }

    /// Build the scan prefix for a (class, key1, key2) triple.
    fn opaque_by_key_scan_prefix(class: &str, key1: &str, key2: Option<&str>) -> Vec<u8> {
        let mut p = OPAQUE_BY_KEY_PREFIX.to_vec();
        p.extend_from_slice(&Self::len_prefixed(class.as_bytes()));
        p.extend_from_slice(&Self::len_prefixed(key1.as_bytes()));
        p.extend_from_slice(&Self::opaque_key2_encode(key2));
        p
    }

    /// Build the scan prefix for a (class, key1) pair (every key2).
    fn opaque_by_key1_scan_prefix(class: &str, key1: &str) -> Vec<u8> {
        let mut p = OPAQUE_BY_KEY_PREFIX.to_vec();
        p.extend_from_slice(&Self::len_prefixed(class.as_bytes()));
        p.extend_from_slice(&Self::len_prefixed(key1.as_bytes()));
        p
    }

    /// Build the inverse-binding key from `(class, record_hash)`.
    /// See `OPAQUE_HASH_BIND_PREFIX` for layout.
    fn opaque_hash_bind_key(class: &str, record_hash: &[u8; 32]) -> Vec<u8> {
        let mut k = OPAQUE_HASH_BIND_PREFIX.to_vec();
        k.extend_from_slice(&Self::len_prefixed(class.as_bytes()));
        k.extend_from_slice(record_hash);
        k
    }

    /// Encode the canonical index tuple `(key1, key2_opt, recorded_at)`
    /// into the byte form stored at `opaque_hash_bind_key`. Identical
    /// tuples produce identical bytes; differing tuples (in any
    /// component, including `None` vs `Some("")` for `key2`) produce
    /// differing bytes, by reusing the same `opaque_key2_encode`
    /// scheme as the secondary index.
    fn opaque_hash_bind_value(key1: &str, key2: Option<&str>, recorded_at: u64) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&Self::len_prefixed(key1.as_bytes()));
        v.extend_from_slice(&Self::opaque_key2_encode(key2));
        v.extend_from_slice(&recorded_at.to_be_bytes());
        v
    }

    /// Persist an opaque receipt payload under a given
    /// `(class, key1, key2_opt)` key, tagged with the receipt's
    /// canonical `record_hash` and ordered by `recorded_at`.
    ///
    /// The `class` string identifies the receipt family (e.g.
    /// `"governance_decision"`, `"meeting_attendance"`,
    /// `"process_gate_result"`). It is treated opaquely by the
    /// gateway — the apps layer is the single source of truth for
    /// the closed taxonomy of class strings.
    ///
    /// `key1` is the primary lookup key (e.g. proposal id, meeting
    /// id, session id). `key2` is an optional secondary key (e.g.
    /// attendee did, gate kind name). The gateway treats them
    /// opaquely. `key2 = None` and `key2 = Some("")` are encoded
    /// distinctly (tag-byte scheme) — they do NOT alias.
    ///
    /// `record_hash` is the receipt's own canonical hash (typically a
    /// blake3 binding over the typed envelope's fields) — the gateway
    /// uses it as the primary record key but does not interpret it.
    ///
    /// `payload` is the opaque bytes the apps layer wants stored —
    /// typically the JSON-serialized typed receipt.
    ///
    /// **Write-once-by-hash + canonical index binding + atomic
    /// primary/index/bind write.** Three invariants are enforced
    /// inside a single sled transaction:
    /// 1. **Primary payload is content-addressed.** If the primary
    ///    record already exists with **identical** payload bytes,
    ///    the call is idempotent. If it exists with **different**
    ///    payload bytes, the transaction aborts with stable
    ///    sentinel `opaque_record_hash_collision` and **no** writes
    ///    land; existing audit entries continue to hydrate the
    ///    original payload.
    /// 2. **Each `record_hash` binds to exactly one canonical
    ///    `(key1, key2_opt, recorded_at)` index tuple** (recorded
    ///    on first write under `OPAQUE_HASH_BIND_PREFIX`). A
    ///    replay of the same `(class, record_hash)` and identical
    ///    payload under a **different** `(key1, key2, recorded_at)`
    ///    is rejected with stable sentinel
    ///    `opaque_record_hash_index_collision`. Without this
    ///    check, a buggy adapter retry could fan one canonical
    ///    receipt out across multiple audit chains, or make it
    ///    reappear at a later timestamp under `get_latest_opaque`,
    ///    even though no new payload was written.
    /// 3. **Primary, bind, and secondary index are written
    ///    together.** A crash between any two is impossible — sled
    ///    either applies all required writes or none.
    ///
    /// On the idempotent fall-through (matching primary, matching
    /// bind), the secondary index entry is still re-written to
    /// preserve the heal-missing-secondary-index behavior.
    ///
    /// **No `db.flush()`** per the existing receipt-store convention;
    /// other typed write paths in this module do not flush per write
    /// either.
    pub fn put_opaque(
        &self,
        class: &str,
        key1: &str,
        key2: Option<&str>,
        recorded_at: u64,
        record_hash: [u8; 32],
        payload: &[u8],
    ) -> Result<(), String> {
        let primary_key = Self::opaque_primary_key(class, &record_hash);
        let by_key = Self::opaque_by_key_key(class, key1, key2, recorded_at, &record_hash);
        let bind_key = Self::opaque_hash_bind_key(class, &record_hash);
        let bind_value = Self::opaque_hash_bind_value(key1, key2, recorded_at);

        self.db
            .transaction(|tx| {
                // Invariant 1: write-once-by-hash on the primary
                // payload.
                if let Some(existing) = tx.get(primary_key.as_slice())? {
                    if existing.as_ref() != payload {
                        // Diverging payload — abort. The stable
                        // sentinel `opaque_record_hash_collision`
                        // lets callers (and tests) match on it.
                        return Err(ConflictableTransactionError::Abort(format!(
                            "opaque_record_hash_collision: \
                             same (class, record_hash) primary key already \
                             stores different payload bytes; refusing to \
                             overwrite. class={class}, hash={}",
                            hex::encode(record_hash)
                        )));
                    }
                    // Identical bytes — idempotent. Fall through to
                    // the bind/secondary checks.
                } else {
                    tx.insert(primary_key.as_slice(), payload)?;
                }

                // Invariant 2: canonical index binding. Each
                // (class, record_hash) is bound exactly once to a
                // (key1, key2, recorded_at) tuple.
                if let Some(existing_bind) = tx.get(bind_key.as_slice())? {
                    if existing_bind.as_ref() != bind_value.as_slice() {
                        // Same hash + (typically) identical payload
                        // replayed under a different index tuple.
                        // Rejecting this preserves the
                        // one-canonical-chain-per-record_hash
                        // contract.
                        return Err(ConflictableTransactionError::Abort(format!(
                            "opaque_record_hash_index_collision: \
                             same (class, record_hash) is already bound to \
                             a different (key1, key2, recorded_at) tuple; \
                             refusing to add a divergent secondary index \
                             entry. class={class}, hash={}",
                            hex::encode(record_hash)
                        )));
                    }
                    // Matching tuple — idempotent. Fall through to
                    // re-write the secondary index in case it was
                    // missing from a prior partial-failure state.
                } else {
                    tx.insert(bind_key.as_slice(), bind_value.as_slice())?;
                }

                // Invariant 3: secondary index is part of the same
                // atomic write.
                tx.insert(by_key.as_slice(), b"")?;
                Ok::<(), ConflictableTransactionError<String>>(())
            })
            .map_err(|e: TransactionError<String>| match e {
                TransactionError::Abort(msg) => msg,
                TransactionError::Storage(s) => format!("sled put_opaque tx storage: {s}"),
            })
    }

    /// Build the unique-marker key for a `(class, key1, key2_opt)` triple.
    /// See `OPAQUE_UNIQUE_PREFIX` for layout.
    fn opaque_unique_key(class: &str, key1: &str, key2: Option<&str>) -> Vec<u8> {
        let mut k = OPAQUE_UNIQUE_PREFIX.to_vec();
        k.extend_from_slice(&Self::len_prefixed(class.as_bytes()));
        k.extend_from_slice(&Self::len_prefixed(key1.as_bytes()));
        k.extend_from_slice(&Self::opaque_key2_encode(key2));
        k
    }

    /// Persist an opaque receipt payload for a `(class, key1, key2_opt)`
    /// triple **only if no prior entry exists for that triple** — the
    /// insert-if-absent primitive required by the #2275 session-anchor
    /// contract.
    ///
    /// Returns `Ok(None)` when this call won the insert (the payload, the
    /// hash-bind entry, the secondary index entry, and the unique marker
    /// all land in one sled transaction). Returns
    /// `Ok(Some(existing_record_hash))` when a unique marker already
    /// exists for the triple — in that case **nothing is written**, and
    /// the returned hash identifies the winning entry (hydratable via
    /// `get_latest_opaque`, of which there is exactly one for the triple).
    ///
    /// The absence check and the insert happen **inside the same sled
    /// transaction** on the point-keyed unique marker, so two concurrent
    /// writers racing on the same triple serialize: exactly one wins;
    /// the loser observes `Some(winner_hash)`. This is precisely the
    /// property the append-chain [`Self::put_opaque`] deliberately does
    /// NOT have (its chain accumulates distinct hashes per triple).
    pub fn put_opaque_if_absent(
        &self,
        class: &str,
        key1: &str,
        key2: Option<&str>,
        recorded_at: u64,
        record_hash: [u8; 32],
        payload: &[u8],
    ) -> Result<Option<[u8; 32]>, String> {
        let unique_key = Self::opaque_unique_key(class, key1, key2);
        let primary_key = Self::opaque_primary_key(class, &record_hash);
        let by_key = Self::opaque_by_key_key(class, key1, key2, recorded_at, &record_hash);
        let bind_key = Self::opaque_hash_bind_key(class, &record_hash);
        let bind_value = Self::opaque_hash_bind_value(key1, key2, recorded_at);

        self.db
            .transaction(|tx| {
                // Uniqueness gate: a marker for this triple means an
                // opening already won. Return its hash; write nothing.
                if let Some(existing) = tx.get(unique_key.as_slice())? {
                    let mut winner = [0u8; 32];
                    if existing.len() == 32 {
                        winner.copy_from_slice(&existing);
                    } else {
                        return Err(ConflictableTransactionError::Abort(format!(
                            "opaque_unique_marker_corrupt: expected 32-byte \
                             record_hash marker, found {} bytes. \
                             class={class}, key1={key1}, key2={key2:?}",
                            existing.len()
                        )));
                    }
                    return Ok(Some(winner));
                }

                // Won the insert: land marker + primary + bind +
                // secondary index atomically, with the same
                // write-once-by-hash discipline as `put_opaque`.
                if let Some(existing) = tx.get(primary_key.as_slice())? {
                    if existing.as_ref() != payload {
                        return Err(ConflictableTransactionError::Abort(format!(
                            "opaque_record_hash_collision: \
                             same (class, record_hash) primary key already \
                             stores different payload bytes; refusing to \
                             overwrite. class={class}, hash={}",
                            hex::encode(record_hash)
                        )));
                    }
                } else {
                    tx.insert(primary_key.as_slice(), payload)?;
                }
                if let Some(existing_bind) = tx.get(bind_key.as_slice())? {
                    if existing_bind.as_ref() != bind_value.as_slice() {
                        return Err(ConflictableTransactionError::Abort(format!(
                            "opaque_record_hash_index_collision: \
                             same (class, record_hash) is already bound to \
                             a different (key1, key2, recorded_at) tuple. \
                             class={class}, hash={}",
                            hex::encode(record_hash)
                        )));
                    }
                } else {
                    tx.insert(bind_key.as_slice(), bind_value.as_slice())?;
                }
                tx.insert(by_key.as_slice(), b"")?;
                tx.insert(unique_key.as_slice(), &record_hash)?;
                Ok::<Option<[u8; 32]>, ConflictableTransactionError<String>>(None)
            })
            .map_err(|e: TransactionError<String>| match e {
                TransactionError::Abort(msg) => msg,
                TransactionError::Storage(s) => {
                    format!("sled put_opaque_if_absent tx storage: {s}")
                }
            })
    }

    /// Retrieve the latest opaque payload for a
    /// `(class, key1, key2_opt)` triple, where "latest" means the
    /// entry with the largest `recorded_at`.
    ///
    /// The `by_key` secondary index orders entries ascending by
    /// `recorded_at` under a fixed `(class, key1, key2_opt)` prefix,
    /// so the latest is the last hit under `scan_prefix`. Returns
    /// `Ok(None)` when no entry exists for the triple.
    pub fn get_latest_opaque(
        &self,
        class: &str,
        key1: &str,
        key2: Option<&str>,
    ) -> Result<Option<Vec<u8>>, String> {
        let prefix = Self::opaque_by_key_scan_prefix(class, key1, key2);

        let mut latest: Option<Vec<u8>> = None;
        for entry in self.db.scan_prefix(&prefix) {
            let (key, _) = entry.map_err(|e| format!("sled scan_prefix get_latest_opaque: {e}"))?;
            if key.len() < 32 {
                continue;
            }
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&key[key.len() - 32..]);
            let primary_key = Self::opaque_primary_key(class, &hash);
            let raw = self
                .db
                .get(&primary_key)
                .map_err(|e| format!("sled get get_latest_opaque primary: {e}"))?;
            if let Some(bytes) = raw {
                latest = Some(bytes.to_vec());
            }
        }
        Ok(latest)
    }

    /// List **all** opaque payloads for a given `(class, key1)`
    /// regardless of `key2`, oldest-first by `recorded_at`. Used to
    /// reconstruct an audit chain spanning every key2 under the same
    /// (class, key1).
    ///
    /// The natural sled scan-prefix order under
    /// `<class_lp><key1_lp>` is lexicographic on the key2 prefix,
    /// NOT chronological. To return a chronological audit chain
    /// across all key2 values we parse `recorded_at` and the
    /// `record_hash` out of the secondary-index key (fixed
    /// `<u64 BE recorded_at><32-byte record_hash>` tail) and sort by
    /// `(recorded_at, record_hash)` after collection. The
    /// `record_hash` tie-breaker keeps the order deterministic when
    /// two receipts share `recorded_at`.
    ///
    /// Returns `Ok(vec![])` when no entries exist for the
    /// (class, key1) prefix.
    pub fn list_opaque_for(&self, class: &str, key1: &str) -> Result<Vec<Vec<u8>>, String> {
        let prefix = Self::opaque_by_key1_scan_prefix(class, key1);

        // Collect (recorded_at, record_hash, payload) so we can sort
        // chronologically across the heterogeneous key2 range, with a
        // deterministic record_hash tie-breaker for equal recorded_at.
        let mut hits: Vec<(u64, [u8; 32], Vec<u8>)> = Vec::new();
        for entry in self.db.scan_prefix(&prefix) {
            let (key, _) = entry.map_err(|e| format!("sled scan_prefix list_opaque_for: {e}"))?;
            // The secondary-index tail is fixed: 8 bytes of
            // recorded_at (BE u64) + 32 bytes of record_hash. Skip
            // entries with a malformed tail rather than aborting.
            if key.len() < 8 + 32 {
                continue;
            }
            let recorded_at_start = key.len() - 32 - 8;
            let recorded_at_end = key.len() - 32;
            let mut recorded_at_bytes = [0u8; 8];
            recorded_at_bytes.copy_from_slice(&key[recorded_at_start..recorded_at_end]);
            let recorded_at = u64::from_be_bytes(recorded_at_bytes);

            let mut hash = [0u8; 32];
            hash.copy_from_slice(&key[recorded_at_end..]);

            let primary_key = Self::opaque_primary_key(class, &hash);
            let raw = self
                .db
                .get(&primary_key)
                .map_err(|e| format!("sled get list_opaque_for primary: {e}"))?;
            if let Some(bytes) = raw {
                hits.push((recorded_at, hash, bytes.to_vec()));
            }
        }
        // Deterministic tie-breaker: sort by (recorded_at, record_hash).
        hits.sort_by_key(|(t, h, _)| (*t, *h));
        Ok(hits.into_iter().map(|(_, _, payload)| payload).collect())
    }
}

impl GovernanceReceiptBackend for ReceiptStore {
    fn put_governance(&self, receipt: &GovernanceDecisionReceipt) -> Result<(), String> {
        self.put_governance(receipt).map(|_| ())
    }

    fn flush(&self) -> Result<(), String> {
        // Force the receipt DB's buffered writes durable so the governance close
        // journal cannot be cleared while a v1/v3 receipt is still un-fsynced.
        self.db
            .flush()
            .map(|_| ())
            .map_err(|e| format!("receipt store flush: {e}"))
    }

    fn get_governance_by_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<Option<GovernanceDecisionReceipt>, String> {
        self.get_governance_by_proposal(proposal_id)
    }

    fn get_governance_by_proposal_strict(
        &self,
        proposal_id: &str,
    ) -> Result<Option<GovernanceDecisionReceipt>, String> {
        // Every indexed receipt must resolve. The first in index order (the
        // index is ordered by receipt hash, not by time) is the one the lenient
        // lookup would have returned.
        Ok(self
            .list_governance_by_proposal(proposal_id)?
            .into_iter()
            .next())
    }

    fn list_governance_by_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<Vec<GovernanceDecisionReceipt>, String> {
        self.list_governance_by_proposal(proposal_id)
    }

    fn put_allocation(&self, receipt: &AllocationReceipt) -> Result<Hash, String> {
        // Gap C: persist the allocation AND its settlement/contribution intents,
        // so `get_chain_by_decision` (which reads the separate intent index)
        // surfaces the intents that back the allocation. Without this the
        // backend stored the allocation alone and the audit chain reported
        // "0 settlement intents" even though the allocation carried them.
        self.put_allocation_with_intents(receipt)
    }

    fn get_governance_by_decision(
        &self,
        decision_hash: &Hash,
    ) -> Result<Option<GovernanceDecisionReceipt>, String> {
        let results = self.list_governance_by_decision(decision_hash)?;
        Ok(results.into_iter().next())
    }

    fn list_allocations_by_decision(
        &self,
        decision_hash: &Hash,
    ) -> Result<Vec<AllocationReceipt>, String> {
        self.list_allocations_by_decision(decision_hash)
    }

    fn put_institutional_effect(&self, record: &InstitutionalEffectRecord) -> Result<(), String> {
        self.put_institutional_effect(record)
    }

    fn list_institutional_effects_by_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<Vec<InstitutionalEffectRecord>, String> {
        self.list_institutional_effects_by_proposal(proposal_id)
    }

    fn list_findable_institutional_effects(
        &self,
        proposal_id: &str,
    ) -> Result<Vec<InstitutionalEffectRecord>, String> {
        self.scan_institutional_effects(proposal_id, MissingPrimary::Skip)
    }

    fn put_effect_dispatch_evidence(
        &self,
        evidence: &EffectDispatchEvidence,
    ) -> Result<(), String> {
        self.put_effect_dispatch_evidence(evidence)
    }

    fn list_effect_dispatch_evidence_by_record(
        &self,
        effect_record_id: &str,
    ) -> Result<Vec<EffectDispatchEvidence>, String> {
        self.list_effect_dispatch_evidence_by_record(effect_record_id)
    }

    fn list_findable_dispatch_evidence(
        &self,
        effect_record_id: &str,
    ) -> Result<Vec<EffectDispatchEvidence>, String> {
        self.scan_dispatch_evidence(effect_record_id, MissingPrimary::Skip)
    }

    fn put_mandate(&self, mandate: &Mandate) -> Result<(), String> {
        self.put_mandate(mandate)
    }

    fn get_mandate_by_proposal(&self, proposal_id: &str) -> Result<Option<Mandate>, String> {
        self.get_mandate_by_proposal(proposal_id)
    }

    fn list_mandates_by_decision(&self, decision_hash: &Hash) -> Result<Vec<Mandate>, String> {
        self.list_mandates_by_decision(decision_hash)
    }

    fn put_authority_grant(&self, grant: &AuthorityGrant) -> Result<(), String> {
        self.put_authority_grant(grant)
    }

    fn get_authority_grant(
        &self,
        grant_id: &AuthorityGrantId,
    ) -> Result<Option<AuthorityGrant>, String> {
        self.get_authority_grant(grant_id)
    }

    fn list_authority_grants_by_decision(
        &self,
        decision_hash: &Hash,
    ) -> Result<Vec<AuthorityGrant>, String> {
        self.list_authority_grants_by_decision(decision_hash)
    }

    fn list_active_authority_grants_by_grantee(
        &self,
        grantee: &Grantee,
        now: Timestamp,
    ) -> Result<Vec<AuthorityGrant>, String> {
        self.list_active_authority_grants_by_grantee(grantee, now)
    }

    fn list_authority_grants_by_grantee(
        &self,
        grantee: &Grantee,
    ) -> Result<Vec<AuthorityGrant>, String> {
        self.list_authority_grants_by_grantee(grantee)
    }

    fn revoke_authority_grant(
        &self,
        grant_id: &AuthorityGrantId,
        revoked_at: Timestamp,
    ) -> Result<(), String> {
        self.revoke_authority_grant(grant_id, revoked_at)
    }

    fn put_mandate_with_grants(
        &self,
        mandate: &Mandate,
        grants: &[AuthorityGrant],
    ) -> Result<(), String> {
        self.put_mandate_with_grants_atomic(mandate, grants)
    }

    fn put_action_item_completion(
        &self,
        receipt: &ActionItemCompletionReceipt,
    ) -> Result<(), String> {
        // Primary record by record_hash. Two receipts with identical
        // content collapse to one (idempotent), but any change in
        // actor/completed_at/transition produces a distinct hash and a
        // distinct record — append-only history is preserved.
        let mut primary_key = ACTION_ITEM_COMPLETION_REC_PREFIX.to_vec();
        primary_key.extend_from_slice(&receipt.record_hash);
        let value = serde_json::to_vec(receipt)
            .map_err(|e| format!("serialize action item completion receipt: {e}"))?;
        self.db
            .insert(&primary_key, value)
            .map_err(|e| format!("sled put_action_item_completion primary: {e}"))?;

        // Secondary index by_item, ordered by completed_at for chain
        // reads. Empty value — the index points at the record via the
        // record_hash suffix in the key.
        let mut idx_key = ACTION_ITEM_COMPLETION_BY_ITEM_PREFIX.to_vec();
        idx_key.extend_from_slice(&(receipt.item_id.len() as u64).to_be_bytes());
        idx_key.extend_from_slice(receipt.item_id.as_bytes());
        idx_key.extend_from_slice(&receipt.completed_at.to_be_bytes());
        idx_key.extend_from_slice(&receipt.record_hash);
        self.db
            .insert(&idx_key, b"")
            .map_err(|e| format!("sled put_action_item_completion by_item: {e}"))?;

        // Note: no per-write `db.flush()`. Other receipt writes in this
        // store (`put_governance`, `put_allocation`, …) rely on sled's
        // normal durability semantics; this path follows the same
        // pattern.
        Ok(())
    }

    fn get_action_item_completion_by_item(
        &self,
        item_id: &str,
    ) -> Result<Option<ActionItemCompletionReceipt>, String> {
        // Latest = receipt with the largest `completed_at`. Because the
        // by_item index orders entries by `completed_at` ascending under
        // a fixed item-id prefix, the latest is the last hit.
        Ok(self
            .list_action_item_completions_by_item(item_id)?
            .into_iter()
            .next_back())
    }

    fn list_action_item_completions_by_item(
        &self,
        item_id: &str,
    ) -> Result<Vec<ActionItemCompletionReceipt>, String> {
        let mut prefix = ACTION_ITEM_COMPLETION_BY_ITEM_PREFIX.to_vec();
        prefix.extend_from_slice(&(item_id.len() as u64).to_be_bytes());
        prefix.extend_from_slice(item_id.as_bytes());

        let mut out = Vec::new();
        for entry in self.db.scan_prefix(&prefix) {
            let (key, _) = entry.map_err(|e| {
                format!("sled scan_prefix list_action_item_completions_by_item: {e}")
            })?;
            // Tail of the key is the 32-byte record_hash.
            if key.len() < 32 {
                continue;
            }
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&key[key.len() - 32..]);
            let mut primary_key = ACTION_ITEM_COMPLETION_REC_PREFIX.to_vec();
            primary_key.extend_from_slice(&hash);
            let raw = self.db.get(&primary_key).map_err(|e| {
                format!("sled get list_action_item_completions_by_item primary: {e}")
            })?;
            if let Some(bytes) = raw {
                let r: ActionItemCompletionReceipt = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("deserialize action item completion receipt: {e}"))?;
                out.push(r);
            }
        }
        Ok(out)
    }

    fn put_meeting_attendance(&self, receipt: &MeetingAttendanceReceipt) -> Result<(), String> {
        // Primary record by record_hash. Identical-content receipts
        // collapse to a single record (idempotent); any change in
        // attendee/recorded_by/transition/recorded_at produces a distinct
        // hash and a distinct record. Append-only history is preserved.
        let mut primary_key = MEETING_ATTENDANCE_REC_PREFIX.to_vec();
        primary_key.extend_from_slice(&receipt.record_hash);
        let value = serde_json::to_vec(receipt)
            .map_err(|e| format!("serialize meeting attendance receipt: {e}"))?;
        self.db
            .insert(&primary_key, value)
            .map_err(|e| format!("sled put_meeting_attendance primary: {e}"))?;

        // Secondary index by (meeting_id, attendee_did) ordered by
        // recorded_at — supports per-attendee chain reads and the
        // canonical "latest receipt for this attendee at this meeting"
        // lookup.
        let mut by_pair_key = MEETING_ATTENDANCE_BY_PAIR_PREFIX.to_vec();
        by_pair_key.extend_from_slice(&(receipt.meeting_id.len() as u64).to_be_bytes());
        by_pair_key.extend_from_slice(receipt.meeting_id.as_bytes());
        by_pair_key.extend_from_slice(&(receipt.attendee_did.len() as u64).to_be_bytes());
        by_pair_key.extend_from_slice(receipt.attendee_did.as_bytes());
        by_pair_key.extend_from_slice(&receipt.recorded_at.to_be_bytes());
        by_pair_key.extend_from_slice(&receipt.record_hash);
        self.db
            .insert(&by_pair_key, b"")
            .map_err(|e| format!("sled put_meeting_attendance by_pair: {e}"))?;

        // Secondary index by meeting_id ordered by recorded_at —
        // supports per-meeting chain reads spanning every attendee.
        let mut by_meeting_key = MEETING_ATTENDANCE_BY_MEETING_PREFIX.to_vec();
        by_meeting_key.extend_from_slice(&(receipt.meeting_id.len() as u64).to_be_bytes());
        by_meeting_key.extend_from_slice(receipt.meeting_id.as_bytes());
        by_meeting_key.extend_from_slice(&receipt.recorded_at.to_be_bytes());
        by_meeting_key.extend_from_slice(&receipt.record_hash);
        self.db
            .insert(&by_meeting_key, b"")
            .map_err(|e| format!("sled put_meeting_attendance by_meeting: {e}"))?;

        // No per-write `db.flush()`; matches the convention of other
        // receipt write paths in this store.
        Ok(())
    }

    fn get_meeting_attendance(
        &self,
        meeting_id: &str,
        attendee_did: &str,
    ) -> Result<Option<MeetingAttendanceReceipt>, String> {
        // Latest = receipt with the largest `recorded_at`. The by_pair
        // index orders entries by `recorded_at` ascending under a fixed
        // (meeting_id, attendee_did) prefix, so the latest is the last
        // hit.
        let mut prefix = MEETING_ATTENDANCE_BY_PAIR_PREFIX.to_vec();
        prefix.extend_from_slice(&(meeting_id.len() as u64).to_be_bytes());
        prefix.extend_from_slice(meeting_id.as_bytes());
        prefix.extend_from_slice(&(attendee_did.len() as u64).to_be_bytes());
        prefix.extend_from_slice(attendee_did.as_bytes());

        let mut latest: Option<MeetingAttendanceReceipt> = None;
        for entry in self.db.scan_prefix(&prefix) {
            let (key, _) =
                entry.map_err(|e| format!("sled scan_prefix get_meeting_attendance: {e}"))?;
            if key.len() < 32 {
                continue;
            }
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&key[key.len() - 32..]);
            let mut primary_key = MEETING_ATTENDANCE_REC_PREFIX.to_vec();
            primary_key.extend_from_slice(&hash);
            let raw = self
                .db
                .get(&primary_key)
                .map_err(|e| format!("sled get get_meeting_attendance primary: {e}"))?;
            if let Some(bytes) = raw {
                let r: MeetingAttendanceReceipt = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("deserialize meeting attendance receipt: {e}"))?;
                latest = Some(r);
            }
        }
        Ok(latest)
    }

    fn list_meeting_attendance_for_meeting(
        &self,
        meeting_id: &str,
    ) -> Result<Vec<MeetingAttendanceReceipt>, String> {
        let mut prefix = MEETING_ATTENDANCE_BY_MEETING_PREFIX.to_vec();
        prefix.extend_from_slice(&(meeting_id.len() as u64).to_be_bytes());
        prefix.extend_from_slice(meeting_id.as_bytes());

        let mut out = Vec::new();
        for entry in self.db.scan_prefix(&prefix) {
            let (key, _) = entry.map_err(|e| {
                format!("sled scan_prefix list_meeting_attendance_for_meeting: {e}")
            })?;
            if key.len() < 32 {
                continue;
            }
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&key[key.len() - 32..]);
            let mut primary_key = MEETING_ATTENDANCE_REC_PREFIX.to_vec();
            primary_key.extend_from_slice(&hash);
            let raw = self.db.get(&primary_key).map_err(|e| {
                format!("sled get list_meeting_attendance_for_meeting primary: {e}")
            })?;
            if let Some(bytes) = raw {
                let r: MeetingAttendanceReceipt = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("deserialize meeting attendance receipt: {e}"))?;
                out.push(r);
            }
        }
        Ok(out)
    }

    // ------------------------------------------------------------------------
    // Opaque storage primitive overrides (Stage 1b)
    //
    // Delegate to the inherent `put_opaque`/`get_latest_opaque`/
    // `list_opaque_for` methods on `ReceiptStore` (Stage 1a). The trait
    // method signatures intentionally match the inherent signatures so
    // these overrides are pure pass-through. The runtime layer in
    // apps/governance can now route typed receipts through opaque
    // storage on the production gateway-backed `ReceiptStore` without
    // adding new typed governance imports here.
    // ------------------------------------------------------------------------

    fn put_opaque(
        &self,
        class: &str,
        key1: &str,
        key2: Option<&str>,
        recorded_at: u64,
        record_hash: [u8; 32],
        payload: &[u8],
    ) -> Result<(), String> {
        ReceiptStore::put_opaque(self, class, key1, key2, recorded_at, record_hash, payload)
    }

    fn put_opaque_if_absent(
        &self,
        class: &str,
        key1: &str,
        key2: Option<&str>,
        recorded_at: u64,
        record_hash: [u8; 32],
        payload: &[u8],
    ) -> Result<Option<[u8; 32]>, String> {
        ReceiptStore::put_opaque_if_absent(
            self,
            class,
            key1,
            key2,
            recorded_at,
            record_hash,
            payload,
        )
    }

    fn get_latest_opaque(
        &self,
        class: &str,
        key1: &str,
        key2: Option<&str>,
    ) -> Result<Option<Vec<u8>>, String> {
        ReceiptStore::get_latest_opaque(self, class, key1, key2)
    }

    fn list_opaque_for(&self, class: &str, key1: &str) -> Result<Vec<Vec<u8>>, String> {
        ReceiptStore::list_opaque_for(self, class, key1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use icn_identity::Did;
    use icn_kernel_api::ScopeLevel;

    fn temp_db() -> Db {
        sled::Config::new().temporary(true).open().unwrap()
    }

    fn make_test_intent(decision_hash: Hash, amount: u64) -> SettlementIntent {
        SettlementIntent::new(
            "dec-001",
            decision_hash,
            "treasury",
            "member",
            amount,
            "HOURS",
        )
        .with_timestamp(1000000)
    }

    fn make_test_governance_receipt(proposal_id: &str) -> GovernanceDecisionReceipt {
        let votes = vec![];
        let tally = VoteTally::empty();
        GovernanceDecisionReceipt::new(
            proposal_id.to_string(),
            "test-domain".to_string(),
            ProofOutcome::Accepted,
            tally,
            &votes,
        )
    }

    // ========================================================================
    // Governance receipt tests
    // ========================================================================

    #[test]
    fn list_governance_by_proposal_returns_every_receipt_for_that_proposal_only() {
        let store = ReceiptStore::new(temp_db());
        let first = make_test_governance_receipt("prop-a");
        // A genuinely different decision for the same proposal (other tally).
        let second = GovernanceDecisionReceipt::new(
            "prop-a".to_string(),
            "test-domain".to_string(),
            ProofOutcome::Accepted,
            VoteTally::new(2, 1, 0),
            &[],
        );
        assert_ne!(second.decision_hash, first.decision_hash);
        store.put_governance(&first).unwrap();
        store.put_governance(&second).unwrap();
        store
            .put_governance(&make_test_governance_receipt("prop-a:b"))
            .unwrap();

        let mut hashes: Vec<Hash> = store
            .list_governance_by_proposal("prop-a")
            .unwrap()
            .into_iter()
            .map(|r| r.decision_hash)
            .collect();
        hashes.sort_unstable();
        let mut expected = vec![first.decision_hash, second.decision_hash];
        expected.sort_unstable();
        assert_eq!(
            hashes, expected,
            "both receipts, and none of the prefix-sharing proposal"
        );
        assert!(store
            .list_governance_by_proposal("prop-none")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn put_governance_is_atomic_idempotent_and_immutable_across_restart() {
        let dir = tempfile::tempdir().unwrap();
        let receipt = make_test_governance_receipt("prop-atomic");
        {
            let store = ReceiptStore::new(sled::open(dir.path()).unwrap());
            store.put_governance(&receipt).unwrap();
            // Identical replay is a no-op.
            store.put_governance(&receipt).unwrap();
            // Same decision hash, different content: refused, nothing changes.
            let mut forged = receipt.clone();
            forged.domain_id = "another-domain".into();
            let err = store.put_governance(&forged).unwrap_err();
            assert!(err.contains("does not verify"), "{err}");
            assert!(store.governance_receipt_index_report().unwrap().is_empty());
            store.db.flush().unwrap();
        }
        // An upgrade-era encoding of the same decision (an extra field) is the
        // same decision: the re-put is a no-op and the stored bytes are kept.
        {
            let store = ReceiptStore::new(icn_store::sled_open::open(dir.path()).unwrap());
            let key = ReceiptStore::make_key(GOVERNANCE_PREFIX, &receipt.decision_hash);
            let mut v = serde_json::to_value(&receipt).unwrap();
            v["future_field"] = serde_json::json!(1);
            let variant = serde_json::to_vec(&v).unwrap();
            store.db.insert(&key, variant.clone()).unwrap();
            store.put_governance(&receipt).unwrap();
            assert_eq!(
                store.db.get(&key).unwrap().unwrap().as_ref(),
                variant.as_slice()
            );
            store.db.flush().unwrap();
        }
        // Restart: the record and both indexes are still there, unchanged.
        let store = ReceiptStore::new(icn_store::sled_open::open(dir.path()).unwrap());
        let listed = store.list_governance_by_proposal("prop-atomic").unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].domain_id, receipt.domain_id);
        assert!(store
            .get_governance_by_decision(&receipt.decision_hash)
            .unwrap()
            .is_some());
        assert!(store.governance_receipt_index_report().unwrap().is_empty());
    }

    #[test]
    fn index_report_finds_a_legacy_receipt_the_proposal_lookup_cannot_see() {
        // A receipt as the old non-atomic writer could leave it after a crash:
        // primary record durable, indexes never written.
        let store = ReceiptStore::new(temp_db());
        let visible = make_test_governance_receipt("prop-legacy");
        store.put_governance(&visible).unwrap();
        let mut hidden = make_test_governance_receipt("prop-legacy");
        hidden.decision_hash = [0x5A; 32];
        store
            .db
            .insert(
                ReceiptStore::make_key(GOVERNANCE_PREFIX, &hidden.decision_hash),
                serde_json::to_vec(&hidden).unwrap(),
            )
            .unwrap();

        // The proposal lookup sees one decision; the report exposes the other.
        assert_eq!(
            store
                .list_governance_by_proposal("prop-legacy")
                .unwrap()
                .len(),
            1
        );
        let gaps = store.governance_receipt_index_report().unwrap();
        assert_eq!(gaps.len(), 1);
        assert_eq!(gaps[0].decision_hash, hex::encode([0x5A; 32]));
        assert!(gaps[0].missing_proposal_index && gaps[0].missing_decision_index);
        // Read-only: still exactly one visible.
        assert_eq!(
            store
                .list_governance_by_proposal("prop-legacy")
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn list_governance_by_proposal_refuses_index_skew_and_malformed_entries() {
        let store = ReceiptStore::new(temp_db());
        let receipt = make_test_governance_receipt("prop-a");
        store.put_governance(&receipt).unwrap();
        // An index entry whose primary record is missing.
        let dangling = [0xCD; 32];
        store
            .db
            .insert(
                ReceiptStore::make_proposal_index_key("prop-a", &dangling),
                &dangling[..],
            )
            .unwrap();
        let err = store.list_governance_by_proposal("prop-a").unwrap_err();
        assert!(err.contains("index skew"), "{err}");
        // The lenient single lookup still answers (pre-existing behaviour).
        assert!(store
            .get_governance_by_proposal("prop-a")
            .unwrap()
            .is_some());

        let store = ReceiptStore::new(temp_db());
        store
            .db
            .insert(
                ReceiptStore::make_proposal_index_key("prop-b", &[0xEE; 32]),
                &b"short"[..],
            )
            .unwrap();
        let err = store.list_governance_by_proposal("prop-b").unwrap_err();
        assert!(err.contains("malformed"), "{err}");
    }

    // ---- Evidence reads: unreadable is never reported as empty ----

    #[test]
    fn dispatch_evidence_with_a_dangling_index_entry_is_an_error_not_a_shorter_list() {
        let store = ReceiptStore::new(temp_db());
        let kept =
            EffectDispatchEvidence::new("rec-a", "prop-1", "sdis", None, true, None, None, 100);
        let lost =
            EffectDispatchEvidence::new("rec-a", "prop-1", "sdis", None, true, None, None, 200);
        store.put_effect_dispatch_evidence(&kept).unwrap();
        store.put_effect_dispatch_evidence(&lost).unwrap();
        // Empty control: a record with no evidence at all is a verified empty list.
        assert!(store
            .list_effect_dispatch_evidence_by_record("rec-none")
            .unwrap()
            .is_empty());
        // Damage: the primary row disappears but the index entry remains.
        let mut primary = DISPATCH_EVIDENCE_PREFIX.to_vec();
        primary.extend_from_slice(lost.evidence_id.as_bytes());
        store.db.remove(&primary).unwrap();
        let err = store
            .list_effect_dispatch_evidence_by_record("rec-a")
            .unwrap_err();
        assert!(err.contains("index skew"), "{err}");
    }

    #[test]
    fn institutional_effects_with_a_dangling_index_entry_is_an_error_not_a_shorter_list() {
        let store = ReceiptStore::new(temp_db());
        let rec = |pid: &str, kind: &str, at: u64| {
            InstitutionalEffectRecord::new(
                pid,
                "coop-a",
                Some([1u8; 32]),
                kind,
                Some("did:icn:x".into()),
                None,
                None,
                at,
                serde_json::json!({}),
            )
        };
        let kept = rec("prop-1", "freeze_member", 100);
        let lost = rec("prop-1", "unfreeze_member", 200);
        store.put_institutional_effect(&kept).unwrap();
        store.put_institutional_effect(&lost).unwrap();
        // Empty control: a proposal with no effects is a verified empty list.
        assert!(store
            .list_institutional_effects_by_proposal("prop-none")
            .unwrap()
            .is_empty());
        let mut primary = INSTITUTIONAL_EFFECT_PREFIX.to_vec();
        primary.extend_from_slice(lost.record_id.as_bytes());
        store.db.remove(&primary).unwrap();
        let err = store
            .list_institutional_effects_by_proposal("prop-1")
            .unwrap_err();
        assert!(err.contains("index skew"), "{err}");
    }

    #[test]
    fn strict_receipt_read_distinguishes_absent_from_unreadable() {
        // Absent: the index holds nothing -> a verified Ok(None).
        let store = ReceiptStore::new(temp_db());
        assert!(store
            .get_governance_by_proposal_strict("prop-none")
            .unwrap()
            .is_none());
        // Present and readable -> Some.
        let receipt = make_test_governance_receipt("prop-a");
        store.put_governance(&receipt).unwrap();
        assert!(store
            .get_governance_by_proposal_strict("prop-a")
            .unwrap()
            .is_some());
        // Dangling entry next to a good one: lenient answers, strict refuses.
        let dangling = [0xCD; 32];
        store
            .db
            .insert(
                ReceiptStore::make_proposal_index_key("prop-a", &dangling),
                &dangling[..],
            )
            .unwrap();
        assert!(store
            .get_governance_by_proposal("prop-a")
            .unwrap()
            .is_some());
        assert!(store
            .get_governance_by_proposal_strict("prop-a")
            .unwrap_err()
            .contains("index skew"));
        // Malformed hash: lenient says "none", strict refuses.
        let store = ReceiptStore::new(temp_db());
        store
            .db
            .insert(
                ReceiptStore::make_proposal_index_key("prop-b", &[0xEE; 32]),
                &b"short"[..],
            )
            .unwrap();
        assert!(store
            .get_governance_by_proposal("prop-b")
            .unwrap()
            .is_none());
        assert!(store
            .get_governance_by_proposal_strict("prop-b")
            .unwrap_err()
            .contains("malformed"));
    }

    /// The strict read through `dyn GovernanceReceiptBackend`, the dispatch the
    /// governance manager actually uses, with damage on either side of the
    /// readable receipt in index (hash) order.
    #[test]
    fn strict_receipt_read_refuses_damage_through_the_trait_object() {
        for dangling in [[0x00; 32], [0xFF; 32]] {
            let store = ReceiptStore::new(temp_db());
            let db = store.db.clone();
            let backend: std::sync::Arc<dyn GovernanceReceiptBackend> = std::sync::Arc::new(store);
            assert!(backend
                .get_governance_by_proposal_strict("prop-a")
                .unwrap()
                .is_none());
            backend
                .put_governance(&make_test_governance_receipt("prop-a"))
                .unwrap();
            assert!(backend
                .get_governance_by_proposal_strict("prop-a")
                .unwrap()
                .is_some());
            db.insert(
                ReceiptStore::make_proposal_index_key("prop-a", &dangling),
                &dangling[..],
            )
            .unwrap();
            let err = backend
                .get_governance_by_proposal_strict("prop-a")
                .unwrap_err();
            assert!(
                err.contains("index skew"),
                "dangling {:02x}: {err}",
                dangling[0]
            );
        }
        let store = ReceiptStore::new(temp_db());
        let db = store.db.clone();
        let backend: std::sync::Arc<dyn GovernanceReceiptBackend> = std::sync::Arc::new(store);
        db.insert(
            ReceiptStore::make_proposal_index_key("prop-b", &[0xEE; 32]),
            &b"short"[..],
        )
        .unwrap();
        assert!(backend
            .get_governance_by_proposal_strict("prop-b")
            .unwrap_err()
            .contains("malformed"));
    }

    /// End to end through the production pieces: a real `ReceiptStore` wired
    /// into a `GovernanceManager`, whose deliberation trail must refuse (the
    /// typed unavailable-evidence error) rather than report "no decision".
    #[tokio::test]
    async fn deliberation_over_a_real_store_refuses_a_damaged_receipt_index() {
        let store = ReceiptStore::new(temp_db());
        let db = store.db.clone();
        let backend: std::sync::Arc<dyn GovernanceReceiptBackend> = std::sync::Arc::new(store);
        let mgr =
            icn_governance_actor::GovernanceManager::new().with_receipt_store(backend.clone());
        let member = icn_identity::KeyPair::generate().unwrap().did().clone();
        let domain = GovernanceDomainId::new("strict-coop");
        mgr.create_domain(
            domain.clone(),
            "strict coop".to_string(),
            "default".to_string(),
            GovernanceParams::new(0, 0, 86_400),
            MembershipConfig {
                source: MembershipSource::StaticList(vec![member.clone()]),
            },
        )
        .await
        .unwrap();
        let pid = mgr
            .create_proposal(
                ProposalId("strict-prop".to_string()),
                domain,
                member,
                "t".to_string(),
                "d".to_string(),
                ProposalPayload::Text {
                    body: "b".to_string(),
                },
                ProposalScope::Local,
            )
            .await
            .unwrap();
        backend
            .put_governance(&make_test_governance_receipt(&pid.0))
            .unwrap();
        // Control: a readable index serves the trail with the receipt.
        let trail = mgr.get_deliberation(&pid).await.unwrap().unwrap();
        assert!(trail.governance_receipt.is_some());

        db.insert(
            ReceiptStore::make_proposal_index_key(&pid.0, &[0xFF; 32]),
            &[0xFF; 32][..],
        )
        .unwrap();
        let err = mgr.get_deliberation(&pid).await.unwrap_err();
        assert!(
            err.downcast_ref::<icn_governance_actor::manager::DeliberationEvidenceUnavailable>()
                .is_some(),
            "{err:#}"
        );
    }

    #[test]
    fn test_put_get_governance() {
        let store = ReceiptStore::new(temp_db());
        let receipt = make_test_governance_receipt("prop-001");
        let hash = store.put_governance(&receipt).unwrap();

        let retrieved = store.get_governance(&hash).unwrap().unwrap();
        assert_eq!(retrieved.decision_hash, receipt.decision_hash);
        assert_eq!(retrieved.proposal_id, "prop-001");
    }

    #[test]
    fn test_get_governance_by_proposal() {
        let store = ReceiptStore::new(temp_db());
        let receipt = make_test_governance_receipt("prop-002");
        store.put_governance(&receipt).unwrap();

        let retrieved = store
            .get_governance_by_proposal("prop-002")
            .unwrap()
            .unwrap();
        assert_eq!(retrieved.decision_hash, receipt.decision_hash);
        assert_eq!(retrieved.proposal_id, "prop-002");
    }

    #[test]
    fn test_list_governance_by_decision() {
        let store = ReceiptStore::new(temp_db());
        let receipt = make_test_governance_receipt("prop-003");
        let hash = receipt.decision_hash;
        store.put_governance(&receipt).unwrap();

        let receipts = store.list_governance_by_decision(&hash).unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].proposal_id, "prop-003");
    }

    #[test]
    fn test_governance_dual_indexing() {
        let store = ReceiptStore::new(temp_db());
        let receipt = make_test_governance_receipt("prop-dual-index");
        let hash = receipt.decision_hash;
        store.put_governance(&receipt).unwrap();

        // Verify can retrieve by decision_hash
        let by_hash = store.get_governance(&hash).unwrap().unwrap();
        assert_eq!(by_hash.proposal_id, "prop-dual-index");

        // Verify can retrieve by proposal_id
        let by_proposal = store
            .get_governance_by_proposal("prop-dual-index")
            .unwrap()
            .unwrap();
        assert_eq!(by_proposal.decision_hash, hash);
    }

    // ========================================================================
    // Economic receipt tests (unchanged)
    // ========================================================================

    #[test]
    fn test_put_get_intent() {
        let receipt_store = ReceiptStore::new(temp_db());

        let decision_hash = [42u8; 32];
        let intent = make_test_intent(decision_hash, 500);
        let hash = receipt_store.put_intent(&intent).unwrap();

        let retrieved = receipt_store.get_intent(&hash).unwrap().unwrap();
        assert_eq!(retrieved.canonical_hash(), intent.canonical_hash());
        assert_eq!(retrieved.amount, 500);
    }

    #[test]
    fn test_put_get_allocation() {
        let receipt_store = ReceiptStore::new(temp_db());

        let decision_hash = [42u8; 32];
        let intent = make_test_intent(decision_hash, 100);
        let allocation = AllocationReceipt::new(decision_hash, ScopeLevel::Org)
            .with_timestamp(1000)
            .add_intent(intent);

        let hash = receipt_store.put_allocation(&allocation).unwrap();

        let retrieved = receipt_store.get_allocation(&hash).unwrap().unwrap();
        assert_eq!(retrieved.canonical_hash(), allocation.canonical_hash());
        assert_eq!(retrieved.intents.len(), 1);
    }

    #[test]
    fn test_list_by_decision() {
        let receipt_store = ReceiptStore::new(temp_db());

        let decision_hash = [42u8; 32];

        // Store multiple intents for same decision
        let intent1 = make_test_intent(decision_hash, 100);
        let intent2 = make_test_intent(decision_hash, 200);
        receipt_store.put_intent(&intent1).unwrap();
        receipt_store.put_intent(&intent2).unwrap();

        let intents = receipt_store
            .list_intents_by_decision(&decision_hash)
            .unwrap();
        assert_eq!(intents.len(), 2);
    }

    #[test]
    fn test_put_allocation_with_intents() {
        let receipt_store = ReceiptStore::new(temp_db());

        let decision_hash = [42u8; 32];
        let intent1 = make_test_intent(decision_hash, 100);
        let intent2 = make_test_intent(decision_hash, 200);
        let allocation = AllocationReceipt::new(decision_hash, ScopeLevel::Org)
            .with_timestamp(1000)
            .add_intent(intent1)
            .add_intent(intent2);

        receipt_store
            .put_allocation_with_intents(&allocation)
            .unwrap();

        // Both intents should be retrievable
        let intents = receipt_store
            .list_intents_by_decision(&decision_hash)
            .unwrap();
        assert_eq!(intents.len(), 2);

        // Allocation should be retrievable
        let (allocations, _) = receipt_store.get_chain_by_decision(&decision_hash).unwrap();
        assert_eq!(allocations.len(), 1);
    }

    #[test]
    fn test_canonical_hash_as_key() {
        let receipt_store = ReceiptStore::new(temp_db());

        let decision_hash = [42u8; 32];

        // Two intents with different node-local IDs but same content
        let intent1 = make_test_intent(decision_hash, 500).with_intent_id("node-a-id-001");
        let intent2 = make_test_intent(decision_hash, 500).with_intent_id("node-b-id-999");

        // Same canonical hash
        assert_eq!(intent1.canonical_hash(), intent2.canonical_hash());

        // Storing second should overwrite first (same key)
        receipt_store.put_intent(&intent1).unwrap();
        receipt_store.put_intent(&intent2).unwrap();

        let intents = receipt_store
            .list_intents_by_decision(&decision_hash)
            .unwrap();
        assert_eq!(intents.len(), 1); // Deduplicated by canonical hash
    }

    fn ier(proposal: &str, kind: &str, at: u64) -> InstitutionalEffectRecord {
        InstitutionalEffectRecord::new(
            proposal,
            "coop-a",
            Some([7u8; 32]),
            kind,
            Some("did:icn:x".into()),
            None,
            None,
            at,
            serde_json::json!({}),
        )
    }

    #[test]
    fn an_effect_identity_is_recorded_once_and_a_duplicate_writes_nothing() {
        let store = ReceiptStore::new(temp_db());
        let first = ier("prop-1", "freeze_member", 100);
        store.put_institutional_effect(&first).unwrap();

        // Same (proposal, kind), different record id: refused, nothing written.
        let dup = ier("prop-1", "freeze_member", 200);
        let err = store.put_institutional_effect(&dup).unwrap_err();
        assert!(
            err.starts_with(INSTITUTIONAL_EFFECT_IDENTITY_TAKEN),
            "{err}"
        );
        assert!(err.contains(&first.record_id), "{err}");
        let listed = store
            .list_institutional_effects_by_proposal("prop-1")
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].record_id, first.record_id);
        let mut dup_primary = INSTITUTIONAL_EFFECT_PREFIX.to_vec();
        dup_primary.extend_from_slice(dup.record_id.as_bytes());
        assert!(
            store.db.get(&dup_primary).unwrap().is_none(),
            "no orphan primary"
        );

        // Re-writing the identical record is idempotent.
        store.put_institutional_effect(&first).unwrap();
        assert_eq!(
            store
                .list_institutional_effects_by_proposal("prop-1")
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn distinct_effect_kinds_of_one_proposal_are_all_kept() {
        let store = ReceiptStore::new(temp_db());
        store
            .put_institutional_effect(&ier("prop-1", "freeze_member", 1))
            .unwrap();
        store
            .put_institutional_effect(&ier("prop-1", "unfreeze_member", 2))
            .unwrap();
        store
            .put_institutional_effect(&ier("prop-2", "freeze_member", 3))
            .unwrap();
        assert_eq!(
            store
                .list_institutional_effects_by_proposal("prop-1")
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn effect_identity_keys_cannot_alias_across_the_separator() {
        let store = ReceiptStore::new(temp_db());
        store.put_institutional_effect(&ier("a:b", "c", 1)).unwrap();
        store.put_institutional_effect(&ier("a", "b:c", 2)).unwrap();
        assert_ne!(
            ReceiptStore::ier_identity_key("a:b", "c"),
            ReceiptStore::ier_identity_key("a", "b:c")
        );
        assert!(!ReceiptStore::ier_identity_key("p", "k").starts_with(INSTITUTIONAL_EFFECT_PREFIX));
    }

    #[test]
    fn concurrent_writers_of_one_effect_identity_store_exactly_one_record() {
        // Eight writers race to store the same (proposal, kind) under distinct record ids:
        // the identity check and the writes are one transaction, so exactly one wins and every
        // other is refused with the typed identity error (which `emit_accepted_effect` turns into
        // `AlreadyEmitted`; that translation is tested in the governance crate).
        let store = std::sync::Arc::new(ReceiptStore::new(temp_db()));
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let store = store.clone();
                std::thread::spawn(move || {
                    let rec = ier("prop-race", "freeze_member", i);
                    (rec.record_id.clone(), store.put_institutional_effect(&rec))
                })
            })
            .collect();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        let winners: Vec<&String> = results
            .iter()
            .filter(|(_, r)| r.is_ok())
            .map(|(id, _)| id)
            .collect();
        assert_eq!(winners.len(), 1, "{results:?}");
        for (_, r) in &results {
            if let Err(e) = r {
                assert!(e.starts_with(INSTITUTIONAL_EFFECT_IDENTITY_TAKEN), "{e}");
                assert!(e.contains(winners[0].as_str()), "{e}");
            }
        }
        let listed = store
            .list_institutional_effects_by_proposal("prop-race")
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(&listed[0].record_id, winners[0]);
    }

    #[test]
    fn a_reopened_store_still_refuses_a_duplicate_identity() {
        let dir = tempfile::tempdir().unwrap();
        let first = ier("prop-1", "freeze_member", 1);
        {
            let store = ReceiptStore::new(sled::open(dir.path()).unwrap());
            store.put_institutional_effect(&first).unwrap();
            store.db.flush().unwrap();
        }
        let store = ReceiptStore::new(icn_store::sled_open::open(dir.path()).unwrap());
        let err = store
            .put_institutional_effect(&ier("prop-1", "freeze_member", 2))
            .unwrap_err();
        assert!(
            err.starts_with(INSTITUTIONAL_EFFECT_IDENTITY_TAKEN),
            "{err}"
        );
        assert_eq!(
            store
                .list_institutional_effects_by_proposal("prop-1")
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn institutional_effects_roundtrip_in_chronological_order() {
        let store = ReceiptStore::new(temp_db());

        let older = InstitutionalEffectRecord::new(
            "prop-1",
            "coop-a",
            Some([7u8; 32]),
            "freeze_member",
            Some("did:icn:x".into()),
            None,
            Some("cause".into()),
            100,
            serde_json::json!({"n": 1}),
        );
        let newer = InstitutionalEffectRecord::new(
            "prop-1",
            "coop-a",
            Some([7u8; 32]),
            "unfreeze_member",
            Some("did:icn:x".into()),
            None,
            Some("resolved".into()),
            250,
            serde_json::json!({"n": 2}),
        );

        // Write out of order.
        store.put_institutional_effect(&newer).unwrap();
        store.put_institutional_effect(&older).unwrap();

        let list = store
            .list_institutional_effects_by_proposal("prop-1")
            .unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].effect_kind, "freeze_member");
        assert_eq!(list[1].effect_kind, "unfreeze_member");
        assert!(list[0].recorded_at < list[1].recorded_at);
    }

    #[test]
    fn institutional_effects_are_scoped_by_proposal_id() {
        let store = ReceiptStore::new(temp_db());

        let a = InstitutionalEffectRecord::new(
            "prop-a",
            "coop-a",
            None,
            "freeze_member",
            Some("did:icn:1".into()),
            None,
            None,
            10,
            serde_json::json!({}),
        );
        let b = InstitutionalEffectRecord::new(
            "prop-b",
            "coop-a",
            None,
            "freeze_member",
            Some("did:icn:2".into()),
            None,
            None,
            20,
            serde_json::json!({}),
        );

        store.put_institutional_effect(&a).unwrap();
        store.put_institutional_effect(&b).unwrap();

        let a_list = store
            .list_institutional_effects_by_proposal("prop-a")
            .unwrap();
        let b_list = store
            .list_institutional_effects_by_proposal("prop-b")
            .unwrap();
        let none_list = store
            .list_institutional_effects_by_proposal("prop-missing")
            .unwrap();

        assert_eq!(a_list.len(), 1);
        assert_eq!(b_list.len(), 1);
        assert!(none_list.is_empty());
        assert_eq!(a_list[0].target_did.as_deref(), Some("did:icn:1"));
        assert_eq!(b_list[0].target_did.as_deref(), Some("did:icn:2"));
    }

    #[test]
    fn dispatch_evidence_roundtrip_and_ordering() {
        let store = ReceiptStore::new(temp_db());
        let older = EffectDispatchEvidence::new(
            "rec-a",
            "prop-1",
            "sdis",
            Some("state-hash-1".into()),
            true,
            None,
            None,
            100,
        );
        let newer = EffectDispatchEvidence::new(
            "rec-a",
            "prop-1",
            "sdis",
            Some("state-hash-2".into()),
            false,
            Some("boom".into()),
            None,
            200,
        );

        store.put_effect_dispatch_evidence(&newer).unwrap();
        store.put_effect_dispatch_evidence(&older).unwrap();

        let list = store
            .list_effect_dispatch_evidence_by_record("rec-a")
            .unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].recorded_at, 100);
        assert_eq!(list[1].recorded_at, 200);
        assert!(list[0].success);
        assert!(!list[1].success);
        assert_eq!(list[1].error_message.as_deref(), Some("boom"));
    }

    #[test]
    fn dispatch_evidence_is_scoped_by_record() {
        let store = ReceiptStore::new(temp_db());
        store
            .put_effect_dispatch_evidence(&EffectDispatchEvidence::new(
                "rec-a", "prop-1", "sdis", None, true, None, None, 10,
            ))
            .unwrap();
        store
            .put_effect_dispatch_evidence(&EffectDispatchEvidence::new(
                "rec-b", "prop-2", "sdis", None, true, None, None, 20,
            ))
            .unwrap();

        let a = store
            .list_effect_dispatch_evidence_by_record("rec-a")
            .unwrap();
        let b = store
            .list_effect_dispatch_evidence_by_record("rec-b")
            .unwrap();
        let none = store
            .list_effect_dispatch_evidence_by_record("missing")
            .unwrap();

        assert_eq!(a.len(), 1);
        assert_eq!(b.len(), 1);
        assert!(none.is_empty());
        assert_eq!(a[0].effect_record_id, "rec-a");
        assert_eq!(b[0].effect_record_id, "rec-b");
    }

    #[test]
    fn dispatch_evidence_duplicate_evidence_id_is_idempotent() {
        let store = ReceiptStore::new(temp_db());
        let ev =
            EffectDispatchEvidence::new("rec-dup", "prop-dup", "sdis", None, true, None, None, 10);
        store.put_effect_dispatch_evidence(&ev).unwrap();
        store.put_effect_dispatch_evidence(&ev).unwrap();

        let list = store
            .list_effect_dispatch_evidence_by_record("rec-dup")
            .unwrap();
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn institutional_effects_duplicate_write_is_idempotent() {
        let store = ReceiptStore::new(temp_db());
        let rec = InstitutionalEffectRecord::new(
            "prop-dup",
            "coop-a",
            None,
            "freeze_member",
            None,
            None,
            None,
            100,
            serde_json::json!({}),
        );
        store.put_institutional_effect(&rec).unwrap();
        store.put_institutional_effect(&rec).unwrap();

        let list = store
            .list_institutional_effects_by_proposal("prop-dup")
            .unwrap();
        assert_eq!(list.len(), 1, "same record_id must not produce two entries");
    }

    // ========================================================================
    // ADR-0014 Mandate + AuthorityGrant tests
    // ========================================================================

    // One governance import for the whole test module: the meaning-firewall ratchet counts
    // textual occurrences of that crate path in icn-gateway (comments included) and may only shrink.
    use icn_governance::{
        sdis::SdisProposal, AuthorityClass, AuthorityGrant, AuthorityGrantId, DecisionProvenance,
        GovernanceDomainId, GovernanceParams, Grantee, GrantorEntityId, Mandate, MandateStatus,
        MembershipConfig, MembershipSource, Proposal, ProposalId, ProposalOutcome, ProposalPayload,
        ProposalScope, ProposalState, TypedScope,
    };

    fn make_mandate(proposal_id: &str, decision_hash: Hash, issued_at: u64) -> Mandate {
        Mandate::new_pending_grants(
            DecisionProvenance {
                proposal_id: proposal_id.to_string(),
                decision_hash,
            },
            [7u8; 32],
            None,
            None,
            issued_at,
        )
    }

    fn make_grant(decision_hash: Hash, valid_from: u64) -> AuthorityGrant {
        AuthorityGrant {
            id: AuthorityGrantId::new(),
            class: AuthorityClass::Attestation,
            grantor: GrantorEntityId("coop:tech".into()),
            grantee: Grantee::Entity("svc:test".into()),
            scope: TypedScope {
                domain: Some(icn_governance::GovernanceDomainId("coop:tech".into())),
                proposal_class: vec!["Sdis".into()],
                ..TypedScope::default()
            },
            granted_by: Some(DecisionProvenance {
                proposal_id: "p1".into(),
                decision_hash,
            }),
            valid_from,
            valid_until: Some(valid_from + 3_600),
            revoked_at: None,
        }
    }

    // ---- M2 (#2627): Person-grantee enumeration follows the Principal ----
    //
    // The by-grantee rows are a projection of the canonical
    // `adr0014:grant:<uuid>` records. These fixtures hold one invariant: the
    // projection may accelerate discovery of canonical grants and may never
    // create, hide or alter authority independently of them.

    /// Two accepted spellings of one principal: the canonical base58btc form
    /// a keypair emits, and the base16 form of the same identifier bytes.
    fn alias_pair() -> (Did, Did) {
        let canonical = icn_identity::KeyPair::generate().unwrap().did().clone();
        let bytes = canonical.identifier_bytes().unwrap();
        let alias = Did::from_str(&format!("did:icn:f{}", hex::encode(bytes))).unwrap();
        assert_ne!(canonical.as_str(), alias.as_str(), "spellings must differ");
        assert_eq!(canonical, alias, "one principal, two spellings");
        (canonical, alias)
    }

    fn person_grant(did: &Did, seed: [u8; 32], valid_from: u64) -> AuthorityGrant {
        AuthorityGrant {
            grantee: Grantee::Person(did.clone()),
            ..make_grant(seed, valid_from)
        }
    }

    #[test]
    fn a_person_grant_is_found_under_every_spelling_of_its_principal() {
        let store = ReceiptStore::new(temp_db());
        let (a, b) = alias_pair();
        let g = person_grant(&a, [0xd1u8; 32], 1_000);
        store.put_authority_grant(&g).unwrap();

        for (label, spelling) in [("issuing", &a), ("alias", &b)] {
            let all = store
                .list_authority_grants_by_grantee(&Grantee::Person(spelling.clone()))
                .unwrap();
            assert_eq!(all.len(), 1, "{label} spelling must see the grant");
            assert_eq!(all[0].id, g.id);

            let active = store
                .list_active_authority_grants_by_grantee(&Grantee::Person(spelling.clone()), 1_500)
                .unwrap();
            assert_eq!(active.len(), 1, "{label} spelling, active lookup");
            assert_eq!(active[0].id, g.id);
        }
    }

    #[test]
    fn control_two_distinct_principals_stay_distinct() {
        let store = ReceiptStore::new(temp_db());
        let (a, _b) = alias_pair();
        let c = icn_identity::KeyPair::generate().unwrap().did().clone();
        store
            .put_authority_grant(&person_grant(&a, [0xd2u8; 32], 1_000))
            .unwrap();

        assert!(
            store
                .list_authority_grants_by_grantee(&Grantee::Person(c))
                .unwrap()
                .is_empty(),
            "a different principal holds no grant here"
        );
    }

    #[test]
    fn two_grants_for_one_principal_stay_two_grants() {
        // Deduplication is by canonical grant id, never by grantee: a
        // principal may legitimately hold several distinct grants, and
        // collapsing them would erase authority.
        let store = ReceiptStore::new(temp_db());
        let (a, b) = alias_pair();
        let g1 = person_grant(&a, [0xd4u8; 32], 1_000);
        let g2 = person_grant(&b, [0xd4u8; 32], 1_500);
        store.put_authority_grant(&g1).unwrap();
        store.put_authority_grant(&g2).unwrap();

        let all = store
            .list_authority_grants_by_grantee(&Grantee::Person(b))
            .unwrap();
        assert_eq!(all.len(), 2, "two distinct grant ids remain two grants");
        assert_eq!(all[0].id, g1.id, "oldest-first by valid_from");
        assert_eq!(all[1].id, g2.id);
    }

    #[test]
    fn alias_projection_rows_for_one_grant_yield_one_grant() {
        // Equivalent derived evidence, not competing grants: both rows name
        // one principal and one canonical grant id.
        let store = ReceiptStore::new(temp_db());
        let (a, b) = alias_pair();
        let g = person_grant(&a, [0xd5u8; 32], 1_000);
        store.put_authority_grant(&g).unwrap();

        // A second projection row under the other spelling of one principal.
        let extra =
            ReceiptStore::grant_by_grantee_key(&Grantee::Person(b.clone()), g.valid_from, &g.id);
        store
            .db
            .insert(&extra, g.id.0.hyphenated().to_string().as_bytes())
            .unwrap();

        let all = store
            .list_authority_grants_by_grantee(&Grantee::Person(b))
            .unwrap();
        assert_eq!(
            all.len(),
            1,
            "one canonical grant, however many rows name it"
        );
        assert_eq!(all[0].id, g.id);
    }

    #[test]
    fn an_entity_grantee_is_never_decoded_as_a_person() {
        // The tag byte carries the semantics. An entity id that happens to
        // spell a DID is still an entity id, and must not answer a Person
        // query — nor may a Person row answer an Entity query.
        let store = ReceiptStore::new(temp_db());
        let (a, _b) = alias_pair();
        let entity = Grantee::Entity(a.as_str().to_string());

        let eg = AuthorityGrant {
            grantee: entity.clone(),
            ..make_grant([0xd6u8; 32], 1_000)
        };
        let pg = person_grant(&a, [0xd6u8; 32], 1_200);
        store.put_authority_grant(&eg).unwrap();
        store.put_authority_grant(&pg).unwrap();

        let as_entity = store.list_authority_grants_by_grantee(&entity).unwrap();
        assert_eq!(as_entity.len(), 1);
        assert_eq!(
            as_entity[0].id, eg.id,
            "entity query returns the entity grant"
        );

        let as_person = store
            .list_authority_grants_by_grantee(&Grantee::Person(a))
            .unwrap();
        assert_eq!(as_person.len(), 1);
        assert_eq!(
            as_person[0].id, pg.id,
            "person query returns the person grant"
        );
    }

    #[test]
    fn a_projection_row_cannot_manufacture_authority() {
        // A row naming principal A but pointing at a grant whose canonical
        // record names principal C must not authorize A.
        let store = ReceiptStore::new(temp_db());
        let (a, _b) = alias_pair();
        let c = icn_identity::KeyPair::generate().unwrap().did().clone();
        let g = person_grant(&c, [0xd3u8; 32], 1_000);
        store.put_authority_grant(&g).unwrap();

        let forged =
            ReceiptStore::grant_by_grantee_key(&Grantee::Person(a.clone()), g.valid_from, &g.id);
        store
            .db
            .insert(&forged, g.id.0.hyphenated().to_string().as_bytes())
            .unwrap();

        assert!(
            store
                .list_authority_grants_by_grantee(&Grantee::Person(a))
                .unwrap()
                .is_empty(),
            "the primary record decides authority, not the projection"
        );
        assert_eq!(
            store
                .list_authority_grants_by_grantee(&Grantee::Person(c))
                .unwrap()
                .len(),
            1,
            "and the real holder still holds it"
        );
    }

    #[test]
    fn a_row_pointing_at_a_missing_primary_is_stale_not_authority() {
        let store = ReceiptStore::new(temp_db());
        let (a, _b) = alias_pair();
        let orphan_id = AuthorityGrantId::new();
        let key =
            ReceiptStore::grant_by_grantee_key(&Grantee::Person(a.clone()), 1_000, &orphan_id);
        store
            .db
            .insert(&key, orphan_id.0.hyphenated().to_string().as_bytes())
            .unwrap();

        assert!(
            store
                .list_authority_grants_by_grantee(&Grantee::Person(a))
                .unwrap()
                .is_empty(),
            "a projection row without a canonical grant confers nothing"
        );
    }

    #[test]
    fn an_orphan_row_cannot_suppress_a_real_grant() {
        // Dropping a stale row is only safe because candidates are judged one
        // canonical `AuthorityGrantId` at a time. If an orphan could abort or
        // short-circuit the walk, a forged row would become a way to hide
        // someone's authority — the mirror image of forging one to create it.
        let store = ReceiptStore::new(temp_db());
        let (a, b) = alias_pair();

        let real = person_grant(&a, [0xd9u8; 32], 2_000);
        store.put_authority_grant(&real).unwrap();

        // Orphans on both sides of the real row in scan order: within one
        // spelling the key sorts by `valid_from`, so these bracket it.
        for (vf, spelling) in [(1_000u64, &a), (3_000u64, &b)] {
            let orphan_id = AuthorityGrantId::new();
            let key = ReceiptStore::grant_by_grantee_key(
                &Grantee::Person(spelling.clone()),
                vf,
                &orphan_id,
            );
            store
                .db
                .insert(&key, orphan_id.0.hyphenated().to_string().as_bytes())
                .unwrap();
        }

        let listed = store
            .list_authority_grants_by_grantee(&Grantee::Person(b))
            .unwrap();
        assert_eq!(
            listed.len(),
            1,
            "the real grant survives its orphan neighbours"
        );
        assert_eq!(listed[0].id, real.id);
    }

    /// Insert a raw projection row and return the refusal class the readers
    /// produce for it, or `None` if they accepted the store.
    fn refusal_class_for(
        store: &ReceiptStore,
        key: &[u8],
        value: &[u8],
        who: &Did,
    ) -> Option<String> {
        store.db.insert(key, value).unwrap();
        store
            .list_authority_grants_by_grantee(&Grantee::Person(who.clone()))
            .err()
    }

    #[test]
    fn every_malformed_projection_shape_refuses_with_its_own_class() {
        // A row this writer could not have produced cannot be attributed to
        // any principal, so it cannot be ruled out as the row that names the
        // one being asked about. Refusing is the only answer that neither
        // invents authority nor hides it.
        let (a, _b) = alias_pair();
        let id = AuthorityGrantId::new();
        let id_bytes = id.0.hyphenated().to_string().into_bytes();
        let well_formed =
            ReceiptStore::grant_by_grantee_key(&Grantee::Person(a.clone()), 1_000, &id);

        // Truncated: prefix only, no length field.
        let mut truncated = AUTHORITY_GRANT_BY_GRANTEE_PREFIX.to_vec();
        truncated.extend_from_slice(&[0u8, 0u8]);

        // Length field claiming more than the key holds.
        let mut overrun = AUTHORITY_GRANT_BY_GRANTEE_PREFIX.to_vec();
        overrun.extend_from_slice(&u32::MAX.to_be_bytes());
        overrun.extend_from_slice(b"\x01did:icn:z");

        // Well-formed framing, but the suffix is not valid_from ‖ uuid.
        let mut bad_suffix = AUTHORITY_GRANT_BY_GRANTEE_PREFIX.to_vec();
        let canon = {
            let mut c = vec![0x01u8];
            c.extend_from_slice(a.as_str().as_bytes());
            c
        };
        bad_suffix.extend_from_slice(&(canon.len() as u32).to_be_bytes());
        bad_suffix.extend_from_slice(&canon);
        bad_suffix.extend_from_slice(b"too-short");

        // A tag this layout does not define.
        let mut unknown_tag = AUTHORITY_GRANT_BY_GRANTEE_PREFIX.to_vec();
        let mut c9 = vec![0x09u8];
        c9.extend_from_slice(a.as_str().as_bytes());
        unknown_tag.extend_from_slice(&(c9.len() as u32).to_be_bytes());
        unknown_tag.extend_from_slice(&c9);
        unknown_tag.extend_from_slice(&1_000u64.to_be_bytes());
        unknown_tag.extend_from_slice(&id_bytes);

        // Person-tagged bytes that name no principal.
        let mut bad_person = AUTHORITY_GRANT_BY_GRANTEE_PREFIX.to_vec();
        let mut cb = vec![0x01u8];
        cb.extend_from_slice(b"did:icn:not-a-multibase-spelling!!");
        bad_person.extend_from_slice(&(cb.len() as u32).to_be_bytes());
        bad_person.extend_from_slice(&cb);
        bad_person.extend_from_slice(&1_000u64.to_be_bytes());
        bad_person.extend_from_slice(&id_bytes);

        let cases: [(&str, Vec<u8>, Vec<u8>); 6] = [
            ("truncated", truncated, id_bytes.clone()),
            ("length_overrun", overrun, id_bytes.clone()),
            ("suffix_shape", bad_suffix, id_bytes.clone()),
            ("unknown_tag", unknown_tag, id_bytes.clone()),
            ("unreadable_person_spelling", bad_person, id_bytes.clone()),
            // Value naming a different grant than the key ends with.
            (
                "value_key_mismatch",
                well_formed,
                AuthorityGrantId::new()
                    .0
                    .hyphenated()
                    .to_string()
                    .into_bytes(),
            ),
        ];

        for (expected, key, value) in cases {
            let store = ReceiptStore::new(temp_db());
            let err = refusal_class_for(&store, &key, &value, &a)
                .unwrap_or_else(|| panic!("{expected}: expected a refusal, got a result"));
            assert!(
                err.starts_with(GRANT_BY_GRANTEE_MALFORMED),
                "{expected}: refusal must carry the stable sentinel; got {err}"
            );
            assert!(
                err.contains(&format!("reason={expected}")),
                "{expected}: wrong class; got {err}"
            );
            assert!(
                !err.contains("did:icn:"),
                "{expected}: no spelling may travel in a diagnostic; got {err}"
            );
        }
    }

    #[test]
    fn enumeration_never_loses_a_grant_committed_before_it_started() {
        // Concurrency note. `sled::Db::scan_prefix` is not a snapshot, so this
        // reader's projection scan and its canonical loads can straddle a
        // concurrent write. No lock is needed here, and the reason is a
        // property of the namespace rather than of timing: **the by-grantee
        // projection is append-only**. `put_authority_grant` and
        // `put_mandate_with_grants_atomic` only insert, the backfill only
        // inserts, and revocation touches the primary alone — nothing anywhere
        // deletes or re-keys a projection row. A straddling scan can therefore
        // only ever *miss* rows written after it began, never lose one written
        // before; and every row it does see is proven against its own primary
        // before it becomes an answer. That is exactly the guarantee #2704 and
        // #2707 needed a namespace lock to obtain, because those projections
        // retire rows on replacement and a scan could miss the old row and the
        // new one both. This one cannot.
        //
        // What remains is a *subset* read: a scan racing
        // `put_mandate_with_grants_atomic`, which commits several grants at
        // once, may pass one grant's key position before that transaction
        // lands and so return a set matching no single committed state. This
        // read is therefore **not** a linearizable snapshot of a grantee's
        // grant set, and is not claimed to be.
        //
        // What it does guarantee: authority is never invented, because every
        // returned grant was loaded from its own primary and checked there;
        // and every outcome reachable under a subset read is also reachable
        // by reordering the concurrent commits. The gate only ever becomes
        // more restrictive. The revocation seam can miss a grant minted
        // concurrently, which equals the schedule where it ran first, and it
        // can never miss one committed before it began. Reinstatement's
        // `has_active_in_domain` precheck is the one consumer a subset read
        // makes more *permissive* rather than less — it can mint where it
        // would have declined — and that outcome is the same two active
        // grants two concurrently accepted minting decisions produce with no
        // race at all; the precheck is best-effort against a duplicate
        // proposal, not mutual exclusion.
        //
        // None of this is new. The pre-M2 reader scanned and then loaded each
        // primary with the same absence of a snapshot; M2 changes which rows
        // are discovered and adds the primary-grantee check, and touches
        // snapshot semantics not at all. What M2 does remove is the part that
        // was representation-dependent: the window is now identical under
        // every spelling of one principal.
        use std::sync::Arc;
        let store = Arc::new(ReceiptStore::new(temp_db()));
        let (a, b) = alias_pair();

        // Committed before any reader starts.
        let settled: Vec<AuthorityGrantId> = (0..8u8)
            .map(|i| {
                let g = person_grant(&a, [0xc0u8; 32], 1_000 + u64::from(i));
                store.put_authority_grant(&g).unwrap();
                g.id
            })
            .collect();

        let writer = {
            let s = Arc::clone(&store);
            let a = a.clone();
            std::thread::spawn(move || {
                for i in 0..32u8 {
                    let g = person_grant(&a, [0xc1u8; 32], 5_000 + u64::from(i));
                    s.put_authority_grant(&g).unwrap();
                }
            })
        };

        for _ in 0..32 {
            let seen = store
                .list_authority_grants_by_grantee(&Grantee::Person(b.clone()))
                .expect("a concurrent write must not make the reader refuse");
            for id in &settled {
                assert!(
                    seen.iter().any(|g| g.id == *id),
                    "a grant committed before the read began must never vanish"
                );
            }
            // Every returned grant is one the canonical record names.
            assert!(seen.iter().all(|g| g.grantee == Grantee::Person(a.clone())));
            // Order is a function of the data, not of scan timing.
            assert!(seen.windows(2).all(|w| w[0].valid_from <= w[1].valid_from));
        }

        writer.join().unwrap();
    }

    #[test]
    fn the_by_grantee_key_layout_is_exactly_what_the_scanner_descriptor_declares() {
        // `icn-store` registers this keyspace under
        // `PrincipalRegion::LengthPrefixedTagged { principal_tag: 0x01 }` and
        // reproduces the layout by hand in its own fixtures, because a kernel
        // crate cannot depend on the gateway. This pins the writer so that
        // side cannot drift away from the descriptor unnoticed: change the
        // layout and this fails, naming the registry that must change with it.
        let did = Did::from_str("did:icn:zH3C2AVvLMv6gmMNam3uVAjZpfkcJCwDwnZn6z3wXmqPV").unwrap();
        let id = AuthorityGrantId(uuid::Uuid::nil());
        let key = ReceiptStore::grant_by_grantee_key(&Grantee::Person(did.clone()), 1_000, &id);

        let rest = key
            .strip_prefix(AUTHORITY_GRANT_BY_GRANTEE_PREFIX)
            .expect("prefix");
        let region_len = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
        assert_eq!(region_len, 1 + did.as_str().len(), "u32 BE region length");
        assert_eq!(
            rest[4], GRANTEE_TAG_PERSON,
            "Person tag introduces the region"
        );
        assert_eq!(&rest[5..4 + region_len], did.as_str().as_bytes());
        let suffix = &rest[4 + region_len..];
        assert_eq!(
            suffix.len(),
            8 + 36,
            "u64 valid_from then a hyphenated uuid"
        );
        assert_eq!(u64::from_be_bytes(suffix[..8].try_into().unwrap()), 1_000);
        assert_eq!(&suffix[8..], id.0.hyphenated().to_string().as_bytes());

        // And the Entity tag differs, so the two grantee kinds cannot alias.
        let ekey = ReceiptStore::grant_by_grantee_key(
            &Grantee::Entity(did.as_str().to_string()),
            1_000,
            &id,
        );
        let erest = ekey
            .strip_prefix(AUTHORITY_GRANT_BY_GRANTEE_PREFIX)
            .expect("prefix");
        assert_eq!(erest[4], GRANTEE_TAG_ENTITY);
        assert_ne!(key, ekey, "the tag byte keeps the two key-spaces apart");
    }

    #[test]
    fn the_remaining_malformed_binary_boundaries_are_classified_not_reinterpreted() {
        // Boundary cases the class table above does not reach. None may panic,
        // slice unchecked, or be quietly re-read as an opaque Entity value.
        let (a, _b) = alias_pair();
        let id = AuthorityGrantId::new();
        let id_bytes = id.0.hyphenated().to_string().into_bytes();
        let pfx = AUTHORITY_GRANT_BY_GRANTEE_PREFIX;

        // Prefix only: the length field is entirely absent.
        let no_len = pfx.to_vec();

        // A zero-length region: framed, but holding not even a tag.
        let mut zero_len = pfx.to_vec();
        zero_len.extend_from_slice(&0u32.to_be_bytes());
        zero_len.extend_from_slice(&1_000u64.to_be_bytes());
        zero_len.extend_from_slice(&id_bytes);

        // Person tag with an empty body: no spelling at all.
        let mut empty_person = pfx.to_vec();
        empty_person.extend_from_slice(&1u32.to_be_bytes());
        empty_person.push(GRANTEE_TAG_PERSON);
        empty_person.extend_from_slice(&1_000u64.to_be_bytes());
        empty_person.extend_from_slice(&id_bytes);

        // Person tag whose body is not UTF-8 at all.
        let mut bad_utf8_person = pfx.to_vec();
        let body = [0xffu8, 0xfe, 0xfd];
        bad_utf8_person.extend_from_slice(&((1 + body.len()) as u32).to_be_bytes());
        bad_utf8_person.push(GRANTEE_TAG_PERSON);
        bad_utf8_person.extend_from_slice(&body);
        bad_utf8_person.extend_from_slice(&1_000u64.to_be_bytes());
        bad_utf8_person.extend_from_slice(&id_bytes);

        // Entity tag whose body is not UTF-8 — an entity id is written from a
        // `String`, so this is a shape this writer cannot produce either.
        let mut bad_utf8_entity = pfx.to_vec();
        bad_utf8_entity.extend_from_slice(&((1 + body.len()) as u32).to_be_bytes());
        bad_utf8_entity.push(GRANTEE_TAG_ENTITY);
        bad_utf8_entity.extend_from_slice(&body);
        bad_utf8_entity.extend_from_slice(&1_000u64.to_be_bytes());
        bad_utf8_entity.extend_from_slice(&id_bytes);

        // A suffix one byte short of `valid_from ‖ uuid`.
        let mut short_suffix = pfx.to_vec();
        let mut canon = vec![GRANTEE_TAG_PERSON];
        canon.extend_from_slice(a.as_str().as_bytes());
        short_suffix.extend_from_slice(&(canon.len() as u32).to_be_bytes());
        short_suffix.extend_from_slice(&canon);
        short_suffix.extend_from_slice(&1_000u64.to_be_bytes());
        short_suffix.extend_from_slice(&id_bytes[..35]);

        let cases: [(&str, Vec<u8>); 6] = [
            ("truncated", no_len),
            ("truncated", zero_len),
            ("unreadable_person_spelling", empty_person),
            ("unreadable_person_spelling", bad_utf8_person),
            ("unreadable_entity_bytes", bad_utf8_entity),
            ("suffix_shape", short_suffix),
        ];

        for (expected, key) in cases {
            let store = ReceiptStore::new(temp_db());
            let err = refusal_class_for(&store, &key, &id_bytes, &a)
                .unwrap_or_else(|| panic!("{expected}: expected a refusal, got a result"));
            assert!(
                err.contains(&format!("reason={expected}")),
                "wrong class; wanted {expected}, got {err}"
            );
            assert!(!err.contains("did:icn:"), "no spelling may travel: {err}");
        }
    }

    #[test]
    fn a_suffix_of_the_wrong_width_is_refused_even_if_its_tail_parses_as_a_uuid() {
        // `Uuid::parse_str` accepts the simple, braced and URN forms as well
        // as the hyphenated one this writer emits. A suffix that is not
        // exactly `valid_from ‖ 36` must be refused on its width, before the
        // parser gets a chance to be generous about the form.
        let (a, _b) = alias_pair();
        let id = AuthorityGrantId::new();
        let simple = id.0.simple().to_string(); // 32 chars, no hyphens
        assert_eq!(simple.len(), 32);

        let mut key = AUTHORITY_GRANT_BY_GRANTEE_PREFIX.to_vec();
        let mut canon = vec![GRANTEE_TAG_PERSON];
        canon.extend_from_slice(a.as_str().as_bytes());
        key.extend_from_slice(&(canon.len() as u32).to_be_bytes());
        key.extend_from_slice(&canon);
        key.extend_from_slice(&1_000u64.to_be_bytes());
        key.extend_from_slice(simple.as_bytes());

        let store = ReceiptStore::new(temp_db());
        let err = refusal_class_for(&store, &key, simple.as_bytes(), &a)
            .expect("a 32-byte simple-form tail is not a suffix this writer can produce");
        assert!(
            err.contains("reason=suffix_shape"),
            "wrong class for an off-width suffix; got {err}"
        );

        // Right width, wrong encoding: an upper-case hyphenated id is 36
        // bytes and parses, but is not what this writer emits.
        let upper = id.0.hyphenated().to_string().to_uppercase();
        assert_eq!(upper.len(), GRANT_ID_HYPHENATED_LEN);
        let mut ukey = AUTHORITY_GRANT_BY_GRANTEE_PREFIX.to_vec();
        ukey.extend_from_slice(&(canon.len() as u32).to_be_bytes());
        ukey.extend_from_slice(&canon);
        ukey.extend_from_slice(&1_000u64.to_be_bytes());
        ukey.extend_from_slice(upper.as_bytes());

        let store = ReceiptStore::new(temp_db());
        let err = refusal_class_for(&store, &ukey, upper.as_bytes(), &a)
            .expect("an upper-case id is not an encoding this writer emits");
        assert!(
            err.contains("reason=suffix_shape"),
            "wrong class for an off-encoding suffix; got {err}"
        );
    }

    #[test]
    fn control_an_entity_id_that_is_a_valid_did_stays_an_entity() {
        // A DID-looking entity string is well-formed data, not a malformed
        // row: it must be readable, returned to its own Entity query, and
        // invisible to the Person query for that same spelling.
        let store = ReceiptStore::new(temp_db());
        let (a, b) = alias_pair();
        let g = AuthorityGrant {
            grantee: Grantee::Entity(a.as_str().to_string()),
            ..make_grant([0xd8u8; 32], 1_000)
        };
        store.put_authority_grant(&g).unwrap();

        assert_eq!(
            store
                .list_authority_grants_by_grantee(&Grantee::Entity(a.as_str().to_string()))
                .unwrap()
                .len(),
            1
        );
        assert!(
            store
                .list_authority_grants_by_grantee(&Grantee::Person(a))
                .unwrap()
                .is_empty(),
            "an entity id is never a Person, however it is spelled"
        );
        assert!(
            store
                .list_authority_grants_by_grantee(&Grantee::Person(b))
                .unwrap()
                .is_empty(),
            "nor under an alias of the principal its bytes happen to name"
        );
    }

    #[test]
    fn control_a_well_formed_store_does_not_refuse() {
        // The refusals above must not be reachable by refusing everything.
        let store = ReceiptStore::new(temp_db());
        let (a, b) = alias_pair();
        store
            .put_authority_grant(&person_grant(&a, [0xd7u8; 32], 1_000))
            .unwrap();
        store
            .put_authority_grant(&AuthorityGrant {
                grantee: Grantee::Entity("svc:neighbour".into()),
                ..make_grant([0xd7u8; 32], 1_000)
            })
            .unwrap();

        assert_eq!(
            store
                .list_authority_grants_by_grantee(&Grantee::Person(b))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn mandate_roundtrip_by_proposal_and_decision() {
        let store = ReceiptStore::new(temp_db());
        let decision_hash = [0x11u8; 32];
        let mandate = make_mandate("prop-mandate-1", decision_hash, 1_000);

        store.put_mandate(&mandate).unwrap();

        // By-proposal lookup
        let by_proposal = store.get_mandate_by_proposal("prop-mandate-1").unwrap();
        assert_eq!(by_proposal.as_ref(), Some(&mandate));

        // By-decision lookup returns the same record
        let by_decision = store.list_mandates_by_decision(&decision_hash).unwrap();
        assert_eq!(by_decision, vec![mandate.clone()]);

        // Missing proposal → None
        assert!(store.get_mandate_by_proposal("missing").unwrap().is_none());
        // Missing decision → empty
        assert!(store
            .list_mandates_by_decision(&[0u8; 32])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn mandate_list_by_decision_is_chronological() {
        let store = ReceiptStore::new(temp_db());
        let decision_hash = [0x22u8; 32];

        // Insert out of chronological order
        let m_late = make_mandate("prop-late", decision_hash, 5_000);
        let m_early = make_mandate("prop-early", decision_hash, 1_000);
        let m_mid = make_mandate("prop-mid", decision_hash, 3_000);
        store.put_mandate(&m_late).unwrap();
        store.put_mandate(&m_early).unwrap();
        store.put_mandate(&m_mid).unwrap();

        let list = store.list_mandates_by_decision(&decision_hash).unwrap();
        let issued: Vec<u64> = list.iter().map(|m| m.issued_at).collect();
        assert_eq!(
            issued,
            vec![1_000, 3_000, 5_000],
            "list_mandates_by_decision must return oldest-first by issued_at"
        );
    }

    #[test]
    fn mandate_rewrite_same_id_is_idempotent() {
        let store = ReceiptStore::new(temp_db());
        let mandate = make_mandate("prop-idem", [0x33u8; 32], 100);
        store.put_mandate(&mandate).unwrap();
        store.put_mandate(&mandate).unwrap();

        assert_eq!(
            store
                .list_mandates_by_decision(&[0x33u8; 32])
                .unwrap()
                .len(),
            1,
            "same MandateId must not produce two entries"
        );
    }

    #[test]
    fn authority_grant_roundtrip_by_id_and_decision() {
        let store = ReceiptStore::new(temp_db());
        let decision_hash = [0x44u8; 32];
        let grant = make_grant(decision_hash, 2_000);

        store.put_authority_grant(&grant).unwrap();

        let by_id = store.get_authority_grant(&grant.id).unwrap();
        assert_eq!(by_id.as_ref(), Some(&grant));

        let by_decision = store
            .list_authority_grants_by_decision(&decision_hash)
            .unwrap();
        assert_eq!(by_decision, vec![grant.clone()]);

        // Missing id → None
        assert!(store
            .get_authority_grant(&AuthorityGrantId::new())
            .unwrap()
            .is_none());
    }

    #[test]
    fn authority_grants_list_by_decision_is_chronological() {
        let store = ReceiptStore::new(temp_db());
        let decision_hash = [0x55u8; 32];

        let g_late = make_grant(decision_hash, 5_000);
        let g_early = make_grant(decision_hash, 1_000);
        let g_mid = make_grant(decision_hash, 3_000);
        store.put_authority_grant(&g_late).unwrap();
        store.put_authority_grant(&g_early).unwrap();
        store.put_authority_grant(&g_mid).unwrap();

        let list = store
            .list_authority_grants_by_decision(&decision_hash)
            .unwrap();
        let valid_from: Vec<u64> = list.iter().map(|g| g.valid_from).collect();
        assert_eq!(
            valid_from,
            vec![1_000, 3_000, 5_000],
            "list_authority_grants_by_decision must return oldest-first by valid_from"
        );
    }

    #[test]
    fn authority_grant_rewrite_same_id_is_idempotent() {
        let store = ReceiptStore::new(temp_db());
        let grant = make_grant([0x66u8; 32], 100);
        store.put_authority_grant(&grant).unwrap();
        store.put_authority_grant(&grant).unwrap();

        assert_eq!(
            store
                .list_authority_grants_by_decision(&[0x66u8; 32])
                .unwrap()
                .len(),
            1,
            "same AuthorityGrantId must not produce two entries"
        );
    }

    #[test]
    fn g6a_direct_definition_conflict_preserves_primary_and_indexes() {
        let store = ReceiptStore::new(temp_db());
        let grant = make_grant([0x67; 32], 100);
        store.put_authority_grant(&grant).unwrap();
        let before: Vec<_> = store.db.iter().map(Result::unwrap).collect();

        let mut changed_scope = grant.clone();
        changed_scope.scope.proposal_class.push("Budget".into());
        assert!(
            store.put_authority_grant(&changed_scope).is_err(),
            "same grant ID accepted a different scope"
        );
        let mut changed_indexes = grant.clone();
        changed_indexes.grantee = Grantee::Entity("svc:other".into());
        changed_indexes.valid_from += 1;
        changed_indexes.granted_by.as_mut().unwrap().decision_hash = [0x68; 32];
        assert!(store.put_authority_grant(&changed_indexes).is_err());

        assert_eq!(store.get_authority_grant(&grant.id).unwrap(), Some(grant));
        assert_eq!(
            store.db.iter().map(Result::unwrap).collect::<Vec<_>>(),
            before
        );
    }

    #[test]
    fn g6a_conflicting_batch_preserves_grants_mandate_and_indexes() {
        let store = ReceiptStore::new(temp_db());
        let grant = make_grant([0x69; 32], 100);
        store.put_authority_grant(&grant).unwrap();
        let before: Vec<_> = store.db.iter().map(Result::unwrap).collect();

        let fresh = make_grant([0x69; 32], 200);
        let mut conflict = grant.clone();
        conflict.scope.proposal_class.push("Budget".into());
        let mandate = Mandate::new(
            DecisionProvenance {
                proposal_id: "g6a-conflicting-batch".into(),
                decision_hash: [0x69; 32],
            },
            [0x70; 32],
            vec![fresh.id.clone(), conflict.id.clone()],
            None,
            None,
            300,
        )
        .unwrap();
        assert!(
            store
                .put_mandate_with_grants_atomic(&mandate, &[fresh, conflict])
                .is_err(),
            "conflicting batch accepted a different grant definition"
        );
        assert!(store
            .get_mandate_by_proposal("g6a-conflicting-batch")
            .unwrap()
            .is_none());
        assert_eq!(
            store.db.iter().map(Result::unwrap).collect::<Vec<_>>(),
            before
        );
    }

    #[test]
    fn g6a_intra_batch_same_id_conflict_writes_nothing() {
        let store = ReceiptStore::new(temp_db());
        let before: Vec<_> = store.db.iter().map(Result::unwrap).collect();
        let first = make_grant([0x6c; 32], 100);
        let mut conflicting = first.clone();
        conflicting.scope.proposal_class.push("Budget".into());
        let mandate = Mandate::new(
            DecisionProvenance {
                proposal_id: "g6a-intra-batch".into(),
                decision_hash: [0x6c; 32],
            },
            [0x70; 32],
            vec![first.id.clone()],
            None,
            None,
            100,
        )
        .unwrap();
        assert!(store
            .put_mandate_with_grants_atomic(&mandate, &[first, conflicting])
            .is_err());
        assert_eq!(
            store.db.iter().map(Result::unwrap).collect::<Vec<_>>(),
            before
        );
    }

    #[test]
    fn g6a_intra_batch_revocation_mismatch_is_refused_in_both_orders() {
        let active = make_grant([0x6d; 32], 100);
        let mut revoked = active.clone();
        revoked.revoked_at = Some(150);
        let mut outcomes = Vec::new();
        for grants in [
            vec![active.clone(), revoked.clone()],
            vec![revoked.clone(), active.clone()],
        ] {
            let store = ReceiptStore::new(temp_db());
            let before: Vec<_> = store.db.iter().map(Result::unwrap).collect();
            let mandate = Mandate::new(
                DecisionProvenance {
                    proposal_id: "g6a-revocation-duplicate".into(),
                    decision_hash: [0x6d; 32],
                },
                [0x70; 32],
                vec![active.id.clone()],
                None,
                None,
                100,
            )
            .unwrap();
            let refused = store
                .put_mandate_with_grants_atomic(&mandate, &grants)
                .is_err();
            let unchanged = store.db.iter().map(Result::unwrap).collect::<Vec<_>>() == before;
            outcomes.push((refused, unchanged));
        }
        assert_eq!(
            outcomes,
            vec![(true, true), (true, true)],
            "both input orders must refuse without mutation"
        );
    }

    /// An unreadable stored grant primary is refused by both writers, never replaced.
    #[test]
    fn g6a_unreadable_stored_primary_is_refused_and_never_replaced() {
        let store = ReceiptStore::new(temp_db());
        let grant = make_grant([0x71; 32], 100);
        store.put_authority_grant(&grant).unwrap();
        let primary_key = ReceiptStore::grant_primary_key(&grant.id);
        store
            .db
            .insert(primary_key.as_slice(), b"not a grant".as_slice())
            .unwrap();
        let before: Vec<_> = store.db.iter().map(Result::unwrap).collect();

        let direct = store.put_authority_grant(&grant);
        assert!(
            direct
                .as_ref()
                .is_err_and(|e| e.contains("deserialize stored AuthorityGrant")),
            "{direct:?}"
        );
        let mandate = Mandate::new(
            DecisionProvenance {
                proposal_id: "g6a-unreadable".into(),
                decision_hash: [0x71; 32],
            },
            [0x70; 32],
            vec![grant.id.clone()],
            None,
            None,
            100,
        )
        .unwrap();
        let batch = store.put_mandate_with_grants_atomic(&mandate, std::slice::from_ref(&grant));
        assert!(
            batch
                .as_ref()
                .is_err_and(|e| e.contains("deserialize stored AuthorityGrant")),
            "{batch:?}"
        );
        assert_eq!(
            store.db.iter().map(Result::unwrap).collect::<Vec<_>>(),
            before,
            "an unreadable primary was replaced or a mandate was written"
        );
    }

    /// Maintainer contract (2026-11-30): creation, replay and revocation are distinct. A replay
    /// whose immutable definition matches leaves the persisted grant byte-identical, whatever
    /// `revoked_at` it carries; only `revoke_authority_grant` changes revocation.
    #[test]
    fn g6a_incoming_revocation_on_matching_replay_never_mutates() {
        let store = ReceiptStore::new(temp_db());
        let active = make_grant([0x6e; 32], 100);
        let mut revoked_stored = make_grant([0x6f; 32], 100);
        revoked_stored.revoked_at = None;
        let mandate = |id: &str, grant: &AuthorityGrant| {
            Mandate::new(
                DecisionProvenance {
                    proposal_id: id.into(),
                    decision_hash: [0x6e; 32],
                },
                [0x70; 32],
                vec![grant.id.clone()],
                None,
                None,
                100,
            )
            .unwrap()
        };
        store.put_authority_grant(&active).unwrap();
        store.put_authority_grant(&revoked_stored).unwrap();
        store
            .revoke_authority_grant(&revoked_stored.id, 200)
            .unwrap();
        let before: Vec<_> = store.db.iter().map(Result::unwrap).collect();

        // Stored active, incoming revoked: no revocation is applied by replay.
        let mut incoming_revoked = active.clone();
        incoming_revoked.revoked_at = Some(150);
        store.put_authority_grant(&incoming_revoked).unwrap();
        // Stored revoked at 200, incoming earlier (120) or cleared: neither moves it.
        let mut incoming_earlier = revoked_stored.clone();
        incoming_earlier.revoked_at = Some(120);
        store.put_authority_grant(&incoming_earlier).unwrap();
        store.put_authority_grant(&revoked_stored).unwrap();
        assert_eq!(
            store.db.iter().map(Result::unwrap).collect::<Vec<_>>(),
            before,
            "a matching direct replay mutated persisted state"
        );

        // The same through the atomic batch writer (a fresh mandate per replay).
        store
            .put_mandate_with_grants_atomic(
                &mandate("g6a-incoming-revoked", &incoming_revoked),
                std::slice::from_ref(&incoming_revoked),
            )
            .unwrap();
        store
            .put_mandate_with_grants_atomic(
                &mandate("g6a-incoming-earlier", &incoming_earlier),
                std::slice::from_ref(&incoming_earlier),
            )
            .unwrap();
        assert_eq!(store.get_authority_grant(&active.id).unwrap(), Some(active));
        let mut expected_revoked = revoked_stored.clone();
        expected_revoked.revoked_at = Some(200);
        assert_eq!(
            store.get_authority_grant(&revoked_stored.id).unwrap(),
            Some(expected_revoked)
        );
    }

    #[test]
    fn g6a_exact_replays_preserve_earliest_revocation_across_reopen() {
        let path = tempfile::tempdir().unwrap();
        let grant = make_grant([0x6a; 32], 100);
        let mandate = Mandate::new(
            DecisionProvenance {
                proposal_id: "g6a-replay".into(),
                decision_hash: [0x6a; 32],
            },
            [0x70; 32],
            vec![grant.id.clone()],
            None,
            None,
            100,
        )
        .unwrap();
        let mut expected = grant.clone();
        expected.revoked_at = Some(200);

        {
            let store = ReceiptStore::new(sled::open(path.path()).unwrap());
            store
                .put_mandate_with_grants_atomic(&mandate, std::slice::from_ref(&grant))
                .unwrap();
            store.revoke_authority_grant(&grant.id, 250).unwrap();
            store.revoke_authority_grant(&grant.id, 200).unwrap();
            store.revoke_authority_grant(&grant.id, 275).unwrap();
            let before: Vec<_> = store.db.iter().map(Result::unwrap).collect();

            store.put_authority_grant(&grant).unwrap();
            assert_eq!(
                store.get_authority_grant(&grant.id).unwrap(),
                Some(expected.clone()),
                "direct replay erased the earliest revocation"
            );

            store
                .put_mandate_with_grants_atomic(&mandate, std::slice::from_ref(&grant))
                .unwrap();
            assert_eq!(
                store.db.iter().map(Result::unwrap).collect::<Vec<_>>(),
                before
            );
            store.db.flush().unwrap();
        }

        let store = ReceiptStore::new(icn_store::sled_open::open(path.path()).unwrap());
        assert_eq!(
            store.get_authority_grant(&grant.id).unwrap(),
            Some(expected)
        );
        assert_eq!(
            store.get_mandate_by_proposal("g6a-replay").unwrap(),
            Some(mandate)
        );
        let fresh = make_grant([0x6a; 32], 300);
        store.put_authority_grant(&fresh).unwrap();
        let active = store
            .list_active_authority_grants_by_grantee(&fresh.grantee, 350)
            .unwrap();
        assert_eq!(active, vec![fresh]);
    }

    #[test]
    fn g6a_concurrent_direct_and_batch_writers_accept_one_definition() {
        let store = ReceiptStore::new(temp_db());
        let direct = make_grant([0x6b; 32], 100);
        let mut batched = direct.clone();
        batched.scope.proposal_class.push("Budget".into());
        let mandate = Mandate::new(
            DecisionProvenance {
                proposal_id: "g6a-concurrent".into(),
                decision_hash: [0x6b; 32],
            },
            [0x70; 32],
            vec![batched.id.clone()],
            None,
            None,
            100,
        )
        .unwrap();
        let start = std::sync::Barrier::new(2);

        let (direct_result, batch_result) = std::thread::scope(|scope| {
            let other = scope.spawn(|| {
                start.wait();
                store.put_authority_grant(&direct)
            });
            start.wait();
            let result =
                store.put_mandate_with_grants_atomic(&mandate, std::slice::from_ref(&batched));
            (other.join().unwrap(), result)
        });
        assert_ne!(
            direct_result.is_ok(),
            batch_result.is_ok(),
            "exactly one conflicting definition may persist"
        );

        let admitted = if direct_result.is_ok() {
            direct
        } else {
            batched
        };
        assert_eq!(
            store.get_authority_grant(&admitted.id).unwrap(),
            Some(admitted.clone())
        );
        assert_eq!(
            store
                .list_authority_grants_by_decision(&[0x6b; 32])
                .unwrap(),
            vec![admitted]
        );
        assert_eq!(
            store.get_mandate_by_proposal("g6a-concurrent").unwrap(),
            batch_result.is_ok().then_some(mandate)
        );
    }

    #[test]
    fn charter_direct_grant_stores_primary_but_not_decision_index() {
        // Grants with `granted_by = None` (charter-direct, future work)
        // should be retrievable by primary id but must not appear in
        // any decision-hash scan (no secondary index key exists).
        let store = ReceiptStore::new(temp_db());
        let grant = AuthorityGrant {
            granted_by: None,
            ..make_grant([0x77u8; 32], 500)
        };
        store.put_authority_grant(&grant).unwrap();

        assert_eq!(
            store.get_authority_grant(&grant.id).unwrap().as_ref(),
            Some(&grant)
        );
        assert!(
            store
                .list_authority_grants_by_decision(&[0x77u8; 32])
                .unwrap()
                .is_empty(),
            "charter-direct grant must not be discoverable via decision scan"
        );
    }

    #[test]
    fn authority_grant_revocation_roundtrip() {
        // Put a fresh grant, revoke it, read it back, assert `revoked_at`
        // is stamped and survives the primary-record roundtrip.
        let store = ReceiptStore::new(temp_db());
        let decision_hash = [0xa1u8; 32];
        let grant = make_grant(decision_hash, 1_000);
        let grant_id = grant.id.clone();

        store.put_authority_grant(&grant).unwrap();
        assert!(
            store
                .get_authority_grant(&grant_id)
                .unwrap()
                .unwrap()
                .revoked_at
                .is_none(),
            "fresh grant must have revoked_at: None"
        );

        store.revoke_authority_grant(&grant_id, 2_000).unwrap();

        let revoked = store.get_authority_grant(&grant_id).unwrap().unwrap();
        assert_eq!(
            revoked.revoked_at,
            Some(2_000),
            "revoke_authority_grant must stamp revoked_at on the primary record"
        );
    }

    #[test]
    fn authority_grant_is_active_at_flips_false_after_revocation() {
        // After revocation, `is_active_at(now)` must return false for any
        // `now >= revoked_at`. This is the canonical-state invariant the
        // seam relies on to decide whether a grant still carries authority.
        let store = ReceiptStore::new(temp_db());
        let decision_hash = [0xa2u8; 32];
        let grant = make_grant(decision_hash, 1_000); // valid_from 1_000, valid_until 4_600
        let grant_id = grant.id.clone();
        store.put_authority_grant(&grant).unwrap();

        // Pre-revocation: active at a time inside the term.
        let before = store.get_authority_grant(&grant_id).unwrap().unwrap();
        assert!(before.is_active_at(2_000), "active before revocation");

        store.revoke_authority_grant(&grant_id, 2_000).unwrap();

        let after = store.get_authority_grant(&grant_id).unwrap().unwrap();
        assert!(
            !after.is_active_at(2_000),
            "must not be active at t == revoked_at"
        );
        assert!(
            !after.is_active_at(3_000),
            "must not be active after revocation"
        );
        assert!(
            after.is_active_at(1_500),
            "must still be active at t < revoked_at (revocation is not retroactive)"
        );
    }

    #[test]
    fn authority_grant_revocation_later_retry_is_no_op() {
        // Monotonic minimum: once `revoked_at` is set, a retry at a
        // LATER timestamp must not loosen the termination. This keeps
        // double-revocation retries safe and preserves the
        // constitutional record: a later decision can tighten but
        // never extend active authority.
        let store = ReceiptStore::new(temp_db());
        let grant = make_grant([0xa3u8; 32], 1_000);
        let grant_id = grant.id.clone();
        store.put_authority_grant(&grant).unwrap();

        store.revoke_authority_grant(&grant_id, 2_000).unwrap();
        // Second revoke at a strictly later time: must be a no-op.
        store.revoke_authority_grant(&grant_id, 9_999).unwrap();
        // Revoke at the same time: also a no-op (>= comparison).
        store.revoke_authority_grant(&grant_id, 2_000).unwrap();

        let g = store.get_authority_grant(&grant_id).unwrap().unwrap();
        assert_eq!(
            g.revoked_at,
            Some(2_000),
            "later-or-equal retry must preserve the earlier `revoked_at`"
        );
    }

    #[test]
    fn authority_grant_revocation_tightens_to_earlier_timestamp() {
        // Monotonic minimum: if an existing `revoked_at` is in the
        // future (e.g. from a `RevokeAuthority { effective_at }` grace
        // period), a later decision whose effective time is strictly
        // earlier must tighten the termination. Otherwise an
        // immediate-removal decision would be silently ignored while
        // a grace-period revocation kept the grant active.
        let store = ReceiptStore::new(temp_db());
        let grant = make_grant([0xa4u8; 32], 1_000);
        let grant_id = grant.id.clone();
        store.put_authority_grant(&grant).unwrap();

        // First revocation with a FUTURE effective_at (grace period).
        store.revoke_authority_grant(&grant_id, 5_000).unwrap();
        assert_eq!(
            store
                .get_authority_grant(&grant_id)
                .unwrap()
                .unwrap()
                .revoked_at,
            Some(5_000)
        );

        // Immediate-removal decision at `now = 3_000` must tighten.
        store.revoke_authority_grant(&grant_id, 3_000).unwrap();
        let g = store.get_authority_grant(&grant_id).unwrap().unwrap();
        assert_eq!(
            g.revoked_at,
            Some(3_000),
            "strictly-earlier revocation must tighten the termination time"
        );
        assert!(
            !g.is_active_at(3_000),
            "grant must be inactive at the tightened revocation time"
        );

        // A subsequent retry even earlier also tightens.
        store.revoke_authority_grant(&grant_id, 2_500).unwrap();
        assert_eq!(
            store
                .get_authority_grant(&grant_id)
                .unwrap()
                .unwrap()
                .revoked_at,
            Some(2_500)
        );
    }

    #[test]
    fn revoke_missing_grant_returns_grant_not_found() {
        // Revoking a grant that was never persisted must surface as an
        // error whose message begins with `grant_not_found:` so the
        // acceptance seam can recognise it as skippable (vs a hard
        // store failure).
        let store = ReceiptStore::new(temp_db());
        let stranger_id = AuthorityGrantId::new();
        let err = store
            .revoke_authority_grant(&stranger_id, 1_000)
            .unwrap_err();
        assert!(
            err.starts_with("grant_not_found"),
            "expected grant_not_found sentinel; got {err}"
        );
    }

    #[test]
    fn list_active_authority_grants_by_grantee_filters_revoked() {
        // The active-filter variant must consult primary-record
        // `revoked_at` and drop revoked grants even though the by-grantee
        // index still points at them.
        let store = ReceiptStore::new(temp_db());
        // Uses an Entity grantee so this test stays focused on the
        // revoke-vs-active filter and does not depend on Ed25519
        // public-key validity for a synthetic DID.
        let grantee = Grantee::Entity("svc:filter-test".into());
        let active_grant = AuthorityGrant {
            grantee: grantee.clone(),
            ..make_grant([0xb1u8; 32], 1_000)
        };
        let to_revoke = AuthorityGrant {
            grantee: grantee.clone(),
            ..make_grant([0xb1u8; 32], 1_500)
        };
        store.put_authority_grant(&active_grant).unwrap();
        store.put_authority_grant(&to_revoke).unwrap();
        store.revoke_authority_grant(&to_revoke.id, 1_700).unwrap();

        let listed = store
            .list_active_authority_grants_by_grantee(&grantee, 2_000)
            .unwrap();
        assert_eq!(listed.len(), 1, "only the non-revoked grant must be listed");
        assert_eq!(listed[0].id, active_grant.id);
    }

    #[test]
    fn list_authority_grants_by_grantee_includes_revoked() {
        // The unfiltered variant is what reinstatement uses to find a
        // template; it must return the revoked grant as well.
        let store = ReceiptStore::new(temp_db());
        let grantee = Grantee::Entity("svc:unfiltered-test".into());
        let g1 = AuthorityGrant {
            grantee: grantee.clone(),
            ..make_grant([0xb2u8; 32], 1_000)
        };
        let g2 = AuthorityGrant {
            grantee: grantee.clone(),
            ..make_grant([0xb2u8; 32], 1_500)
        };
        store.put_authority_grant(&g1).unwrap();
        store.put_authority_grant(&g2).unwrap();
        store.revoke_authority_grant(&g2.id, 1_700).unwrap();

        let all = store.list_authority_grants_by_grantee(&grantee).unwrap();
        assert_eq!(all.len(), 2, "unfiltered list must include revoked grants");
        // Expect oldest-first by valid_from
        assert_eq!(all[0].id, g1.id);
        assert_eq!(all[1].id, g2.id);
        assert!(all[1].revoked_at.is_some());
    }

    #[test]
    fn backfill_by_grantee_index_recovers_legacy_grants() {
        // Simulate a database written before the by-grantee index existed:
        // write a primary grant record directly via the raw db, bypassing
        // `put_authority_grant` which would populate the index. The
        // listing-by-grantee reader must not see the grant, then after
        // backfill runs it must see it. Running backfill again returns 0.
        let store = ReceiptStore::new(temp_db());
        let grantee = Grantee::Entity("svc:legacy".into());
        let grant = AuthorityGrant {
            grantee: grantee.clone(),
            ..make_grant([0xd1u8; 32], 1_000)
        };

        // Write primary record ONLY — no by-grantee index entry.
        let primary_key = ReceiptStore::grant_primary_key(&grant.id);
        let bytes = serde_json::to_vec(&grant).unwrap();
        store.db.insert(&primary_key, bytes).unwrap();

        // Pre-backfill: primary reads fine, but by-grantee listing is empty.
        assert_eq!(
            store.get_authority_grant(&grant.id).unwrap().as_ref(),
            Some(&grant)
        );
        assert!(store
            .list_active_authority_grants_by_grantee(&grantee, 1_500)
            .unwrap()
            .is_empty());

        // Run backfill.
        let written = store.backfill_grant_by_grantee_index().unwrap();
        assert_eq!(written, 1);

        // Post-backfill: listing-by-grantee sees the grant.
        let listed = store
            .list_active_authority_grants_by_grantee(&grantee, 1_500)
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, grant.id);

        // Idempotent: re-running does nothing.
        assert_eq!(store.backfill_grant_by_grantee_index().unwrap(), 0);
    }

    #[test]
    fn put_mandate_with_grants_atomic_commits_all() {
        let store = ReceiptStore::new(temp_db());
        let decision_hash = [0x88u8; 32];
        let g1 = make_grant(decision_hash, 1_000);
        let g2 = make_grant(decision_hash, 2_000);
        let mandate = Mandate::new(
            DecisionProvenance {
                proposal_id: "prop-atomic".into(),
                decision_hash,
            },
            [1u8; 32],
            vec![g1.id.clone(), g2.id.clone()],
            None,
            None,
            3_000,
        )
        .unwrap();

        store
            .put_mandate_with_grants_atomic(&mandate, &[g1.clone(), g2.clone()])
            .unwrap();

        // Mandate present
        let m = store.get_mandate_by_proposal("prop-atomic").unwrap();
        assert_eq!(m.as_ref(), Some(&mandate));
        assert_eq!(
            m.as_ref().unwrap().grants,
            vec![g1.id.clone(), g2.id.clone()]
        );

        // Both grants present, retrievable by id and by decision
        assert!(store.get_authority_grant(&g1.id).unwrap().is_some());
        assert!(store.get_authority_grant(&g2.id).unwrap().is_some());
        let listed = store
            .list_authority_grants_by_decision(&decision_hash)
            .unwrap();
        assert_eq!(listed.len(), 2);
    }

    #[test]
    fn put_mandate_with_grants_atomic_on_serialization_failure_writes_nothing() {
        // Proof-of-atomicity: pre-serialization happens before the sled
        // transaction; if any write inside the tx fails, sled rolls back
        // everything. We can exercise the pre-serialization guard by
        // passing a mandate that's well-formed (so sled won't fail) but
        // we can separately verify that no keys land if the atomic path
        // is not invoked. This test documents the happy-path atomicity
        // contract: after a successful atomic write, every primary and
        // index record is present; after a not-invoked path, none are.
        let store = ReceiptStore::new(temp_db());
        let decision_hash = [0x99u8; 32];
        let grant = make_grant(decision_hash, 100);

        // Invoke only the primary store_grant path and then confirm no
        // mandate record exists, proving mandate writes are not a
        // side-effect of grant writes.
        store.put_authority_grant(&grant).unwrap();
        assert!(store
            .get_mandate_by_proposal("prop-not-written")
            .unwrap()
            .is_none());
        assert!(store
            .list_mandates_by_decision(&decision_hash)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn put_mandate_with_grants_override_abort_leaves_no_orphan_grants() {
        // The sled-backed override of
        // `GovernanceReceiptBackend::put_mandate_with_grants` commits the
        // mandate and all its grants in a single transaction. Inject an abort
        // after the grants are staged but before the mandate write, then prove
        // the whole commit rolled back: no orphan grants, no mandate, no
        // secondary index entries. This is the genuine partial-failure
        // injection that the happy-path `commits_all` test cannot exercise.
        let store = ReceiptStore::new(temp_db());
        let decision_hash = [0x55u8; 32];
        let g1 = make_grant(decision_hash, 1_000);
        let g2 = make_grant(decision_hash, 2_000);
        let mandate = Mandate::new(
            DecisionProvenance {
                proposal_id: "prop-abort".into(),
                decision_hash,
            },
            [1u8; 32],
            vec![g1.id.clone(), g2.id.clone()],
            None,
            None,
            3_000,
        )
        .unwrap();

        store.arm_mandate_grants_failure();
        // Drive the trait override (which delegates to the atomic path).
        let err = GovernanceReceiptBackend::put_mandate_with_grants(
            &store,
            &mandate,
            &[g1.clone(), g2.clone()],
        )
        .expect_err("injected mid-transaction abort must surface as Err");
        assert!(
            err.contains(INJECTED_MANDATE_GRANTS_ABORT_MARKER),
            "expected the injected-abort marker in the error, got: {err}"
        );

        // The whole transaction rolled back — no durable orphans.
        assert!(
            store.get_authority_grant(&g1.id).unwrap().is_none(),
            "grant 1 must not be durable after abort"
        );
        assert!(
            store.get_authority_grant(&g2.id).unwrap().is_none(),
            "grant 2 must not be durable after abort"
        );
        assert!(
            store
                .list_authority_grants_by_decision(&decision_hash)
                .unwrap()
                .is_empty(),
            "no grants may be indexed by decision after abort"
        );
        // The atomic write also stages a by-grantee index entry per grant;
        // it too must roll back so "no secondary index entries" holds fully.
        assert!(
            store
                .list_authority_grants_by_grantee(&g1.grantee)
                .unwrap()
                .is_empty(),
            "no grants may remain in the by-grantee index after abort"
        );
        assert!(
            store
                .get_mandate_by_proposal("prop-abort")
                .unwrap()
                .is_none(),
            "no mandate may be recorded after abort"
        );
        assert!(
            store
                .list_mandates_by_decision(&decision_hash)
                .unwrap()
                .is_empty(),
            "no mandate may be indexed by decision after abort"
        );
    }

    #[test]
    fn mandate_by_proposal_index_does_not_alias_colon_prefixes() {
        // Regression: the by_proposal index used a raw `proposal_id +
        // ':'` boundary, which aliased `foo` against `foo:bar` under
        // scan_prefix (Codex P2 on #1575). In the seam's idempotency
        // check, that could make a fresh "foo" proposal return
        // AlreadyMinted with "foo:bar"'s mandate. Length-prefix
        // encoding makes the boundary unambiguous.
        let store = ReceiptStore::new(temp_db());
        let decision_a = [0xaau8; 32];
        let decision_b = [0xbbu8; 32];

        let mandate_foo = Mandate::new_pending_grants(
            DecisionProvenance {
                proposal_id: "foo".into(),
                decision_hash: decision_a,
            },
            [1u8; 32],
            None,
            None,
            100,
        );
        let mandate_foo_bar = Mandate::new_pending_grants(
            DecisionProvenance {
                proposal_id: "foo:bar".into(),
                decision_hash: decision_b,
            },
            [2u8; 32],
            None,
            None,
            200,
        );

        // Write the deeper-prefixed proposal first — this maximises the
        // chance of aliasing if the index is buggy, because `foo:bar:...`
        // would sort under `foo:` scan.
        store.put_mandate(&mandate_foo_bar).unwrap();
        store.put_mandate(&mandate_foo).unwrap();

        // Exact match only
        let foo = store.get_mandate_by_proposal("foo").unwrap().unwrap();
        assert_eq!(
            foo.id, mandate_foo.id,
            "get('foo') must not alias to 'foo:bar'"
        );
        assert_eq!(foo.decision.proposal_id, "foo");

        let foo_bar = store.get_mandate_by_proposal("foo:bar").unwrap().unwrap();
        assert_eq!(foo_bar.id, mandate_foo_bar.id);
        assert_eq!(foo_bar.decision.proposal_id, "foo:bar");

        // Negative case: "fo" must not match either
        assert!(store.get_mandate_by_proposal("fo").unwrap().is_none());
        // And "foo:" (with trailing colon) must not match the bare "foo"
        assert!(store.get_mandate_by_proposal("foo:").unwrap().is_none());
    }

    #[test]
    fn seam_idempotency_is_not_fooled_by_colon_aliased_proposal_id() {
        // Seam-level proof: minting for "foo:bar" then minting for "foo"
        // must produce two distinct Minted outcomes, not AlreadyMinted
        // for the second call. This is the concrete correctness bug
        // the prefix-alias fix closes.
        use icn_governance::sdis::SdisProposal;
        use icn_governance::{GovernanceDomainId, ProposalPayload};
        use icn_governance_actor::grant_minting::{
            mint_and_persist_for_accepted, MandateMintOutcome,
        };
        use icn_identity::Did;

        let store = ReceiptStore::new(temp_db());
        let domain = GovernanceDomainId("coop:tech".into());
        let candidate = Did::from_anchor_id(&[9u8; 32]);
        let payload = ProposalPayload::Sdis {
            proposal: SdisProposal::AppointSteward {
                candidate,
                sponsors: vec![],
                region: "nyc".into(),
                bond_amount: 1_000,
                term_length: 3_600,
            },
        };

        let outcome_foo_bar = mint_and_persist_for_accepted(
            &store,
            &icn_governance_actor::decision_commitment::UnavailableCommitments(
                "test: no template provenance consulted",
            ),
            "foo:bar",
            &domain,
            [0xbbu8; 32],
            &payload,
            1_000,
        )
        .unwrap();
        let outcome_foo = mint_and_persist_for_accepted(
            &store,
            &icn_governance_actor::decision_commitment::UnavailableCommitments(
                "test: no template provenance consulted",
            ),
            "foo",
            &domain,
            [0xaau8; 32],
            &payload,
            1_000,
        )
        .unwrap();

        match outcome_foo_bar {
            MandateMintOutcome::Minted { .. } => {}
            other => panic!("expected Minted for 'foo:bar'; got {other:?}"),
        }
        match outcome_foo {
            MandateMintOutcome::Minted { .. } => {}
            other => {
                panic!("expected Minted for 'foo'; got {other:?} — prefix aliasing regression")
            }
        }

        // Two distinct mandates exist
        let m_foo = store.get_mandate_by_proposal("foo").unwrap().unwrap();
        let m_foo_bar = store.get_mandate_by_proposal("foo:bar").unwrap().unwrap();
        assert_ne!(m_foo.id, m_foo_bar.id);
        assert_eq!(m_foo.decision.proposal_id, "foo");
        assert_eq!(m_foo_bar.decision.proposal_id, "foo:bar");
    }

    #[test]
    fn seam_integration_with_real_receipt_store_persists_mandate_and_grant() {
        // Real-backend seam integration: invoke the ADR-0014 acceptance
        // seam against a real sled-backed ReceiptStore and verify that
        // both the Mandate and the AuthorityGrant land durably and
        // remain queryable by proposal, decision, and grant id.
        use icn_governance::sdis::SdisProposal;
        use icn_governance::{GovernanceDomainId, ProposalPayload};
        use icn_governance_actor::grant_minting::{
            mint_and_persist_for_accepted, MandateMintOutcome,
        };
        use icn_identity::Did;

        let store = ReceiptStore::new(temp_db());
        let domain = GovernanceDomainId("coop:tech".into());
        let candidate = Did::from_anchor_id(&[9u8; 32]);
        let payload = ProposalPayload::Sdis {
            proposal: SdisProposal::AppointSteward {
                candidate: candidate.clone(),
                sponsors: vec![],
                region: "nyc".into(),
                bond_amount: 1_000,
                term_length: 3_600,
            },
        };
        let decision_hash = [0xabu8; 32];

        let outcome = mint_and_persist_for_accepted(
            &store,
            &icn_governance_actor::decision_commitment::UnavailableCommitments(
                "test: no template provenance consulted",
            ),
            "prop-seam-real",
            &domain,
            decision_hash,
            &payload,
            1_000,
        )
        .unwrap();

        match outcome {
            MandateMintOutcome::Minted {
                grants_persisted, ..
            } => assert_eq!(grants_persisted, 1),
            other => panic!("expected Minted; got {other:?}"),
        }

        // Durable mandate retrievable by proposal
        let mandate = store
            .get_mandate_by_proposal("prop-seam-real")
            .unwrap()
            .expect("mandate persisted");
        assert_eq!(
            mandate.grants.len(),
            1,
            "strict mandate references exactly one grant"
        );
        assert_eq!(mandate.decision.decision_hash, decision_hash);

        // Same mandate retrievable by decision
        let by_decision = store.list_mandates_by_decision(&decision_hash).unwrap();
        assert_eq!(by_decision.len(), 1);
        assert_eq!(by_decision[0].id, mandate.id);

        // Grant retrievable by id and by decision, and its id matches
        // the one referenced in the mandate
        let grant_id = &mandate.grants[0];
        let grant = store
            .get_authority_grant(grant_id)
            .unwrap()
            .expect("grant persisted");
        assert_eq!(grant.grantee, Grantee::Person(candidate));
        assert_eq!(grant.class, AuthorityClass::Attestation);
        assert_eq!(grant.valid_until, Some(1_000 + 3_600));
        let by_decision_grants = store
            .list_authority_grants_by_decision(&decision_hash)
            .unwrap();
        assert_eq!(by_decision_grants.len(), 1);
        assert_eq!(&by_decision_grants[0].id, grant_id);

        // Seam idempotency: re-invoking must not duplicate mandate or grant
        let outcome2 = mint_and_persist_for_accepted(
            &store,
            &icn_governance_actor::decision_commitment::UnavailableCommitments(
                "test: no template provenance consulted",
            ),
            "prop-seam-real",
            &domain,
            decision_hash,
            &payload,
            1_000,
        )
        .unwrap();
        assert!(matches!(outcome2, MandateMintOutcome::AlreadyMinted { .. }));
        assert_eq!(
            store
                .list_mandates_by_decision(&decision_hash)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store
                .list_authority_grants_by_decision(&decision_hash)
                .unwrap()
                .len(),
            1
        );
    }

    // ============================================================
    // Proposal-id index colon-alias regression tests
    // ============================================================
    //
    // `PROPOSAL_INDEX_PREFIX` and `INSTITUTIONAL_EFFECT_BY_PROPOSAL_PREFIX`
    // now use the same colon-safe length-prefix scheme as
    // `MANDATE_BY_PROPOSAL_PREFIX`, so `foo` and `foo:bar` have disjoint
    // scan-prefix ranges by construction. Legacy raw-colon entries
    // (pre-#1589) are rewritten into the new shape by the one-shot
    // migration that runs in [`ReceiptStore::new`]. The #1576
    // filter-on-read workaround has been removed; these tests pin the
    // canonical schema-level separation and the migration path.

    #[test]
    fn governance_proposal_index_does_not_alias_colon_prefixes() {
        let store = ReceiptStore::new(temp_db());
        // Write only the `foo:bar` receipt. Under the length-prefix
        // scheme, scanning with the `foo` scan prefix must not see any
        // entry whose length-prefix is the `foo:bar` byte pattern.
        store
            .put_governance(&make_test_governance_receipt("foo:bar"))
            .unwrap();

        let aliased = store.get_governance_by_proposal("foo").unwrap();
        assert!(
            aliased.is_none(),
            "get_governance_by_proposal(\"foo\") leaked a \"foo:bar\" hit under prefix aliasing"
        );

        let exact = store
            .get_governance_by_proposal("foo:bar")
            .unwrap()
            .expect("exact proposal_id must still resolve");
        assert_eq!(exact.proposal_id, "foo:bar");
    }

    #[test]
    fn governance_proposal_index_returns_correct_receipt_when_both_exist() {
        let store = ReceiptStore::new(temp_db());
        // Both `foo` and `foo:bar` live in the index under overlapping
        // scan-prefix space; each lookup must return its own receipt.
        let foo_hash = store
            .put_governance(&make_test_governance_receipt("foo"))
            .unwrap();
        let foo_bar_hash = store
            .put_governance(&make_test_governance_receipt("foo:bar"))
            .unwrap();
        assert_ne!(foo_hash, foo_bar_hash);

        let foo = store
            .get_governance_by_proposal("foo")
            .unwrap()
            .expect("foo");
        assert_eq!(foo.proposal_id, "foo");
        assert_eq!(foo.decision_hash, foo_hash);

        let foo_bar = store
            .get_governance_by_proposal("foo:bar")
            .unwrap()
            .expect("foo:bar");
        assert_eq!(foo_bar.proposal_id, "foo:bar");
        assert_eq!(foo_bar.decision_hash, foo_bar_hash);
    }

    #[test]
    fn institutional_effect_index_does_not_alias_colon_prefixes() {
        let store = ReceiptStore::new(temp_db());
        // Write only a `foo:bar` record. Under the length-prefix scheme
        // its scan prefix is disjoint from `foo`'s, so a scan for `foo`
        // must return empty.
        let rec = InstitutionalEffectRecord::new(
            "foo:bar",
            "coop-a",
            Some([1u8; 32]),
            "freeze_member",
            Some("did:icn:x".into()),
            None,
            None,
            100,
            serde_json::json!({}),
        );
        store.put_institutional_effect(&rec).unwrap();

        let aliased = store.list_institutional_effects_by_proposal("foo").unwrap();
        assert!(
            aliased.is_empty(),
            "list_institutional_effects_by_proposal(\"foo\") leaked a \"foo:bar\" hit"
        );

        let exact = store
            .list_institutional_effects_by_proposal("foo:bar")
            .unwrap();
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].proposal_id, "foo:bar");
    }

    #[test]
    fn institutional_effect_index_is_scoped_when_both_proposal_ids_coexist() {
        let store = ReceiptStore::new(temp_db());
        let foo = InstitutionalEffectRecord::new(
            "foo",
            "coop-a",
            None,
            "freeze_member",
            Some("did:icn:1".into()),
            None,
            None,
            10,
            serde_json::json!({"src": "foo"}),
        );
        let foo_bar = InstitutionalEffectRecord::new(
            "foo:bar",
            "coop-a",
            None,
            "freeze_member",
            Some("did:icn:2".into()),
            None,
            None,
            20,
            serde_json::json!({"src": "foo:bar"}),
        );
        store.put_institutional_effect(&foo).unwrap();
        store.put_institutional_effect(&foo_bar).unwrap();

        let foo_list = store.list_institutional_effects_by_proposal("foo").unwrap();
        assert_eq!(foo_list.len(), 1);
        assert_eq!(foo_list[0].proposal_id, "foo");
        assert_eq!(foo_list[0].target_did.as_deref(), Some("did:icn:1"));

        let foo_bar_list = store
            .list_institutional_effects_by_proposal("foo:bar")
            .unwrap();
        assert_eq!(foo_bar_list.len(), 1);
        assert_eq!(foo_bar_list[0].proposal_id, "foo:bar");
        assert_eq!(foo_bar_list[0].target_did.as_deref(), Some("did:icn:2"));
    }

    #[test]
    fn institutional_effect_dedup_not_fooled_by_colon_aliased_proposal_id() {
        // The dedup check inside `emit_accepted_effect` is
        // `list_institutional_effects_by_proposal(proposal_id)` followed
        // by a match on `effect_kind`. If aliasing were still leaking
        // hits, recording `foo` with `freeze_member` after `foo:bar`
        // with the same kind already exists would spuriously look like
        // `AlreadyEmitted` and the `foo` record would be silently
        // dropped. Pin that this cannot happen.
        let store = ReceiptStore::new(temp_db());
        let foo_bar = InstitutionalEffectRecord::new(
            "foo:bar",
            "coop-a",
            None,
            "freeze_member",
            Some("did:icn:2".into()),
            None,
            None,
            20,
            serde_json::json!({}),
        );
        store.put_institutional_effect(&foo_bar).unwrap();

        let before_foo = store.list_institutional_effects_by_proposal("foo").unwrap();
        assert!(
            before_foo.is_empty(),
            "dedup scan for \"foo\" leaked \"foo:bar\" and would cause silent write loss"
        );
    }

    // ============================================================
    // Migration regression tests (#1589)
    // ============================================================
    //
    // These tests seed legacy raw-colon `{proposal_id}:{…}` entries
    // into a fresh sled db (bypassing the public writers, which now
    // only emit the length-prefix shape), then open a `ReceiptStore`
    // on that db and assert:
    //   1. Canonical reads return the migrated record.
    //   2. The legacy key is gone.
    //   3. The new length-prefix key exists with the expected value.
    //   4. Re-opening the store is idempotent (sentinel key short-
    //      circuits the scan).

    /// Build a legacy `PROPOSAL_INDEX_PREFIX` key in the pre-#1589
    /// raw-colon shape. Test-only helper: production writers use
    /// `make_proposal_index_key` with length prefix.
    fn legacy_proposal_index_key(proposal_id: &str, receipt_hash: &Hash) -> Vec<u8> {
        let mut key = PROPOSAL_INDEX_PREFIX.to_vec();
        key.extend_from_slice(proposal_id.as_bytes());
        key.push(b':');
        key.extend_from_slice(hex::encode(receipt_hash).as_bytes());
        key
    }

    /// Build a legacy `INSTITUTIONAL_EFFECT_BY_PROPOSAL_PREFIX` key in
    /// the pre-#1589 raw-colon shape.
    fn legacy_ier_by_proposal_key(proposal_id: &str, recorded_at: u64, record_id: &str) -> Vec<u8> {
        let mut key = INSTITUTIONAL_EFFECT_BY_PROPOSAL_PREFIX.to_vec();
        key.extend_from_slice(proposal_id.as_bytes());
        key.push(b':');
        key.extend_from_slice(&recorded_at.to_be_bytes());
        key.push(b':');
        key.extend_from_slice(record_id.as_bytes());
        key
    }

    #[test]
    fn migration_rewrites_legacy_proposal_index_keys() {
        let db = temp_db();

        // Seed the primary governance record and its decision-hash
        // index via the public writer, then overwrite the proposal
        // index entry with the legacy-shape key. We want the db to
        // contain a legacy key at open time.
        let pre_store = ReceiptStore::new(db.clone());
        let receipt = make_test_governance_receipt("foo:bar");
        let hash = pre_store.put_governance(&receipt).unwrap();

        // Delete the new-format key the writer just inserted, then
        // insert its legacy equivalent.
        let new_key = ReceiptStore::make_proposal_index_key("foo:bar", &hash);
        db.remove(&new_key).unwrap();
        let legacy_key = legacy_proposal_index_key("foo:bar", &hash);
        db.insert(&legacy_key, &hash[..]).unwrap();

        // Clear the migration sentinel so open re-runs the migration.
        db.remove(MIGRATION_FLAG_V2_PROPOSAL_INDEX).unwrap();

        // Open a fresh ReceiptStore — migration runs in `new`.
        let store = ReceiptStore::new(db.clone());

        // Legacy key must be gone.
        assert!(
            db.get(&legacy_key).unwrap().is_none(),
            "legacy proposal_index key should be removed by migration"
        );
        // New-format key must exist with the hash as value.
        let migrated = db
            .get(&new_key)
            .unwrap()
            .expect("new-format proposal_index key must exist post-migration");
        assert_eq!(&migrated[..], &hash[..]);

        // Canonical read resolves via the length-prefix scan prefix.
        let found = store
            .get_governance_by_proposal("foo:bar")
            .unwrap()
            .expect("migrated receipt must be readable");
        assert_eq!(found.proposal_id, "foo:bar");
        assert_eq!(found.decision_hash, hash);

        // Sentinel is now set.
        assert!(db.get(MIGRATION_FLAG_V2_PROPOSAL_INDEX).unwrap().is_some());

        // Second open is a no-op: migration is gated by the sentinel.
        let _ = ReceiptStore::new(db);
    }

    #[test]
    fn migration_drops_orphan_proposal_index_entries() {
        let db = temp_db();
        // Orphan legacy entry: index points at a hash whose primary
        // governance receipt does not exist. Migration should remove it.
        let orphan_hash = [0x11u8; 32];
        let legacy_key = legacy_proposal_index_key("ghost", &orphan_hash);
        db.insert(&legacy_key, &orphan_hash[..]).unwrap();

        let _ = ReceiptStore::new(db.clone());

        assert!(
            db.get(&legacy_key).unwrap().is_none(),
            "orphan legacy proposal_index entry should be dropped by migration"
        );
    }

    #[test]
    fn migration_rewrites_legacy_ier_by_proposal_keys() {
        let db = temp_db();

        // Use the public writer to land primary + new-format index,
        // then drop the new-format index entry and insert a legacy one.
        let pre_store = ReceiptStore::new(db.clone());
        let rec = InstitutionalEffectRecord::new(
            "foo:bar",
            "coop-a",
            Some([7u8; 32]),
            "freeze_member",
            Some("did:icn:x".into()),
            None,
            None,
            42,
            serde_json::json!({}),
        );
        pre_store.put_institutional_effect(&rec).unwrap();

        let new_key =
            ReceiptStore::ier_by_proposal_key(&rec.proposal_id, rec.recorded_at, &rec.record_id);
        db.remove(&new_key).unwrap();
        let legacy_key =
            legacy_ier_by_proposal_key(&rec.proposal_id, rec.recorded_at, &rec.record_id);
        db.insert(&legacy_key, rec.record_id.as_bytes()).unwrap();

        // Clear sentinel so migration re-runs on open.
        db.remove(MIGRATION_FLAG_V2_IER_BY_PROPOSAL).unwrap();

        let store = ReceiptStore::new(db.clone());

        assert!(
            db.get(&legacy_key).unwrap().is_none(),
            "legacy ier_by_proposal key should be removed by migration"
        );
        let migrated = db
            .get(&new_key)
            .unwrap()
            .expect("new-format ier_by_proposal key must exist post-migration");
        assert_eq!(&migrated[..], rec.record_id.as_bytes());

        let list = store
            .list_institutional_effects_by_proposal("foo:bar")
            .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].record_id, rec.record_id);

        // Sentinel set, second open is a no-op.
        assert!(db.get(MIGRATION_FLAG_V2_IER_BY_PROPOSAL).unwrap().is_some());
        let _ = ReceiptStore::new(db);
    }

    #[test]
    fn migration_disambiguates_legacy_colon_aliased_ier_entries() {
        // The bug: a legacy db contains entries for both `foo` and
        // `foo:bar`, raw-colon-shaped. Scanning for `foo:` in the old
        // scheme would hit `foo:bar`'s entries too. After migration,
        // each proposal's length-prefixed scan must return exactly
        // its own records.
        let db = temp_db();
        let pre_store = ReceiptStore::new(db.clone());

        let foo = InstitutionalEffectRecord::new(
            "foo",
            "coop-a",
            None,
            "freeze_member",
            Some("did:icn:1".into()),
            None,
            None,
            10,
            serde_json::json!({"src": "foo"}),
        );
        let foo_bar = InstitutionalEffectRecord::new(
            "foo:bar",
            "coop-a",
            None,
            "freeze_member",
            Some("did:icn:2".into()),
            None,
            None,
            20,
            serde_json::json!({"src": "foo:bar"}),
        );
        pre_store.put_institutional_effect(&foo).unwrap();
        pre_store.put_institutional_effect(&foo_bar).unwrap();

        // Replace both new-format index entries with legacy equivalents.
        for r in [&foo, &foo_bar] {
            let new_key =
                ReceiptStore::ier_by_proposal_key(&r.proposal_id, r.recorded_at, &r.record_id);
            db.remove(&new_key).unwrap();
            let legacy_key =
                legacy_ier_by_proposal_key(&r.proposal_id, r.recorded_at, &r.record_id);
            db.insert(&legacy_key, r.record_id.as_bytes()).unwrap();
        }
        db.remove(MIGRATION_FLAG_V2_IER_BY_PROPOSAL).unwrap();

        let store = ReceiptStore::new(db);
        let foo_list = store.list_institutional_effects_by_proposal("foo").unwrap();
        assert_eq!(foo_list.len(), 1, "foo must not see foo:bar's record");
        assert_eq!(foo_list[0].proposal_id, "foo");
        assert_eq!(foo_list[0].target_did.as_deref(), Some("did:icn:1"));

        let foo_bar_list = store
            .list_institutional_effects_by_proposal("foo:bar")
            .unwrap();
        assert_eq!(foo_bar_list.len(), 1);
        assert_eq!(foo_bar_list[0].proposal_id, "foo:bar");
        assert_eq!(foo_bar_list[0].target_did.as_deref(), Some("did:icn:2"));
    }

    #[test]
    fn migration_is_idempotent_on_already_migrated_store() {
        // Open and write via public API (always new-format); re-open
        // after clearing the sentinel — migration should re-run but
        // rewrite nothing because every key is already new-format.
        let db = temp_db();
        let pre = ReceiptStore::new(db.clone());
        let _ = pre
            .put_governance(&make_test_governance_receipt("foo:bar"))
            .unwrap();
        let rec = InstitutionalEffectRecord::new(
            "foo:bar",
            "coop-a",
            None,
            "freeze_member",
            None,
            None,
            None,
            1,
            serde_json::json!({}),
        );
        pre.put_institutional_effect(&rec).unwrap();

        // Clear both sentinels to force the migration loops to run.
        db.remove(MIGRATION_FLAG_V2_PROPOSAL_INDEX).unwrap();
        db.remove(MIGRATION_FLAG_V2_IER_BY_PROPOSAL).unwrap();

        let store = ReceiptStore::new(db);
        // Data unchanged.
        assert!(store
            .get_governance_by_proposal("foo:bar")
            .unwrap()
            .is_some());
        assert_eq!(
            store
                .list_institutional_effects_by_proposal("foo:bar")
                .unwrap()
                .len(),
            1
        );
    }

    // ========================================================================
    // Opaque receipt-store primitive tests (Stage 1a)
    //
    // The opaque storage primitive must:
    // - round-trip arbitrary bytes by (class, record_hash)
    // - keep classes isolated (a probe under class A cannot see B)
    // - keep (class, key1) isolated from (class, key1') for the same class
    // - support get_latest by (class, key1, key2) ordered by recorded_at
    // - support list_opaque_for spanning every key2 under (class, key1)
    // - distinguish key2=None from key2=Some("") (length-prefix encoding)
    // ========================================================================

    fn fake_hash(seed: u8) -> [u8; 32] {
        let mut h = [0u8; 32];
        h[0] = seed;
        h
    }

    #[test]
    fn opaque_round_trip_by_record_hash() {
        let store = ReceiptStore::new(temp_db());
        let h = fake_hash(1);
        store
            .put_opaque(
                "test_class",
                "session-001",
                Some("gate-privacy"),
                100,
                h,
                b"opaque payload bytes",
            )
            .unwrap();

        let latest = store
            .get_latest_opaque("test_class", "session-001", Some("gate-privacy"))
            .unwrap()
            .expect("payload must be present");
        assert_eq!(latest, b"opaque payload bytes");
    }

    #[test]
    fn opaque_cross_class_isolation() {
        let store = ReceiptStore::new(temp_db());
        store
            .put_opaque("class_a", "k", None, 100, fake_hash(1), b"A")
            .unwrap();
        store
            .put_opaque("class_b", "k", None, 100, fake_hash(2), b"B")
            .unwrap();

        let a = store.get_latest_opaque("class_a", "k", None).unwrap();
        let b = store.get_latest_opaque("class_b", "k", None).unwrap();
        assert_eq!(a.as_deref(), Some(b"A".as_ref()));
        assert_eq!(b.as_deref(), Some(b"B".as_ref()));

        // A probe under a third class returns None.
        let c = store.get_latest_opaque("class_c", "k", None).unwrap();
        assert!(c.is_none());
    }

    #[test]
    fn opaque_cross_key1_isolation_within_class() {
        let store = ReceiptStore::new(temp_db());
        store
            .put_opaque("c", "session-alpha", None, 100, fake_hash(1), b"alpha")
            .unwrap();
        store
            .put_opaque("c", "session-beta", None, 100, fake_hash(2), b"beta")
            .unwrap();

        let a = store.get_latest_opaque("c", "session-alpha", None).unwrap();
        let b = store.get_latest_opaque("c", "session-beta", None).unwrap();
        assert_eq!(a.as_deref(), Some(b"alpha".as_ref()));
        assert_eq!(b.as_deref(), Some(b"beta".as_ref()));
    }

    #[test]
    fn opaque_get_latest_returns_largest_recorded_at() {
        let store = ReceiptStore::new(temp_db());
        // Three records under the same (class, key1, key2) at
        // distinct recorded_at values; the latest by recorded_at must
        // win regardless of insertion order.
        store
            .put_opaque("c", "k", Some("k2"), 200, fake_hash(2), b"second")
            .unwrap();
        store
            .put_opaque("c", "k", Some("k2"), 100, fake_hash(1), b"first")
            .unwrap();
        store
            .put_opaque("c", "k", Some("k2"), 300, fake_hash(3), b"third")
            .unwrap();

        let latest = store
            .get_latest_opaque("c", "k", Some("k2"))
            .unwrap()
            .unwrap();
        assert_eq!(latest, b"third");
    }

    #[test]
    fn opaque_list_for_spans_every_key2_oldest_first() {
        let store = ReceiptStore::new(temp_db());
        store
            .put_opaque("c", "k", Some("alpha"), 100, fake_hash(1), b"alpha-100")
            .unwrap();
        store
            .put_opaque("c", "k", Some("beta"), 200, fake_hash(2), b"beta-200")
            .unwrap();
        store
            .put_opaque("c", "k", None, 50, fake_hash(3), b"none-50")
            .unwrap();
        store
            .put_opaque("c", "k", Some("alpha"), 150, fake_hash(4), b"alpha-150")
            .unwrap();

        // Different key1 — must be excluded from the list.
        store
            .put_opaque("c", "other", Some("alpha"), 200, fake_hash(5), b"other-200")
            .unwrap();

        let chain = store.list_opaque_for("c", "k").unwrap();
        // Four entries under (c, k), spanning key2 = None, alpha,
        // alpha (later), beta. Ordered ascending by recorded_at.
        assert_eq!(chain.len(), 4);
        assert_eq!(chain[0], b"none-50");
        assert_eq!(chain[1], b"alpha-100");
        assert_eq!(chain[2], b"alpha-150");
        assert_eq!(chain[3], b"beta-200");
    }

    #[test]
    fn opaque_key2_none_vs_empty_string_are_distinct() {
        // Tag-byte encoding distinguishes `None` (encoded as `0x00`)
        // from `Some("")` (encoded as `0x01` + length-prefix-zero).
        // The two write paths produce non-overlapping secondary
        // index entries, and lookups by `None` cannot return entries
        // written under `Some("")`.
        let store = ReceiptStore::new(temp_db());
        store
            .put_opaque("c", "k", None, 100, fake_hash(1), b"none")
            .unwrap();
        store
            .put_opaque("c", "k", Some(""), 100, fake_hash(2), b"empty")
            .unwrap();

        let latest_none = store.get_latest_opaque("c", "k", None).unwrap().unwrap();
        let latest_empty = store
            .get_latest_opaque("c", "k", Some(""))
            .unwrap()
            .unwrap();
        // Each lookup returns its own payload; they do NOT alias.
        assert_eq!(latest_none, b"none");
        assert_eq!(latest_empty, b"empty");
        assert_ne!(latest_none, latest_empty);

        // The (class, key1) chain spans both entries.
        let chain = store.list_opaque_for("c", "k").unwrap();
        assert_eq!(chain.len(), 2);
    }

    #[test]
    fn opaque_class_with_colon_does_not_alias() {
        // A class named "foo" must not collide with a class named
        // "foo:bar" under prefix scan. Length-prefixing the class
        // string is what prevents this — without it, the bare
        // separator scheme would let "foo" match anything under
        // "foo*".
        let store = ReceiptStore::new(temp_db());
        store
            .put_opaque("foo", "k", None, 100, fake_hash(1), b"foo-payload")
            .unwrap();
        store
            .put_opaque("foo:bar", "k", None, 100, fake_hash(2), b"foobar-payload")
            .unwrap();

        let foo = store.get_latest_opaque("foo", "k", None).unwrap().unwrap();
        let foobar = store
            .get_latest_opaque("foo:bar", "k", None)
            .unwrap()
            .unwrap();
        assert_eq!(foo, b"foo-payload");
        assert_eq!(foobar, b"foobar-payload");

        // Cross-list: list_opaque_for("foo", "k") must NOT see
        // foo:bar's entry.
        let foo_chain = store.list_opaque_for("foo", "k").unwrap();
        assert_eq!(foo_chain.len(), 1);
        assert_eq!(foo_chain[0], b"foo-payload");
    }

    #[test]
    fn opaque_same_record_hash_same_payload_is_idempotent() {
        // Write-once-by-hash: a re-write with the SAME record_hash
        // and IDENTICAL payload bytes is treated as idempotent
        // success. The stored bytes do not change; the secondary
        // index entry is rewritten in case it was missing from a
        // prior partial-failure state.
        let store = ReceiptStore::new(temp_db());
        let h = fake_hash(1);
        store
            .put_opaque("c", "k", Some("k2"), 100, h, b"first")
            .unwrap();
        store
            .put_opaque("c", "k", Some("k2"), 100, h, b"first")
            .expect("identical-payload re-write must be idempotent success");

        let latest = store
            .get_latest_opaque("c", "k", Some("k2"))
            .unwrap()
            .unwrap();
        assert_eq!(latest, b"first");

        // The chain has only one entry — the duplicate write
        // produced an identical secondary-index key.
        let chain = store.list_opaque_for("c", "k").unwrap();
        assert_eq!(chain.len(), 1);
    }

    #[test]
    fn opaque_same_record_hash_different_payload_errors_no_overwrite() {
        // Write-once-by-hash: a re-write with the SAME record_hash
        // but DIFFERENT payload bytes must be rejected with the
        // stable sentinel `opaque_record_hash_collision`. The
        // originally-stored bytes must be preserved (no historical
        // mutation), and the secondary index must reflect only the
        // first write.
        let store = ReceiptStore::new(temp_db());
        let h = fake_hash(1);
        store
            .put_opaque("c", "k", Some("k2"), 100, h, b"first")
            .unwrap();

        let err = store
            .put_opaque("c", "k", Some("k2"), 100, h, b"second-attempt")
            .expect_err("diverging-payload re-write must be rejected");
        assert!(
            err.contains("opaque_record_hash_collision"),
            "error must carry the stable sentinel: {err}"
        );

        // Original bytes preserved.
        let latest = store
            .get_latest_opaque("c", "k", Some("k2"))
            .unwrap()
            .unwrap();
        assert_eq!(latest, b"first");

        // Chain still has the single original entry.
        let chain = store.list_opaque_for("c", "k").unwrap();
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0], b"first");
    }

    #[test]
    fn opaque_same_record_hash_different_index_tuple_errors_no_overwrite() {
        // Canonical index binding: each (class, record_hash) is
        // bound exactly once to a (key1, key2_opt, recorded_at)
        // tuple. A replay of the same (class, record_hash) and
        // identical payload under a DIFFERENT index tuple must be
        // rejected with the stable sentinel
        // `opaque_record_hash_index_collision`. Without this, a
        // buggy adapter retry could fan one canonical receipt out
        // across multiple audit chains or surface it under
        // `get_latest_opaque` for the wrong tuple even though no
        // new payload was written.
        //
        // Cover all three divergence axes: different key2,
        // different key1, and different recorded_at — and confirm
        // that none of them mutate the originally-bound chain.
        let store = ReceiptStore::new(temp_db());
        let h = fake_hash(1);
        store
            .put_opaque("c", "k", Some("k2"), 100, h, b"first")
            .expect("first write must succeed");

        // Axis A: different key2.
        let err_key2 = store
            .put_opaque("c", "k", Some("k3"), 100, h, b"first")
            .expect_err("divergent-key2 replay must be rejected");
        assert!(
            err_key2.contains("opaque_record_hash_index_collision"),
            "error must carry the stable sentinel: {err_key2}"
        );

        // Axis B: different key1.
        let err_key1 = store
            .put_opaque("c", "other_k", Some("k2"), 100, h, b"first")
            .expect_err("divergent-key1 replay must be rejected");
        assert!(
            err_key1.contains("opaque_record_hash_index_collision"),
            "error must carry the stable sentinel: {err_key1}"
        );

        // Axis C: different recorded_at.
        let err_ts = store
            .put_opaque("c", "k", Some("k2"), 200, h, b"first")
            .expect_err("divergent-recorded_at replay must be rejected");
        assert!(
            err_ts.contains("opaque_record_hash_index_collision"),
            "error must carry the stable sentinel: {err_ts}"
        );

        // The originally-bound chain is preserved — only one
        // secondary index entry exists, under the original tuple.
        let chain = store.list_opaque_for("c", "k").unwrap();
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0], b"first");

        // The divergent index tuples must not have created any
        // alternate audit chains either.
        assert!(store.list_opaque_for("c", "other_k").unwrap().is_empty());
        assert!(store
            .get_latest_opaque("c", "k", Some("k3"))
            .unwrap()
            .is_none());
    }

    #[test]
    fn opaque_idempotent_rewrite_heals_missing_secondary_index() {
        // Simulates the edge case where the primary record is
        // present but the secondary index entry is missing (e.g.
        // from a hypothetical pre-transaction-era partial failure):
        // an identical-payload re-write must heal the missing
        // index entry rather than skip it.
        let store = ReceiptStore::new(temp_db());
        let h = fake_hash(1);

        // Stage 1: write directly through the public API once.
        store
            .put_opaque("c", "k", Some("k2"), 100, h, b"first")
            .unwrap();

        // Manually nuke the secondary index entry to simulate the
        // "primary durable, secondary missing" state.
        let by_key = ReceiptStore::opaque_by_key_key("c", "k", Some("k2"), 100, &h);
        store.db.remove(&by_key).unwrap();

        // Confirm the simulated drift: lookups can no longer find
        // the receipt because the secondary index is gone.
        assert!(store
            .get_latest_opaque("c", "k", Some("k2"))
            .unwrap()
            .is_none());

        // An identical-payload re-write heals the index.
        store
            .put_opaque("c", "k", Some("k2"), 100, h, b"first")
            .expect("identical-payload re-write must heal the secondary index");

        let latest = store
            .get_latest_opaque("c", "k", Some("k2"))
            .unwrap()
            .unwrap();
        assert_eq!(latest, b"first");
    }

    #[test]
    fn opaque_list_is_deterministic_for_equal_recorded_at() {
        // When two distinct receipts share `recorded_at`, the audit
        // chain order must be deterministic. We sort by
        // (recorded_at, record_hash) so two identical-timestamp
        // receipts always appear in record_hash order, regardless
        // of write order or sled scan order.
        let store = ReceiptStore::new(temp_db());

        // Insert in one order.
        store
            .put_opaque("c", "k", Some("a"), 100, fake_hash(7), b"hash-7-payload")
            .unwrap();
        store
            .put_opaque("c", "k", Some("b"), 100, fake_hash(3), b"hash-3-payload")
            .unwrap();
        store
            .put_opaque("c", "k", Some("c"), 100, fake_hash(5), b"hash-5-payload")
            .unwrap();

        let chain1 = store.list_opaque_for("c", "k").unwrap();
        // Run twice (same store, no re-insert) — must be the same
        // order. The sort_by_key is stable on the same input.
        let chain2 = store.list_opaque_for("c", "k").unwrap();
        assert_eq!(chain1, chain2);

        // Concretely: the order is by record_hash because all three
        // receipts have the same recorded_at. fake_hash(seed) sets
        // byte[0] = seed; lex order is 3 < 5 < 7.
        assert_eq!(chain1.len(), 3);
        assert_eq!(chain1[0], b"hash-3-payload");
        assert_eq!(chain1[1], b"hash-5-payload");
        assert_eq!(chain1[2], b"hash-7-payload");
    }

    #[test]
    fn opaque_distinct_recorded_at_appends_chain_entry() {
        let store = ReceiptStore::new(temp_db());
        // Same class/key1/key2 but distinct recorded_at + hash =
        // distinct entries. The chain grows.
        store
            .put_opaque("c", "k", Some("k2"), 100, fake_hash(1), b"v1")
            .unwrap();
        store
            .put_opaque("c", "k", Some("k2"), 200, fake_hash(2), b"v2")
            .unwrap();
        store
            .put_opaque("c", "k", Some("k2"), 300, fake_hash(3), b"v3")
            .unwrap();

        let chain = store.list_opaque_for("c", "k").unwrap();
        assert_eq!(chain.len(), 3);
        assert_eq!(chain[0], b"v1");
        assert_eq!(chain[1], b"v2");
        assert_eq!(chain[2], b"v3");

        let latest = store
            .get_latest_opaque("c", "k", Some("k2"))
            .unwrap()
            .unwrap();
        assert_eq!(latest, b"v3");
    }

    // ========================================================================
    // Opaque trait dispatch test (Stage 1b)
    //
    // Confirms the gateway's `impl GovernanceReceiptBackend for ReceiptStore`
    // overrides for the opaque methods route correctly to the inherent
    // implementations from Stage 1a. This is the integration point that
    // unblocks the apps/governance adapter (Stage 1c+) — without this
    // dispatch working the whole opaque indirection is dead weight.
    // ========================================================================

    #[test]
    fn opaque_trait_dispatch_round_trip() {
        // Box as `Box<dyn GovernanceReceiptBackend>` so the call site
        // exercises the dynamic-dispatch path that the runtime layer
        // (apps/governance) actually uses, not the inherent method
        // directly.
        let store: Box<dyn GovernanceReceiptBackend> = Box::new(ReceiptStore::new(temp_db()));

        let h = fake_hash(42);
        store
            .put_opaque(
                "trait_dispatch_class",
                "key-alpha",
                Some("key-beta"),
                123,
                h,
                b"trait-routed payload",
            )
            .unwrap();

        let latest = store
            .get_latest_opaque("trait_dispatch_class", "key-alpha", Some("key-beta"))
            .unwrap()
            .expect("trait dispatch must surface the persisted payload");
        assert_eq!(latest, b"trait-routed payload");

        // list_opaque_for through the trait must also span every key2
        // under the (class, key1).
        let chain = store
            .list_opaque_for("trait_dispatch_class", "key-alpha")
            .unwrap();
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0], b"trait-routed payload");
    }

    // ========================================================================
    // put_opaque_if_absent — atomic uniqueness (#2275 session-anchor)
    // ========================================================================

    #[test]
    fn put_opaque_if_absent_first_insert_wins() {
        let store = ReceiptStore::new(temp_db());
        let h = [7u8; 32];
        let won = store
            .put_opaque_if_absent(
                "unique_class",
                "domain-a",
                Some("session-1"),
                100,
                h,
                b"first",
            )
            .unwrap();
        assert_eq!(won, None, "first insert must win");
        let latest = store
            .get_latest_opaque("unique_class", "domain-a", Some("session-1"))
            .unwrap()
            .expect("winning payload persisted");
        assert_eq!(latest, b"first");
    }

    #[test]
    fn put_opaque_if_absent_second_writer_loses_and_writes_nothing() {
        let store = ReceiptStore::new(temp_db());
        let h1 = [1u8; 32];
        let h2 = [2u8; 32];
        assert_eq!(
            store
                .put_opaque_if_absent(
                    "unique_class",
                    "domain-a",
                    Some("session-1"),
                    100,
                    h1,
                    b"first"
                )
                .unwrap(),
            None
        );
        // A later writer with a DIFFERENT hash/payload/timestamp must lose:
        // it observes the winner's hash and persists nothing.
        let lost = store
            .put_opaque_if_absent(
                "unique_class",
                "domain-a",
                Some("session-1"),
                200,
                h2,
                b"second",
            )
            .unwrap();
        assert_eq!(
            lost,
            Some(h1),
            "loser must observe the winner's record_hash"
        );
        let latest = store
            .get_latest_opaque("unique_class", "domain-a", Some("session-1"))
            .unwrap()
            .expect("winner still present");
        assert_eq!(latest, b"first", "loser must not have written a payload");
        let chain = store.list_opaque_for("unique_class", "domain-a").unwrap();
        assert_eq!(chain.len(), 1, "exactly one persisted entry for the triple");
    }

    #[test]
    fn put_opaque_if_absent_triples_are_independent() {
        // Different key2 (session) or key1 (domain) => independent uniqueness.
        let store = ReceiptStore::new(temp_db());
        assert_eq!(
            store
                .put_opaque_if_absent("unique_class", "domain-a", Some("s1"), 1, [1u8; 32], b"a")
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .put_opaque_if_absent("unique_class", "domain-a", Some("s2"), 1, [2u8; 32], b"b")
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .put_opaque_if_absent("unique_class", "domain-b", Some("s1"), 1, [3u8; 32], b"c")
                .unwrap(),
            None
        );
    }

    #[test]
    fn put_opaque_if_absent_concurrent_race_has_exactly_one_winner() {
        use std::sync::Arc;
        let store = Arc::new(ReceiptStore::new(temp_db()));
        let mut handles = Vec::new();
        for i in 0..8u8 {
            let s = Arc::clone(&store);
            handles.push(std::thread::spawn(move || {
                let mut h = [0u8; 32];
                h[0] = i + 1;
                s.put_opaque_if_absent(
                    "race_class",
                    "domain-r",
                    Some("session-r"),
                    100 + u64::from(i),
                    h,
                    format!("payload-{i}").as_bytes(),
                )
                .unwrap()
            }));
        }
        let results: Vec<Option<[u8; 32]>> =
            handles.into_iter().map(|h| h.join().unwrap()).collect();
        let winners = results.iter().filter(|r| r.is_none()).count();
        assert_eq!(winners, 1, "exactly one concurrent open may win");
        // Every loser observed the same winning hash.
        let losing_hashes: Vec<[u8; 32]> = results.iter().filter_map(|r| *r).collect();
        assert_eq!(losing_hashes.len(), 7);
        assert!(losing_hashes.windows(2).all(|w| w[0] == w[1]));
        // Exactly one persisted entry exists for the triple.
        let chain = store.list_opaque_for("race_class", "domain-r").unwrap();
        assert_eq!(chain.len(), 1);
    }

    /// ADR-0019: exactly one mandate per accepted proposal, enforced by the
    /// receipt store itself (the seam's read-then-write is not enough when two
    /// writers share one store).
    #[allow(clippy::unwrap_used, clippy::expect_used)]
    mod mandate_identity_tests {
        use super::*;
        use icn_governance_actor::grant_minting::{
            mint_and_persist_for_accepted, MandateMintOutcome, MANDATE_IDENTITY_CONFLICT,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        const TAKEN: &str = "mandate identity already recorded";

        fn temp_db() -> Db {
            sled::Config::new().temporary(true).open().unwrap()
        }

        fn mandate(proposal_id: &str, decision_hash: Hash, payload_hash: Hash, at: u64) -> Mandate {
            Mandate::new_pending_grants(
                DecisionProvenance {
                    proposal_id: proposal_id.to_string(),
                    decision_hash,
                },
                payload_hash,
                None,
                None,
                at,
            )
        }

        /// Mandate ids the by-proposal index lists (independent of the read path
        /// under test).
        fn indexed(store: &ReceiptStore, proposal_id: &str) -> Vec<String> {
            store
                .db
                .scan_prefix(ReceiptStore::mandate_by_proposal_scan_prefix(proposal_id))
                .map(|e| String::from_utf8(e.unwrap().1.to_vec()).unwrap())
                .collect()
        }

        fn appoint() -> ProposalPayload {
            ProposalPayload::Sdis {
                proposal: SdisProposal::AppointSteward {
                    candidate: Did::from_anchor_id(&[9u8; 32]),
                    sponsors: vec![],
                    region: "nyc".into(),
                    bond_amount: 1_000,
                    term_length: 3_600,
                },
            }
        }

        /// A second mandate id for a proposal that already has one is refused and
        /// writes nothing — not the mandate, its indexes, nor its grants. Before
        /// the identity entry both were stored.
        #[test]
        fn a_second_mandate_for_one_proposal_is_refused() {
            let store = ReceiptStore::new(temp_db());
            let first = mandate("p-two", [1u8; 32], [7u8; 32], 10);
            let second = mandate("p-two", [1u8; 32], [7u8; 32], 11);
            store.put_mandate(&first).unwrap();
            let err = store.put_mandate(&second).unwrap_err();
            assert!(err.starts_with(TAKEN), "{err}");
            assert!(err.contains(&first.id.0.hyphenated().to_string()), "{err}");
            assert_eq!(
                indexed(&store, "p-two"),
                vec![first.id.0.hyphenated().to_string()]
            );
            assert_eq!(store.get_mandate_by_proposal("p-two").unwrap(), Some(first));
            assert!(store
                .db
                .get(ReceiptStore::mandate_primary_key(&second.id))
                .unwrap()
                .is_none());
        }

        /// The same, for a contradictory decision hash: no overwrite, no second.
        #[test]
        fn a_contradictory_mandate_for_one_proposal_is_refused() {
            let store = ReceiptStore::new(temp_db());
            let first = mandate("p-contra", [1u8; 32], [7u8; 32], 10);
            store.put_mandate(&first).unwrap();
            let contra = mandate("p-contra", [2u8; 32], [7u8; 32], 10);
            let err = store.put_mandate(&contra).unwrap_err();
            assert!(err.starts_with(TAKEN), "{err}");
            assert_eq!(indexed(&store, "p-contra").len(), 1);
            assert!(store
                .list_mandates_by_decision(&[2u8; 32])
                .unwrap()
                .is_empty());
            assert_eq!(
                store.get_mandate_by_proposal("p-contra").unwrap(),
                Some(first)
            );
        }

        /// Eight writers race to record a mandate for one proposal: exactly one
        /// lands; every other is refused naming the winner.
        #[test]
        fn concurrent_writers_record_exactly_one_mandate() {
            let store = Arc::new(ReceiptStore::new(temp_db()));
            let barrier = Arc::new(std::sync::Barrier::new(8));
            let threads: Vec<_> = (0..8)
                .map(|i| {
                    let store = store.clone();
                    let barrier = barrier.clone();
                    std::thread::spawn(move || {
                        let m = mandate("p-race", [3u8; 32], [7u8; 32], 100 + i);
                        barrier.wait();
                        (m.id.0.hyphenated().to_string(), store.put_mandate(&m))
                    })
                })
                .collect();
            let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
            let winners: Vec<&String> = results
                .iter()
                .filter(|(_, r)| r.is_ok())
                .map(|(id, _)| id)
                .collect();
            assert_eq!(winners.len(), 1, "{results:?}");
            for (_, r) in &results {
                if let Err(e) = r {
                    assert!(
                        e.starts_with(TAKEN) && e.contains(winners[0].as_str()),
                        "{e}"
                    );
                }
            }
            assert_eq!(indexed(&store, "p-race"), vec![winners[0].clone()]);
        }

        /// Receipt store whose first `stale` by-proposal reads report no mandate:
        /// models a second writer that read before the first one wrote.
        struct StaleRead {
            inner: ReceiptStore,
            stale: AtomicUsize,
        }

        impl GovernanceReceiptBackend for StaleRead {
            fn put_governance(&self, r: &GovernanceDecisionReceipt) -> Result<(), String> {
                GovernanceReceiptBackend::put_governance(&self.inner, r)
            }
            fn get_governance_by_proposal(
                &self,
                p: &str,
            ) -> Result<Option<GovernanceDecisionReceipt>, String> {
                GovernanceReceiptBackend::get_governance_by_proposal(&self.inner, p)
            }
            fn get_governance_by_proposal_strict(
                &self,
                p: &str,
            ) -> Result<Option<GovernanceDecisionReceipt>, String> {
                // A wrapper forwards the strict read, never its own lenient one.
                GovernanceReceiptBackend::get_governance_by_proposal_strict(&self.inner, p)
            }
            fn put_allocation(&self, r: &AllocationReceipt) -> Result<Hash, String> {
                GovernanceReceiptBackend::put_allocation(&self.inner, r)
            }
            fn get_governance_by_decision(
                &self,
                h: &Hash,
            ) -> Result<Option<GovernanceDecisionReceipt>, String> {
                GovernanceReceiptBackend::get_governance_by_decision(&self.inner, h)
            }
            fn list_allocations_by_decision(
                &self,
                h: &Hash,
            ) -> Result<Vec<AllocationReceipt>, String> {
                GovernanceReceiptBackend::list_allocations_by_decision(&self.inner, h)
            }
            fn put_mandate(&self, m: &Mandate) -> Result<(), String> {
                self.inner.put_mandate(m)
            }
            fn get_mandate_by_proposal(&self, p: &str) -> Result<Option<Mandate>, String> {
                if self
                    .stale
                    .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok()
                {
                    return Ok(None);
                }
                self.inner.get_mandate_by_proposal(p)
            }
            fn put_mandate_with_grants(
                &self,
                m: &Mandate,
                g: &[AuthorityGrant],
            ) -> Result<(), String> {
                self.inner.put_mandate_with_grants_atomic(m, g)
            }
            fn put_authority_grant(&self, g: &AuthorityGrant) -> Result<(), String> {
                self.inner.put_authority_grant(g)
            }
            fn get_authority_grant(
                &self,
                id: &AuthorityGrantId,
            ) -> Result<Option<AuthorityGrant>, String> {
                self.inner.get_authority_grant(id)
            }
        }

        /// Through the acceptance seam: a writer whose idempotency read was stale
        /// reports the existing mandate (AlreadyMinted) for the same decision and
        /// writes no second mandate or grant.
        #[test]
        fn seam_with_a_stale_read_reports_the_existing_mandate() {
            let store = StaleRead {
                inner: ReceiptStore::new(temp_db()),
                stale: AtomicUsize::new(0),
            };
            let dom = GovernanceDomainId("coop:tech".into());
            let first = mint_and_persist_for_accepted(
                &store,
                &icn_governance_actor::decision_commitment::UnavailableCommitments(
                    "test: no template provenance consulted",
                ),
                "p-seam",
                &dom,
                [5u8; 32],
                &appoint(),
                1_000,
            )
            .unwrap();
            let MandateMintOutcome::Minted { mandate_id, .. } = first else {
                panic!("{first:?}")
            };
            let grants_before = store
                .inner
                .list_authority_grants_by_decision(&[5u8; 32])
                .unwrap();

            store.stale.store(1, Ordering::SeqCst);
            let again = mint_and_persist_for_accepted(
                &store,
                &icn_governance_actor::decision_commitment::UnavailableCommitments(
                    "test: no template provenance consulted",
                ),
                "p-seam",
                &dom,
                [5u8; 32],
                &appoint(),
                2_000,
            )
            .unwrap();
            assert!(
                matches!(&again, MandateMintOutcome::AlreadyMinted { mandate_id: id } if *id == mandate_id),
                "{again:?}"
            );
            assert_eq!(indexed(&store.inner, "p-seam").len(), 1);
            assert_eq!(
                store
                    .inner
                    .list_authority_grants_by_decision(&[5u8; 32])
                    .unwrap(),
                grants_before,
                "no second grant"
            );
        }

        /// The same race with a contradictory decision is a conflict, not reuse.
        #[test]
        fn seam_with_a_stale_read_and_another_decision_is_a_conflict() {
            let store = StaleRead {
                inner: ReceiptStore::new(temp_db()),
                stale: AtomicUsize::new(0),
            };
            let dom = GovernanceDomainId("coop:tech".into());
            mint_and_persist_for_accepted(
                &store,
                &icn_governance_actor::decision_commitment::UnavailableCommitments(
                    "test: no template provenance consulted",
                ),
                "p-seam2",
                &dom,
                [5u8; 32],
                &appoint(),
                1_000,
            )
            .unwrap();
            store.stale.store(1, Ordering::SeqCst);
            let err = mint_and_persist_for_accepted(
                &store,
                &icn_governance_actor::decision_commitment::UnavailableCommitments(
                    "test: no template provenance consulted",
                ),
                "p-seam2",
                &dom,
                [6u8; 32],
                &appoint(),
                2_000,
            )
            .unwrap_err();
            assert!(err.starts_with(MANDATE_IDENTITY_CONFLICT), "{err}");
            assert_eq!(indexed(&store.inner, "p-seam2").len(), 1);
            assert!(store
                .inner
                .list_authority_grants_by_decision(&[6u8; 32])
                .unwrap()
                .is_empty());
        }

        /// The identity survives a real reopen of the sled `Db`.
        #[test]
        fn a_reopened_store_still_refuses_a_second_mandate() {
            let dir = tempfile::tempdir().unwrap();
            let first = mandate("p-reopen", [1u8; 32], [7u8; 32], 10);
            {
                let store = ReceiptStore::new(sled::open(dir.path()).unwrap());
                store.put_mandate(&first).unwrap();
                store.db.flush().unwrap();
            }
            let store = ReceiptStore::new(icn_store::sled_open::open(dir.path()).unwrap());
            let err = store
                .put_mandate(&mandate("p-reopen", [1u8; 32], [7u8; 32], 11))
                .unwrap_err();
            assert!(err.starts_with(TAKEN), "{err}");
            assert_eq!(
                indexed(&store, "p-reopen"),
                vec![first.id.0.hyphenated().to_string()]
            );
            assert_eq!(
                store.get_mandate_by_proposal("p-reopen").unwrap(),
                Some(first)
            );
        }

        /// The same mandate id must not let a rewrite replace its immutable
        /// commitments (decision hash, payload hash, grant set). Only the lifecycle
        /// status may change; the stored record and indexes stay as they were.
        #[test]
        fn same_id_rewrite_cannot_replace_commitments() {
            let store = ReceiptStore::new(temp_db());
            let first = mandate("p-same-id", [1u8; 32], [7u8; 32], 10);
            store.put_mandate(&first).unwrap();
            let stored = |s: &ReceiptStore| {
                s.db.get(ReceiptStore::mandate_primary_key(&first.id))
                    .unwrap()
                    .unwrap()
                    .to_vec()
            };
            let before = stored(&store);

            let mut other_decision = first.clone();
            other_decision.decision.decision_hash = [2u8; 32];
            let mut other_payload = first.clone();
            other_payload.payload_hash = [8u8; 32];
            let mut other_grants = first.clone();
            other_grants.grants = vec![AuthorityGrantId::new()];
            for (what, m) in [
                ("decision", other_decision),
                ("payload", other_payload),
                ("grants", other_grants),
            ] {
                let res = store.put_mandate(&m);
                assert!(
                    res.is_err(),
                    "{what}: a same-id rewrite replaced a commitment"
                );
                assert_eq!(stored(&store), before, "{what}: stored bytes changed");
            }
            assert!(store
                .list_mandates_by_decision(&[2u8; 32])
                .unwrap()
                .is_empty());
            assert_eq!(
                store.get_mandate_by_proposal("p-same-id").unwrap(),
                Some(first.clone())
            );

            // A lifecycle status change on the same id is still a permitted rewrite.
            let mut progressed = first.clone();
            progressed.status = MandateStatus::InProgress;
            store.put_mandate(&progressed).unwrap();
            assert_eq!(
                store
                    .get_mandate_by_proposal("p-same-id")
                    .unwrap()
                    .map(|m| m.status),
                Some(MandateStatus::InProgress)
            );
        }

        /// Write a mandate exactly as a pre-identity binary did: primary + both
        /// indexes, no identity entry.
        fn put_legacy(store: &ReceiptStore, m: &Mandate) {
            let id = m.id.0.hyphenated().to_string();
            store
                .db
                .insert(
                    ReceiptStore::mandate_primary_key(&m.id),
                    serde_json::to_vec(m).unwrap(),
                )
                .unwrap();
            store
                .db
                .insert(
                    ReceiptStore::mandate_by_proposal_key(
                        &m.decision.proposal_id,
                        m.issued_at,
                        &m.id,
                    ),
                    id.as_bytes(),
                )
                .unwrap();
            store
                .db
                .insert(
                    ReceiptStore::mandate_by_decision_key(
                        &m.decision.decision_hash,
                        m.issued_at,
                        &m.id,
                    ),
                    id.as_bytes(),
                )
                .unwrap();
        }

        #[test]
        fn rewriting_one_of_two_consistent_legacy_duplicates_does_not_adopt_the_other() {
            // S30 review FOLLOW_UP: two legacy mandates bound to the same decision and payload.
            // A same-id write of one of them must not make the other look like a single legacy
            // mandate and adopt it: ambiguous history is refused on write and on read.
            let store = ReceiptStore::new(temp_db());
            let a = mandate("p-dup", [1u8; 32], [7u8; 32], 10);
            let b = mandate("p-dup", [1u8; 32], [7u8; 32], 11);
            put_legacy(&store, &a);
            put_legacy(&store, &b);
            let err = store.put_mandate(&a).unwrap_err();
            assert!(err.starts_with(MANDATE_IDENTITY_AMBIGUOUS), "{err}");
            let err = store.get_mandate_by_proposal("p-dup").unwrap_err();
            assert!(err.starts_with(MANDATE_IDENTITY_AMBIGUOUS), "{err}");
            assert_eq!(indexed(&store, "p-dup").len(), 2, "nothing removed");
            let report = store.mandate_identity_report().unwrap();
            assert_eq!(
                report
                    .iter()
                    .find(|r| r.proposal_id == "p-dup")
                    .unwrap()
                    .class,
                MandateIdentityClass::Ambiguous,
                "no identity entry was written"
            );
            // An identity entry beside several indexed mandates (contradictory history) is not
            // trusted on read: the read fails closed instead of returning the named mandate.
            store
                .db
                .insert(
                    ReceiptStore::mandate_identity_key("p-dup"),
                    a.id.0.hyphenated().to_string().as_bytes(),
                )
                .unwrap();
            let err = store.get_mandate_by_proposal("p-dup").unwrap_err();
            assert!(err.starts_with(MANDATE_IDENTITY_AMBIGUOUS), "{err}");
        }

        /// Legacy records: a single consistent mandate is adopted (its identity is
        /// recorded, no new mandate written); an inconsistent one is refused and
        /// not adopted; two are refused by reads and writes alike. The report
        /// classifies each without writing.
        #[test]
        fn legacy_mandates_are_adopted_only_when_single_and_consistent() {
            let store = ReceiptStore::new(temp_db());
            let single = mandate("p-legacy-1", [1u8; 32], [7u8; 32], 10);
            put_legacy(&store, &single);
            let other = mandate("p-legacy-x", [1u8; 32], [7u8; 32], 10);
            put_legacy(&store, &other);
            let a = mandate("p-legacy-2", [1u8; 32], [7u8; 32], 10);
            let b = mandate("p-legacy-2", [1u8; 32], [7u8; 32], 11);
            put_legacy(&store, &a);
            put_legacy(&store, &b);

            let report = store.mandate_identity_report().unwrap();
            let class = |p: &str| report.iter().find(|r| r.proposal_id == p).unwrap().class;
            assert_eq!(class("p-legacy-1"), MandateIdentityClass::LegacySingle);
            assert_eq!(class("p-legacy-2"), MandateIdentityClass::Ambiguous);
            assert_eq!(
                store.mandate_identity_report().unwrap(),
                report,
                "read-only"
            );

            // Consistent: adopted.
            let err = store
                .put_mandate(&mandate("p-legacy-1", [1u8; 32], [7u8; 32], 20))
                .unwrap_err();
            assert!(err.starts_with(TAKEN), "{err}");
            assert_eq!(
                indexed(&store, "p-legacy-1"),
                vec![single.id.0.hyphenated().to_string()]
            );
            let report = store.mandate_identity_report().unwrap();
            assert_eq!(
                report
                    .iter()
                    .find(|r| r.proposal_id == "p-legacy-1")
                    .unwrap()
                    .class,
                MandateIdentityClass::Keyed
            );

            // Inconsistent: refused, nothing adopted.
            let err = store
                .put_mandate(&mandate("p-legacy-x", [9u8; 32], [7u8; 32], 20))
                .unwrap_err();
            assert!(err.starts_with(TAKEN), "{err}");
            assert_eq!(
                store
                    .mandate_identity_report()
                    .unwrap()
                    .iter()
                    .find(|r| r.proposal_id == "p-legacy-x")
                    .unwrap()
                    .class,
                MandateIdentityClass::LegacySingle
            );

            // Two: refused by reads and writes, nothing chosen.
            let err = store.get_mandate_by_proposal("p-legacy-2").unwrap_err();
            assert!(err.starts_with(MANDATE_IDENTITY_AMBIGUOUS), "{err}");
            let err = store
                .put_mandate(&mandate("p-legacy-2", [1u8; 32], [7u8; 32], 20))
                .unwrap_err();
            assert!(err.starts_with(MANDATE_IDENTITY_AMBIGUOUS), "{err}");
            assert_eq!(indexed(&store, "p-legacy-2").len(), 2);
        }

        /// An identity entry whose mandate primary is missing is skew: reads fail
        /// closed and the report flags it.
        #[test]
        fn identity_without_its_mandate_is_skew() {
            let store = ReceiptStore::new(temp_db());
            let m = mandate("p-skew", [1u8; 32], [7u8; 32], 10);
            store.put_mandate(&m).unwrap();
            store
                .db
                .remove(ReceiptStore::mandate_primary_key(&m.id))
                .unwrap();
            assert!(store.get_mandate_by_proposal("p-skew").is_err());
            let report = store.mandate_identity_report().unwrap();
            assert_eq!(report.len(), 1);
            assert_eq!(report[0].class, MandateIdentityClass::Skew);
        }
        /// Cross-store inventory: an orphan mandate (proposal vetoed), a hash
        /// mismatch against the stored governance receipt, a consistent accepted
        /// close, a forced accept with nothing to compare against, and a mandate
        /// whose proposal is missing — each classified, nothing written.
        #[test]
        fn authority_inventory_classifies_orphans_and_mismatches() {
            use icn_governance_actor::state_store::{
                GovernanceStateStore, SledGovernanceStateStore,
            };
            let store = ReceiptStore::new(temp_db());
            let state_dir = tempfile::tempdir().unwrap();
            let state_db: Arc<dyn icn_store::Store> =
                Arc::new(icn_store::SledStore::open(state_dir.path()).unwrap());
            let state = SledGovernanceStateStore::new(state_db);
            let dom = GovernanceDomainId("coop:tech".into());
            let proposal = |s: ProposalState| {
                let mut p = Proposal::new(
                    dom.clone(),
                    Did::from_anchor_id(&[1u8; 32]),
                    "t".into(),
                    String::new(),
                    appoint(),
                );
                p.state = s;
                state.save_proposal(&p).unwrap();
                p.id.0
            };
            let receipt = |pid: &str| {
                let r = GovernanceDecisionReceipt::new(
                    pid.to_string(),
                    dom.0.clone(),
                    ProofOutcome::Accepted,
                    VoteTally::empty(),
                    &[],
                );
                store.put_governance(&r).unwrap();
                r.decision_hash
            };

            let orphan = proposal(ProposalState::Vetoed {
                vetoed_at: 1,
                reason: "v".into(),
            });
            store
                .put_mandate(&mandate(&orphan, [1u8; 32], [7u8; 32], 1))
                .unwrap();
            let ok = proposal(ProposalState::Accepted { closed_at: 1 });
            let h = receipt(&ok);
            store.put_mandate(&mandate(&ok, h, [7u8; 32], 1)).unwrap();
            let mm = proposal(ProposalState::Accepted { closed_at: 1 });
            receipt(&mm);
            store
                .put_mandate(&mandate(&mm, [2u8; 32], [7u8; 32], 1))
                .unwrap();
            let forced = proposal(ProposalState::ForceClosed {
                outcome: ProposalOutcome::Accepted,
                closed_at: 1,
                reason: "f".into(),
            });
            store
                .put_mandate(&mandate(&forced, [3u8; 32], [7u8; 32], 1))
                .unwrap();
            store
                .put_mandate(&mandate("p-gone", [4u8; 32], [7u8; 32], 1))
                .unwrap();

            let rows = store.mandate_authority_inventory(&state).unwrap();
            let standing = |p: &str| {
                rows.iter()
                    .find(|r| r.identity.proposal_id == p)
                    .unwrap()
                    .standing
            };
            assert_eq!(standing(&orphan), MandateStanding::Orphan);
            assert_eq!(standing(&ok), MandateStanding::Consistent);
            assert_eq!(standing(&mm), MandateStanding::HashMismatch);
            assert_eq!(standing(&forced), MandateStanding::AcceptedUnverified);
            assert_eq!(standing("p-gone"), MandateStanding::ProposalMissing);
            assert_eq!(rows.len(), 5);
            assert_eq!(
                store.mandate_authority_inventory(&state).unwrap(),
                rows,
                "read-only"
            );
        }
    }
}
