//! ICN Store - Persistent key-value storage abstraction
#![allow(missing_docs)]
// Prevent panics in production code paths
#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
// Allow unwrap/expect in test code - panics are acceptable for tests
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

/// Hybrid blob store: sled metadata + filesystem blobs
pub mod blob_store;
pub mod did_collision_scan;
pub mod fault;
/// Storage maintenance tasks
pub mod maintenance;
/// N2-A startup gate: refuse to open stores a key-equality binary cannot open
/// safely (#2627)
pub mod n2a_startup_gate;
/// Peer cache for persisting discovered peers
pub mod peer_cache;
/// Proof-of-storage challenge system
pub mod pos;
pub mod recovery;
pub mod sled_conf;
pub mod sled_open;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::SystemTime;

// Re-export peer cache types
pub use fault::{FaultDomain, StoreFaulted, StoreOutcomeUnknown};
pub use peer_cache::{CachedPeer, PeerCache, PeerSource, DEFAULT_PEER_TTL};

// Re-export proof-of-storage types
pub use pos::{
    ChallengeConfig, ChallengeState, ContentChunkTree, MerkleProof, MerkleProofData,
    PendingChallenge, StorageChallenge, StorageContentNotFound, StorageFailureReason, StorageProof,
    CHALLENGE_PROTOCOL_VERSION, DEFAULT_BLOCKS_PER_CHALLENGE, DEFAULT_CHALLENGE_TIMEOUT_SECS,
    DEFAULT_CHUNK_SIZE, MAX_BYTE_SAMPLE_SIZE,
};

// Re-export maintenance types
pub use maintenance::{
    MaintenanceConfig, MaintenanceHandle, MaintenanceManager, MaintenanceResult,
};

// Note: StoreTransaction, TransactionalStore, and StoreTransactionError are publicly defined
// in this file at the crate root (accessible as icn_store::TransactionalStore, etc.).

/// Content hash type (32-byte SHA-256)
pub type ContentHash = [u8; 32];

/// Replica information for a single peer
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReplicaInfo {
    /// DID of the peer holding this replica
    pub peer_did: String,
    /// When this replica was last seen/verified
    pub last_seen: SystemTime,
    /// Health status of this replica
    pub health: ReplicaHealth,
}

/// Health status of a replica
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ReplicaHealth {
    /// Replica verified recently (healthy)
    Healthy,
    /// Replica not verified recently (stale)
    Stale,
    /// Peer reported as offline/unreachable
    Unreachable,
    /// Replica failed proof-of-storage challenges (potential Byzantine behavior)
    /// The u32 is the consecutive failure count
    Unhealthy(u32),
}

/// Metadata about all replicas for a given content hash
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplicaMetadata {
    /// Content hash this metadata describes
    pub content_hash: ContentHash,
    /// List of all known replicas
    pub replicas: Vec<ReplicaInfo>,
    /// When this metadata was last updated
    pub updated_at: SystemTime,

    // Proof-of-Storage fields (optional for backward compatibility)
    /// Merkle root of content chunks (for challenge verification)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merkle_root: Option<[u8; 32]>,
    /// Content size in bytes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_size: Option<u64>,
    /// Chunk size used for Merkle tree (default: 4KB)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk_size: Option<u32>,
    /// Last challenge timestamp per replica (peer DID string in `did:icn:<base58-pubkey>` format -> Unix seconds).
    ///
    /// Callers are responsible for ensuring that the map keys are valid peer DIDs before insertion.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub last_challenged: HashMap<String, u64>,
    /// Last successful verification per replica (peer DID string in `did:icn:<base58-pubkey>` format -> Unix seconds).
    ///
    /// Callers are responsible for ensuring that the map keys are valid peer DIDs before insertion.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub last_verified: HashMap<String, u64>,

    /// Per-object replication configuration (scope-aware).
    ///
    /// When present, overrides the global replication target for this object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replication_config: Option<icn_kernel_api::state::ObjectReplication>,
}

impl ReplicaMetadata {
    /// Create new replica metadata for a content hash
    pub fn new(content_hash: ContentHash) -> Self {
        Self {
            content_hash,
            replicas: Vec::new(),
            updated_at: SystemTime::now(),
            merkle_root: None,
            content_size: None,
            chunk_size: None,
            last_challenged: HashMap::new(),
            last_verified: HashMap::new(),
            replication_config: None,
        }
    }

    /// Create replica metadata with Merkle tree info for PoS verification
    pub fn with_merkle_info(
        content_hash: ContentHash,
        merkle_root: [u8; 32],
        content_size: u64,
        chunk_size: u32,
    ) -> Self {
        Self {
            content_hash,
            replicas: Vec::new(),
            updated_at: SystemTime::now(),
            merkle_root: Some(merkle_root),
            content_size: Some(content_size),
            chunk_size: Some(chunk_size),
            last_challenged: HashMap::new(),
            last_verified: HashMap::new(),
            replication_config: None,
        }
    }

    /// Set Merkle tree info for PoS verification
    pub fn set_merkle_info(&mut self, merkle_root: [u8; 32], content_size: u64, chunk_size: u32) {
        self.merkle_root = Some(merkle_root);
        self.content_size = Some(content_size);
        self.chunk_size = Some(chunk_size);
        self.updated_at = SystemTime::now();
    }

    /// Record a challenge being sent to a replica
    pub fn record_challenge(&mut self, peer_did: &str) {
        let now = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.last_challenged.insert(peer_did.to_string(), now);
        self.updated_at = SystemTime::now();
    }

    /// Record successful verification of a replica
    pub fn record_verification(&mut self, peer_did: &str) {
        let now = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.last_verified.insert(peer_did.to_string(), now);
        self.updated_at = SystemTime::now();
    }

    /// Check if a replica was recently verified (within given seconds)
    pub fn was_recently_verified(&self, peer_did: &str, within_secs: u64) -> bool {
        let now = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        self.last_verified
            .get(peer_did)
            .map(|verified_at| now.saturating_sub(*verified_at) < within_secs)
            .unwrap_or(false)
    }

    /// Add or update a replica entry
    pub fn add_replica(&mut self, peer_did: String, health: ReplicaHealth) {
        // Update existing replica if found
        for replica in &mut self.replicas {
            if replica.peer_did == peer_did {
                replica.last_seen = SystemTime::now();
                replica.health = health;
                self.updated_at = SystemTime::now();
                return;
            }
        }

        // Add new replica
        self.replicas.push(ReplicaInfo {
            peer_did,
            last_seen: SystemTime::now(),
            health,
        });
        self.updated_at = SystemTime::now();
    }

    /// Remove a replica entry
    pub fn remove_replica(&mut self, peer_did: &str) -> bool {
        let before_len = self.replicas.len();
        self.replicas.retain(|r| r.peer_did != peer_did);
        if self.replicas.len() < before_len {
            self.updated_at = SystemTime::now();
            true
        } else {
            false
        }
    }

    /// Get count of healthy replicas
    pub fn healthy_count(&self) -> usize {
        self.replicas
            .iter()
            .filter(|r| r.health == ReplicaHealth::Healthy)
            .count()
    }

    /// Get all healthy replica DIDs
    pub fn healthy_replicas(&self) -> Vec<String> {
        self.replicas
            .iter()
            .filter(|r| r.health == ReplicaHealth::Healthy)
            .map(|r| r.peer_did.clone())
            .collect()
    }

    /// Mark a replica as unhealthy due to failed proof-of-storage challenges
    ///
    /// This is called when a replica exceeds the grace period for failed challenges.
    /// Returns true if the replica was found and marked unhealthy.
    pub fn mark_replica_unhealthy(&mut self, peer_did: &str, failure_count: u32) -> bool {
        for replica in &mut self.replicas {
            if replica.peer_did == peer_did {
                replica.health = ReplicaHealth::Unhealthy(failure_count);
                replica.last_seen = SystemTime::now();
                self.updated_at = SystemTime::now();
                return true;
            }
        }
        false
    }

    /// Get count of unhealthy replicas
    pub fn unhealthy_count(&self) -> usize {
        self.replicas
            .iter()
            .filter(|r| matches!(r.health, ReplicaHealth::Unhealthy(_)))
            .count()
    }

    /// Get all unhealthy replica DIDs
    pub fn unhealthy_replicas(&self) -> Vec<String> {
        self.replicas
            .iter()
            .filter(|r| matches!(r.health, ReplicaHealth::Unhealthy(_)))
            .map(|r| r.peer_did.clone())
            .collect()
    }

    /// Check if re-replication is needed based on healthy vs unhealthy replica ratio
    ///
    /// Returns true if the number of healthy replicas is below the minimum threshold.
    pub fn needs_re_replication(&self, min_healthy_replicas: usize) -> bool {
        self.healthy_count() < min_healthy_replicas
    }

    /// Builder method to attach a per-object replication config.
    pub fn with_replication_config(
        mut self,
        config: icn_kernel_api::state::ObjectReplication,
    ) -> Self {
        self.replication_config = Some(config);
        self
    }

    /// Return the effective target replica count.
    ///
    /// Uses the per-object config factor if present, otherwise falls back to `default`.
    pub fn effective_target_replicas(&self, default: usize) -> usize {
        self.replication_config
            .as_ref()
            .map(|c| c.effective_factor())
            .unwrap_or(default)
    }

    /// Return the `max_scope` from the per-object config, if any.
    pub fn max_scope(&self) -> Option<icn_kernel_api::scope::ScopeLevel> {
        self.replication_config.map(|c| c.max_scope)
    }

    /// Check whether a peer at the given scope level is within this object's max_scope.
    ///
    /// Returns `true` if there is no replication config (no restriction) or if the
    /// peer's scope is included by `max_scope`.
    pub fn is_within_scope(&self, peer_scope: icn_kernel_api::scope::ScopeLevel) -> bool {
        match self.replication_config {
            Some(config) => config.max_scope.includes(peer_scope),
            None => true,
        }
    }
}

/// Storage trait for pluggable backends
pub trait Store: Send + Sync {
    /// Get a value by key
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>>;
    /// Store a key-value pair
    fn put(&self, key: &[u8], value: &[u8]) -> Result<()>;
    /// Delete a key
    fn delete(&self, key: &[u8]) -> Result<()>;

    /// Delete several keys as one indivisible unit.
    ///
    /// Deleting `n` keys with `n` calls to [`Store::delete`] has `n - 1`
    /// boundaries a crash or an I/O error can stop at, and each one leaves a
    /// state the caller never asked for. Where the surviving rows are alias
    /// spellings of one principal that is not merely untidy: the survivor is
    /// no longer ambiguous, so the next read *accepts* it — a deletion that
    /// makes the state it was removing look valid (icn#2704).
    ///
    /// Implementations must guarantee that at every boundary from which the
    /// persisted state is read again — a crash and recovery, a reopen, a
    /// restart — either every key in `keys` is gone or none of them is.
    /// Durability is not required: a deletion lost whole is the "none of them"
    /// case, and the caller's remedy is the same in both, which is to ask
    /// again. A *partial* outcome is what may not happen.
    ///
    /// There is deliberately **no default implementation**. A default could
    /// only loop over [`Store::delete`], which is exactly the behaviour this
    /// method exists to replace, and a new backend would inherit the defect
    /// silently.
    ///
    /// This is not a second atomicity mechanism. [`TransactionalStore`]
    /// already provides these semantics; its `transaction` is generic and
    /// therefore not dyn-compatible, so an `Arc<dyn Store>` — which is how
    /// every domain store holds its backend — could never reach it. This
    /// method is the dyn-compatible way in, and a backend that has a
    /// transaction should implement it with one.
    ///
    /// An empty `keys` is a successful no-op: nothing to remove is not a
    /// failure, and it must not become an empty write.
    fn delete_atomic(&self, keys: &[Vec<u8>]) -> Result<()>;

