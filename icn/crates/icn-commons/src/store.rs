//! Commons Storage Backend
//!
//! Persistent storage abstraction for CommonsManager data using a key-value store.
//!
//! # Storage Layout
//!
//! ```text
//! commons/anchors/<anchor_id>              -> PersonhoodAnchor
//! commons/anchors/by_did/<did>             -> anchor_id
//! commons/holders/<holder_id>              -> CommonsHolderRecord
//! commons/holders/by_did/<did>             -> holder_id
//! commons/holders/by_anchor/<anchor_id>    -> holder_id
//! commons/charters/<charter_id>            -> Charter
//! commons/charters/by_domain/<domain_id>   -> charter_id
//! commons/stewards/<steward_id>            -> StewardRecord
//! commons/stewards/by_did/<did>            -> steward_id
//! commons/amendments/<amendment_id>        -> Amendment
//! commons/appeals/<appeal_id>              -> Appeal
//! commons/revocations/<revocation_id>      -> RevocationRecord
//! ```

use anyhow::{Context, Result};
use icn_governance::{Amendment, Appeal, Charter, StewardId, StewardRecord, StewardStatus};
use icn_identity::{
    identifier_bytes_of_spelling, CommonsHolderRecord, Did, PersonhoodAnchor, RevocationRecord,
};
use lru::LruCache;
use serde::{de::DeserializeOwned, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::{Arc, RwLock};
use tracing::{debug, warn};

// ============================================================================
// Storage Key Prefixes
// ============================================================================

pub const ANCHOR_PREFIX: &[u8] = b"commons/anchors/";
pub const ANCHOR_BY_DID_PREFIX: &[u8] = b"commons/anchors/by_did/";
pub const HOLDER_PREFIX: &[u8] = b"commons/holders/";
pub const HOLDER_BY_DID_PREFIX: &[u8] = b"commons/holders/by_did/";
pub const HOLDER_BY_ANCHOR_PREFIX: &[u8] = b"commons/holders/by_anchor/";
/// Width of a `CommonsHolderRecord` id in bytes. Values under
/// [`HOLDER_BY_DID_PREFIX`] are this many bytes hex-encoded, which is the shape
/// [`CommonsStore::put_holder`] writes and the only shape a holder id can have.
pub const HOLDER_ID_BYTES: usize = 32;
/// Width of a `PersonhoodAnchor` id in bytes. Values under
/// [`ANCHOR_BY_DID_PREFIX`] are this many bytes hex-encoded, which is the shape
/// both [`CommonsStore::put_anchor`] and [`CommonsStore::put_anchor_did_index`]
/// write and the only shape an anchor id can have.
pub const ANCHOR_ID_BYTES: usize = 32;
pub const CHARTER_PREFIX: &[u8] = b"commons/charters/";
pub const CHARTER_BY_DOMAIN_PREFIX: &[u8] = b"commons/charters/by_domain/";
pub const STEWARD_PREFIX: &[u8] = b"commons/stewards/";
pub const STEWARD_BY_DID_PREFIX: &[u8] = b"commons/stewards/by_did/";
pub const AMENDMENT_PREFIX: &[u8] = b"commons/amendments/";
pub const APPEAL_PREFIX: &[u8] = b"commons/appeals/";
pub const REVOCATION_PREFIX: &[u8] = b"commons/revocations/";
// Note: ceremony and enrollment session storage stays in icn-gateway (gateway-local types).

// ============================================================================
// Weak-holder mint classification (#2627 M3)
// ============================================================================

/// Why the holder-by-DID namespace could not be read as evidence about one
/// principal.
///
/// Carried as a class and never as content. A diagnostic that reproduced the
/// spelling, the stored holder id or the row bytes would put the member
/// identity into logs and error bodies that the refusal exists to protect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HolderIndexDefect {
    /// A physical key under the prefix carries a suffix that is not UTF-8, is
    /// empty, or does not parse as a DID.
    ///
    /// The layout says a spelling belongs there, so such a row names *some*
    /// principal this scan cannot identify — and therefore cannot rule out as
    /// the one being asked about. It is unreadable evidence, not absent
    /// evidence.
    MalformedRow,
    /// An index row names this principal, but the holder id it carries does not
    /// resolve to a primary record.
    ///
    /// The evidence that a holder exists is real; the record it names cannot be
    /// proven. Minting here would write a replacement over durable evidence
    /// this layer has no authority to discard.
    PrimaryMissing,
    /// An index row resolves to a primary record filed under a different
    /// spelling than the row's own suffix.
    ///
    /// Two derivations of one identity disagree, and that is true whether the
    /// primary names another principal outright or the same principal spelled
    /// another way. Neither is absence, and neither authorizes adoption: a
    /// projection must never manufacture the identity its primary denies, and
    /// re-filing the row under the body's spelling would be a normalization no
    /// rule here permits.
    PrimaryMismatch,
    /// No holder-by-DID row names this principal under any spelling, yet a
    /// holder primary does: the primary filed under the id a weak mint for
    /// this spelling would write, or a primary under any id whose body carries
    /// this principal (S46 CO-1a).
    ///
    /// This is the shape a creation leaves when its index writes did not land
    /// (a pre-A3 split write, or a non-latching `write_atomic` error that
    /// left a prefix of the batch). The primary is durable evidence that a
    /// holder was being created; the missing row is evidence that the creation
    /// did not finish. Neither is absence. Minting would overwrite or duplicate
    /// a record this layer cannot account for, and re-indexing it would be a
    /// repair no rule here authorizes, so the mint refuses and the record is
    /// left byte-for-byte for an operator.
    PrimaryUnindexed,
    /// No holder-by-DID row names this principal and no primary occupies the
    /// id a weak mint would write, but the holder-by-anchor row that mint
    /// would write already exists (S46 CO-1a).
    ///
    /// An index row without its primary is the shape an interrupted delete or
    /// a foreign writer leaves. It is not absence, and the mint would write
    /// over it.
    AnchorIndexOccupied,
    /// A key under the holder primary namespace is not a hex holder id, or a
    /// primary row does not decode (S46 CO-1a).
    ///
    /// Such a row may be a holder for this principal; it cannot be ruled out,
    /// so it is unreadable evidence, not absent evidence.
    PrimaryUnreadable,
}

impl HolderIndexDefect {
    /// A stable, payload-free reason class for diagnostics.
    pub fn reason_class(self) -> &'static str {
        match self {
            HolderIndexDefect::MalformedRow => "holder_index_malformed",
            HolderIndexDefect::PrimaryMissing => "holder_index_primary_missing",
            HolderIndexDefect::PrimaryMismatch => "holder_index_primary_mismatch",
            HolderIndexDefect::PrimaryUnindexed => "holder_primary_unindexed",
            HolderIndexDefect::AnchorIndexOccupied => "holder_anchor_index_occupied",
            HolderIndexDefect::PrimaryUnreadable => "holder_primary_unreadable",
        }
    }
}

/// Why the durable anchor-by-DID namespace could not be read as evidence about
/// one principal.
///
/// Carried as a class and never as content, for the same reason
/// [`HolderIndexDefect`] is: a diagnostic that reproduced the spelling or the
/// stored anchor id would put the enrolling identity into logs and error bodies
/// that the refusal exists to protect.
///
/// This enum deliberately has **no** `PrimaryMismatch` arm, and that absence is
/// the one place the anchor namespace must not be reasoned about like the
/// holder namespace. A holder index row always agrees with its primary by
/// construction — `put_holder` derives the key from `holder.holder_did` — so a
/// disagreement there is a defect. An anchor index row carries no such
/// relation: [`CommonsStore::put_anchor`] files an anchor under the DID the
/// anchor itself derives (`anchor.to_did()`), while
/// [`CommonsStore::put_anchor_did_index`] files the *same* anchor under the
/// enrollment spelling, which appears nowhere in the anchor body. A row whose
/// key spelling differs from its primary's own DID is therefore the normal,
/// intended shape of this namespace, not evidence of corruption.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorIndexDefect {
    /// A physical key under the prefix carries a suffix that is not UTF-8, is
    /// empty, or does not parse as a DID; or its value is not the hex anchor id
    /// the layout requires.
    ///
    /// The layout says a spelling belongs there, so such a row names *some*
    /// principal this scan cannot identify — and therefore cannot rule out as
    /// the one being asked about. It is unreadable evidence, not absent
    /// evidence.
    MalformedRow,
    /// An index row names this principal, but the anchor id it carries does not
    /// resolve to a primary record.
    ///
    /// The evidence that an anchor exists is real; the record it names cannot
    /// be proven. Enrolling here would mint a second personhood anchor over
    /// durable evidence this layer has no authority to discard. Refusing does
    /// not depend on the state being reachable today: `delete_anchor` is the
    /// shape that would produce it — it removes only the anchor's own
    /// derived-DID row and leaves any enrollment row dangling — but it has no
    /// caller in the workspace, so this arm is a guard against a wiring that
    /// does not exist yet rather than a defect observed in a shipped path.
    PrimaryMissing,
}

impl AnchorIndexDefect {
    /// A stable, payload-free reason class for diagnostics.
    pub fn reason_class(self) -> &'static str {
        match self {
            AnchorIndexDefect::MalformedRow => "anchor_index_malformed",
            AnchorIndexDefect::PrimaryMissing => "anchor_index_primary_missing",
        }
    }
}

/// What the durable anchor-by-DID namespace proves about one principal, decided
/// before any enrollment artifact is derived or written.
///
/// `create_anchor_from_enrollment` mints a `PersonhoodAnchor` whose id is
/// `SHA-256("icn-anchor-v1" ‖ vui ‖ genesis)` with a *fresh random* `genesis`,
/// so the id differs on every call and the constructor's own
/// `get_anchor(anchor_id)` existence check can never fire. Existence was
/// therefore decided nowhere: not by that check, and not by the callers, whose
/// `get_anchor_by_did` is a single exact-key `get` that proves only that one
/// spelling is unused. This states the difference so a caller cannot confuse
/// "this spelling is unused" with "this principal has no anchor".
///
/// What authorizes refusing is narrow, and is not an identity rule: the
/// enrollment route already refuses a repeat with "This identity has already
/// been enrolled (VUI collision)" and fails to deliver it, because that VUI is
/// `SHA-256(did.to_string())` — spelling-derived, so it cannot see an alias —
/// and the whole check is skipped when no steward manager is configured. This
/// asks the question that route already intends to ask. It decides nothing
/// about the identity semantics of an anchor.
#[derive(Debug)]
pub enum AnchorEnrollmentClassification {
    /// A row under this principal's exact textual spelling resolves to a
    /// primary anchor. The principal is already enrolled under the very
    /// spelling being presented.
    Held { anchor_id: String },
    /// A row under a *different* textual spelling of this principal exists.
    ///
    /// M4 authorizes no rule that adopts, re-keys or merges that anchor, so a
    /// caller about to enrol must stop rather than choose.
    SamePrincipalOtherSpelling,
    /// No physical row names this principal, and every row in the namespace was
    /// readable enough for that to be a proof rather than a guess.
    ProvenAbsent,
    /// The namespace cannot be read as evidence about this principal.
    Unreadable(AnchorIndexDefect),
}