    /// Write `new` to `key` **only if** the stored value still equals
    /// `expected`, as one indivisible compare-and-write.
    ///
    /// `expected` is the exact byte string the caller previously read, or
    /// `None` for "the key must be absent". Absence is a value here: `None`
    /// does not match an empty stored value, and `Some(b"")` does not match an
    /// absent key. The comparison is over bytes, never over a decoded view of
    /// them, so a caller that validated a record it read is guaranteed that
    /// the record it is replacing is that very one.
    ///
    /// Returns [`CompareAndPut::Applied`] when the write happened, and
    /// [`CompareAndPut::Conflict`] — carrying the value actually found — when
    /// it did not because the stored value differed. A conflict is an expected
    /// outcome under concurrency, not an error: the caller re-reads,
    /// revalidates and decides again. An `Err` means the backend could not
    /// answer, and the caller must assume nothing was written.
    ///
    /// # Unsupported backends fail closed
    ///
    /// The default implementation returns [`CompareAndPutUnsupported`]. It
    /// does **not** fall back to `get` followed by `put`: that sequence has a
    /// window between the two calls, which is exactly the lost update this
    /// method exists to rule out, and a backend that inherited it would look
    /// atomic while not being so. Where [`Store::delete_atomic`] has no default
    /// because any default would reproduce the defect it replaces, here the
    /// only safe default is a refusal, so a refusal is what is provided. A
    /// backend overrides this only if it can make the comparison and the write
    /// one atomic step.
    ///
    /// Durability matches [`Store::put`]: the write is not forced to disk
    /// until [`Store::flush`].
    fn compare_and_put(
        &self,
        key: &[u8],
        expected: Option<&[u8]>,
        new: &[u8],
    ) -> Result<CompareAndPut> {
        let _ = (key, expected, new);
        Err(CompareAndPutUnsupported.into())
    }

    /// Apply every write in `writes` **only if** every expectation in `expect` still holds, as
    /// one indivisible step across all the keys involved.
    ///
    /// This is the multi-key generalization of [`Store::compare_and_put`] and keeps its
    /// semantics exactly:
    ///
    /// * **Exact bytes.** An [`Expectation`] with `value: Some(v)` holds only if the stored value
    ///   is exactly `v`; `value: None` holds only if the key is absent. Absence is a value: `None`
    ///   does not match an empty stored value and `Some(b"")` does not match an absent key.
    /// * **All or nothing.** If every expectation holds, every [`Mutation`] is applied (`Some(v)`
    ///   writes `v`, `None` deletes) and [`CompareAndWrite::Applied`] is returned. Otherwise
    ///   nothing is written and [`CompareAndWrite::Conflict`] names the first failing expectation
    ///   (in the caller's order) with the value actually found. A conflict is an expected outcome
    ///   under concurrency, not an error.
    /// * **An error leaves the outcome unknown.** Only a [`CompareAndWriteInvalid`] or
    ///   [`CompareAndWriteUnsupported`] refusal guarantees that nothing was read or written. Any
    ///   other `Err` means the backend could not answer, and the call may have applied none,
    ///   some or all of `writes`: within the running process, *and after a restart*. On sled
    ///   0.34.7 a storage error after the commit has begun can leave a prefix of the writes
    ///   visible in memory, and when the error does not stop sled's log writer, the batch's
    ///   atomic-recovery marker is cancelled (not sealed), so the writes already linked can also
    ///   be recovered from disk. The error's kind (an abort reason or a storage error) is not a
    ///   reliable classification of what happened. A caller that needs all-or-nothing across
    ///   failures must detect and reconcile, for example by fencing on a key whose expected value
    ///   commits to the whole write set and re-reading it after reopening, and must not act on
    ///   any key in `writes` until it has done so. A backend with a [`FaultDomain`] (sled does)
    ///   reports such an error as [`StoreOutcomeUnknown`] and faults the store: every later
    ///   operation on the domain's handles is refused with [`StoreFaulted`] until reopen.
    /// * **Request validation.** `writes` must be non-empty; neither list may name a key twice;
    ///   neither list may exceed [`MAX_COMPARE_AND_WRITE_ENTRIES`]. A malformed request is refused
    ///   with [`CompareAndWriteInvalid`] before anything is read or written. A key may appear in
    ///   both lists (the usual read-check-replace).
    /// * **Durability** matches [`Store::put`]: not forced to disk until [`Store::flush`]. An
    ///   `Ok(Applied)` is visible in the process at once but may be lost by a crash before a later
    ///   `flush` returns `Ok`; a `flush` error leaves its durability unknown.
    /// * **Interoperation.** On a backend that implements this, single-key writes to the same keys
    ///   ([`Store::put`], [`Store::compare_and_put`], [`Store::delete`]) are serialized with it:
    ///   none can land between the comparison and the write of a compare-and-write.
    /// * **Cost.** A backend may hold a coarse lock for the whole call (sled holds a
    ///   process-wide write lock that stalls every sled store in the process), so keep both lists
    ///   small. Values are unbounded in size, as for [`Store::put`].
    /// * **No snapshot reads elsewhere.** This makes the *write* atomic. Plain [`Store::get`] and
    ///   [`Store::scan`] are not snapshot reads and may observe some keys before and some after a
    ///   concurrent compare-and-write.
    ///
    /// The store gives the keys and values no meaning (Meaning Firewall).
    ///
    /// A wrapper `Store` that delegates to an inner store inherits the refusing default below; it
    /// must forward this method deliberately if it wants the capability.
    ///
    /// # Unsupported backends fail closed
    ///
    /// The default implementation returns [`CompareAndWriteUnsupported`]. It never falls back to
    /// sequential reads and writes, which would look atomic while not being so.
    fn compare_and_write(
        &self,
        expect: &[Expectation<'_>],
        writes: &[Mutation<'_>],
    ) -> Result<CompareAndWrite> {
        let _ = (expect, writes);
        Err(CompareAndWriteUnsupported.into())
    }

    /// Scan all key-value pairs with the given prefix
    fn scan(&self, prefix: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>>;

    /// Scan the keys with the given prefix, without materializing values.
    ///
    /// An audit that only needs keys should not pull every stored value into
    /// memory alongside them — on a large ledger or application store that is
    /// the difference between a report and an exhausted process, and it also
    /// means a key-only pass never holds payloads it has no business holding.
    ///
    /// The default is correct but not cheaper; backends that can iterate keys
    /// alone should override it.
    fn scan_keys(&self, prefix: &[u8]) -> Result<Vec<Vec<u8>>> {
        Ok(self.scan(prefix)?.into_iter().map(|(k, _)| k).collect())
    }

    /// Scan keys with the size of each value, without retaining the values.
    ///
    /// An audit that reports how much data a row holds does not need the data.
    /// The default is correct but still materializes everything at once;
    /// backends that can measure a value and drop it should override this so
    /// peak memory is one value rather than all of them.
    fn scan_key_sizes(&self, prefix: &[u8]) -> Result<Vec<(Vec<u8>, usize)>> {
        Ok(self
            .scan(prefix)?
            .into_iter()
            .map(|(k, v)| (k, v.len()))
            .collect())
    }

    /// Count entries with a given prefix without loading values
    ///
    /// More efficient than `scan().len()` as it doesn't deserialize values.
    fn scan_count(&self, prefix: &[u8]) -> Result<usize> {
        // Default implementation uses scan - backends can override for efficiency
        Ok(self.scan(prefix)?.len())
    }

    /// Scan entries with pagination support
    ///
    /// Returns entries starting at `offset` with a maximum of `limit` entries.
    /// More memory-efficient than loading all entries for large datasets.
    ///
    /// # Arguments
    /// * `prefix` - Key prefix to scan
    /// * `offset` - Number of entries to skip
    /// * `limit` - Maximum number of entries to return
    ///
    /// # Returns
    /// Tuple of (entries, total_count) where total_count is the total matching entries
    #[allow(clippy::type_complexity)]
    fn scan_paginated(
        &self,
        prefix: &[u8],
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<(Vec<u8>, Vec<u8>)>, usize)> {
        // Default implementation - backends can override for efficiency
        let all = self.scan(prefix)?;
        let total = all.len();
        let paginated = all.into_iter().skip(offset).take(limit).collect();
        Ok((paginated, total))
    }

    /// Scan entries in reverse key order with pagination support
    ///
    /// Returns entries in reverse key order (most recent first for timestamp-keyed data),
    /// starting at `offset` with a maximum of `limit` entries.
    /// This is efficient for audit trails where keys include timestamps.
    ///
    /// # Arguments
    /// * `prefix` - Key prefix to scan
    /// * `offset` - Number of entries to skip
    /// * `limit` - Maximum number of entries to return
    ///
    /// # Returns
    /// Tuple of (entries, total_count) where entries are in reverse key order
    #[allow(clippy::type_complexity)]
    fn scan_reverse_paginated(
        &self,
        prefix: &[u8],
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<(Vec<u8>, Vec<u8>)>, usize)> {
        // Default implementation - backends can override for efficiency
        // For Sled, this can use .rev() on the iterator for true efficiency
        let all = self.scan(prefix)?;
        let total = all.len();
        let paginated = all.into_iter().rev().skip(offset).take(limit).collect();
        Ok((paginated, total))
    }

    /// Scan up to `limit` entries whose key is strictly greater than `after`
    /// (or from the start of `prefix` when `after` is `None`), in ascending key
    /// order.
    ///
    /// This is cursor/seek pagination: a caller pages the whole prefix by
    /// passing the last returned key back as `after`. Unlike repeated
    /// [`Store::scan_paginated`] (which recomputes a count and re-walks from the
    /// start on every call — `O(n²/limit)` to traverse the prefix), resuming
    /// from a key cursor traverses each entry once (`O(n)` total) while keeping
    /// at most one page resident.
    ///
    /// # Arguments
    /// * `prefix` - Key prefix to scan
    /// * `after` - Exclusive lower-bound key; `None` starts at the prefix
    /// * `limit` - Maximum number of entries to return
    #[allow(clippy::type_complexity)]
    fn scan_after(
        &self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        // Default implementation materializes via scan() then filters — backends
        // (e.g. Sled) should override with a true seek for streaming behavior.
        // Relies on scan() yielding keys in ascending order, as the other
        // paginated defaults already do.
        let out = self
            .scan(prefix)?
            .into_iter()
            .filter(|(k, _)| match after {
                Some(a) => k.as_slice() > a,
                None => true,
            })
            .take(limit)
            .collect();
        Ok(out)
    }

    // Replica tracking operations (Phase 17)
    /// Get replica metadata for a content hash
    fn get_replica_metadata(&self, content_hash: &ContentHash) -> Result<Option<ReplicaMetadata>>;

    /// Store replica metadata for a content hash
    fn put_replica_metadata(&self, metadata: &ReplicaMetadata) -> Result<()>;

    /// List all content hashes with replica metadata
    fn list_replica_hashes(&self) -> Result<Vec<ContentHash>>;

    /// Get count of replicas for a content hash
    fn get_replica_count(&self, content_hash: &ContentHash) -> Result<usize> {
        Ok(self
            .get_replica_metadata(content_hash)?
            .map(|m| m.replicas.len())
            .unwrap_or(0))
    }

    /// Add or update a replica for a content hash
    fn add_replica(
        &self,
        content_hash: &ContentHash,
        peer_did: String,
        health: ReplicaHealth,
    ) -> Result<()> {
        let mut metadata = self
            .get_replica_metadata(content_hash)?
            .unwrap_or_else(|| ReplicaMetadata::new(*content_hash));

        metadata.add_replica(peer_did, health);
        self.put_replica_metadata(&metadata)
    }

    /// Remove a replica for a content hash
    fn remove_replica(&self, content_hash: &ContentHash, peer_did: &str) -> Result<bool> {
        if let Some(mut metadata) = self.get_replica_metadata(content_hash)? {
            let removed = metadata.remove_replica(peer_did);
            if removed {
                self.put_replica_metadata(&metadata)?;
            }
            Ok(removed)
        } else {
            Ok(false)
        }
    }

    /// List content hashes that have a `Scoped` replication policy matching the given scope.
    ///
    /// Scans all replica metadata and returns hashes where the per-object
    /// `replication_config` has a `Scoped` policy at the requested scope level.
    ///
    /// Note: This performs a full scan of all replica metadata (O(n)). For
    /// deployments with large object counts, consider adding a scope-indexed
    /// lookup in a future optimization pass.
    fn list_scoped_replica_hashes(
        &self,
        scope: icn_kernel_api::scope::ScopeLevel,
    ) -> Result<Vec<ContentHash>> {
        use icn_kernel_api::state::ReplicationPolicy;

        let all_hashes = self.list_replica_hashes()?;
        let mut result = Vec::new();
        for hash in all_hashes {
            if let Some(metadata) = self.get_replica_metadata(&hash)? {
                if let Some(config) = &metadata.replication_config {
                    if let ReplicationPolicy::Scoped {
                        scope: obj_scope, ..
                    } = &config.policy
                    {
                        if *obj_scope == scope {
                            result.push(hash);
                        }
                    }
                }
            }
        }
        Ok(result)
    }

    /// Check if this store backend supports transactions
    ///
    /// Returns true if `transaction()` can be called on this store.
    /// Backends without transaction support will return false.
    fn supports_transactions(&self) -> bool {
        false
    }

    /// Force all buffered writes durable (fsync).
    ///
    /// Default is a no-op for in-memory / non-durable backends. Durable
    /// backends (sled) override it to flush the page cache and write-ahead log.
    /// Used by the governance close write-ahead journal to force the close
    /// intent durable before any cross-store provenance artifact is written, so
    /// a crash cannot persist a receipt in one store while losing the unflushed
    /// intent in another.
    fn flush(&self) -> Result<()> {
        Ok(())
    }
}

/// Operations available within a transaction
///
/// This trait provides the subset of Store operations that can be performed
/// atomically within a transaction. All operations are deferred until the
/// transaction commits.
pub trait StoreTransaction {
    /// Get a value by key within the transaction
    ///
    /// Returns the value if it exists, considering any pending modifications
    /// within this transaction.
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>>;

    /// Set a key-value pair within the transaction
    ///
    /// The value will be written when the transaction commits.
    fn set(&self, key: &[u8], value: &[u8]) -> Result<()>;

    /// Delete a key within the transaction
    ///
    /// The deletion will be applied when the transaction commits.
    fn delete(&self, key: &[u8]) -> Result<()>;
}

/// Extension trait for stores that support transactional batch operations
///
/// This trait is separate from `Store` to maintain dyn-compatibility of the base trait.
/// Use this when you need atomic multi-key operations.
///
/// # Retry Semantics
///
/// The closure is constrained to [`Fn`] (not [`FnOnce`]) because the underlying
/// storage backend (Sled) may retry the transaction if it encounters conflicts
/// with concurrent operations. This means:
///
/// - **The closure may be called multiple times** - design for idempotency
/// - **Avoid side effects** that should not repeat (network calls, external state)
/// - **Any non-transactional side effects** should happen AFTER the transaction
///   returns `Ok`, based on the returned result
///
/// # Example
/// ```ignore
/// use icn_store::{SledStore, TransactionalStore};
///
/// let store = SledStore::temporary()?;
/// store.transaction(|tx| {
///     let balance = tx.get(b"balance:alice")?.unwrap_or_default();
///     let new_balance = parse_balance(&balance)? + 100;
///     tx.set(b"balance:alice", &encode_balance(new_balance))?;
///     tx.set(b"log:12345", b"credited alice 100")?;
///     Ok(())
/// })?;
/// ```
pub trait TransactionalStore: Store {
    /// Execute a transactional batch of operations atomically
    ///
    /// All operations within the transaction are applied atomically - either all
    /// succeed or all are rolled back. This is useful for maintaining consistency
    /// when multiple keys need to be updated together.
    ///
    /// # Arguments
    /// * `f` - A closure that receives a `StoreTransaction` and returns a result.
    ///   If the closure returns `Ok`, all operations are committed.
    ///   If it returns `Err`, all operations are rolled back.
    ///
    /// # Important: Retry Behavior
    ///
    /// The closure uses `Fn` (not `FnOnce`) because the transaction may be
    /// retried on conflicts. Avoid side effects inside the closure that are
    /// not safe to repeat.
    ///
    /// # Use Cases
    /// - Ledger entry + index update
    /// - Trust edge + cache invalidation
    /// - Contract state + event emission
    fn transaction<F, T>(&self, f: F) -> Result<T>
    where
        F: Fn(&dyn StoreTransaction) -> Result<T>;
}

/// Error indicating a store transaction was aborted
#[derive(Debug, Clone, thiserror::Error)]
pub enum StoreTransactionError {
    /// Transaction was explicitly aborted by user code
    #[error("Transaction aborted: {reason}")]
    Aborted { reason: String },

    /// Transaction failed due to a conflict (e.g., concurrent modification)
    ///
    /// Note: Sled's current `TransactionError` type only exposes `Abort` and
    /// `Storage` variants (conflicts are handled internally via retry). This
    /// variant is reserved for future use if more detailed conflict information
    /// becomes available from the storage backend.
    #[error("Transaction conflict: another operation modified the same keys")]
    Conflict,

    /// Storage backend error during transaction
    #[error("Storage error during transaction: {details}")]
    StorageError { details: String },
}

/// Result of [`Store::compare_and_put`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompareAndPut {
    /// The stored value equalled `expected` and the new value was written.
    Applied,
    /// The stored value did not equal `expected`; nothing was written.
    /// `current` is the value found at the moment of the comparison (`None`
    /// when the key was absent), so a caller can revalidate without a second
    /// read.
    Conflict { current: Option<Vec<u8>> },
}

/// The backend cannot make a compare-and-write one atomic step.
///
/// Returned (inside the `anyhow::Error`) by the default
/// [`Store::compare_and_put`]. Callers that need the guarantee treat it as a
/// refusal to write; they must not substitute `get` then `put`. Detect it with
/// `err.downcast_ref::<CompareAndPutUnsupported>()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this store backend does not support atomic compare-and-put")]
pub struct CompareAndPutUnsupported;

/// Upper bound on the entries in each list of one [`Store::compare_and_write`].
pub const MAX_COMPARE_AND_WRITE_ENTRIES: usize = 256;

/// One condition of a [`Store::compare_and_write`]: `key` holds exactly `value` (`None`: absent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expectation<'a> {
    pub key: &'a [u8],
    pub value: Option<&'a [u8]>,
}

/// One write of a [`Store::compare_and_write`]: set `key` to `value`, or delete it when `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mutation<'a> {
    pub key: &'a [u8],
    pub value: Option<&'a [u8]>,
}