/// What the durable holder-by-DID namespace proves about one principal, decided
/// before anything is written.
///
/// The weak-holder mint derives a holder's permanent id from the *textual* DID
/// it is handed, while every gate upstream of it compares principals (I7). A
/// single exact-key miss therefore proves only that one spelling is unused — it
/// is not evidence that the principal has no holder, and treating it as such
/// minted a second durable holder for one member (inventory rows #65, #67).
/// This states the difference so a caller cannot accidentally confuse them.
#[derive(Debug)]
pub enum HolderMintClassification {
    /// A row under this principal's exact textual spelling resolves to a
    /// primary record that carries this principal. Boxed because it is much
    /// larger than the other three answers.
    Held(Box<CommonsHolderRecord>),
    /// A row under a *different* textual spelling of this principal exists.
    ///
    /// M3 authorizes no rule that adopts, re-keys or merges that holder, so a
    /// caller about to mint must stop rather than choose.
    SamePrincipalOtherSpelling,
    /// No physical row names this principal, and every row in the namespace was
    /// readable enough for that to be a proof rather than a guess.
    ///
    /// Since S46 CO-1a this also proves that nothing a mint would write over
    /// exists: no primary or holder-by-anchor row occupies the weak mint's
    /// id, and no readable primary under any id carries this principal.
    ProvenAbsent,
    /// The namespace cannot be read as evidence about this principal.
    Unreadable(HolderIndexDefect),
}

/// The anchor id — and so the holder id — a weak holder minted for this exact
/// textual spelling is filed under: `SHA-256` of the spelling.
///
/// One definition for the mint and for the classifier that decides whether the
/// mint may run (S46 CO-1a), so the key the classifier checks is the key the
/// mint writes. The derivation itself is unchanged since M3: altering it would
/// re-key every weak holder already persisted, which is a migration, not a
/// guard.
pub(crate) fn weak_holder_anchor_id(did: &Did) -> [u8; 32] {
    Sha256::digest(did.to_string().as_bytes()).into()
}

// ============================================================================
// Steward-by-holder-DID write integrity (N2-A)
// ============================================================================

/// Byte length of a [`StewardId`]; its stored form is `hex::encode` of these
/// bytes, so 64 lowercase hex digits.
const STEWARD_ID_BYTES: usize = 32;

/// Why the steward-by-holder-DID namespace could not be read as evidence about
/// one principal.
///
/// Carried as a class and never as content, for the reason
/// [`HolderIndexDefect`] is: a diagnostic that reproduced the spelling or the
/// stored steward id would put the office holder's identity into logs and error
/// bodies the refusal exists to protect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StewardIndexDefect {
    /// A key under the prefix carries a suffix that is not UTF-8 or does not
    /// parse as a DID, or a row's value is not the hex steward id
    /// `put_steward` writes. Such a row names *some* principal this read cannot
    /// identify, so it cannot be ruled out as the one being asked about.
    MalformedRow,
    /// A row names this principal, but the steward id it carries resolves to no
    /// primary record. The evidence that a steward exists is real; writing
    /// over it would discard durable evidence this layer has no authority to
    /// discard.
    PrimaryMissing,
    /// A row resolves to a primary filed under a different holder spelling than
    /// the row's own suffix. `put_steward` derives the key from
    /// `steward.holder_did`, so every row it writes agrees with its body; a
    /// disagreement is a defect, and re-filing it would be a normalization no
    /// rule here permits.
    PrimaryMismatch,
}

impl StewardIndexDefect {
    /// A stable, payload-free reason class for diagnostics.
    pub fn reason_class(self) -> &'static str {
        match self {
            StewardIndexDefect::MalformedRow => "steward_index_malformed",
            StewardIndexDefect::PrimaryMissing => "steward_index_primary_missing",
            StewardIndexDefect::PrimaryMismatch => "steward_index_primary_mismatch",
        }
    }
}

// ============================================================================
// Fallible listings (S46 A2)
// ============================================================================

/// The `keyspace` a holder listing reports in a [`CommonsListingError`].
const LISTING_KEYSPACE_HOLDERS: &str = "commons/holders";
/// The `keyspace` a steward listing reports in a [`CommonsListingError`].
const LISTING_KEYSPACE_STEWARDS: &str = "commons/stewards";
/// A primary key whose suffix is not the hex record id the writer files it under.
const LISTING_REASON_KEY_UNCLASSIFIABLE: &str = "primary_key_unclassifiable";
/// A primary row whose value does not decode as the record its keyspace holds.
const LISTING_REASON_ROW_UNDECODABLE: &str = "primary_row_undecodable";

/// Why a Commons listing could not be produced as a complete answer.
///
/// A listing is an enumeration of authoritative state, so it has exactly three outcomes: the
/// complete list (which may be empty), "the state could not be read right now", and "the state
/// was read but some of it is not a record". The last two must never be reported as the first:
/// an empty or shortened list on failure is a false authoritative statement ("no members").
///
/// Carried as a class and a count, never as content, for the reason [`HolderIndexDefect`] is: a
/// diagnostic that reproduced a key, a DID or row bytes would put member identities into logs and
/// error bodies. `Unavailable` keeps the backend error as its `source` for operators; its
/// `Display` does not repeat it.
#[derive(Debug)]
pub enum CommonsListingError {
    /// The scan itself failed; nothing is known about the keyspace.
    Unavailable {
        /// The keyspace that was being listed (a fixed name, not a key).
        keyspace: &'static str,
        /// The backend error.
        source: anyhow::Error,
    },
    /// The scan succeeded, but `unreadable_rows` primary rows cannot be read as records.
    Invalid {
        /// The keyspace that was being listed (a fixed name, not a key).
        keyspace: &'static str,
        /// How many primary rows are unreadable (keys and values together).
        unreadable_rows: usize,
        /// `primary_key_unclassifiable` if any key was not a hex record id (it takes
        /// precedence), else `primary_row_undecodable`.
        reason_class: &'static str,
    },
}

impl CommonsListingError {
    /// The keyspace that was being listed.
    pub fn keyspace(&self) -> &'static str {
        match self {
            CommonsListingError::Unavailable { keyspace, .. }
            | CommonsListingError::Invalid { keyspace, .. } => keyspace,
        }
    }

    /// A stable, payload-free reason class for diagnostics.
    pub fn reason_class(&self) -> &'static str {
        match self {
            CommonsListingError::Unavailable { .. } => "listing_unavailable",
            CommonsListingError::Invalid { reason_class, .. } => reason_class,
        }
    }

    /// How many primary rows were unreadable (zero for `Unavailable`: nothing was read).
    pub fn unreadable_rows(&self) -> usize {
        match self {
            CommonsListingError::Unavailable { .. } => 0,
            CommonsListingError::Invalid {
                unreadable_rows, ..
            } => *unreadable_rows,
        }
    }
}

impl std::fmt::Display for CommonsListingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CommonsListingError::Unavailable { keyspace, .. } => {
                write!(f, "commons listing unavailable: scan of {keyspace} failed")
            }
            CommonsListingError::Invalid {
                keyspace,
                unreadable_rows,
                reason_class,
            } => write!(
                f,
                "commons listing invalid: {unreadable_rows} unreadable primary row(s) in \
                 {keyspace} ({reason_class})"
            ),
        }
    }
}

impl std::error::Error for CommonsListingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CommonsListingError::Unavailable { source, .. } => Some(&**source),
            CommonsListingError::Invalid { .. } => None,
        }
    }
}

/// What the steward-by-holder-DID namespace proves about one holder principal.
///
/// The index is keyed by the holder's *textual* spelling, and its value — a
/// `StewardId` — is `SHA-256("steward:" ‖ steward_did.as_str())`, a hash over
/// another spelling. Two spellings of one holder therefore reach two
/// independent steward records, which the N2-A startup gate refuses
/// (`icn-commons/steward_by_did`, `FailClosed`). An exact-key miss proves only
/// that one spelling is unused; this states the difference so neither the
/// writer nor registration can act on a spelling answer as if it were a
/// principal answer. Principals are compared with `Did` equality, which
/// decodes — the same relation the collision scan groups rows by.
#[derive(Debug)]
pub enum StewardPrincipalClassification {
    /// A row under this holder's exact spelling resolves to a primary record
    /// filed under that same spelling. Boxed: much larger than the others.
    Held(Box<StewardRecord>),
    /// A row under a *different* spelling of this holder principal exists. No
    /// rule chooses which office holder survives, so a writer must stop.
    SamePrincipalOtherSpelling,
    /// No row names this principal, and every row was readable enough for that
    /// to be a proof rather than a guess.
    ProvenAbsent,
    /// The namespace cannot be read as evidence about this principal.
    Unreadable(StewardIndexDefect),
}

/// How [`CommonsStore::put_steward`] may write a record that passed its check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StewardWriteMode {
    /// Primary record and its steward-by-holder-DID row.
    Full,
    /// Primary record only: an authority-reducing transition on a pre-guard
    /// orphaned or unindexed record. The index is left exactly as found.
    RecordOnly,
}

/// Whether moving a steward from status `from` to `to` strictly reduces the
/// authority it holds.
///
/// `Active` is the only status that can act (`can_attest`). `Suspended` is
/// reversible (`reinstate`), `Retired` and `Revoked` are terminal, and
/// `Revoked` additionally records cause. The allowed moves are therefore
/// exactly the lifecycle callers that remove authority — `suspend_steward`,
/// `retire_steward`, `revoke_steward` — applied in the reducing direction:
///
/// - `Active → Suspended | Retired | Revoked`
/// - `Suspended → Retired | Revoked`
/// - `Retired → Revoked`
///
/// Everything else — `reinstate` (`Suspended → Active`), re-suspending with a
/// new reason, rewriting a revocation — is not a reduction.
fn steward_status_reduces(from: &StewardStatus, to: &StewardStatus) -> bool {
    use StewardStatus::{Active, Retired, Revoked, Suspended};
    matches!(
        (from, to),
        (Active, Suspended { .. } | Retired | Revoked { .. })
            | (Suspended { .. }, Retired | Revoked { .. })
            | (Retired, Revoked { .. })
    )
}

/// Whether `incoming` differs from the `existing` filed record only by
/// removing authority.
///
/// Required, all of:
/// - identity fields (`steward_id`, `steward_did`, `holder_did`) byte-identical;
/// - status unchanged or moved by [`steward_status_reduces`];
/// - bond unchanged or lower (`slash_steward_bond[_for_decision]`);
/// - `applied_sanctions` a superset of the filed set, with AT MOST ONE new
///   marker per write, and only alongside a sanction's effect: the status
///   unchanged and either the bond lowered or the bond already zero (a valid
///   sanction whose bond is exhausted still records its marker). The store
///   limits markers per write; it does not bind a marker to a dispatched
///   decision, so marker provenance is not established here;
/// - at least one actual reduction: a reducing status move, a lower bond, or
///   a single sanction marker recorded at zero bond;
/// - every other field — term, jurisdiction, specializations, contact,
///   reputation, attestation and dispute counters, approval, timestamps of
///   creation — unchanged. `updated_at` may move.
///
/// The last rule is checked by normalizing the four permitted fields and
/// comparing the serialized records, so a field added to `StewardRecord`
/// later is held equal by default (fail-closed) rather than silently allowed.
fn steward_write_reduces_authority(
    existing: &StewardRecord,
    incoming: &StewardRecord,
) -> Result<bool> {
    if existing.steward_id != incoming.steward_id
        || existing.steward_did.as_str() != incoming.steward_did.as_str()
        || existing.holder_did.as_str() != incoming.holder_did.as_str()
    {
        return Ok(false);
    }
    let status_reduced = steward_status_reduces(&existing.status, &incoming.status);
    if !status_reduced && existing.status != incoming.status {
        return Ok(false);
    }
    if incoming.bond_amount > existing.bond_amount
        || !existing
            .applied_sanctions
            .is_subset(&incoming.applied_sanctions)
    {
        return Ok(false);
    }
    let added_markers = incoming.applied_sanctions.len() - existing.applied_sanctions.len();
    let bond_lowered = incoming.bond_amount < existing.bond_amount;
    let zero_bond_sanction = existing.bond_amount == 0 && incoming.bond_amount == 0;
    if added_markers > 1
        || (added_markers == 1
            && (existing.status != incoming.status || !(bond_lowered || zero_bond_sanction)))
    {
        return Ok(false);
    }
    if !status_reduced && !bond_lowered && added_markers == 0 {
        return Ok(false);
    }

    let mut normalized = incoming.clone();
    normalized.status = existing.status.clone();
    normalized.bond_amount = existing.bond_amount;
    normalized.applied_sanctions = existing.applied_sanctions.clone();
    normalized.updated_at = existing.updated_at;
    let a = serde_json::to_vec(&normalized).context("Serialization failed")?;
    let b = serde_json::to_vec(existing).context("Serialization failed")?;
    Ok(a == b)
}