/// Result of [`Store::compare_and_write`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompareAndWrite {
    /// Every expectation held and every mutation was applied.
    Applied,
    /// The expectation on `key` did not hold; `current` is what was found. Nothing was written.
    Conflict {
        key: Vec<u8>,
        current: Option<Vec<u8>>,
    },
}

/// The backend cannot apply a multi-key compare-and-write atomically (the trait default).
/// Detect it with `err.downcast_ref::<CompareAndWriteUnsupported>()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this store cannot apply a multi-key compare-and-write atomically")]
pub struct CompareAndWriteUnsupported;

/// A malformed [`Store::compare_and_write`] request, refused before any read or write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CompareAndWriteInvalid {
    #[error("a compare-and-write must write at least one key")]
    NoWrites,
    #[error("too many entries in one compare-and-write")]
    TooManyEntries,
    #[error("an expectation names the same key twice")]
    DuplicateExpectation,
    #[error("a mutation names the same key twice")]
    DuplicateMutation,
}

/// Validate a compare-and-write request (shared by every implementation).
pub fn validate_compare_and_write(
    expect: &[Expectation<'_>],
    writes: &[Mutation<'_>],
) -> std::result::Result<(), CompareAndWriteInvalid> {
    if writes.is_empty() {
        return Err(CompareAndWriteInvalid::NoWrites);
    }
    if expect.len() > MAX_COMPARE_AND_WRITE_ENTRIES || writes.len() > MAX_COMPARE_AND_WRITE_ENTRIES
    {
        return Err(CompareAndWriteInvalid::TooManyEntries);
    }
    let mut seen = std::collections::BTreeSet::new();
    if !expect.iter().all(|e| seen.insert(e.key)) {
        return Err(CompareAndWriteInvalid::DuplicateExpectation);
    }
    seen.clear();
    if !writes.iter().all(|m| seen.insert(m.key)) {
        return Err(CompareAndWriteInvalid::DuplicateMutation);
    }
    Ok(())
}

/// Storage statistics for monitoring
#[derive(Debug, Clone, Default)]
pub struct StorageStats {
    /// Size of the database on disk in bytes
    pub size_on_disk_bytes: u64,
    /// Space amplification factor (actual size / logical size)
    /// Values close to 1.0 indicate efficient storage
    pub space_amplification: f64,
    /// Number of entries in the database (if available)
    pub entry_count: Option<usize>,
}

/// Sled-based storage implementation
/// Count the items an iterator yields, propagating the first read error.
///
/// Split out from its callers so the fail-closed behaviour is testable without
/// a corrupt sled database: the property under test is "an `Err` item becomes
/// an `Err` result", and that is a property of this function.
pub(crate) fn count_rows_failing_closed<T, E>(
    iter: impl Iterator<Item = std::result::Result<T, E>>,
) -> Result<usize>
where
    E: Into<anyhow::Error>,
{
    let mut n = 0usize;
    for item in iter {
        item.map_err(Into::into)?;
        n += 1;
    }
    Ok(n)
}

/// Count items whose key embeds `did:icn:`, propagating the first read error.
pub(crate) fn count_did_bearing_failing_closed<K, V, E>(
    iter: impl Iterator<Item = std::result::Result<(K, V), E>>,
) -> Result<usize>
where
    K: AsRef<[u8]>,
    E: Into<anyhow::Error>,
{
    const NEEDLE: &[u8] = b"did:icn:";
    let mut n = 0usize;
    for item in iter {
        let (key, _) = item.map_err(Into::into)?;
        if key.as_ref().windows(NEEDLE.len()).any(|w| w == NEEDLE) {
            n += 1;
        }
    }
    Ok(n)
}

pub struct SledStore {
    db: sled::Db,
    /// Shared by every handle of this database that came from the same owner (see
    /// [`fault`]). Never cleared.
    fault: std::sync::Arc<FaultDomain>,
}

impl SledStore {
    /// Open a Sled database at the given path (see [`sled_open::open`])
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let db = sled_open::open(path)?;
        Ok(SledStore::from_db(db))
    }

    /// Enumerate every tree in the database with its row count, read-only.
    ///
    /// [`Store::scan`] reads only sled's **default** tree, so a caller that
    /// audits a store through the `Store` trait alone cannot tell an empty
    /// database from one whose rows all live in a named tree (as
    /// `icn-gateway`'s service discovery does). An audit that reported "no
    /// rows" on that basis would be a false negative, so the fact is made
    /// available rather than left implicit.
    ///
    /// Iterator errors propagate. For a migration gate, a tree that could not
    /// be read completely must not be reported as a tree that contained
    /// nothing: corruption and an incomplete copy are evidence, not absence.
    ///
    /// The returned name for sled's default tree is `__sled__default`.
    pub fn tree_row_counts(&self) -> Result<Vec<(String, usize)>> {
        let mut out = vec![(
            "__sled__default".to_string(),
            count_rows_failing_closed(self.db.iter())?,
        )];

        for raw in self.db.tree_names() {
            let name = String::from_utf8_lossy(&raw).into_owned();
            if name == "__sled__default" {
                continue;
            }
            let tree = self.db.open_tree(&raw)?;
            out.push((name, count_rows_failing_closed(tree.iter())?));
        }

        Ok(out)
    }

    /// Count rows in every tree whose key embeds `did:icn:`, read-only.
    ///
    /// Complements [`SledStore::tree_row_counts`]: it answers whether a named
    /// tree this store's `Store` impl cannot reach holds principal-keyed rows
    /// that a collision scan would therefore miss.
    ///
    /// Iterator errors propagate, for the same reason. Discarding an unreadable
    /// key here would be the worst case of all: if that key were the only
    /// principal-bearing row in a named tree, the count would fall to zero and
    /// the gate would pass a store it never finished reading.
    pub fn did_bearing_rows_per_tree(&self) -> Result<Vec<(String, usize)>> {
        let mut out = vec![(
            "__sled__default".to_string(),
            count_did_bearing_failing_closed(self.db.iter())?,
        )];

        for raw in self.db.tree_names() {
            let name = String::from_utf8_lossy(&raw).into_owned();
            if name == "__sled__default" {
                continue;
            }
            let tree = self.db.open_tree(&raw)?;
            out.push((name, count_did_bearing_failing_closed(tree.iter())?));
        }

        Ok(out)
    }

    /// Create a temporary on-disk Sled database for tests.
    ///
    /// The database path is created under `ICN_TEST_TMPDIR`, `TMPDIR`, or `/tmp`.
    pub fn temporary() -> Result<Self> {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let base = std::env::var_os("ICN_TEST_TMPDIR")
            .or_else(|| std::env::var_os("TMPDIR"))
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
        let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let unique = format!("icn-sled-{}-{}-{}", std::process::id(), seq, ts);
        let path = base.join(unique);
        std::fs::create_dir_all(&path)
            .with_context(|| format!("Failed to create temporary sled directory: {:?}", path))?;

        let db = sled::Config::new().path(&path).temporary(true).open()?;
        Ok(SledStore::from_db(db))
    }

    /// Wrap an already-opened Sled database.
    ///
    /// Use this when a caller already holds a `sled::Db` (often via `Arc<sled::Db>`)
    /// and needs `Store`-trait access without opening a second handle. `sled::Db`
    /// is internally reference-counted, so cloning into the wrapper is cheap.
    ///
    /// The wrapper starts a **new** [`FaultDomain`]: a fault recorded through another wrapper of
    /// the same `sled::Db` is not seen here. A second handle of a database that already has an
    /// owner should come from [`SledStore::share`] or [`SledStore::from_db_in`].
    pub fn from_db(db: sled::Db) -> Self {
        Self::from_db_in(db, std::sync::Arc::new(FaultDomain::new()))
    }

    /// Wrap an already-opened Sled database inside an existing fault domain, so this handle and
    /// the domain's other handles see each other's faults.
    pub fn from_db_in(db: sled::Db, fault: std::sync::Arc<FaultDomain>) -> Self {
        SledStore { db, fault }
    }

    /// Another handle to the same database, in the same fault domain.
    pub fn share(&self) -> SledStore {
        SledStore {
            db: self.db.clone(),
            fault: self.fault.clone(),
        }
    }

    /// This handle's fault domain.
    pub fn fault_domain(&self) -> std::sync::Arc<FaultDomain> {
        self.fault.clone()
    }

    /// The fault this handle's domain has recorded, if any.
    pub fn fault(&self) -> Option<StoreFaulted> {
        self.fault.fault()
    }

    /// Get direct access to underlying Sled database
    ///
    /// This is useful for components that need raw Sled access
    /// rather than the Store trait abstraction.
    pub fn db(&self) -> &sled::Db {
        &self.db
    }

    /// Flush all pending writes to disk
    ///
    /// This ensures data durability by syncing all buffered writes.
    /// Returns the number of bytes flushed.
    ///
    /// `Ok` is the durability acknowledgement for every write that returned before this call. An
    /// error leaves durability unknown and faults the store (see [`fault`]).
    pub fn flush(&self) -> Result<usize> {
        let start = std::time::Instant::now();
        let flushed = self.fault.write_single("flush", || Ok(self.db.flush()?))?;
        icn_obs::metrics::storage::flush_total_inc();
        icn_obs::metrics::storage::flush_bytes_add(flushed as u64);
        icn_obs::metrics::storage::flush_duration_record(start.elapsed().as_secs_f64());
        Ok(flushed)
    }

    /// Asynchronously flush all pending writes to disk
    ///
    /// Async version of [`flush`] that does not block the current thread
    /// while waiting for the I/O operation to complete.
    pub async fn flush_async(&self) -> Result<usize> {
        let start = std::time::Instant::now();
        self.fault.check()?;
        let flushed = self
            .db
            .flush_async()
            .await
            .map_err(|e| self.fault.fail_async("flush", e.into()))?;
        icn_obs::metrics::storage::flush_total_inc();
        icn_obs::metrics::storage::flush_bytes_add(flushed as u64);
        icn_obs::metrics::storage::flush_duration_record(start.elapsed().as_secs_f64());
        Ok(flushed)
    }

    /// Get storage statistics for monitoring
    ///
    /// Returns disk usage and space amplification metrics.
    /// Also updates the storage metrics gauges for Prometheus.
    /// Useful for deciding when maintenance is needed.
    pub fn stats(&self) -> Result<StorageStats> {
        let size_on_disk_bytes = self.db.size_on_disk()?;

        // Space amplification: ratio of actual disk usage to logical data size
        // Values close to 1.0 indicate efficient storage
        // Higher values may indicate fragmentation or pending garbage collection
        let space_amplification = self.db.space_amplification()?;

        // Update Prometheus metrics
        icn_obs::metrics::storage::size_bytes_set(size_on_disk_bytes);
        icn_obs::metrics::storage::space_amplification_set(space_amplification);

        Ok(StorageStats {
            size_on_disk_bytes,
            space_amplification,
            entry_count: None, // Counting all entries is expensive
        })
    }

    /// Get the size of the database on disk in bytes
    pub fn size_on_disk(&self) -> Result<u64> {
        Ok(self.db.size_on_disk()?)
    }

    /// Check if the database needs optimization
    ///
    /// Returns true if space amplification exceeds the threshold (default: 2.0)
    /// indicating significant storage overhead that may benefit from maintenance.
    ///
    /// Note: Sled performs automatic garbage collection, so high amplification
    /// may resolve naturally over time with normal operations.
    pub fn needs_optimization(&self, threshold: f64) -> Result<bool> {
        let amplification = self.db.space_amplification()?;
        Ok(amplification > threshold)
    }

    /// Generate a unique ID
    ///
    /// Useful for creating unique keys without coordination.
    pub fn generate_id(&self) -> Result<u64> {
        Ok(self.db.generate_id()?)
    }

    /// Export all key-value pairs as a serializable snapshot.
    ///
    /// Returns a vector of `(key, value)` byte pairs representing the complete
    /// database contents. This is suitable for backup and can be restored with
    /// [`import_snapshot`].
    ///
    /// Note: This loads the entire database into memory. For very large databases,
    /// consider streaming or chunked approaches.
    pub fn export_snapshot(&self) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let mut entries = Vec::new();
        for item in self.db.iter() {
            let (k, v) = item?;
            entries.push((k.to_vec(), v.to_vec()));
        }
        Ok(entries)
    }

    /// Import key-value pairs from a snapshot, restoring database state.
    ///
    /// Inserts all entries from the snapshot into this database. Any existing
    /// keys will be overwritten. This is the counterpart to [`export_snapshot`].
    pub fn import_snapshot(&self, entries: &[(Vec<u8>, Vec<u8>)]) -> Result<()> {
        for (key, value) in entries {
            self.db.insert(key.as_slice(), value.as_slice())?;
        }
        self.db.flush()?;
        Ok(())
    }
}