// ============================================================================
// Storage Backend Trait
// ============================================================================

/// One write of a [`CommonsStoreBackend::write_atomic`] batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommonsWrite<'a> {
    /// Set `key` to `value`.
    Put { key: &'a [u8], value: &'a [u8] },
    /// Remove `key` (absent is not an error).
    Delete { key: &'a [u8] },
}

impl<'a> CommonsWrite<'a> {
    /// The key this write touches.
    pub fn key(&self) -> &'a [u8] {
        match self {
            CommonsWrite::Put { key, .. } | CommonsWrite::Delete { key } => key,
        }
    }
}

/// Low-level key-value store backend trait
pub trait CommonsStoreBackend: Send + Sync {
    /// Get a value by key
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>>;

    /// Store a key-value pair
    fn put(&self, key: &[u8], value: &[u8]) -> Result<()>;

    /// Delete a key
    fn delete(&self, key: &[u8]) -> Result<()>;

    /// Scan all keys with a given prefix
    fn scan(&self, prefix: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>>;

    /// Check if a key exists
    fn exists(&self, key: &[u8]) -> Result<bool> {
        Ok(self.get(key)?.is_some())
    }

    /// Flush pending writes to durable storage. Default is a no-op for in-memory backends.
    fn flush(&self) -> Result<()> {
        Ok(())
    }

    /// Apply every write in `writes` as one unit.
    ///
    /// - **`Ok`**: every write was applied (visibility; durability still follows the backend's
    ///   normal flush rules, as for [`Self::put`]).
    /// - **`Err`**: the outcome is UNKNOWN to the caller: none, all, or (on a backend-internal
    ///   I/O or corruption error) only part of the batch may be visible. Callers must not assume
    ///   any of these and must re-read. A failure the backend detects before applying anything
    ///   (for example a refused request) leaves nothing applied.
    /// - **Crash/restart**: after a crash during an otherwise successful commit, recovery shows
    ///   all of the batch or none of it, to the extent the storage engine guarantees this (sled
    ///   replays a batch only once its commit is sealed). This does NOT extend to a batch that
    ///   already returned `Err`: a backend-internal failure part-way through may leave a prefix
    ///   that is also replayed after a clean restart, so the `Err` rule (re-read) still applies.
    ///
    /// There is deliberately **no default implementation** (the same rule as `icn-store`'s
    /// `Store::delete_atomic`): a default could only loop `put`/`delete`, which is exactly the
    /// torn primary/index write this method exists to prevent, and a new backend would inherit
    /// the defect silently.
    fn write_atomic(&self, writes: &[CommonsWrite<'_>]) -> Result<()>;
}

/// Allow `Arc<dyn CommonsStoreBackend>` to be used as a backend directly.
/// This enables type-erased `CommonsManager` construction without changing handler signatures.
impl CommonsStoreBackend for Arc<dyn CommonsStoreBackend> {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.as_ref().get(key)
    }
    fn put(&self, key: &[u8], value: &[u8]) -> Result<()> {
        self.as_ref().put(key, value)
    }
    fn delete(&self, key: &[u8]) -> Result<()> {
        self.as_ref().delete(key)
    }
    fn scan(&self, prefix: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        self.as_ref().scan(prefix)
    }
    fn flush(&self) -> Result<()> {
        self.as_ref().flush()
    }
    fn write_atomic(&self, writes: &[CommonsWrite<'_>]) -> Result<()> {
        self.as_ref().write_atomic(writes)
    }
}

// ============================================================================
// In-Memory Implementation
// ============================================================================

/// In-memory store implementation for testing and development
#[derive(Default)]
pub struct InMemoryCommonsStore {
    pub(crate) data: RwLock<BTreeMap<Vec<u8>, Vec<u8>>>,
}

impl InMemoryCommonsStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Get total entry count
    pub fn len(&self) -> usize {
        self.data
            .read()
            .unwrap_or_else(|poisoned| {
                warn!("Data lock poisoned, recovering");
                poisoned.into_inner()
            })
            .len()
    }

    /// Check if empty
    pub fn is_empty(&self) -> bool {
        self.data
            .read()
            .unwrap_or_else(|poisoned| {
                warn!("Data lock poisoned, recovering");
                poisoned.into_inner()
            })
            .is_empty()
    }

    /// Clear all data
    pub fn clear(&self) {
        self.data
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Data lock poisoned, recovering");
                poisoned.into_inner()
            })
            .clear();
    }
}

impl CommonsStoreBackend for InMemoryCommonsStore {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(self
            .data
            .read()
            .unwrap_or_else(|poisoned| {
                warn!("Data lock poisoned, recovering");
                poisoned.into_inner()
            })
            .get(key)
            .cloned())
    }

    fn put(&self, key: &[u8], value: &[u8]) -> Result<()> {
        self.data
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Data lock poisoned, recovering");
                poisoned.into_inner()
            })
            .insert(key.to_vec(), value.to_vec());
        Ok(())
    }

    fn delete(&self, key: &[u8]) -> Result<()> {
        self.data
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Data lock poisoned, recovering");
                poisoned.into_inner()
            })
            .remove(key);
        Ok(())
    }

    fn write_atomic(&self, writes: &[CommonsWrite<'_>]) -> Result<()> {
        let mut data = self.data.write().unwrap_or_else(|poisoned| {
            warn!("Data lock poisoned, recovering");
            poisoned.into_inner()
        });
        for write in writes {
            match write {
                CommonsWrite::Put { key, value } => {
                    data.insert(key.to_vec(), value.to_vec());
                }
                CommonsWrite::Delete { key } => {
                    data.remove(*key);
                }
            }
        }
        Ok(())
    }

    fn scan(&self, prefix: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let data = self.data.read().unwrap_or_else(|poisoned| {
            warn!("Data lock poisoned, recovering");
            poisoned.into_inner()
        });
        Ok(data
            .range(prefix.to_vec()..)
            .take_while(|(k, _)| k.starts_with(prefix))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect())
    }
}

// ============================================================================
// Sled Implementation (Feature-gated)
// ============================================================================

/// Sled-based persistent store implementation
///
/// Sled is an unconditional dependency of `icn-commons`. No feature flag is
/// required to use this backend.
pub struct SledCommonsStore {
    db: sled::Db,
}

/// Returns `true` when a `sled::Error` indicates that the OS file lock
/// for the database is currently held by another process (or the
/// previous in-process flusher hasn't exited yet).
///
/// Two shapes are matched, both representing the same underlying race:
///
/// 1. **Bare `WouldBlock`.** Some platforms / future sled versions
///    can surface the kernel's `EAGAIN` from `flock(LOCK_NB)`
///    directly as `Error::Io(io::Error::new(ErrorKind::WouldBlock, ...))`.
/// 2. **Sled 0.34's wrapped form.** sled 0.34.7 wraps the
///    `try_lock_exclusive` failure as
///    `Error::Io(io::Error::new(ErrorKind::Other, format!("could not
///    acquire lock on {:?}: {:?}", path, e)))`. The outer `kind()` is
///    `Other`, not `WouldBlock`. The classifier must detect this
///    wrapped form by message substring, otherwise the retry loop in
///    `SledCommonsStore::open` would never trigger for the actual
///    real-world race this primitive is meant to defend against.
///    See `sled-0.34.7/src/config.rs::Config::try_lock` for the wrap
///    site.
///
/// Other I/O errors (`NotFound`, `PermissionDenied`, etc.) and
/// non-I/O sled errors do not match.
fn is_sled_lock_contention(e: &sled::Error) -> bool {
    match e {
        sled::Error::Io(io_err) => match io_err.kind() {
            // Direct `EAGAIN` surface (some platforms / future sled).
            std::io::ErrorKind::WouldBlock => true,
            // Sled 0.34's wrap: `kind = Other` with a message that
            // begins with "could not acquire lock". The substring
            // match is intentionally narrow; any other `Other` I/O
            // error must NOT be retried.
            std::io::ErrorKind::Other => {
                let msg = io_err.to_string();
                msg.contains("could not acquire lock")
            }
            _ => false,
        },
        _ => false,
    }
}

impl SledCommonsStore {
    /// Open a persistent Sled database at the given path.
    ///
    /// Retries briefly on lock contention. sled 0.34 spawns a
    /// background flusher thread that holds the OS `flock(LOCK_EX)` on
    /// the database directory's lockfile. On `Db::drop`, sled signals
    /// the flusher to stop but does **not** synchronously join it —
    /// the flock is released only when the flusher actually exits.
    /// Without a retry, an immediate-reopen pattern (drop a manager,
    /// open a new one against the same path) races against sled's
    /// internal shutdown. sled 0.34.7 surfaces the `flock(LOCK_NB)`
    /// failure as a wrapped `io::Error` with `kind = Other` and a
    /// message beginning with "could not acquire lock"; see
    /// `is_sled_lock_contention` for the exact match. This is
    /// load-dependent and primarily fires on busy CI runners but is
    /// also reachable in production daemon-restart scenarios.
    ///
    /// The retry loop:
    /// - retries only on lock-contention errors per
    ///   `is_sled_lock_contention`; every other error path is
    ///   surfaced immediately (`NotFound`, `PermissionDenied`,
    ///   deserialization, corruption, etc.);
    /// - performs at most one cold-open attempt + `MAX_RETRIES`
    ///   sleeping retries (so up to `1 + MAX_RETRIES` total
    ///   `sled::open()` calls — currently up to 9);
    /// - uses exponential backoff capped at a `MAX_TOTAL_BACKOFF_MS`
    ///   total sleep budget (500ms) so a genuinely-stuck lockfile
    ///   fails fast;
    /// - is a no-op on the cold-open path (single attempt, no sleep).
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self> {
        // Number of *retries* after the initial cold-open attempt.
        // Total `sled::open()` calls in the worst case is therefore
        // `1 + MAX_RETRIES`. Naming this MAX_RETRIES (rather than
        // MAX_ATTEMPTS) matches the loop semantics: `attempt` counts
        // how many retries have already slept.
        const MAX_RETRIES: u32 = 8;
        const INITIAL_BACKOFF_MS: u64 = 10;
        const MAX_TOTAL_BACKOFF_MS: u64 = 500;

        let path = path.as_ref();
        let mut retries: u32 = 0;
        let mut total_slept_ms: u64 = 0;
        loop {
            match sled::open(path) {
                Ok(db) => return Ok(SledCommonsStore { db }),
                Err(e)
                    if is_sled_lock_contention(&e)
                        && retries < MAX_RETRIES
                        && total_slept_ms < MAX_TOTAL_BACKOFF_MS =>
                {
                    let remaining_budget = MAX_TOTAL_BACKOFF_MS - total_slept_ms;
                    let backoff_ms = (INITIAL_BACKOFF_MS << retries).min(remaining_budget);
                    debug!(
                        retry = retries,
                        backoff_ms,
                        path = ?path,
                        "Sled open hit lock-contention; backing off and retrying"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(backoff_ms));
                    total_slept_ms += backoff_ms;
                    retries += 1;
                }
                Err(e) => return Err(e).context("Failed to open Sled database"),
            }
        }
    }

    /// Create a temporary Sled database (deleted on drop)
    pub fn temporary() -> Result<Self> {
        let db = sled::Config::new()
            .temporary(true)
            .open()
            .context("Failed to create temporary Sled database")?;
        Ok(SledCommonsStore { db })
    }

    /// Flush all pending writes to disk
    pub fn flush(&self) -> Result<()> {
        self.db.flush().context("Failed to flush Sled database")?;
        Ok(())
    }

    /// Get approximate database size in bytes
    pub fn size_on_disk(&self) -> Result<u64> {
        Ok(self.db.size_on_disk().unwrap_or(0))
    }
}

impl CommonsStoreBackend for SledCommonsStore {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(self.db.get(key)?.map(|v| v.to_vec()))
    }

    fn put(&self, key: &[u8], value: &[u8]) -> Result<()> {
        self.db.insert(key, value)?;
        Ok(())
    }

    fn delete(&self, key: &[u8]) -> Result<()> {
        self.db.remove(key)?;
        Ok(())
    }

    fn scan(&self, prefix: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let mut results = Vec::new();
        for item in self.db.scan_prefix(prefix) {
            let (k, v) = item?;
            results.push((k.to_vec(), v.to_vec()));
        }
        Ok(results)
    }

    fn flush(&self) -> Result<()> {
        self.db.flush().context("Failed to flush Sled database")?;
        Ok(())
    }

    /// One `sled::Batch` applied with `apply_batch`, which sled commits atomically.
    fn write_atomic(&self, writes: &[CommonsWrite<'_>]) -> Result<()> {
        let mut batch = sled::Batch::default();
        for write in writes {
            match write {
                CommonsWrite::Put { key, value } => batch.insert(*key, *value),
                CommonsWrite::Delete { key } => batch.remove(*key),
            }
        }
        self.db
            .apply_batch(batch)
            .context("Failed to apply atomic Commons write batch")?;
        Ok(())
    }
}

// ============================================================================
// Commons Store (High-Level Interface)
// ============================================================================

/// Cache configuration
#[derive(Clone)]
pub struct CacheConfig {
    pub anchor_cache_size: usize,
    pub holder_cache_size: usize,
    pub charter_cache_size: usize,
    pub steward_cache_size: usize,
    pub amendment_cache_size: usize,
    pub appeal_cache_size: usize,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            anchor_cache_size: 1000,
            holder_cache_size: 1000,
            charter_cache_size: 500,
            steward_cache_size: 200,
            amendment_cache_size: 500,
            appeal_cache_size: 500,
        }
    }
}

/// High-level Commons storage with caching.
///
/// `S` is the storage backend. When used from `CommonsInner`, `S` is
/// `Arc<dyn CommonsStoreBackend>` (a single Arc wrapping the backend). The
/// backend is stored as `S` directly — not wrapped in an additional `Arc` —
/// so callers that already pass an `Arc` do not end up with a nested
/// `Arc<Arc<...>>`.
pub struct CommonsStore<S: CommonsStoreBackend> {
    store: S,
    // Caches for frequently accessed records
    anchor_cache: RwLock<LruCache<String, PersonhoodAnchor>>,
    holder_cache: RwLock<LruCache<String, CommonsHolderRecord>>,
    charter_cache: RwLock<LruCache<String, Charter>>,
    steward_cache: RwLock<LruCache<String, StewardRecord>>,
    amendment_cache: RwLock<LruCache<String, Amendment>>,
    appeal_cache: RwLock<LruCache<String, Appeal>>,
}

impl<S: CommonsStoreBackend> CommonsStore<S> {
    /// Create a new CommonsStore with default cache sizes.
    ///
    /// Pass the backend directly. If the backend is already an `Arc<B>`,
    /// pass the `Arc` — it will not be double-wrapped.
    pub fn new(store: S) -> Self {
        Self::with_config(store, CacheConfig::default())
    }

    /// Create with custom cache configuration
    pub fn with_config(store: S, config: CacheConfig) -> Self {
        // Helper to ensure cache size is at least 1
        // SAFETY: .max(1) ensures the value is always non-zero
        #[allow(clippy::unwrap_used)]
        fn cache_size(size: usize) -> NonZeroUsize {
            NonZeroUsize::new(size.max(1)).unwrap()
        }

        Self {
            store,
            anchor_cache: RwLock::new(LruCache::new(cache_size(config.anchor_cache_size))),
            holder_cache: RwLock::new(LruCache::new(cache_size(config.holder_cache_size))),
            charter_cache: RwLock::new(LruCache::new(cache_size(config.charter_cache_size))),
            steward_cache: RwLock::new(LruCache::new(cache_size(config.steward_cache_size))),
            amendment_cache: RwLock::new(LruCache::new(cache_size(config.amendment_cache_size))),
            appeal_cache: RwLock::new(LruCache::new(cache_size(config.appeal_cache_size))),
        }
    }

    /// Get reference to underlying backend
    pub fn backend(&self) -> &S {
        &self.store
    }

    // ========================================================================
    // Generic Helpers
    // ========================================================================

    fn make_key(prefix: &[u8], id: &str) -> Vec<u8> {
        let mut key = prefix.to_vec();
        key.extend_from_slice(id.as_bytes());
        key
    }

    fn serialize<T: Serialize>(value: &T) -> Result<Vec<u8>> {
        serde_json::to_vec(value).context("Serialization failed")
    }

    fn deserialize<T: DeserializeOwned>(data: &[u8]) -> Result<T> {
        serde_json::from_slice(data).context("Deserialization failed")
    }

    /// Scan `prefix` for a strict listing and return the values of its primary rows, plus how
    /// many keys could not be classified.
    ///
    /// A key under one of `index_prefixes` (matched as an exact byte prefix, never a substring)
    /// is an index row and is skipped. Every other key must be `prefix` followed by exactly
    /// `2 * id_bytes` lowercase hex digits — the shape the writer files a primary under — or it
    /// is counted as unclassifiable: the layout says a record belongs there, so silently
    /// skipping it would shorten the listing. A scan error is `Unavailable`, never an empty list.
    fn listing_primary_rows(
        &self,
        keyspace: &'static str,
        prefix: &[u8],
        index_prefixes: &[&[u8]],
        id_bytes: usize,
    ) -> Result<(Vec<Vec<u8>>, usize), CommonsListingError> {
        let entries = self
            .store
            .scan(prefix)
            .map_err(|source| CommonsListingError::Unavailable { keyspace, source })?;
        let mut primaries = Vec::with_capacity(entries.len());
        let mut unclassifiable = 0usize;
        for (key, value) in entries {
            if index_prefixes.iter().any(|index| key.starts_with(index)) {
                continue;
            }
            let well_formed = key.strip_prefix(prefix).is_some_and(|suffix| {
                suffix.len() == 2 * id_bytes
                    && suffix
                        .iter()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            });
            if well_formed {
                primaries.push(value);
            } else {
                unclassifiable += 1;
            }
        }
        Ok((primaries, unclassifiable))
    }

    /// `Ok` only when every primary row was classified and decoded.
    fn listing_verdict(
        keyspace: &'static str,
        unclassifiable: usize,
        undecodable: usize,
    ) -> Result<(), CommonsListingError> {
        let unreadable_rows = unclassifiable + undecodable;
        if unreadable_rows == 0 {
            return Ok(());
        }
        let reason_class = if unclassifiable > 0 {
            LISTING_REASON_KEY_UNCLASSIFIABLE
        } else {
            LISTING_REASON_ROW_UNDECODABLE
        };
        Err(CommonsListingError::Invalid {
            keyspace,
            unreadable_rows,
            reason_class,
        })
    }

    // ========================================================================
    // PersonhoodAnchor Operations
    // ========================================================================

    /// Store a PersonhoodAnchor
    pub fn put_anchor(&self, anchor: &PersonhoodAnchor) -> Result<()> {
        let id = hex::encode(anchor.id());
        let did = anchor.to_did().to_string();

        // Store main record
        let key = Self::make_key(ANCHOR_PREFIX, &id);
        let value = Self::serialize(anchor)?;
        self.store.put(&key, &value)?;

        // Update DID index
        let did_key = Self::make_key(ANCHOR_BY_DID_PREFIX, &did);
        self.store.put(&did_key, id.as_bytes())?;

        // Update cache
        self.anchor_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Anchor cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .put(id.clone(), anchor.clone());

        debug!("Stored anchor: {}", id);
        Ok(())
    }

    /// Get a PersonhoodAnchor by ID
    pub fn get_anchor(&self, id: &str) -> Result<Option<PersonhoodAnchor>> {
        // Check cache
        if let Some(cached) = self
            .anchor_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Anchor cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .get(id)
        {
            return Ok(Some(cached.clone()));
        }

        // Load from storage
        let key = Self::make_key(ANCHOR_PREFIX, id);
        if let Some(value) = self.store.get(&key)? {
            let anchor: PersonhoodAnchor = Self::deserialize(&value)?;
            self.anchor_cache
                .write()
                .unwrap_or_else(|poisoned| {
                    warn!("Anchor cache lock poisoned, recovering");
                    poisoned.into_inner()
                })
                .put(id.to_string(), anchor.clone());
            return Ok(Some(anchor));
        }

        Ok(None)
    }

    /// Get anchor by DID
    pub fn get_anchor_by_did(&self, did: &str) -> Result<Option<PersonhoodAnchor>> {
        let did_key = Self::make_key(ANCHOR_BY_DID_PREFIX, did);
        if let Some(id_bytes) = self.store.get(&did_key)? {
            let id = String::from_utf8(id_bytes).context("Invalid anchor ID")?;
            return self.get_anchor(&id);
        }
        Ok(None)
    }

    /// Add a DID -> anchor_id index entry
    ///
    /// This is used when the enrollment DID differs from the anchor's internal DID.
    pub fn put_anchor_did_index(&self, did: &str, anchor_id: &str) -> Result<()> {
        let did_key = Self::make_key(ANCHOR_BY_DID_PREFIX, did);
        self.store.put(&did_key, anchor_id.as_bytes())?;
        Ok(())
    }