impl Store for SledStore {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.fault
            .read("get", || Ok(self.db.get(key)?.map(|v| v.to_vec())))
    }

    fn put(&self, key: &[u8], value: &[u8]) -> Result<()> {
        self.fault.write_single("put", || {
            self.db.insert(key, value)?;
            Ok(())
        })
    }

    fn delete(&self, key: &[u8]) -> Result<()> {
        self.fault.write_single("delete", || {
            self.db.remove(key)?;
            Ok(())
        })
    }

    /// Delegates to this store's own transaction rather than reimplementing
    /// atomicity: sled stages a transaction's writes and applies them under a
    /// pinned log reservation that is sealed only once every one of them has
    /// been written, and recovery replays such a group only when it finds that
    /// seal, so a crash during the commit recovers none of it. A storage *error* during the
    /// commit is different: the outcome is unknown (some removals may be applied, in memory and
    /// after restart), and the store is faulted (see [`fault`]).
    ///
    /// Removing a key that is not there is not an error and repeating a
    /// removal changes nothing, so the closure is safe under the retry
    /// [`TransactionalStore`] documents.
    fn delete_atomic(&self, keys: &[Vec<u8>]) -> Result<()> {
        if keys.is_empty() {
            return Ok(());
        }
        self.transaction(|tx| {
            for key in keys {
                tx.delete(key)?;
            }
            Ok(())
        })
    }

    /// Delegates to sled's own `compare_and_swap`, which compares and links the
    /// new value in one atomic step on the key's page (it retries internally
    /// only when the page changed under it but the key's value did not). An
    /// expected value of `None` matches only an absent key.
    fn compare_and_put(
        &self,
        key: &[u8],
        expected: Option<&[u8]>,
        new: &[u8],
    ) -> Result<CompareAndPut> {
        self.fault.write_single("compare_and_put", || {
            match self.db.compare_and_swap(key, expected, Some(new))? {
                Ok(()) => Ok(CompareAndPut::Applied),
                Err(mismatch) => Ok(CompareAndPut::Conflict {
                    current: mismatch.current.map(|v| v.to_vec()),
                }),
            }
        })
    }

    /// One sled transaction: read every expected key, and either return the first mismatch with
    /// nothing staged, or stage every mutation. Sled commits a transaction's writes as one sealed
    /// log group (recovery replays it whole or not at all) and serializes it with single-key
    /// operations on the same tree; the closure only reads and stages, so sled's conflict retry
    /// is safe.
    fn compare_and_write(
        &self,
        expect: &[Expectation<'_>],
        writes: &[Mutation<'_>],
    ) -> Result<CompareAndWrite> {
        validate_compare_and_write(expect, writes)?;
        // ORDERING INVARIANT: every expectation is read before anything is staged. Sled commits
        // whatever was staged when the closure returns `Ok`, including on the `Conflict` path,
        // so staging a write before the last comparison (or "on conflict") would commit a
        // partial write while reporting `Conflict`. Reads therefore always see the database,
        // never a write staged by this call, which is also why a key may be in both lists.
        self.transaction(|tx| {
            for e in expect {
                let current = tx.get(e.key)?;
                if current.as_deref() != e.value {
                    return Ok(CompareAndWrite::Conflict {
                        key: e.key.to_vec(),
                        current,
                    });
                }
            }
            for m in writes {
                match m.value {
                    Some(value) => tx.set(m.key, value)?,
                    None => tx.delete(m.key)?,
                }
            }
            Ok(CompareAndWrite::Applied)
        })
    }

    fn flush(&self) -> Result<()> {
        // Delegate to the inherent flush (fsync + metrics); the trait flush
        // returns `()` since callers only need the durability barrier.
        SledStore::flush(self).map(|_| ())
    }

    fn scan(&self, prefix: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        self.fault.read("scan", || {
            let mut results = Vec::new();

            for item in self.db.scan_prefix(prefix) {
                let (k, v) = item?;
                results.push((k.to_vec(), v.to_vec()));
            }

            Ok(results)
        })
    }

    fn scan_keys(&self, prefix: &[u8]) -> Result<Vec<Vec<u8>>> {
        self.fault.read("scan_keys", || {
            let mut keys = Vec::new();
            for item in self.db.scan_prefix(prefix).keys() {
                keys.push(item?.to_vec());
            }
            Ok(keys)
        })
    }

    fn scan_key_sizes(&self, prefix: &[u8]) -> Result<Vec<(Vec<u8>, usize)>> {
        self.fault.read("scan_key_sizes", || {
            let mut out = Vec::new();
            for item in self.db.scan_prefix(prefix) {
                // `v` is dropped at the end of each iteration, so peak memory holds
                // one value rather than every value in the keyspace.
                let (k, v) = item?;
                out.push((k.to_vec(), v.len()));
            }
            Ok(out)
        })
    }

    fn scan_count(&self, prefix: &[u8]) -> Result<usize> {
        self.fault.read("scan_count", || {
            // Efficient count using iterator - doesn't materialize values
            let count = self.db.scan_prefix(prefix).count();
            Ok(count)
        })
    }

    fn scan_paginated(
        &self,
        prefix: &[u8],
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<(Vec<u8>, Vec<u8>)>, usize)> {
        self.fault.read("scan_paginated", || {
            // First get total count efficiently
            let total = self.db.scan_prefix(prefix).count();

            // Then get paginated results
            let mut results = Vec::with_capacity(limit.min(total.saturating_sub(offset)));
            for item in self.db.scan_prefix(prefix).skip(offset).take(limit) {
                let (k, v) = item?;
                results.push((k.to_vec(), v.to_vec()));
            }

            Ok((results, total))
        })
    }

    fn scan_reverse_paginated(
        &self,
        prefix: &[u8],
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<(Vec<u8>, Vec<u8>)>, usize)> {
        self.fault.read("scan_reverse_paginated", || {
            // First get total count efficiently (without loading values)
            let total = self.db.scan_prefix(prefix).count();

            // Then get paginated results in reverse order
            // Sled's scan_prefix().rev() efficiently iterates in reverse
            let mut results = Vec::with_capacity(limit.min(total.saturating_sub(offset)));
            for item in self.db.scan_prefix(prefix).rev().skip(offset).take(limit) {
                let (k, v) = item?;
                results.push((k.to_vec(), v.to_vec()));
            }

            Ok((results, total))
        })
    }

    fn scan_after(
        &self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        self.fault.read("scan_after", || {
            use std::ops::Bound;

            // Seek directly to the cursor: strictly after the last key on resume,
            // or at the prefix on the first page. Sled keys are ordered, so this
            // visits each entry at most once across the whole paged traversal.
            let lower = match after {
                Some(a) => Bound::Excluded(a.to_vec()),
                None => Bound::Included(prefix.to_vec()),
            };

            let mut results = Vec::with_capacity(limit);
            for item in self.db.range((lower, Bound::<Vec<u8>>::Unbounded)) {
                let (k, v) = item?;
                // range() is unbounded above; stop as soon as we leave the prefix.
                if !k.starts_with(prefix) {
                    break;
                }
                results.push((k.to_vec(), v.to_vec()));
                if results.len() >= limit {
                    break;
                }
            }

            Ok(results)
        })
    }

    // Replica tracking implementation
    fn get_replica_metadata(&self, content_hash: &ContentHash) -> Result<Option<ReplicaMetadata>> {
        self.fault.read("get_replica_metadata", || {
            let key = Self::replica_key(content_hash);
            if let Some(value) = self.db.get(&key)? {
                let metadata: ReplicaMetadata = serde_json::from_slice(&value)
                    .context("Failed to deserialize replica metadata")?;
                Ok(Some(metadata))
            } else {
                Ok(None)
            }
        })
    }

    fn put_replica_metadata(&self, metadata: &ReplicaMetadata) -> Result<()> {
        self.fault.write_single("put_replica_metadata", || {
            let key = Self::replica_key(&metadata.content_hash);
            let value =
                serde_json::to_vec(metadata).context("Failed to serialize replica metadata")?;
            self.db.insert(&key, value)?;
            Ok(())
        })
    }

    fn list_replica_hashes(&self) -> Result<Vec<ContentHash>> {
        self.fault.read("list_replica_hashes", || {
            let prefix = b"replica:";
            let mut hashes = Vec::new();

            for item in self.db.scan_prefix(prefix) {
                let (key, _) = item?;
                // Key format: "replica:" + 32-byte hash
                if key.len() == prefix.len() + 32 {
                    let mut hash = [0u8; 32];
                    hash.copy_from_slice(&key[prefix.len()..]);
                    hashes.push(hash);
                }
            }

            Ok(hashes)
        })
    }

    fn supports_transactions(&self) -> bool {
        true
    }
}

/// Wrapper for Sled's transactional tree that implements StoreTransaction
struct SledTransaction<'a> {
    tree: &'a sled::transaction::TransactionalTree,
}