    /// What the durable anchor-by-DID namespace proves about one principal.
    ///
    /// The question an enrollment must ask — "does this *principal* already
    /// have a personhood anchor?" — is not the question
    /// [`Self::get_anchor_by_did`] answers. That is one exact-key `get`, so a
    /// miss proves only that one spelling is unused. Absence of the principal
    /// is a claim about *every* spelling, so it is established by reading the
    /// namespace, never inferred from the single key that missed.
    ///
    /// This is deliberately *not* a change to [`Self::get_anchor_by_did`]:
    /// reads stay fail-closed per spelling. It answers only the question an
    /// enrollment must ask.
    ///
    /// A healthy store holds *two* rows per anchor — one under
    /// `anchor.to_did()` from [`Self::put_anchor`] and one under the enrollment
    /// spelling from [`Self::put_anchor_did_index`] — and those two DIDs name
    /// different principals, because the anchor-derived one is a function of a
    /// random anchor id. Two rows for one anchor are therefore normal and are
    /// not a collision; two rows for one *principal* are the defect.
    pub fn classify_anchor_enrollment(&self, did: &Did) -> Result<AnchorEnrollmentClassification> {
        // The exact spelling. A hit here is also where the row's value is
        // proven to be an anchor id that resolves: `get_anchor_by_did` maps an
        // unresolvable value to `Ok(None)`, which an enrollment would read as
        // permission to mint over durable evidence.
        let did_key = Self::make_key(ANCHOR_BY_DID_PREFIX, &did.to_string());
        if let Some(id_bytes) = self.store.get(&did_key)? {
            let Ok(id) = String::from_utf8(id_bytes) else {
                return Ok(AnchorEnrollmentClassification::Unreadable(
                    AnchorIndexDefect::MalformedRow,
                ));
            };
            // The value must be the shape both anchor writers emit —
            // `hex::encode` of a 32-byte anchor id, so 64 lowercase hex digits.
            // Without this check a value that is UTF-8 but not an anchor id at
            // all simply fails to resolve, and the row would be reported as a
            // dangling reference whose primary is missing. Both refuse, so
            // nothing is unsafe either way; but they are different defects and
            // an operator acts on them differently.
            if id.len() != 2 * ANCHOR_ID_BYTES
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Ok(AnchorEnrollmentClassification::Unreadable(
                    AnchorIndexDefect::MalformedRow,
                ));
            }
            if self.get_anchor(&id)?.is_none() {
                return Ok(AnchorEnrollmentClassification::Unreadable(
                    AnchorIndexDefect::PrimaryMissing,
                ));
            }
            // Note the absence of a key/body agreement check here. For a
            // holder that check is sound because `put_holder` derives the key
            // from the body; for an anchor it would refuse every row
            // `put_anchor_did_index` writes, which is the namespace working as
            // designed. See [`AnchorIndexDefect`].
            return Ok(AnchorEnrollmentClassification::Held { anchor_id: id });
        }

        // No row under this spelling. Absence of the *principal* is a claim
        // about every spelling, so it is established by reading the namespace —
        // never inferred from the single key that missed. A row that names this
        // principal under another spelling is decisive on its own: whatever
        // state its primary is in, the principal is already anchored here, and
        // adopting or re-keying that anchor is not a rule M4 carries.
        //
        // Rows are compared by decoded identifier bytes, not by parsing each
        // suffix into a `Did`. That is not an optimisation, it is the only
        // correct reading of this namespace: `put_anchor` files an anchor under
        // `Did::from_anchor_id`, whose 32 bytes are a SHA-256 anchor id and so
        // are not a valid Ed25519 point — `Did::from_str` rejects it. Half the
        // rows in a *healthy* store are therefore unparseable as a validated
        // `Did`, and a classifier built on `from_str` would report every one of
        // them as unreadable evidence and refuse every enrollment.
        // `identifier_bytes_of_spelling` is the decode `Did` itself delegates
        // to, and the one the collision scanner groups by, so the runtime
        // refusal and the startup gate read these bytes the same way by
        // construction rather than by coincidence.
        let want = identifier_bytes_of_spelling(did.as_str())
            .context("the enrolling DID names no ICN principal")?;
        for (key, _) in self.store.scan(ANCHOR_BY_DID_PREFIX)? {
            // A scanned key that does not carry the prefix it was scanned
            // under is a backend contract this store cannot interpret. Both
            // in-tree backends return whole keys, so this is unreachable
            // today — but skipping such a row would be the one arm in this
            // function that turns unreadable evidence back into inferred
            // absence, which is the mistake the whole classification exists
            // to prevent.
            let Some(suffix) = key.strip_prefix(ANCHOR_BY_DID_PREFIX) else {
                return Ok(AnchorEnrollmentClassification::Unreadable(
                    AnchorIndexDefect::MalformedRow,
                ));
            };
            let Ok(spelling) = std::str::from_utf8(suffix) else {
                return Ok(AnchorEnrollmentClassification::Unreadable(
                    AnchorIndexDefect::MalformedRow,
                ));
            };
            // An `Err` here means the suffix names no ICN principal at all —
            // not that it names a different one. The layout says a spelling
            // belongs there, so such a row cannot be ruled out as this
            // principal, and skipping it would turn unreadable evidence back
            // into inferred absence.
            let Ok(row_bytes) = identifier_bytes_of_spelling(spelling) else {
                return Ok(AnchorEnrollmentClassification::Unreadable(
                    AnchorIndexDefect::MalformedRow,
                ));
            };
            if row_bytes == want {
                return Ok(AnchorEnrollmentClassification::SamePrincipalOtherSpelling);
            }
        }

        Ok(AnchorEnrollmentClassification::ProvenAbsent)
    }

    /// Delete an anchor
    pub fn delete_anchor(&self, id: &str) -> Result<bool> {
        if let Some(anchor) = self.get_anchor(id)? {
            let did = anchor.to_did().to_string();

            // Delete main record
            let key = Self::make_key(ANCHOR_PREFIX, id);
            self.store.delete(&key)?;

            // Delete DID index
            let did_key = Self::make_key(ANCHOR_BY_DID_PREFIX, &did);
            self.store.delete(&did_key)?;

            // Remove from cache
            self.anchor_cache
                .write()
                .unwrap_or_else(|poisoned| {
                    warn!("Anchor cache lock poisoned, recovering");
                    poisoned.into_inner()
                })
                .pop(id);

            debug!("Deleted anchor: {}", id);
            return Ok(true);
        }
        Ok(false)
    }

    /// List all anchors
    pub fn list_anchors(&self) -> Result<Vec<PersonhoodAnchor>> {
        let entries = self.store.scan(ANCHOR_PREFIX)?;
        let mut anchors = Vec::new();

        for (key, value) in entries {
            // Skip index entries
            if !key.starts_with(ANCHOR_BY_DID_PREFIX) {
                if let Ok(anchor) = Self::deserialize::<PersonhoodAnchor>(&value) {
                    anchors.push(anchor);
                }
            }
        }

        Ok(anchors)
    }

    // ========================================================================
    // CommonsHolderRecord Operations
    // ========================================================================

    /// Store a CommonsHolderRecord
    pub fn put_holder(&self, holder: &CommonsHolderRecord) -> Result<()> {
        let id = hex::encode(holder.id());
        let did = holder.holder_did.to_string();
        let anchor_id = hex::encode(holder.anchor_id);

        // Main record, DID index and anchor index: one atomic batch (S46 A3), so a failed
        // index write never leaves a primary row behind.
        let key = Self::make_key(HOLDER_PREFIX, &id);
        let value = Self::serialize(holder)?;
        let did_key = Self::make_key(HOLDER_BY_DID_PREFIX, &did);
        let anchor_key = Self::make_key(HOLDER_BY_ANCHOR_PREFIX, &anchor_id);
        if let Err(error) = self.store.write_atomic(&[
            CommonsWrite::Put {
                key: &key,
                value: &value,
            },
            CommonsWrite::Put {
                key: &did_key,
                value: id.as_bytes(),
            },
            CommonsWrite::Put {
                key: &anchor_key,
                value: id.as_bytes(),
            },
        ]) {
            // The outcome is unknown: drop the cached entry so later reads re-read storage.
            self.holder_cache
                .write()
                .unwrap_or_else(|poisoned| {
                    warn!("Holder cache lock poisoned, recovering");
                    poisoned.into_inner()
                })
                .pop(&id);
            return Err(error);
        }

        // Update cache
        self.holder_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Holder cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .put(id.clone(), holder.clone());

        debug!("Stored holder: {}", id);
        Ok(())
    }

    /// Get a CommonsHolderRecord by ID
    pub fn get_holder(&self, id: &str) -> Result<Option<CommonsHolderRecord>> {
        // Check cache
        if let Some(cached) = self
            .holder_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Holder cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .get(id)
        {
            return Ok(Some(cached.clone()));
        }

        // Load from storage
        let key = Self::make_key(HOLDER_PREFIX, id);
        if let Some(value) = self.store.get(&key)? {
            let holder: CommonsHolderRecord = Self::deserialize(&value)?;
            self.holder_cache
                .write()
                .unwrap_or_else(|poisoned| {
                    warn!("Holder cache lock poisoned, recovering");
                    poisoned.into_inner()
                })
                .put(id.to_string(), holder.clone());
            return Ok(Some(holder));
        }

        Ok(None)
    }

    /// Get holder by DID
    pub fn get_holder_by_did(&self, did: &str) -> Result<Option<CommonsHolderRecord>> {
        let did_key = Self::make_key(HOLDER_BY_DID_PREFIX, did);
        if let Some(id_bytes) = self.store.get(&did_key)? {
            let id = String::from_utf8(id_bytes).context("Invalid holder ID")?;
            return self.get_holder(&id);
        }
        Ok(None)
    }

    /// Classify what the holder-by-DID namespace proves about `did`, before any
    /// weak holder is minted for it (#2627 M3).
    ///
    /// A weak holder's durable id is `SHA-256` of the *textual* spelling it was
    /// created from, so two spellings of one principal produce two ids and two
    /// primary records. The gates that authorize a profile update compare
    /// principals, so an alias reaches this seam legitimately. Deciding
    /// existence with the one exact key would therefore answer a question about
    /// *this spelling* and let the caller act on it as if it were an answer
    /// about *this principal*.
    ///
    /// So absence is proven, never inferred: the exact spelling is read first
    /// because the ordinary case is one canonical spelling looked up by itself
    /// and must not pay for a scan, and only a miss — the one case that is
    /// about to create durable identity — reads the whole namespace.
    ///
    /// This is deliberately *not* a change to [`Self::get_holder_by_did`]:
    /// reads stay fail-closed per spelling. It answers only the question a mint
    /// must ask.
    ///
    /// # Availability cost (S46 CO-1 S1)
    ///
    /// The proof is node-wide, so its failure is too. A single unreadable row
    /// anywhere under the holder namespace — a holder-by-DID row whose key
    /// does not parse as a DID, a primary that does not decode, or a key under
    /// `commons/holders/` that is neither an index row nor a hex holder id —
    /// makes **every** first-time weak mint on this node refuse (fail-closed),
    /// for every principal, not only the one the row may belong to: an
    /// unreadable row may be anyone's holder. A torn or foreign row that *is*
    /// readable (a primary with no index row, an orphaned anchor index, a
    /// foreign record at the mint target) refuses the principal it names or
    /// whose mint target it occupies. Either way the refusal persists until an
    /// operator intervenes: S1 performs no repair, re-index or removal by
    /// mandate, and recovery belongs to a later CO-1 slice or an operator
    /// procedure. A principal whose exact spelling is already held is
    /// unaffected; only the miss path pays.
    ///
    /// A backend read failure on the miss path is an `Err`, never absence.
    ///
    /// # Cost
    ///
    /// A first-time mint scans the holder-by-DID rows and then every row under
    /// the holder prefix (which re-reads both index keyspaces), about `3N` rows
    /// for `N` holders, loads them into memory and decodes every holder
    /// primary. The caller holds the commons write lock throughout, so every
    /// other commons mutation waits for the scan. Acceptable at alpha scale;
    /// a hit on the exact spelling pays one point read.
    pub fn classify_holder_mint(&self, did: &Did) -> Result<HolderMintClassification> {
        // The exact spelling. A hit here is also where the primary is proven to
        // carry the principal its index row claims: `get_holder_by_did` does
        // not re-check that, so a crossed row would otherwise hand this
        // principal's caller another principal's record to mutate.
        let did_key = Self::make_key(HOLDER_BY_DID_PREFIX, &did.to_string());
        if let Some(id_bytes) = self.store.get(&did_key)? {
            let Ok(id) = String::from_utf8(id_bytes) else {
                return Ok(HolderMintClassification::Unreadable(
                    HolderIndexDefect::MalformedRow,
                ));
            };
            // The value must be the shape `put_holder` writes — `hex::encode`
            // of a 32-byte holder id, so 64 lowercase hex digits. Without this
            // check a value that is UTF-8 but not a holder id at all simply
            // fails to resolve, and the row would be reported as a stale index
            // whose primary is missing. Both refuse, so nothing is unsafe
            // either way; but they are different defects and an operator acts
            // on them differently, so the classification must not conflate a
            // dangling reference with an unreadable one.
            if id.len() != 2 * HOLDER_ID_BYTES
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Ok(HolderMintClassification::Unreadable(
                    HolderIndexDefect::MalformedRow,
                ));
            }
            let Some(holder) = self.get_holder(&id)? else {
                return Ok(HolderMintClassification::Unreadable(
                    HolderIndexDefect::PrimaryMissing,
                ));
            };
            // Byte-identical, not merely the same principal. A primary filed
            // under one spelling but carrying another is an index/body
            // disagreement whichever principal it names, and writing it back
            // would file a *second* index row under the body's spelling —
            // silently normalizing a row M3 has no authority to rewrite. Every
            // row `put_holder` writes agrees with its body by construction, so
            // no healthy row reaches this arm.
            if holder.holder_did.as_str() != did.as_str() {
                return Ok(HolderMintClassification::Unreadable(
                    HolderIndexDefect::PrimaryMismatch,
                ));
            }
            return Ok(HolderMintClassification::Held(Box::new(holder)));
        }

        // No row under this spelling. Absence of the *principal* is a claim
        // about every spelling, so it is established by reading the namespace —
        // never inferred from the single key that missed. A row that names this
        // principal under another spelling is decisive on its own: whatever
        // state its primary is in, the principal is already held here, and
        // adopting or re-keying that holder is not a rule M3 carries.
        for (key, _) in self.store.scan(HOLDER_BY_DID_PREFIX)? {
            // A scanned key that does not carry the prefix it was scanned
            // under is a backend contract this store cannot interpret. Both
            // in-tree backends return whole keys, so this is unreachable
            // today — but skipping such a row would be the one arm in this
            // function that turns unreadable evidence back into inferred
            // absence, which is the mistake the whole classification exists
            // to prevent.
            let Some(suffix) = key.strip_prefix(HOLDER_BY_DID_PREFIX) else {
                return Ok(HolderMintClassification::Unreadable(
                    HolderIndexDefect::MalformedRow,
                ));
            };
            let Ok(spelling) = std::str::from_utf8(suffix) else {
                return Ok(HolderMintClassification::Unreadable(
                    HolderIndexDefect::MalformedRow,
                ));
            };
            let Ok(row_did) = Did::from_str(spelling) else {
                return Ok(HolderMintClassification::Unreadable(
                    HolderIndexDefect::MalformedRow,
                ));
            };
            if row_did == *did {
                return Ok(HolderMintClassification::SamePrincipalOtherSpelling);
            }
        }

        // S46 CO-1a. No index row names this principal, which is still not
        // proof that no holder exists: a creation whose index writes did not
        // land leaves its primary with no row pointing at it, and every point
        // lookup reads that as absence. The weak id is a function of the
        // spelling, so the ghost of an earlier mint for this very spelling sits
        // exactly where the new record would be written. Absence is therefore
        // also proven against what the mint would overwrite, and against every
        // primary that could carry this principal. Nothing here writes,
        // re-indexes or removes a row: a torn record is refused and left as
        // found.
        let target = hex::encode(weak_holder_anchor_id(did));
        if self.store.exists(&Self::make_key(HOLDER_PREFIX, &target))? {
            return Ok(HolderMintClassification::Unreadable(
                HolderIndexDefect::PrimaryUnindexed,
            ));
        }
        if self
            .store
            .exists(&Self::make_key(HOLDER_BY_ANCHOR_PREFIX, &target))?
        {
            return Ok(HolderMintClassification::Unreadable(
                HolderIndexDefect::AnchorIndexOccupied,
            ));
        }
        // A failed scan is an error, never absence; an unclassifiable key or
        // an undecodable row may be this principal's holder, so it refuses.
        let (primaries, unclassifiable) = self.listing_primary_rows(
            LISTING_KEYSPACE_HOLDERS,
            HOLDER_PREFIX,
            &[HOLDER_BY_DID_PREFIX, HOLDER_BY_ANCHOR_PREFIX],
            HOLDER_ID_BYTES,
        )?;
        if unclassifiable > 0 {
            return Ok(HolderMintClassification::Unreadable(
                HolderIndexDefect::PrimaryUnreadable,
            ));
        }
        for value in primaries {
            let Ok(holder) = Self::deserialize::<CommonsHolderRecord>(&value) else {
                return Ok(HolderMintClassification::Unreadable(
                    HolderIndexDefect::PrimaryUnreadable,
                ));
            };
            // Principal equality, not spelling equality: a primary carrying
            // any spelling of this principal is a holder for it.
            if holder.holder_did == *did {
                return Ok(HolderMintClassification::Unreadable(
                    HolderIndexDefect::PrimaryUnindexed,
                ));
            }
        }

        Ok(HolderMintClassification::ProvenAbsent)
    }

    /// Get holder by anchor ID
    pub fn get_holder_by_anchor(&self, anchor_id: &str) -> Result<Option<CommonsHolderRecord>> {
        let anchor_key = Self::make_key(HOLDER_BY_ANCHOR_PREFIX, anchor_id);
        if let Some(id_bytes) = self.store.get(&anchor_key)? {
            let id = String::from_utf8(id_bytes).context("Invalid holder ID")?;
            return self.get_holder(&id);
        }
        Ok(None)
    }

    /// Delete a holder
    pub fn delete_holder(&self, id: &str) -> Result<bool> {
        if let Some(holder) = self.get_holder(id)? {
            let did = holder.holder_did.to_string();
            let anchor_id = hex::encode(holder.anchor_id);

            // Main record and both indexes: one atomic batch (S46 A3).
            let key = Self::make_key(HOLDER_PREFIX, id);
            let did_key = Self::make_key(HOLDER_BY_DID_PREFIX, &did);
            let anchor_key = Self::make_key(HOLDER_BY_ANCHOR_PREFIX, &anchor_id);
            let removed = self.store.write_atomic(&[
                CommonsWrite::Delete { key: &key },
                CommonsWrite::Delete { key: &did_key },
                CommonsWrite::Delete { key: &anchor_key },
            ]);
            if let Err(error) = removed {
                self.holder_cache
                    .write()
                    .unwrap_or_else(|poisoned| {
                        warn!("Holder cache lock poisoned, recovering");
                        poisoned.into_inner()
                    })
                    .pop(id);
                return Err(error);
            }

            // Remove from cache
            self.holder_cache
                .write()
                .unwrap_or_else(|poisoned| {
                    warn!("Holder cache lock poisoned, recovering");
                    poisoned.into_inner()
                })
                .pop(id);

            debug!("Deleted holder: {}", id);
            return Ok(true);
        }
        Ok(false)
    }

    /// Every holder primary record, in key order, or why the list cannot be complete.
    ///
    /// `Ok(vec![])` means a successful scan found no holder. A failed scan is
    /// [`CommonsListingError::Unavailable`]; a primary key that is not a hex holder id, or a
    /// primary row that does not decode, is [`CommonsListingError::Invalid`] — never an omitted
    /// row. For valid data the result equals what the retired lossy `list_holders` returned.
    pub fn read_holders(&self) -> Result<Vec<CommonsHolderRecord>, CommonsListingError> {
        let (rows, unclassifiable) = self.listing_primary_rows(
            LISTING_KEYSPACE_HOLDERS,
            HOLDER_PREFIX,
            &[HOLDER_BY_DID_PREFIX, HOLDER_BY_ANCHOR_PREFIX],
            HOLDER_ID_BYTES,
        )?;
        let mut holders = Vec::with_capacity(rows.len());
        let mut undecodable = 0usize;
        for value in rows {
            match Self::deserialize::<CommonsHolderRecord>(&value) {
                Ok(holder) => holders.push(holder),
                Err(_) => undecodable += 1,
            }
        }
        Self::listing_verdict(LISTING_KEYSPACE_HOLDERS, unclassifiable, undecodable)?;
        Ok(holders)
    }

    // ========================================================================
    // Charter Operations
    // ========================================================================

    /// Store a Charter
    pub fn put_charter(&self, charter: &Charter) -> Result<()> {
        let id = charter.charter_id.to_hex();
        // Use domain_id directly (not full_domain_id which adds an extra prefix)
        let domain_id = &charter.domain_id;

        // Store main record
        let key = Self::make_key(CHARTER_PREFIX, &id);
        let value = Self::serialize(charter)?;
        self.store.put(&key, &value)?;

        // Update domain index
        let domain_key = Self::make_key(CHARTER_BY_DOMAIN_PREFIX, domain_id);
        self.store.put(&domain_key, id.as_bytes())?;

        // Update cache
        self.charter_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Charter cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .put(id.clone(), charter.clone());

        debug!("Stored charter: {}", id);
        Ok(())
    }

    /// Get a Charter by ID
    pub fn get_charter(&self, id: &str) -> Result<Option<Charter>> {
        // Check cache
        if let Some(cached) = self
            .charter_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Charter cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .get(id)
        {
            return Ok(Some(cached.clone()));
        }

        // Load from storage
        let key = Self::make_key(CHARTER_PREFIX, id);
        if let Some(value) = self.store.get(&key)? {
            let charter: Charter = Self::deserialize(&value)?;
            self.charter_cache
                .write()
                .unwrap_or_else(|poisoned| {
                    warn!("Charter cache lock poisoned, recovering");
                    poisoned.into_inner()
                })
                .put(id.to_string(), charter.clone());
            return Ok(Some(charter));
        }

        Ok(None)
    }

    /// Get charter by domain
    pub fn get_charter_by_domain(&self, domain_id: &str) -> Result<Option<Charter>> {
        let domain_key = Self::make_key(CHARTER_BY_DOMAIN_PREFIX, domain_id);
        if let Some(id_bytes) = self.store.get(&domain_key)? {
            let id = String::from_utf8(id_bytes).context("Invalid charter ID")?;
            return self.get_charter(&id);
        }
        Ok(None)
    }

    /// List all charters
    pub fn list_charters(&self) -> Result<Vec<Charter>> {
        let entries = self.store.scan(CHARTER_PREFIX)?;
        let mut charters = Vec::new();

        for (key, value) in entries {
            let key_str = String::from_utf8_lossy(&key);
            if !key_str.contains("/by_domain/") {
                if let Ok(charter) = Self::deserialize::<Charter>(&value) {
                    charters.push(charter);
                }
            }
        }

        Ok(charters)
    }

    // ========================================================================
    // StewardRecord Operations
    // ========================================================================

    /// Classify what the steward-by-holder-DID namespace proves about `holder`.
    ///
    /// Follows [`Self::classify_holder_mint`] (#2627 M3): the exact spelling is
    /// read first, because the ordinary case — one canonical spelling, and every
    /// lifecycle update of a healthy record — must not pay for a scan; only a
    /// miss reads the whole namespace, and absence of the *principal* is
    /// established there, never inferred from the one key that missed.
    ///
    /// This is deliberately not a change to [`Self::get_steward_by_did`]: reads
    /// stay fail-closed per spelling. It answers only what a write, and the
    /// registration that precedes one, must ask.
    pub fn classify_steward_principal(
        &self,
        holder: &Did,
    ) -> Result<StewardPrincipalClassification> {
        let did_key = Self::make_key(STEWARD_BY_DID_PREFIX, &holder.to_string());
        if let Some(id_bytes) = self.store.get(&did_key)? {
            let Ok(id) = String::from_utf8(id_bytes) else {
                return Ok(StewardPrincipalClassification::Unreadable(
                    StewardIndexDefect::MalformedRow,
                ));
            };
            if id.len() != 2 * STEWARD_ID_BYTES
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Ok(StewardPrincipalClassification::Unreadable(
                    StewardIndexDefect::MalformedRow,
                ));
            }
            let Some(steward) = self.get_steward(&id)? else {
                return Ok(StewardPrincipalClassification::Unreadable(
                    StewardIndexDefect::PrimaryMissing,
                ));
            };
            // Byte-identical, not merely the same principal: a primary filed
            // under one spelling but carrying another is an index/body
            // disagreement whichever principal it names.
            if steward.holder_did.as_str() != holder.as_str() {
                return Ok(StewardPrincipalClassification::Unreadable(
                    StewardIndexDefect::PrimaryMismatch,
                ));
            }
            return Ok(StewardPrincipalClassification::Held(Box::new(steward)));
        }

        // Rows are compared by decoded identifier bytes, as the anchor classifier
        // does, not by parsing each suffix into a validated `Did`. A holder
        // spelling from `Did::from_anchor_id` decodes to a principal but is not
        // an Ed25519 point, so `Did::from_str` rejects it; reading such a row as
        // malformed would make one legitimate row refuse every later steward
        // write. `identifier_bytes_of_spelling` is the decode `Did` equality
        // delegates to, so this is the same relation: equal bytes are the same
        // principal, and a holder that decodes to nothing equals no other
        // spelling (its exact spelling already missed above).
        let want = identifier_bytes_of_spelling(holder.as_str()).ok();
        for (key, _) in self.store.scan(STEWARD_BY_DID_PREFIX)? {
            // A key without the prefix it was scanned under is a backend
            // contract this store cannot interpret; skipping it would turn
            // unreadable evidence back into inferred absence.
            let Some(suffix) = key.strip_prefix(STEWARD_BY_DID_PREFIX) else {
                return Ok(StewardPrincipalClassification::Unreadable(
                    StewardIndexDefect::MalformedRow,
                ));
            };
            let Ok(spelling) = std::str::from_utf8(suffix) else {
                return Ok(StewardPrincipalClassification::Unreadable(
                    StewardIndexDefect::MalformedRow,
                ));
            };
            // A suffix that names no ICN principal is unreadable evidence.
            let Ok(row_bytes) = identifier_bytes_of_spelling(spelling) else {
                return Ok(StewardPrincipalClassification::Unreadable(
                    StewardIndexDefect::MalformedRow,
                ));
            };
            if want == Some(row_bytes) {
                return Ok(StewardPrincipalClassification::SamePrincipalOtherSpelling);
            }
        }

        Ok(StewardPrincipalClassification::ProvenAbsent)
    }

    /// Refuse a steward write that would leave the steward-by-holder-DID index
    /// disagreeing with the records it names, before any byte is written.
    ///
    /// The checks, in order:
    /// 1. the record's `steward_id` is the id its own `steward_did` derives, so
    ///    the primary key and the index value name the steward the body does;
    /// 2. if a primary is already filed under that id, its `steward_did` and
    ///    `holder_did` are byte-identical to this record's — identity fields
    ///    are immutable once filed, so an update cannot move a steward to
    ///    another holder and leave the old holder's row pointing at it;
    /// 3. the holder principal (`Did` equality) is classified: a row under the
    ///    exact spelling must already name *this* steward; a row under another
    ///    spelling of the holder refuses (the startup gate would refuse it);
    ///    an unreadable namespace refuses; and proven absence admits only a
    ///    record that is not yet filed — an existing primary with no index row
    ///    is refused rather than silently re-indexed.
    ///
    /// One exception, so that index state written before this guard can never
    /// block removing authority: an *orphaned* primary (its holder's row names
    /// another steward) or an *unindexed* one (no row) may still take an
    /// authority-reducing transition — see [`steward_write_reduces_authority`]
    /// — as a [`StewardWriteMode::RecordOnly`] write that creates, moves or
    /// rewrites no index row. Every other write to such a record refuses.
    ///
    /// Refusal is the whole remedy: nothing is adopted, re-keyed, merged,
    /// repaired or removed. Diagnostics carry reason classes, never DIDs.
    fn check_steward_write(&self, steward: &StewardRecord) -> Result<StewardWriteMode> {
        if steward.steward_id != StewardId::from_did(&steward.steward_did) {
            return Self::refuse_steward_write("steward_record_identity_mismatch");
        }
        let id = steward.id().to_hex();
        let filed = self.get_steward(&id)?;
        if let Some(existing) = &filed {
            if existing.steward_did.as_str() != steward.steward_did.as_str()
                || existing.holder_did.as_str() != steward.holder_did.as_str()
            {
                return Self::refuse_steward_write("steward_record_identity_mismatch");
            }
        }
        match self.classify_steward_principal(&steward.holder_did)? {
            StewardPrincipalClassification::Held(held) => {
                if held.steward_id != steward.steward_id {
                    if Self::reduction_of(filed.as_ref(), steward)? {
                        return Ok(Self::record_only("steward_principal_held_by_other_steward"));
                    }
                    return Self::refuse_steward_write("steward_principal_held_by_other_steward");
                }
            }
            StewardPrincipalClassification::SamePrincipalOtherSpelling => {
                return Self::refuse_steward_write("steward_principal_already_indexed");
            }
            StewardPrincipalClassification::Unreadable(defect) => {
                return Self::refuse_steward_write(defect.reason_class());
            }
            StewardPrincipalClassification::ProvenAbsent => {
                if filed.is_some() {
                    if Self::reduction_of(filed.as_ref(), steward)? {
                        return Ok(Self::record_only("steward_primary_unindexed"));
                    }
                    return Self::refuse_steward_write("steward_primary_unindexed");
                }
            }
        }
        Ok(StewardWriteMode::Full)
    }

    /// Whether `incoming` is an authority-reducing transition of the record
    /// already `filed` under its id. No filed record ⇒ no (a registration).
    fn reduction_of(filed: Option<&StewardRecord>, incoming: &StewardRecord) -> Result<bool> {
        match filed {
            Some(existing) => steward_write_reduces_authority(existing, incoming),
            None => Ok(false),
        }
    }

    fn record_only(index_state: &'static str) -> StewardWriteMode {
        warn!(
            target: "commons_audit",
            action = "steward_write_record_only",
            index_state = index_state,
            "Writing an authority-reducing steward transition to the primary record \
             only; the steward-by-holder-DID index is left exactly as found"
        );
        StewardWriteMode::RecordOnly
    }

    fn refuse_steward_write<T>(reason: &'static str) -> Result<T> {
        warn!(
            target: "commons_audit",
            action = "steward_write_refused",
            reason = reason,
            "Refusing a steward write that would leave the steward-by-holder-DID \
             index disagreeing with the records it names"
        );
        anyhow::bail!(reason)
    }

    /// Store a StewardRecord.
    ///
    /// The only writer of `commons/stewards/by_did/`. Every write — the first
    /// registration and each lifecycle transition — passes
    /// `check_steward_write` first, so the index this writes is one the
    /// N2-A startup gate opens.
    pub fn put_steward(&self, steward: &StewardRecord) -> Result<()> {
        let mode = self.check_steward_write(steward)?;

        let id = steward.id().to_hex();
        let did = steward.holder_did.to_string();

        // Main record and (for a full write) the DID index: one atomic batch (S46 A3).
        // A record-only write never touches the index, which must not be created, moved or
        // rewritten for a row the guard refused to vouch for.
        let key = Self::make_key(STEWARD_PREFIX, &id);
        let value = Self::serialize(steward)?;
        let did_key = Self::make_key(STEWARD_BY_DID_PREFIX, &did);
        let mut writes = vec![CommonsWrite::Put {
            key: &key,
            value: &value,
        }];
        if mode == StewardWriteMode::Full {
            writes.push(CommonsWrite::Put {
                key: &did_key,
                value: id.as_bytes(),
            });
        }
        if let Err(error) = self.store.write_atomic(&writes) {
            self.steward_cache
                .write()
                .unwrap_or_else(|poisoned| {
                    warn!("Steward cache lock poisoned, recovering");
                    poisoned.into_inner()
                })
                .pop(&id);
            return Err(error);
        }

        // Update cache
        self.steward_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Steward cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .put(id.clone(), steward.clone());

        debug!("Stored steward: {}", id);
        Ok(())
    }

    /// Get a StewardRecord by ID
    pub fn get_steward(&self, id: &str) -> Result<Option<StewardRecord>> {
        // Check cache
        if let Some(cached) = self
            .steward_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Steward cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .get(id)
        {
            return Ok(Some(cached.clone()));
        }

        // Load from storage
        let key = Self::make_key(STEWARD_PREFIX, id);
        if let Some(value) = self.store.get(&key)? {
            let steward: StewardRecord = Self::deserialize(&value)?;
            self.steward_cache
                .write()
                .unwrap_or_else(|poisoned| {
                    warn!("Steward cache lock poisoned, recovering");
                    poisoned.into_inner()
                })
                .put(id.to_string(), steward.clone());
            return Ok(Some(steward));
        }

        Ok(None)
    }

    /// Get steward by DID
    pub fn get_steward_by_did(&self, did: &str) -> Result<Option<StewardRecord>> {
        let did_key = Self::make_key(STEWARD_BY_DID_PREFIX, did);
        if let Some(id_bytes) = self.store.get(&did_key)? {
            let id = String::from_utf8(id_bytes).context("Invalid steward ID")?;
            return self.get_steward(&id);
        }
        Ok(None)
    }

    /// Every steward primary record, in key order, or why the list cannot be complete.
    ///
    /// Same contract as [`Self::read_holders`], over `commons/stewards/` with
    /// `commons/stewards/by_did/` as the only index sub-keyspace.
    pub fn read_stewards(&self) -> Result<Vec<StewardRecord>, CommonsListingError> {
        let (rows, unclassifiable) = self.listing_primary_rows(
            LISTING_KEYSPACE_STEWARDS,
            STEWARD_PREFIX,
            &[STEWARD_BY_DID_PREFIX],
            STEWARD_ID_BYTES,
        )?;
        let mut stewards = Vec::with_capacity(rows.len());
        let mut undecodable = 0usize;
        for value in rows {
            match Self::deserialize::<StewardRecord>(&value) {
                Ok(steward) => stewards.push(steward),
                Err(_) => undecodable += 1,
            }
        }
        Self::listing_verdict(LISTING_KEYSPACE_STEWARDS, unclassifiable, undecodable)?;
        Ok(stewards)
    }

    // ========================================================================
    // Amendment Operations
    // ========================================================================

    /// Store an Amendment
    pub fn put_amendment(&self, amendment: &Amendment) -> Result<()> {
        let id = amendment.id.to_hex();

        let key = Self::make_key(AMENDMENT_PREFIX, &id);
        let value = Self::serialize(amendment)?;
        self.store.put(&key, &value)?;

        self.amendment_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Amendment cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .put(id.clone(), amendment.clone());

        debug!("Stored amendment: {}", id);
        Ok(())
    }

    /// Get an Amendment by ID
    pub fn get_amendment(&self, id: &str) -> Result<Option<Amendment>> {
        if let Some(cached) = self
            .amendment_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Amendment cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .get(id)
        {
            return Ok(Some(cached.clone()));
        }

        let key = Self::make_key(AMENDMENT_PREFIX, id);
        if let Some(value) = self.store.get(&key)? {
            let amendment: Amendment = Self::deserialize(&value)?;
            self.amendment_cache
                .write()
                .unwrap_or_else(|poisoned| {
                    warn!("Amendment cache lock poisoned, recovering");
                    poisoned.into_inner()
                })
                .put(id.to_string(), amendment.clone());
            return Ok(Some(amendment));
        }

        Ok(None)
    }

    /// List all amendments
    pub fn list_amendments(&self) -> Result<Vec<Amendment>> {
        let entries = self.store.scan(AMENDMENT_PREFIX)?;
        let mut amendments = Vec::new();

        for (_key, value) in entries {
            if let Ok(amendment) = Self::deserialize::<Amendment>(&value) {
                amendments.push(amendment);
            }
        }

        Ok(amendments)
    }

    // ========================================================================
    // Appeal Operations
    // ========================================================================

    /// Store an Appeal
    pub fn put_appeal(&self, appeal: &Appeal) -> Result<()> {
        let id = appeal.id.to_hex();

        let key = Self::make_key(APPEAL_PREFIX, &id);
        let value = Self::serialize(appeal)?;
        self.store.put(&key, &value)?;

        self.appeal_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Appeal cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .put(id.clone(), appeal.clone());

        debug!("Stored appeal: {}", id);
        Ok(())
    }

    /// Get an Appeal by ID
    pub fn get_appeal(&self, id: &str) -> Result<Option<Appeal>> {
        if let Some(cached) = self
            .appeal_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Appeal cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .get(id)
        {
            return Ok(Some(cached.clone()));
        }

        let key = Self::make_key(APPEAL_PREFIX, id);
        if let Some(value) = self.store.get(&key)? {
            let appeal: Appeal = Self::deserialize(&value)?;
            self.appeal_cache
                .write()
                .unwrap_or_else(|poisoned| {
                    warn!("Appeal cache lock poisoned, recovering");
                    poisoned.into_inner()
                })
                .put(id.to_string(), appeal.clone());
            return Ok(Some(appeal));
        }

        Ok(None)
    }

    /// List all appeals
    pub fn list_appeals(&self) -> Result<Vec<Appeal>> {
        let entries = self.store.scan(APPEAL_PREFIX)?;
        let mut appeals = Vec::new();

        for (_key, value) in entries {
            if let Ok(appeal) = Self::deserialize::<Appeal>(&value) {
                appeals.push(appeal);
            }
        }

        Ok(appeals)
    }

    // ========================================================================
    // Revocation Operations
    // ========================================================================

    /// Store a RevocationRecord
    pub fn put_revocation(&self, revocation: &RevocationRecord) -> Result<()> {
        let id = hex::encode(revocation.revocation_id);

        let key = Self::make_key(REVOCATION_PREFIX, &id);
        let value = Self::serialize(revocation)?;
        self.store.put(&key, &value)?;

        debug!("Stored revocation: {}", id);
        Ok(())
    }

    /// Get a RevocationRecord by ID
    pub fn get_revocation(&self, id: &str) -> Result<Option<RevocationRecord>> {
        let key = Self::make_key(REVOCATION_PREFIX, id);
        if let Some(value) = self.store.get(&key)? {
            let revocation: RevocationRecord = Self::deserialize(&value)?;
            return Ok(Some(revocation));
        }
        Ok(None)
    }

    /// List all revocations
    pub fn list_revocations(&self) -> Result<Vec<RevocationRecord>> {
        let entries = self.store.scan(REVOCATION_PREFIX)?;
        let mut revocations = Vec::new();

        for (_key, value) in entries {
            if let Ok(revocation) = Self::deserialize::<RevocationRecord>(&value) {
                revocations.push(revocation);
            }
        }

        Ok(revocations)
    }

    // ========================================================================
    // Cache Management
    // ========================================================================

    /// Clear all caches
    pub fn clear_caches(&self) {
        self.anchor_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Anchor cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .clear();
        self.holder_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Holder cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .clear();
        self.charter_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Charter cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .clear();
        self.steward_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Steward cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .clear();
        self.amendment_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Amendment cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .clear();
        self.appeal_cache
            .write()
            .unwrap_or_else(|poisoned| {
                warn!("Appeal cache lock poisoned, recovering");
                poisoned.into_inner()
            })
            .clear();
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;
    use tempfile::tempdir;

    /// Deterministic end-to-end test of the retry path through real
    /// sled lock contention.
    ///
    /// A "blocker" `sled::Db` is opened first, holding the OS
    /// `flock(LOCK_EX)` on the database directory's lockfile. A
    /// background thread is scheduled to drop the blocker after a
    /// short delay, simulating the previous instance's shutdown
    /// (including sled's own flusher-thread shutdown delay). The main
    /// thread then calls `SledCommonsStore::open` against the same
    /// path. Without the retry loop this would surface sled 0.34's
    /// wrapped lock-contention error immediately. With the retry
    /// loop, subsequent attempts succeed once the blocker thread has
    /// dropped the prior `Db` and sled has released the kernel lock.
    ///
    /// This test is deterministic by construction: the blocker is a
    /// real sled handle (not a synthetic error), the timing is
    /// well within the configured retry budget (`MAX_TOTAL_BACKOFF_MS`
    /// = 500ms), and we assert the blocker actually dropped before
    /// the main thread observed success.
    #[test]
    fn sled_open_retries_through_flock_contention_to_success() {
        let tmp = tempdir().expect("tempdir");
        let path = tmp.path().join("commons.sled");

        // Open the blocker first — this acquires the OS flock.
        let blocker = sled::open(&path).expect("blocker open should succeed");

        // Confirm the lock is currently held: a second sled::open()
        // against the same path must fail with a lock-contention
        // error that our classifier recognises. We test this through
        // the inherent `sled::open()` (not `SledCommonsStore::open`)
        // so the assertion is independent of the retry loop being
        // tested.
        let immediate_attempt = sled::open(&path);
        match immediate_attempt {
            Err(e) => assert!(
                is_sled_lock_contention(&e),
                "while blocker holds the flock, the immediate-open \
                 attempt must surface a lock-contention error our \
                 classifier recognises; got: {e:?}"
            ),
            Ok(_unexpected) => panic!(
                "while blocker holds the flock, sled::open must fail; \
                 got Ok unexpectedly"
            ),
        }

        // Schedule the blocker drop on a background thread. The
        // delay is comfortably less than the retry budget but
        // greater than the initial backoff so the retry loop is
        // forced to spin at least once.
        let blocker_dropped = Arc::new(AtomicBool::new(false));
        let bd_clone = blocker_dropped.clone();
        let blocker_handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            drop(blocker);
            bd_clone.store(true, Ordering::SeqCst);
        });

        // Call into the retry loop. This must succeed within the
        // configured retry budget.
        let store = SledCommonsStore::open(&path).expect(
            "SledCommonsStore::open must succeed via the retry loop \
             once the blocker thread releases the flock",
        );

        // The blocker thread must have actually run and dropped
        // before the main thread observed success.
        blocker_handle.join().expect("blocker thread panicked");
        assert!(
            blocker_dropped.load(Ordering::SeqCst),
            "blocker drop must have executed before SledCommonsStore::open returned"
        );

        drop(store);
    }

    /// The lock-contention classifier must match both shapes the
    /// real sled stack can surface for a held flock:
    /// (a) bare `io::ErrorKind::WouldBlock` (some platforms / future
    ///     sled versions / direct `EAGAIN` surface), and
    /// (b) sled 0.34's wrapped form: `kind = Other` with a message
    ///     that begins with `"could not acquire lock"` (the actual
    ///     production case in this workspace, see
    ///     `sled-0.34.7/src/config.rs::Config::try_lock`).
    ///
    /// All other I/O errors (`NotFound`, `PermissionDenied`,
    /// generic `Other` without the lock prefix, etc.) and non-I/O
    /// sled errors must NOT match — otherwise the retry loop would
    /// mask genuine failures.
    #[test]
    fn is_sled_lock_contention_classifier_matches_both_shapes() {
        // Shape (a): bare WouldBlock.
        let would_block = sled::Error::Io(std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            "simulated EAGAIN from flock",
        ));
        assert!(
            is_sled_lock_contention(&would_block),
            "bare WouldBlock must be classified as lock contention"
        );

        // Shape (b): sled 0.34's wrap. Reproduces the exact format
        // string from `sled-0.34.7/src/config.rs` so the substring
        // match is pinned to real production wording.
        let sled_wrapped = sled::Error::Io(std::io::Error::other(
            "could not acquire lock on \"/tmp/.tmpXXXXXX/db\": \
             Os { code: 11, kind: WouldBlock, message: \"Resource temporarily unavailable\" }",
        ));
        assert!(
            is_sled_lock_contention(&sled_wrapped),
            "sled 0.34's wrapped lock-contention error must be \
             classified as lock contention"
        );

        // Negative: another `Other`-kind I/O error without the lock
        // prefix must NOT match — the substring check is intentionally
        // narrow.
        let other_unrelated = sled::Error::Io(std::io::Error::other("some unrelated I/O failure"));
        assert!(
            !is_sled_lock_contention(&other_unrelated),
            "generic `Other` I/O errors without the lock prefix must \
             NOT be classified as lock contention"
        );

        // Negative: PermissionDenied.
        let permission_denied = sled::Error::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "simulated EACCES",
        ));
        assert!(
            !is_sled_lock_contention(&permission_denied),
            "PermissionDenied must NOT be classified as lock contention"
        );

        // Negative: NotFound.
        let not_found = sled::Error::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "simulated ENOENT",
        ));
        assert!(
            !is_sled_lock_contention(&not_found),
            "NotFound must NOT be classified as lock contention"
        );
    }
}