impl StoreTransaction for SledTransaction<'_> {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.tree
            .get(key)
            .map(|opt| opt.map(|v| v.to_vec()))
            .map_err(|e| anyhow::anyhow!("Transaction get failed: {e}"))
    }

    fn set(&self, key: &[u8], value: &[u8]) -> Result<()> {
        self.tree
            .insert(key, value)
            .map(|_| ())
            .map_err(|e| anyhow::anyhow!("Transaction set failed: {e}"))
    }

    fn delete(&self, key: &[u8]) -> Result<()> {
        self.tree
            .remove(key)
            .map(|_| ())
            .map_err(|e| anyhow::anyhow!("Transaction delete failed: {e}"))
    }
}

impl TransactionalStore for SledStore {
    fn transaction<F, T>(&self, f: F) -> Result<T>
    where
        F: Fn(&dyn StoreTransaction) -> Result<T>,
    {
        // Held exclusively for the whole transaction and until any fault is published (see
        // `fault`): no other operation in this domain can see the commit part-way. Only a
        // commit-time storage error is ambiguous; when the closure fails, sled discards the
        // staged writes, so an abort is not a fault.
        self.fault.write_exclusive(
            "transaction",
            || self.transaction_unfenced(&f),
            transaction_outcome_is_unknown,
        )
    }
}

/// Whether a transaction error leaves the outcome unknown: only a commit-time storage error
/// does. A closure abort (including a read error inside the closure) makes sled discard the
/// staged writes before anything is committed.
pub(crate) fn transaction_outcome_is_unknown(e: &anyhow::Error) -> bool {
    matches!(
        e.downcast_ref::<StoreTransactionError>(),
        Some(StoreTransactionError::StorageError { .. })
    )
}

impl SledStore {
    fn transaction_unfenced<F, T>(&self, f: &F) -> Result<T>
    where
        F: Fn(&dyn StoreTransaction) -> Result<T>,
    {
        use sled::transaction::ConflictableTransactionError;

        // Use Sled's transaction API
        let result = self.db.transaction(|tx_tree| {
            let tx = SledTransaction { tree: tx_tree };

            // Call user's closure
            match f(&tx) {
                Ok(value) => Ok(value),
                Err(e) => {
                    // Convert anyhow::Error to abort
                    Err(ConflictableTransactionError::Abort(e.to_string()))
                }
            }
        });

        match result {
            Ok(value) => Ok(value),
            Err(sled::transaction::TransactionError::Abort(reason)) => {
                Err(StoreTransactionError::Aborted { reason }.into())
            }
            Err(sled::transaction::TransactionError::Storage(e)) => {
                Err(StoreTransactionError::StorageError {
                    details: e.to_string(),
                }
                .into())
            }
        }
    }
}

impl SledStore {
    /// Generate storage key for replica metadata
    fn replica_key(content_hash: &ContentHash) -> Vec<u8> {
        let mut key = Vec::with_capacity(8 + 32);
        key.extend_from_slice(b"replica:");
        key.extend_from_slice(content_hash);
        key
    }
}

#[cfg(test)]
mod tests {

    /// One sled-shaped iterator item: a key/value pair, or a read error.
    type Row = std::result::Result<(Vec<u8>, Vec<u8>), std::io::Error>;

    /// A read error mid-iteration must become an error, never a smaller count.
    ///
    /// Exercised at the helper rather than by corrupting a sled database: the
    /// property is "an `Err` item propagates", which belongs to these functions,
    /// and faking a torn page would test sled instead.
    #[test]
    fn tree_row_count_propagates_an_iterator_error() {
        let ok: Vec<Row> = vec![
            Ok((b"a".to_vec(), b"v".to_vec())),
            Ok((b"b".to_vec(), b"v".to_vec())),
        ];
        assert_eq!(crate::count_rows_failing_closed(ok.into_iter()).unwrap(), 2);

        let torn: Vec<Row> = vec![
            Ok((b"a".to_vec(), b"v".to_vec())),
            Err(std::io::Error::other("torn page")),
            Ok((b"c".to_vec(), b"v".to_vec())),
        ];
        assert!(
            crate::count_rows_failing_closed(torn.into_iter()).is_err(),
            "an unreadable row must fail the scan, not shrink the count"
        );
    }

    #[test]
    fn did_bearing_count_propagates_an_iterator_error() {
        let did = b"did:icn:z6Mkabc".to_vec();

        let ok: Vec<Row> = vec![
            Ok((did.clone(), b"v".to_vec())),
            Ok((b"plain".to_vec(), b"v".to_vec())),
        ];
        assert_eq!(
            crate::count_did_bearing_failing_closed(ok.into_iter()).unwrap(),
            1
        );

        // The worst case the propagation exists for: the unreadable row is the
        // only principal-bearing one, so discarding it would report zero and
        // let the gate pass a store it never finished reading.
        let torn: Vec<Row> = vec![
            Ok((b"plain".to_vec(), b"v".to_vec())),
            Err(std::io::Error::other("torn page")),
        ];
        assert!(
            crate::count_did_bearing_failing_closed(torn.into_iter()).is_err(),
            "an unreadable key must not become an absence of principals"
        );
    }

    #[test]
    fn an_empty_tree_is_legitimately_empty_not_an_error() {
        let rows: Vec<Row> = vec![];
        assert_eq!(
            crate::count_rows_failing_closed(rows.into_iter()).unwrap(),
            0
        );

        let dids: Vec<Row> = vec![];
        assert_eq!(
            crate::count_did_bearing_failing_closed(dids.into_iter()).unwrap(),
            0
        );
    }
    use super::*;

    fn test_hash() -> ContentHash {
        let mut hash = [0u8; 32];
        hash[0] = 0xAA;
        hash[31] = 0xBB;
        hash
    }

    fn test_hash2() -> ContentHash {
        let mut hash = [0u8; 32];
        hash[0] = 0xCC;
        hash[31] = 0xDD;
        hash
    }

    #[test]
    fn test_replica_metadata_new() {
        let hash = test_hash();
        let metadata = ReplicaMetadata::new(hash);

        assert_eq!(metadata.content_hash, hash);
        assert_eq!(metadata.replicas.len(), 0);
    }

    #[test]
    fn test_replica_metadata_add_replica() {
        let hash = test_hash();
        let mut metadata = ReplicaMetadata::new(hash);

        // Add first replica
        metadata.add_replica("did:icn:peer1".to_string(), ReplicaHealth::Healthy);
        assert_eq!(metadata.replicas.len(), 1);
        assert_eq!(metadata.replicas[0].peer_did, "did:icn:peer1");
        assert_eq!(metadata.replicas[0].health, ReplicaHealth::Healthy);

        // Add second replica
        metadata.add_replica("did:icn:peer2".to_string(), ReplicaHealth::Healthy);
        assert_eq!(metadata.replicas.len(), 2);

        // Update first replica (should not add duplicate)
        metadata.add_replica("did:icn:peer1".to_string(), ReplicaHealth::Stale);
        assert_eq!(metadata.replicas.len(), 2);
        assert_eq!(metadata.replicas[0].health, ReplicaHealth::Stale);
    }

    #[test]
    fn test_replica_metadata_remove_replica() {
        let hash = test_hash();
        let mut metadata = ReplicaMetadata::new(hash);

        metadata.add_replica("did:icn:peer1".to_string(), ReplicaHealth::Healthy);
        metadata.add_replica("did:icn:peer2".to_string(), ReplicaHealth::Healthy);
        assert_eq!(metadata.replicas.len(), 2);

        // Remove existing replica
        let removed = metadata.remove_replica("did:icn:peer1");
        assert!(removed);
        assert_eq!(metadata.replicas.len(), 1);
        assert_eq!(metadata.replicas[0].peer_did, "did:icn:peer2");

        // Try to remove non-existent replica
        let removed = metadata.remove_replica("did:icn:peer3");
        assert!(!removed);
        assert_eq!(metadata.replicas.len(), 1);
    }

    #[test]
    fn test_replica_metadata_healthy_count() {
        let hash = test_hash();
        let mut metadata = ReplicaMetadata::new(hash);

        assert_eq!(metadata.healthy_count(), 0);

        metadata.add_replica("did:icn:peer1".to_string(), ReplicaHealth::Healthy);
        metadata.add_replica("did:icn:peer2".to_string(), ReplicaHealth::Stale);
        metadata.add_replica("did:icn:peer3".to_string(), ReplicaHealth::Healthy);
        metadata.add_replica("did:icn:peer4".to_string(), ReplicaHealth::Unreachable);

        assert_eq!(metadata.healthy_count(), 2);
        assert_eq!(metadata.healthy_replicas().len(), 2);
        assert!(metadata
            .healthy_replicas()
            .contains(&"did:icn:peer1".to_string()));
        assert!(metadata
            .healthy_replicas()
            .contains(&"did:icn:peer3".to_string()));
    }

    #[test]
    fn test_store_replica_metadata_roundtrip() -> Result<()> {
        let store = SledStore::temporary()?;
        let hash = test_hash();

        // Initially no metadata
        assert!(store.get_replica_metadata(&hash)?.is_none());

        // Create and store metadata
        let mut metadata = ReplicaMetadata::new(hash);
        metadata.add_replica("did:icn:peer1".to_string(), ReplicaHealth::Healthy);
        metadata.add_replica("did:icn:peer2".to_string(), ReplicaHealth::Stale);
        store.put_replica_metadata(&metadata)?;

        // Retrieve and verify
        let retrieved = store.get_replica_metadata(&hash)?.unwrap();
        assert_eq!(retrieved.content_hash, hash);
        assert_eq!(retrieved.replicas.len(), 2);
        assert_eq!(retrieved.replicas[0].peer_did, "did:icn:peer1");
        assert_eq!(retrieved.replicas[1].peer_did, "did:icn:peer2");

        Ok(())
    }

    #[test]
    fn test_store_get_replica_count() -> Result<()> {
        let store = SledStore::temporary()?;
        let hash = test_hash();

        // Initially 0
        assert_eq!(store.get_replica_count(&hash)?, 0);

        // Add replicas via convenience method
        store.add_replica(&hash, "did:icn:peer1".to_string(), ReplicaHealth::Healthy)?;
        assert_eq!(store.get_replica_count(&hash)?, 1);

        store.add_replica(&hash, "did:icn:peer2".to_string(), ReplicaHealth::Healthy)?;
        assert_eq!(store.get_replica_count(&hash)?, 2);

        Ok(())
    }

    #[test]
    fn test_store_add_replica() -> Result<()> {
        let store = SledStore::temporary()?;
        let hash = test_hash();

        // Add first replica
        store.add_replica(&hash, "did:icn:peer1".to_string(), ReplicaHealth::Healthy)?;
        let metadata = store.get_replica_metadata(&hash)?.unwrap();
        assert_eq!(metadata.replicas.len(), 1);
        assert_eq!(metadata.replicas[0].peer_did, "did:icn:peer1");

        // Add second replica
        store.add_replica(&hash, "did:icn:peer2".to_string(), ReplicaHealth::Stale)?;
        let metadata = store.get_replica_metadata(&hash)?.unwrap();
        assert_eq!(metadata.replicas.len(), 2);

        // Update first replica health
        store.add_replica(
            &hash,
            "did:icn:peer1".to_string(),
            ReplicaHealth::Unreachable,
        )?;
        let metadata = store.get_replica_metadata(&hash)?.unwrap();
        assert_eq!(metadata.replicas.len(), 2); // Still 2, not 3
        assert_eq!(metadata.replicas[0].health, ReplicaHealth::Unreachable);

        Ok(())
    }

    #[test]
    fn test_store_remove_replica() -> Result<()> {
        let store = SledStore::temporary()?;
        let hash = test_hash();

        // Setup: add two replicas
        store.add_replica(&hash, "did:icn:peer1".to_string(), ReplicaHealth::Healthy)?;
        store.add_replica(&hash, "did:icn:peer2".to_string(), ReplicaHealth::Healthy)?;

        // Remove existing replica
        let removed = store.remove_replica(&hash, "did:icn:peer1")?;
        assert!(removed);
        assert_eq!(store.get_replica_count(&hash)?, 1);

        // Try to remove non-existent replica
        let removed = store.remove_replica(&hash, "did:icn:peer3")?;
        assert!(!removed);
        assert_eq!(store.get_replica_count(&hash)?, 1);

        // Remove from non-existent hash
        let removed = store.remove_replica(&test_hash2(), "did:icn:peer1")?;
        assert!(!removed);

        Ok(())
    }

    #[test]
    fn test_store_list_replica_hashes() -> Result<()> {
        let store = SledStore::temporary()?;
        let hash1 = test_hash();
        let hash2 = test_hash2();

        // Initially empty
        assert_eq!(store.list_replica_hashes()?.len(), 0);

        // Add metadata for two hashes
        store.add_replica(&hash1, "did:icn:peer1".to_string(), ReplicaHealth::Healthy)?;
        store.add_replica(&hash2, "did:icn:peer2".to_string(), ReplicaHealth::Healthy)?;

        // Should list both hashes
        let hashes = store.list_replica_hashes()?;
        assert_eq!(hashes.len(), 2);
        assert!(hashes.contains(&hash1));
        assert!(hashes.contains(&hash2));

        Ok(())
    }

    #[test]
    fn test_replica_metadata_serialization() -> Result<()> {
        let hash = test_hash();
        let mut metadata = ReplicaMetadata::new(hash);
        metadata.add_replica("did:icn:peer1".to_string(), ReplicaHealth::Healthy);
        metadata.add_replica("did:icn:peer2".to_string(), ReplicaHealth::Stale);

        // Serialize
        let json = serde_json::to_string(&metadata)?;
        assert!(json.contains("did:icn:peer1"));
        assert!(json.contains("Healthy"));
        assert!(json.contains("Stale"));

        // Deserialize
        let deserialized: ReplicaMetadata = serde_json::from_str(&json)?;
        assert_eq!(deserialized.content_hash, hash);
        assert_eq!(deserialized.replicas.len(), 2);

        Ok(())
    }

    #[test]
    fn test_replica_key_format() {
        let hash = test_hash();
        let key = SledStore::replica_key(&hash);

        // Should be "replica:" + 32 bytes
        assert_eq!(key.len(), 8 + 32);
        assert_eq!(&key[0..8], b"replica:");
        assert_eq!(&key[8..], &hash);
    }

    #[test]
    fn test_basic_store_operations() -> Result<()> {
        let store = SledStore::temporary()?;

        // Test put and get
        let key = b"test:key1";
        let value = b"hello world";
        store.put(key, value)?;

        let retrieved = store.get(key)?;
        assert_eq!(retrieved.as_deref(), Some(value.as_slice()));

        // Test overwrite
        let new_value = b"updated value";
        store.put(key, new_value)?;
        let retrieved = store.get(key)?;
        assert_eq!(retrieved.as_deref(), Some(new_value.as_slice()));

        // Test get non-existent key
        let missing = store.get(b"does:not:exist")?;
        assert!(missing.is_none());

        // Test delete
        store.delete(key)?;
        let deleted = store.get(key)?;
        assert!(deleted.is_none());

        Ok(())
    }

    #[test]
    fn test_store_scan() -> Result<()> {
        let store = SledStore::temporary()?;

        // Insert multiple values with same prefix
        store.put(b"users:alice", b"Alice data")?;
        store.put(b"users:bob", b"Bob data")?;
        store.put(b"users:charlie", b"Charlie data")?;
        store.put(b"posts:post1", b"Post data")?;

        // Scan users
        let users = store.scan(b"users:")?;
        assert_eq!(users.len(), 3);

        // Scan posts
        let posts = store.scan(b"posts:")?;
        assert_eq!(posts.len(), 1);

        // Scan with non-matching prefix
        let empty = store.scan(b"nonexistent:")?;
        assert_eq!(empty.len(), 0);

        Ok(())
    }

    #[test]
    fn test_store_scan_count() -> Result<()> {
        let store = SledStore::temporary()?;

        // Insert multiple values
        store.put(b"items:1", b"data1")?;
        store.put(b"items:2", b"data2")?;
        store.put(b"items:3", b"data3")?;
        store.put(b"other:1", b"other")?;

        // Count with prefix
        assert_eq!(store.scan_count(b"items:")?, 3);
        assert_eq!(store.scan_count(b"other:")?, 1);
        assert_eq!(store.scan_count(b"nonexistent:")?, 0);

        Ok(())
    }

    #[test]
    fn test_store_scan_paginated() -> Result<()> {
        let store = SledStore::temporary()?;

        // Insert 10 items
        for i in 0..10 {
            store.put(format!("items:{i:02}").as_bytes(), b"data")?;
        }

        // Get first page (5 items)
        let (page1, total) = store.scan_paginated(b"items:", 0, 5)?;
        assert_eq!(total, 10);
        assert_eq!(page1.len(), 5);

        // Get second page
        let (page2, total) = store.scan_paginated(b"items:", 5, 5)?;
        assert_eq!(total, 10);
        assert_eq!(page2.len(), 5);

        // Get partial last page
        let (page3, total) = store.scan_paginated(b"items:", 8, 5)?;
        assert_eq!(total, 10);
        assert_eq!(page3.len(), 2);

        // Offset beyond total
        let (empty, total) = store.scan_paginated(b"items:", 20, 5)?;
        assert_eq!(total, 10);
        assert_eq!(empty.len(), 0);

        Ok(())
    }

    #[test]
    fn test_store_scan_after_cursor() -> Result<()> {
        let store = SledStore::temporary()?;

        for i in 0..10 {
            store.put(format!("items:{i:02}").as_bytes(), b"data")?;
        }
        // A key outside the prefix must never leak into results.
        store.put(b"other:00", b"x")?;

        // First page from the start of the prefix.
        let page1 = store.scan_after(b"items:", None, 4)?;
        assert_eq!(page1.len(), 4);
        assert_eq!(page1[0].0, b"items:00");
        assert_eq!(page1[3].0, b"items:03");

        // Resume strictly after the last key seen (cursor pagination).
        let cursor = page1.last().unwrap().0.clone();
        let page2 = store.scan_after(b"items:", Some(&cursor), 4)?;
        assert_eq!(page2.len(), 4);
        assert_eq!(
            page2[0].0, b"items:04",
            "resumes after the cursor, no repeat"
        );

        // Final partial page; stays within the prefix (never "other:00").
        let cursor2 = page2.last().unwrap().0.clone();
        let page3 = store.scan_after(b"items:", Some(&cursor2), 4)?;
        assert_eq!(page3.len(), 2);
        assert_eq!(page3[1].0, b"items:09");

        // Past the end → empty (loop terminator).
        let cursor3 = page3.last().unwrap().0.clone();
        assert!(store.scan_after(b"items:", Some(&cursor3), 4)?.is_empty());

        Ok(())
    }

    #[test]
    fn test_store_scan_reverse_paginated() -> Result<()> {
        let store = SledStore::temporary()?;

        // Insert items (they'll be sorted by key)
        store.put(b"items:001", b"first")?;
        store.put(b"items:002", b"second")?;
        store.put(b"items:003", b"third")?;
        store.put(b"items:004", b"fourth")?;
        store.put(b"items:005", b"fifth")?;

        // Get first page in reverse (should start with 005)
        let (page, total) = store.scan_reverse_paginated(b"items:", 0, 3)?;
        assert_eq!(total, 5);
        assert_eq!(page.len(), 3);
        assert_eq!(&page[0].0, b"items:005");
        assert_eq!(&page[1].0, b"items:004");
        assert_eq!(&page[2].0, b"items:003");

        // Get second page
        let (page2, _) = store.scan_reverse_paginated(b"items:", 3, 3)?;
        assert_eq!(page2.len(), 2);
        assert_eq!(&page2[0].0, b"items:002");
        assert_eq!(&page2[1].0, b"items:001");

        Ok(())
    }

    #[test]
    fn test_replica_health_enum() {
        // Test all enum variants
        let healthy = ReplicaHealth::Healthy;
        let stale = ReplicaHealth::Stale;
        let unreachable = ReplicaHealth::Unreachable;

        // Test equality
        assert_eq!(healthy, ReplicaHealth::Healthy);
        assert_ne!(healthy, stale);
        assert_ne!(stale, unreachable);

        // Test serialization
        let json = serde_json::to_string(&healthy).unwrap();
        assert_eq!(json, "\"Healthy\"");

        let parsed: ReplicaHealth = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, healthy);
    }

    #[test]
    fn test_storage_stats() -> Result<()> {
        let store = SledStore::temporary()?;

        // Get initial stats - temporary DB may start at 0
        let stats = store.stats()?;
        // Space amplification should be a valid ratio (may be 0 for empty DB)
        assert!(stats.space_amplification >= 0.0);

        // Add some data
        for i in 0..100 {
            store.put(format!("key:{i}").as_bytes(), b"test value")?;
        }
        store.flush()?;

        // Stats should reflect the added data
        let stats_after = store.stats()?;
        assert!(stats_after.size_on_disk_bytes >= stats.size_on_disk_bytes);

        Ok(())
    }

    #[test]
    fn test_flush() -> Result<()> {
        let store = SledStore::temporary()?;

        // Add some data
        store.put(b"test:key", b"test value")?;

        // Flush should succeed and return bytes flushed
        let _flushed = store.flush()?;
        // flushed may be 0 if already flushed - just verify it doesn't error

        // Data should still be readable after flush
        let value = store.get(b"test:key")?;
        assert_eq!(value.as_deref(), Some(b"test value".as_slice()));

        Ok(())
    }

    #[test]
    fn test_size_on_disk() -> Result<()> {
        let store = SledStore::temporary()?;

        let initial_size = store.size_on_disk()?;

        // Add data
        for i in 0..50 {
            store.put(format!("data:{i}").as_bytes(), &vec![0u8; 1000])?;
        }
        store.flush()?;

        let final_size = store.size_on_disk()?;
        // Size should have grown (may not be linear due to compression/overhead)
        assert!(final_size >= initial_size);

        Ok(())
    }

    #[test]
    fn test_needs_optimization() -> Result<()> {
        let store = SledStore::temporary()?;

        // Fresh database should not need optimization
        // (space amplification should be close to 1.0)
        let needs_opt = store.needs_optimization(10.0)?;
        assert!(!needs_opt, "Fresh database should not need optimization");

        Ok(())
    }

    #[test]
    fn test_generate_id() -> Result<()> {
        let store = SledStore::temporary()?;

        // Generate IDs should be unique
        let id1 = store.generate_id()?;
        let id2 = store.generate_id()?;
        let id3 = store.generate_id()?;

        assert_ne!(id1, id2);
        assert_ne!(id2, id3);
        assert_ne!(id1, id3);

        Ok(())
    }

    #[test]
    fn test_replica_info_creation() {
        let info = ReplicaInfo {
            peer_did: "did:icn:test".to_string(),
            last_seen: SystemTime::now(),
            health: ReplicaHealth::Healthy,
        };

        assert_eq!(info.peer_did, "did:icn:test");
        assert_eq!(info.health, ReplicaHealth::Healthy);

        // Test serialization roundtrip
        let json = serde_json::to_string(&info).unwrap();
        let parsed: ReplicaInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.peer_did, info.peer_did);
        assert_eq!(parsed.health, info.health);
    }

    #[test]
    fn test_sled_store_temporary() -> Result<()> {
        // Temporary store should be independent
        let store1 = SledStore::temporary()?;
        let store2 = SledStore::temporary()?;

        store1.put(b"key", b"value1")?;

        // Store 2 should not see store 1's data
        assert!(store2.get(b"key")?.is_none());

        Ok(())
    }

    #[test]
    fn test_store_delete_nonexistent() -> Result<()> {
        let store = SledStore::temporary()?;

        // Deleting non-existent key should succeed silently
        store.delete(b"nonexistent:key")?;

        // Verify the key still doesn't exist
        assert!(store.get(b"nonexistent:key")?.is_none());

        Ok(())
    }

    #[test]
    fn test_store_empty_values() -> Result<()> {
        let store = SledStore::temporary()?;

        // Empty value
        store.put(b"empty:value", b"")?;
        let retrieved = store.get(b"empty:value")?;
        assert_eq!(retrieved, Some(vec![]));

        // Empty key (edge case)
        store.put(b"", b"value for empty key")?;
        let retrieved = store.get(b"")?;
        assert_eq!(
            retrieved.as_deref(),
            Some(b"value for empty key".as_slice())
        );

        Ok(())
    }

    #[test]
    fn test_store_binary_data() -> Result<()> {
        let store = SledStore::temporary()?;

        // Binary data with null bytes
        let binary_key = &[0x00, 0x01, 0x02, 0xFF, 0xFE];
        let binary_value = &[0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x00];

        store.put(binary_key, binary_value)?;
        let retrieved = store.get(binary_key)?;
        assert_eq!(retrieved.as_deref(), Some(binary_value.as_slice()));

        Ok(())
    }

    // Transaction tests

    #[test]
    fn test_supports_transactions() {
        let store = SledStore::temporary().unwrap();
        assert!(store.supports_transactions());
    }

    #[test]
    fn test_transaction_commit() -> Result<()> {
        let store = SledStore::temporary()?;

        // Execute a transaction that sets multiple keys
        store.transaction(|tx| {
            tx.set(b"balance:alice", b"100")?;
            tx.set(b"balance:bob", b"200")?;
            tx.set(b"log:0001", b"initial deposit")?;
            Ok(())
        })?;

        // Verify all keys were committed
        assert_eq!(store.get(b"balance:alice")?, Some(b"100".to_vec()));
        assert_eq!(store.get(b"balance:bob")?, Some(b"200".to_vec()));
        assert_eq!(store.get(b"log:0001")?, Some(b"initial deposit".to_vec()));

        Ok(())
    }

    #[test]
    fn test_transaction_rollback_on_error() -> Result<()> {
        let store = SledStore::temporary()?;

        // Set initial value
        store.put(b"balance:alice", b"100")?;

        // Execute a transaction that fails partway through
        let result: Result<()> = store.transaction(|tx| {
            tx.set(b"balance:alice", b"50")?; // This would commit on success
            tx.set(b"balance:bob", b"50")?; // This too

            // Simulate an error condition
            anyhow::bail!("Simulated error: insufficient funds")
        });

        // Transaction should have failed
        assert!(result.is_err());

        // Original value should be preserved (rollback)
        assert_eq!(store.get(b"balance:alice")?, Some(b"100".to_vec()));

        // New key should not exist (rollback)
        assert!(store.get(b"balance:bob")?.is_none());

        Ok(())
    }

    #[test]
    fn test_transaction_read_own_writes() -> Result<()> {
        let store = SledStore::temporary()?;

        // Set initial value
        store.put(b"counter", b"10")?;

        // Transaction that reads and modifies
        let final_value = store.transaction(|tx| {
            // Read initial value
            let current = tx.get(b"counter")?.unwrap_or_default();
            let current_num: i32 = String::from_utf8_lossy(&current).parse().unwrap_or(0);

            // Increment and write
            let new_value = (current_num + 5).to_string();
            tx.set(b"counter", new_value.as_bytes())?;

            // Read back (should see our write)
            let updated = tx.get(b"counter")?.unwrap_or_default();
            Ok(String::from_utf8_lossy(&updated).to_string())
        })?;

        assert_eq!(final_value, "15");
        assert_eq!(store.get(b"counter")?, Some(b"15".to_vec()));

        Ok(())
    }

    #[test]
    fn test_transaction_delete() -> Result<()> {
        let store = SledStore::temporary()?;

        // Set initial values
        store.put(b"key:a", b"value_a")?;
        store.put(b"key:b", b"value_b")?;
        store.put(b"key:c", b"value_c")?;

        // Transaction that deletes some keys
        store.transaction(|tx| {
            tx.delete(b"key:a")?;
            tx.delete(b"key:b")?;
            // Keep key:c
            Ok(())
        })?;

        // Verify deletions were committed
        assert!(store.get(b"key:a")?.is_none());
        assert!(store.get(b"key:b")?.is_none());
        assert_eq!(store.get(b"key:c")?, Some(b"value_c".to_vec()));

        Ok(())
    }

    #[test]
    fn test_transaction_delete_rollback() -> Result<()> {
        let store = SledStore::temporary()?;

        // Set initial value
        store.put(b"important:key", b"precious_data")?;

        // Transaction that deletes then fails
        let result: Result<()> = store.transaction(|tx| {
            tx.delete(b"important:key")?;
            anyhow::bail!("Abort after delete")
        });

        // Transaction should have failed
        assert!(result.is_err());

        // Key should still exist (deletion rolled back)
        assert_eq!(
            store.get(b"important:key")?,
            Some(b"precious_data".to_vec())
        );

        Ok(())
    }

    #[test]
    fn test_transaction_returns_value() -> Result<()> {
        let store = SledStore::temporary()?;

        store.put(b"data:x", b"42")?;

        // Transaction that returns a computed value
        let result: i32 = store.transaction(|tx| {
            let value = tx.get(b"data:x")?.unwrap_or_default();
            let num: i32 = String::from_utf8_lossy(&value).parse().unwrap_or(0);
            Ok(num * 2)
        })?;

        assert_eq!(result, 84);

        Ok(())
    }

    #[test]
    fn test_transaction_error_message() {
        let store = SledStore::temporary().unwrap();

        let result: Result<()> = store.transaction(|_tx| anyhow::bail!("Custom error message"));

        let err = result.unwrap_err();
        let err_msg = err.to_string();
        assert!(
            err_msg.contains("Custom error message"),
            "Error should contain original message: {err_msg}"
        );
    }

    #[test]
    fn test_transaction_multiple_operations_atomicity() -> Result<()> {
        let store = SledStore::temporary()?;

        // Set up a ledger scenario: transfer from alice to bob
        store.put(b"balance:alice", b"1000")?;
        store.put(b"balance:bob", b"500")?;

        // Successful transfer
        store.transaction(|tx| {
            // Read balances
            let alice = String::from_utf8_lossy(&tx.get(b"balance:alice")?.unwrap_or_default())
                .parse::<i32>()
                .unwrap_or(0);
            let bob = String::from_utf8_lossy(&tx.get(b"balance:bob")?.unwrap_or_default())
                .parse::<i32>()
                .unwrap_or(0);

            // Transfer 100
            let transfer = 100;
            tx.set(b"balance:alice", (alice - transfer).to_string().as_bytes())?;
            tx.set(b"balance:bob", (bob + transfer).to_string().as_bytes())?;
            tx.set(b"log:transfer:001", b"alice->bob:100")?;

            Ok(())
        })?;

        // Verify the transfer completed atomically
        assert_eq!(store.get(b"balance:alice")?, Some(b"900".to_vec()));
        assert_eq!(store.get(b"balance:bob")?, Some(b"600".to_vec()));
        assert_eq!(
            store.get(b"log:transfer:001")?,
            Some(b"alice->bob:100".to_vec())
        );

        Ok(())
    }

    // ---- Scope-aware replication config tests ----

    #[test]
    fn test_replica_metadata_with_config() -> Result<()> {
        use icn_kernel_api::scope::ScopeLevel;
        use icn_kernel_api::state::{ObjectReplication, ReplicationPolicy};

        let hash = test_hash();
        let config = ObjectReplication::new(
            ReplicationPolicy::Scoped {
                scope: ScopeLevel::Cell,
                factor: 2,
            },
            ScopeLevel::Cell,
            ScopeLevel::Org,
        )
        .unwrap();

        let metadata = ReplicaMetadata::new(hash).with_replication_config(config);

        // Serialize roundtrip
        let json = serde_json::to_string(&metadata)?;
        let parsed: ReplicaMetadata = serde_json::from_str(&json)?;
        assert_eq!(parsed.replication_config, Some(config));
        assert_eq!(parsed.content_hash, hash);

        Ok(())
    }

    #[test]
    fn test_replica_metadata_backward_compat() -> Result<()> {
        // Simulate old format without replication_config field
        let json = r#"{
            "content_hash": [170,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,187],
            "replicas": [],
            "updated_at": {"secs_since_epoch": 1700000000, "nanos_since_epoch": 0}
        }"#;

        let parsed: ReplicaMetadata = serde_json::from_str(json)?;
        assert!(parsed.replication_config.is_none());
        assert_eq!(parsed.content_hash, test_hash());

        Ok(())
    }

    #[test]
    fn test_effective_target_replicas_from_config() {
        use icn_kernel_api::scope::ScopeLevel;
        use icn_kernel_api::state::{ObjectReplication, ReplicationPolicy};

        let config = ObjectReplication::new(
            ReplicationPolicy::Scoped {
                scope: ScopeLevel::Cell,
                factor: 5,
            },
            ScopeLevel::Cell,
            ScopeLevel::Org,
        )
        .unwrap();

        let metadata = ReplicaMetadata::new(test_hash()).with_replication_config(config);
        assert_eq!(metadata.effective_target_replicas(3), 5);
    }

    #[test]
    fn test_effective_target_replicas_default() {
        let metadata = ReplicaMetadata::new(test_hash());
        assert_eq!(metadata.effective_target_replicas(3), 3);
    }

    #[test]
    fn test_is_within_scope() {
        use icn_kernel_api::scope::ScopeLevel;
        use icn_kernel_api::state::{ObjectReplication, ReplicationPolicy};

        let config = ObjectReplication::new(
            ReplicationPolicy::Scoped {
                scope: ScopeLevel::Cell,
                factor: 2,
            },
            ScopeLevel::Cell,
            ScopeLevel::Org,
        )
        .unwrap();

        let metadata = ReplicaMetadata::new(test_hash()).with_replication_config(config);

        // Cell peer within Org max_scope → true
        assert!(metadata.is_within_scope(ScopeLevel::Cell));
        assert!(metadata.is_within_scope(ScopeLevel::Org));
        assert!(metadata.is_within_scope(ScopeLevel::Local));

        // Federation and Commons are wider than Org max_scope → false
        assert!(!metadata.is_within_scope(ScopeLevel::Federation));
        assert!(!metadata.is_within_scope(ScopeLevel::Commons));

        // No config → always in scope
        let no_config = ReplicaMetadata::new(test_hash());
        assert!(no_config.is_within_scope(ScopeLevel::Commons));
    }

    #[test]
    fn test_list_scoped_replica_hashes() -> Result<()> {
        use icn_kernel_api::scope::ScopeLevel;
        use icn_kernel_api::state::{ObjectReplication, ReplicationPolicy};

        let store = SledStore::temporary()?;

        // Object 1: Scoped at Cell
        let hash1 = test_hash();
        let config1 = ObjectReplication::new(
            ReplicationPolicy::Scoped {
                scope: ScopeLevel::Cell,
                factor: 2,
            },
            ScopeLevel::Cell,
            ScopeLevel::Org,
        )
        .unwrap();
        let meta1 = ReplicaMetadata::new(hash1).with_replication_config(config1);
        store.put_replica_metadata(&meta1)?;

        // Object 2: Scoped at Org
        let hash2 = test_hash2();
        let config2 = ObjectReplication::new(
            ReplicationPolicy::Scoped {
                scope: ScopeLevel::Org,
                factor: 3,
            },
            ScopeLevel::Cell,
            ScopeLevel::Federation,
        )
        .unwrap();
        let meta2 = ReplicaMetadata::new(hash2).with_replication_config(config2);
        store.put_replica_metadata(&meta2)?;

        // Object 3: No config (non-scoped)
        let mut hash3 = [0u8; 32];
        hash3[0] = 0xEE;
        let meta3 = ReplicaMetadata::new(hash3);
        store.put_replica_metadata(&meta3)?;

        // Query Cell-scoped → only hash1
        let cell_hashes = store.list_scoped_replica_hashes(ScopeLevel::Cell)?;
        assert_eq!(cell_hashes.len(), 1);
        assert_eq!(cell_hashes[0], hash1);

        // Query Org-scoped → only hash2
        let org_hashes = store.list_scoped_replica_hashes(ScopeLevel::Org)?;
        assert_eq!(org_hashes.len(), 1);
        assert_eq!(org_hashes[0], hash2);

        // Query Federation-scoped → none
        let fed_hashes = store.list_scoped_replica_hashes(ScopeLevel::Federation)?;
        assert!(fed_hashes.is_empty());

        Ok(())
    }

    // ----- Store::delete_atomic (icn#2704) ---------------------------------

    #[test]
    fn delete_atomic_removes_every_named_key_and_leaves_the_rest() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = SledStore::open(dir.path())?;
        store.put(b"keep:1", b"1")?;
        store.put(b"drop:1", b"1")?;
        store.put(b"drop:2", b"2")?;

        store.delete_atomic(&[b"drop:1".to_vec(), b"drop:2".to_vec()])?;

        assert!(store.get(b"drop:1")?.is_none());
        assert!(store.get(b"drop:2")?.is_none());
        assert_eq!(store.get(b"keep:1")?.as_deref(), Some(b"1".as_slice()));

        // Reopened from disk: the removals are what the next process reads,
        // not merely what this handle remembers.
        Store::flush(&store)?;
        drop(store);
        let reopened = SledStore::open(dir.path())?;
        assert!(reopened.get(b"drop:1")?.is_none());
        assert!(reopened.get(b"drop:2")?.is_none());
        assert_eq!(reopened.get(b"keep:1")?.as_deref(), Some(b"1".as_slice()));
        Ok(())
    }

    #[test]
    fn delete_atomic_is_a_no_op_for_nothing_and_for_absent_keys() -> Result<()> {
        // Both matter for retry. Nothing to remove must not become an empty
        // write, and repeating a removal that already happened must not turn
        // a converged state into an error.
        let store = SledStore::temporary()?;
        store.put(b"present", b"1")?;

        store.delete_atomic(&[])?;
        assert_eq!(store.get(b"present")?.as_deref(), Some(b"1".as_slice()));

        store.delete_atomic(&[b"present".to_vec(), b"never-existed".to_vec()])?;
        store.delete_atomic(&[b"present".to_vec()])?;
        assert!(store.get(b"present")?.is_none());
        Ok(())
    }

    // ---- compare_and_put -------------------------------------------------

    /// A store that deliberately does **not** override `compare_and_put`, so it
    /// exercises the trait default. Every required method delegates to sled.
    struct NoCas(SledStore);

    impl Store for NoCas {
        fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
            self.0.get(key)
        }
        fn put(&self, key: &[u8], value: &[u8]) -> Result<()> {
            self.0.put(key, value)
        }
        fn delete(&self, key: &[u8]) -> Result<()> {
            self.0.delete(key)
        }
        fn delete_atomic(&self, keys: &[Vec<u8>]) -> Result<()> {
            self.0.delete_atomic(keys)
        }
        fn scan(&self, prefix: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
            self.0.scan(prefix)
        }
        fn get_replica_metadata(&self, h: &ContentHash) -> Result<Option<ReplicaMetadata>> {
            self.0.get_replica_metadata(h)
        }
        fn put_replica_metadata(&self, m: &ReplicaMetadata) -> Result<()> {
            self.0.put_replica_metadata(m)
        }
        fn list_replica_hashes(&self) -> Result<Vec<ContentHash>> {
            self.0.list_replica_hashes()
        }
    }

    #[test]
    fn compare_and_put_absent_expectation_matches_only_an_absent_key() -> Result<()> {
        let store = SledStore::temporary()?;

        assert_eq!(
            store.compare_and_put(b"k", None, b"first")?,
            CompareAndPut::Applied
        );
        assert_eq!(store.get(b"k")?.as_deref(), Some(b"first".as_slice()));

        // The key is now present, so "must be absent" conflicts and reports
        // what it found; nothing is overwritten.
        assert_eq!(
            store.compare_and_put(b"k", None, b"second")?,
            CompareAndPut::Conflict {
                current: Some(b"first".to_vec())
            }
        );
        assert_eq!(store.get(b"k")?.as_deref(), Some(b"first".as_slice()));
        Ok(())
    }

    #[test]
    fn compare_and_put_compares_exact_bytes_and_reports_the_current_value() -> Result<()> {
        let store = SledStore::temporary()?;
        store.put(b"k", b"v1")?;

        // A mismatch writes nothing and carries the value actually found.
        assert_eq!(
            store.compare_and_put(b"k", Some(b"other"), b"v2")?,
            CompareAndPut::Conflict {
                current: Some(b"v1".to_vec())
            }
        );
        assert_eq!(store.get(b"k")?.as_deref(), Some(b"v1".as_slice()));

        // A prefix of the stored value is not the stored value.
        assert!(matches!(
            store.compare_and_put(b"k", Some(b"v"), b"v2")?,
            CompareAndPut::Conflict { .. }
        ));

        // The exact bytes match.
        assert_eq!(
            store.compare_and_put(b"k", Some(b"v1"), b"v2")?,
            CompareAndPut::Applied
        );
        assert_eq!(store.get(b"k")?.as_deref(), Some(b"v2".as_slice()));
        Ok(())
    }

    #[test]
    fn compare_and_put_distinguishes_absent_from_empty() -> Result<()> {
        let store = SledStore::temporary()?;

        // `Some(empty)` does not match an absent key, and leaves it absent.
        assert_eq!(
            store.compare_and_put(b"k", Some(b""), b"x")?,
            CompareAndPut::Conflict { current: None }
        );
        assert!(store.get(b"k")?.is_none());

        // `None` does not match a stored empty value.
        store.put(b"k", b"")?;
        assert_eq!(
            store.compare_and_put(b"k", None, b"x")?,
            CompareAndPut::Conflict {
                current: Some(Vec::new())
            }
        );
        assert_eq!(store.get(b"k")?.as_deref(), Some(b"".as_slice()));
        Ok(())
    }

    #[test]
    fn compare_and_put_touches_only_its_key() -> Result<()> {
        let store = SledStore::temporary()?;
        store.put(b"a", b"1")?;
        store.put(b"b", b"1")?;
        store.compare_and_put(b"a", Some(b"1"), b"2")?;
        assert_eq!(store.get(b"b")?.as_deref(), Some(b"1".as_slice()));
        Ok(())
    }

    /// Exactly one of many racers for an absent key wins, and the winner's
    /// value is the one stored. A `get`-then-`put` fallback would let several
    /// "win".
    #[test]
    fn compare_and_put_has_exactly_one_winner_for_an_absent_key() -> Result<()> {
        use std::sync::{Arc, Barrier};
        const RACERS: usize = 16;
        for round in 0..50 {
            let store = Arc::new(SledStore::temporary()?);
            let gate = Arc::new(Barrier::new(RACERS));
            let handles: Vec<_> = (0..RACERS)
                .map(|i| {
                    let (store, gate) = (store.clone(), gate.clone());
                    std::thread::spawn(move || {
                        gate.wait();
                        let mine = format!("racer-{i}");
                        let won = store.compare_and_put(b"k", None, mine.as_bytes()).unwrap()
                            == CompareAndPut::Applied;
                        (mine, won)
                    })
                })
                .collect();
            let results: Vec<(String, bool)> =
                handles.into_iter().map(|h| h.join().unwrap()).collect();
            let winners: Vec<_> = results.iter().filter(|(_, w)| *w).collect();
            assert_eq!(winners.len(), 1, "round {round}: {results:?}");
            assert_eq!(
                store.get(b"k")?.as_deref(),
                Some(winners[0].0.as_bytes()),
                "round {round}: stored value must be the winner's"
            );
        }
        Ok(())
    }

    /// Optimistic read-modify-write loops built on `compare_and_put` lose no
    /// increments: the final counter equals the number of successful updates.
    #[test]
    fn compare_and_put_retry_loops_lose_no_update() -> Result<()> {
        use std::sync::{Arc, Barrier};
        const THREADS: usize = 8;
        const PER_THREAD: u64 = 200;
        let store = Arc::new(SledStore::temporary()?);
        let gate = Arc::new(Barrier::new(THREADS));
        let handles: Vec<_> = (0..THREADS)
            .map(|_| {
                let (store, gate) = (store.clone(), gate.clone());
                std::thread::spawn(move || {
                    gate.wait();
                    for _ in 0..PER_THREAD {
                        loop {
                            let seen = store.get(b"n").unwrap();
                            let n = seen
                                .as_deref()
                                .map(|b| u64::from_be_bytes(b.try_into().unwrap()))
                                .unwrap_or(0);
                            match store
                                .compare_and_put(b"n", seen.as_deref(), &(n + 1).to_be_bytes())
                                .unwrap()
                            {
                                CompareAndPut::Applied => break,
                                CompareAndPut::Conflict { .. } => continue,
                            }
                        }
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let n = u64::from_be_bytes(store.get(b"n")?.unwrap().as_slice().try_into().unwrap());
        assert_eq!(n, THREADS as u64 * PER_THREAD);
        Ok(())
    }

    /// The default refuses — it neither errors silently into a write nor
    /// degrades to `get` then `put` — and writes nothing.
    #[test]
    fn compare_and_put_default_refuses_and_writes_nothing() -> Result<()> {
        let store = NoCas(SledStore::temporary()?);

        let err = store
            .compare_and_put(b"k", None, b"x")
            .expect_err("a backend without atomic CAS must refuse");
        assert!(err.downcast_ref::<CompareAndPutUnsupported>().is_some());
        assert!(store.get(b"k")?.is_none(), "a refusal must not write");

        // Refuses even when the comparison would have succeeded by a naive
        // get/put emulation, and when it would have conflicted.
        store.put(b"k", b"v")?;
        for expected in [Some(b"v".as_slice()), Some(b"other".as_slice())] {
            assert!(store
                .compare_and_put(b"k", expected, b"x")
                .unwrap_err()
                .downcast_ref::<CompareAndPutUnsupported>()
                .is_some());
        }
        assert_eq!(store.get(b"k")?.as_deref(), Some(b"v".as_slice()));
        Ok(())
    }

    /// Existing consumers of `put`/`get` are unaffected by the new method.
    #[test]
    fn compare_and_put_does_not_change_plain_put_semantics() -> Result<()> {
        let store = SledStore::temporary()?;
        store.put(b"k", b"a")?;
        store.put(b"k", b"b")?;
        assert_eq!(store.get(b"k")?.as_deref(), Some(b"b".as_slice()));
        Ok(())
    }
}
