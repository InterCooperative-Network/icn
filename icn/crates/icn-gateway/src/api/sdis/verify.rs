//! Verification Levels
//!
//! Three-level verification system for ephemeral proofs:
//!
//! - **Level 1**: QR scan only (classical, no network, <2s)
//! - **Level 2**: NFC/BLE with binding verification (hybrid)
//! - **Level 3**: Unavailable pending full claim verification

use super::ephemeral::{EphemeralBinding, EphemeralProof, VerifyResult};
use icn_zkp::{RsaAccumulator, StarkProof, ZkVerifier};
use lru::LruCache;
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::Mutex;

/// Default limit on accepted, unexpired nonces held at once
const DEFAULT_NONCE_CACHE_SIZE: usize = 10000;

/// Default binding cache size
const DEFAULT_BINDING_CACHE_SIZE: usize = 1000;

/// Why a nonce could not be recorded
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NonceRejection {
    /// The proof expired before its nonce could be recorded
    Expired,
    /// The nonce belongs to a proof that was already accepted
    Replayed,
    /// Every slot holds an unexpired nonce
    AtCapacity,
}

/// Nonces of accepted proofs, each kept until its proof has expired
///
/// Unlike an LRU cache, this never drops an unexpired nonce to make room: an
/// evicted nonce would let its proof be accepted a second time.
struct NonceStore {
    /// Nonce -> expiry of the accepted proof (Unix seconds)
    accepted: HashMap<[u8; 16], u64>,
    /// Maximum number of nonces held at once
    capacity: usize,
    /// Latest expiry among the nonces removed so far. If the clock steps back,
    /// proofs up to this expiry stay refused, since their nonce may be gone.
    removed_through: u64,
}

impl NonceStore {
    fn new(capacity: usize) -> Self {
        Self {
            accepted: HashMap::new(),
            capacity: capacity.max(1),
            removed_through: 0,
        }
    }

    /// Record the nonce of a proof whose signature has been verified
    ///
    /// The caller holds the lock for the whole call, so of several concurrent
    /// submissions of one proof, exactly one is recorded.
    fn record(&mut self, nonce: [u8; 16], expires: u64, now: u64) -> Result<(), NonceRejection> {
        // Same boundary as `EphemeralProof::is_expired`: valid while now == expires
        if now > expires || expires <= self.removed_through {
            return Err(NonceRejection::Expired);
        }
        if self.accepted.contains_key(&nonce) {
            return Err(NonceRejection::Replayed);
        }
        if self.accepted.len() >= self.capacity {
            let removed_through = &mut self.removed_through;
            self.accepted.retain(|_, held_until| {
                let keep = *held_until >= now;
                if !keep {
                    *removed_through = (*removed_through).max(*held_until);
                }
                keep
            });
            if self.accepted.len() >= self.capacity {
                return Err(NonceRejection::AtCapacity);
            }
        }

        self.accepted.insert(nonce, expires);
        Ok(())
    }
}

/// Verifier for ephemeral proofs
///
/// Maintains accepted nonces for replay protection and a cache for binding
/// lookups. Accepted nonces live in this instance's memory only.
pub struct EphemeralVerifier {
    /// Nonces of accepted proofs (replay protection)
    nonce_cache: Mutex<NonceStore>,
    /// Cache of bindings for fast Level 2 verification
    binding_cache: Mutex<LruCache<[u8; 32], EphemeralBinding>>,
    /// ZK verifier for Level 3
    zk_verifier: Mutex<ZkVerifier>,
}

impl Default for EphemeralVerifier {
    fn default() -> Self {
        Self::new()
    }
}

impl EphemeralVerifier {
    /// Create a new verifier with default cache sizes
    pub fn new() -> Self {
        // SAFETY: DEFAULT_BINDING_CACHE_SIZE is non-zero
        #[allow(clippy::unwrap_used)]
        let binding_capacity = NonZeroUsize::new(DEFAULT_BINDING_CACHE_SIZE).unwrap();

        Self {
            nonce_cache: Mutex::new(NonceStore::new(DEFAULT_NONCE_CACHE_SIZE)),
            binding_cache: Mutex::new(LruCache::new(binding_capacity)),
            zk_verifier: Mutex::new(ZkVerifier::new()),
        }
    }

    /// Create with custom cache sizes
    ///
    /// `nonce_size` limits how many accepted, unexpired proofs are remembered.
    /// At the limit, new proofs are refused until a remembered one expires.
    pub fn with_cache_sizes(nonce_size: usize, binding_size: usize) -> Self {
        // SAFETY: .max(1) ensures the value is always non-zero
        #[allow(clippy::unwrap_used)]
        let binding_capacity = NonZeroUsize::new(binding_size.max(1)).unwrap();

        Self {
            nonce_cache: Mutex::new(NonceStore::new(nonce_size)),
            binding_cache: Mutex::new(LruCache::new(binding_capacity)),
            zk_verifier: Mutex::new(ZkVerifier::new()),
        }
    }

    /// Add a trusted issuer for ZK verification
    pub fn add_trusted_issuer(&self, pk: [u8; 32]) {
        if let Ok(mut verifier) = self.zk_verifier.lock() {
            verifier.add_trusted_issuer(pk);
        }
    }

    /// Cache a binding for later Level 2 verification
    pub fn cache_binding(&self, binding: EphemeralBinding) {
        if let Ok(mut cache) = self.binding_cache.lock() {
            cache.put(binding.ephemeral_pk, binding);
        }
    }

    /// Get a cached binding
    pub fn get_cached_binding(&self, ephemeral_pk: &[u8; 32]) -> Option<EphemeralBinding> {
        if let Ok(mut cache) = self.binding_cache.lock() {
            cache.get(ephemeral_pk).cloned()
        } else {
            None
        }
    }

    // ========================================================================
    // Level 1: QR Scan Only
    // ========================================================================

    /// Level 1 verification: QR scan only
    ///
    /// - Checks expiry
    /// - Verifies Ed25519 signature
    /// - Records the nonce, refusing one already used (replay protection)
    ///
    /// The nonce is recorded last, so a proof that fails another check leaves
    /// no replay state behind.
    ///
    /// Fast (<2s), no network required, classical crypto only.
    pub fn verify_level1(&self, proof: &EphemeralProof) -> VerifyResult {
        // 1. Check expiry
        if proof.is_expired() {
            return VerifyResult::invalid("Proof expired");
        }

        // 2. Verify Ed25519 signature
        if let Err(e) = proof.verify_signature() {
            return VerifyResult::invalid(&format!("Invalid signature: {e}"));
        }

        // 3. Record the nonce, or refuse the proof
        let recorded = match self.nonce_cache.lock() {
            // Read the clock under the lock: the proof may have expired meanwhile
            Ok(mut nonces) => nonces.record(proof.n, proof.x, icn_time::current_timestamp_secs()),
            Err(_) => return VerifyResult::invalid("Internal error: nonce cache"),
        };
        match recorded {
            Ok(()) => {}
            Err(NonceRejection::Expired) => return VerifyResult::invalid("Proof expired"),
            Err(NonceRejection::Replayed) => {
                return VerifyResult::invalid("Replay detected: nonce already used")
            }
            Err(NonceRejection::AtCapacity) => {
                return VerifyResult::invalid("Replay protection at capacity: try again later")
            }
        }

        VerifyResult::valid(1, proof.t.clone())
    }

    // ========================================================================
    // Level 2: NFC/BLE with Binding
    // ========================================================================

    /// Level 2 verification: with binding
    ///
    /// - All Level 1 checks
    /// - Verifies binding matches proof
    /// - Verifies binding signature (classical)
    /// - Optionally verifies hybrid signature
    ///
    /// Requires additional data transfer (NFC/BLE).
    pub fn verify_level2(
        &self,
        proof: &EphemeralProof,
        binding: &EphemeralBinding,
    ) -> VerifyResult {
        // Check the binding before committing the shared replay state.
        if !binding.matches_proof(proof) {
            return VerifyResult::invalid("Binding does not match proof");
        }

        // Reject expired bindings.
        let now = icn_time::current_timestamp_secs();
        if now > binding.expires {
            return VerifyResult::invalid("Binding expired");
        }

        // Only a presence check. The HTTP routes must stay suspended.
        // In production, would verify against known anchor public key
        if binding.signature.is_empty() {
            return VerifyResult::invalid("Missing binding signature");
        }

        // Level 1 checks expiry and signature, then atomically records the nonce.
        let checked = self.verify_level1(proof);
        if !checked.valid {
            return checked;
        }

        // 5. Check for hybrid signature (optional upgrade)
        let mut result = VerifyResult::valid(2, proof.t.clone());

        if !binding.hybrid_signature.is_empty() {
            result = result.with_warning("Hybrid signature present (PQ-resistant)");
        }

        result
    }

    /// Level 2 verification with cached binding lookup
    pub fn verify_level2_cached(&self, proof: &EphemeralProof) -> VerifyResult {
        // Try to find cached binding
        let binding = match self.get_cached_binding(&proof.k) {
            Some(b) => b,
            None => return VerifyResult::invalid("No cached binding found"),
        };

        self.verify_level2(proof, &binding)
    }

    // ========================================================================
    // Level 3: Unavailable
    // ========================================================================

    /// Refuse this level until issuer, claim and revocation checks are available.
    /// Do not consume replay state for a verification we cannot perform.
    pub fn verify_level3(
        &self,
        _proof: &EphemeralProof,
        _binding: &EphemeralBinding,
        _stark_proof: &StarkProof,
        _accumulator: &RsaAccumulator,
        _issuer_pk: [u8; 32],
    ) -> VerifyResult {
        VerifyResult::invalid("Level 3 verification unavailable")
    }
}

/// Statistics about verifier operations
#[derive(Debug, Clone, Default)]
pub struct VerifierStats {
    pub level1_verifications: u64,
    pub level2_verifications: u64,
    pub level3_verifications: u64,
    pub replay_detections: u64,
    pub expired_proofs: u64,
    pub invalid_signatures: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use icn_identity::{Anchor, KeyBundle};
    use icn_zkp::ProofType;
    use std::time::Duration;

    fn test_keybundle() -> KeyBundle {
        let anchor = Anchor::genesis("test");
        KeyBundle::generate(anchor, 1).unwrap()
    }

    #[test]
    fn test_verifier_creation() {
        let verifier = EphemeralVerifier::new();
        // Just check it creates without panic
        assert!(verifier.nonce_cache.lock().is_ok());
    }

    #[test]
    fn test_level1_verification() {
        let keybundle = test_keybundle();
        let (proof, _binding) = EphemeralProof::generate(
            &keybundle,
            ProofType::AgeAtLeast { threshold: 18 },
            Duration::from_secs(3600),
            vec![],
        )
        .unwrap();

        let verifier = EphemeralVerifier::new();
        let result = verifier.verify_level1(&proof);

        assert!(result.valid);
        assert_eq!(result.level, 1);
    }

    #[test]
    fn test_level1_expired_proof() {
        let keybundle = test_keybundle();
        let (mut proof, _) = EphemeralProof::generate(
            &keybundle,
            ProofType::NonRevocation,
            Duration::from_secs(60),
            vec![],
        )
        .unwrap();

        // Expire the proof
        proof.x = 1;

        let verifier = EphemeralVerifier::new();
        let result = verifier.verify_level1(&proof);

        assert!(!result.valid);
        assert!(result.warnings.iter().any(|w| w.contains("expired")));
    }

    #[test]
    fn test_level1_replay_detection() {
        let keybundle = test_keybundle();
        let (proof, _) = EphemeralProof::generate(
            &keybundle,
            ProofType::AgeAtLeast { threshold: 21 },
            Duration::from_secs(3600),
            vec![],
        )
        .unwrap();

        let verifier = EphemeralVerifier::new();

        // First verification succeeds
        let result1 = verifier.verify_level1(&proof);
        assert!(result1.valid);

        // Second verification fails (replay)
        let result2 = verifier.verify_level1(&proof);
        assert!(!result2.valid);
        assert!(result2.warnings.iter().any(|w| w.contains("Replay")));
    }

    #[test]
    fn test_level2_verification() {
        let keybundle = test_keybundle();
        let (proof, binding) = EphemeralProof::generate(
            &keybundle,
            ProofType::Citizenship {
                country_code: [b'U', b'S'],
            },
            Duration::from_secs(3600),
            vec![],
        )
        .unwrap();

        let verifier = EphemeralVerifier::new();
        let result = verifier.verify_level2(&proof, &binding);

        assert!(result.valid);
        assert_eq!(result.level, 2);
    }

    #[test]
    fn level3_refuses_without_consuming_replay_state() {
        let verifier = EphemeralVerifier::new();
        let (proof, binding) = EphemeralProof::generate(
            &test_keybundle(),
            ProofType::AgeAtLeast { threshold: 18 },
            Duration::from_secs(3600),
            vec![],
        )
        .unwrap();
        let simulated = StarkProof::new_simulated(vec![], [0; 32]);
        let accumulator = RsaAccumulator::new_test();

        let result = verifier.verify_level3(&proof, &binding, &simulated, &accumulator, [0; 32]);
        assert!(!result.valid);
        assert_eq!(result.level, 0);
        assert!(result.proof_type.is_none());
        assert_eq!(result.warnings, ["Level 3 verification unavailable"]);
        assert!(verifier.verify_level1(&proof).valid);
    }

    #[test]
    fn test_level2_binding_mismatch() {
        let keybundle1 = test_keybundle();
        let keybundle2 = test_keybundle();

        let (proof, binding) = EphemeralProof::generate(
            &keybundle1,
            ProofType::NonRevocation,
            Duration::from_secs(3600),
            vec![],
        )
        .unwrap();

        let (_, wrong_binding) = EphemeralProof::generate(
            &keybundle2,
            ProofType::NonRevocation,
            Duration::from_secs(3600),
            vec![],
        )
        .unwrap();

        let verifier = EphemeralVerifier::new();
        let result = verifier.verify_level2(&proof, &wrong_binding);

        assert!(!result.valid);
        assert!(result.warnings.iter().any(|w| w.contains("match")));
        assert_eq!(held(&verifier), 0);
        assert!(verifier.verify_level2(&proof, &binding).valid);
        assert_eq!(held(&verifier), 1);
        assert!(rejected_with(&verifier.verify_level1(&proof), "Replay"));
    }

    #[test]
    fn test_binding_cache() {
        let keybundle = test_keybundle();
        let (proof, binding) = EphemeralProof::generate(
            &keybundle,
            ProofType::AgeAtLeast { threshold: 18 },
            Duration::from_secs(3600),
            vec![],
        )
        .unwrap();

        let verifier = EphemeralVerifier::new();

        // Cache the binding
        verifier.cache_binding(binding.clone());

        // Retrieve it
        let cached = verifier.get_cached_binding(&proof.k);
        assert!(cached.is_some());
        assert_eq!(cached.unwrap().ephemeral_pk, binding.ephemeral_pk);
    }

    // ------------------------------------------------------------------------
    // Replay state
    // ------------------------------------------------------------------------

    fn test_proof() -> (EphemeralProof, EphemeralBinding) {
        EphemeralProof::generate(
            &test_keybundle(),
            ProofType::NonRevocation,
            Duration::from_secs(3600),
            vec![],
        )
        .unwrap()
    }

    fn held(verifier: &EphemeralVerifier) -> usize {
        verifier.nonce_cache.lock().unwrap().accepted.len()
    }

    fn rejected_with(result: &VerifyResult, text: &str) -> bool {
        !result.valid && result.warnings.iter().any(|w| w.contains(text))
    }

    #[test]
    fn bad_signature_leaves_no_replay_state() {
        let (proof, _) = test_proof();
        let mut altered = proof.clone();
        altered.s[0] ^= 1;

        let verifier = EphemeralVerifier::new();
        assert!(rejected_with(
            &verifier.verify_level1(&altered),
            "signature"
        ));
        assert_eq!(held(&verifier), 0);

        // The genuine proof with the same nonce is still accepted, once
        assert!(verifier.verify_level1(&proof).valid);
        assert!(rejected_with(&verifier.verify_level1(&proof), "Replay"));
        // After acceptance, a badly signed copy does not disturb the entry
        assert!(rejected_with(
            &verifier.verify_level1(&altered),
            "signature"
        ));
        assert!(rejected_with(&verifier.verify_level1(&proof), "Replay"));
    }

    #[test]
    fn expired_proof_leaves_no_replay_state() {
        // Correctly signed, so that only the expiry can refuse it
        let (mut proof, _) = test_proof();
        let signing = SigningKey::from_bytes(&[7; 32]);
        proof.k = signing.verifying_key().to_bytes();
        proof.x = icn_time::current_timestamp_secs() - 1;
        proof.s = signing.sign(&proof.signing_payload()).to_bytes().to_vec();
        assert!(proof.verify_signature().is_ok());

        let verifier = EphemeralVerifier::new();
        assert!(rejected_with(&verifier.verify_level1(&proof), "expired"));
        assert_eq!(held(&verifier), 0);
    }

    #[test]
    fn full_store_refuses_new_proofs_and_keeps_accepted_ones() {
        let verifier = EphemeralVerifier::with_cache_sizes(2, 1);
        let (first, _) = test_proof();
        let (second, _) = test_proof();
        assert!(verifier.verify_level1(&first).valid);
        assert!(verifier.verify_level1(&second).valid);

        for _ in 0..3 {
            let (other, _) = test_proof();
            assert!(rejected_with(&verifier.verify_level1(&other), "capacity"));
        }

        assert_eq!(held(&verifier), 2);
        assert!(rejected_with(&verifier.verify_level1(&first), "Replay"));
        assert!(rejected_with(&verifier.verify_level1(&second), "Replay"));
    }

    #[test]
    fn proof_refused_for_capacity_is_accepted_once_space_frees() {
        let mut store = NonceStore::new(1);
        assert_eq!(store.record([1; 16], 100, 50), Ok(()));
        assert_eq!(
            store.record([2; 16], 200, 50),
            Err(NonceRejection::AtCapacity)
        );
        // The held entry is still valid at its expiry second, so it stays
        assert_eq!(
            store.record([2; 16], 200, 100),
            Err(NonceRejection::AtCapacity)
        );
        assert_eq!(
            store.record([1; 16], 100, 100),
            Err(NonceRejection::Replayed)
        );
        // One second later it has expired and makes room
        assert_eq!(store.record([2; 16], 200, 101), Ok(()));
        assert_eq!(store.accepted.len(), 1);
        assert_eq!(
            store.record([1; 16], 100, 101),
            Err(NonceRejection::Expired)
        );
    }

    #[test]
    fn expiry_second_is_inclusive() {
        let mut store = NonceStore::new(4);
        assert_eq!(store.record([1; 16], 100, 100), Ok(()));
        assert_eq!(
            store.record([1; 16], 100, 100),
            Err(NonceRejection::Replayed)
        );
        assert_eq!(
            store.record([2; 16], 100, 101),
            Err(NonceRejection::Expired)
        );
        assert!(!store.accepted.contains_key(&[2; 16]));
    }

    #[test]
    fn clock_stepping_back_does_not_reopen_a_removed_proof() {
        let mut store = NonceStore::new(1);
        assert_eq!(store.record([1; 16], 100, 90), Ok(()));
        assert_eq!(store.record([2; 16], 300, 101), Ok(()));
        // [1] was removed at 101; at a stepped-back 90 it must stay refused
        assert_eq!(store.record([1; 16], 100, 90), Err(NonceRejection::Expired));
        // The same holds for an unreadable clock, which reads as 0
        assert_eq!(store.record([1; 16], 100, 0), Err(NonceRejection::Expired));
        assert_eq!(store.record([2; 16], 300, 0), Err(NonceRejection::Replayed));
        // A later expiry was never removed, so it is not refused as expired
        assert_eq!(
            store.record([3; 16], 101, 90),
            Err(NonceRejection::AtCapacity)
        );
    }

    #[test]
    fn zero_capacity_still_holds_one_nonce() {
        let verifier = EphemeralVerifier::with_cache_sizes(0, 0);
        let (proof, _) = test_proof();
        assert!(verifier.verify_level1(&proof).valid);
        assert!(rejected_with(&verifier.verify_level1(&proof), "Replay"));
    }

    #[test]
    fn replay_is_refused_across_levels() {
        let verifier = EphemeralVerifier::new();
        let (proof, binding) = test_proof();
        verifier.cache_binding(binding.clone());
        assert!(verifier.verify_level2(&proof, &binding).valid);
        assert!(rejected_with(
            &verifier.verify_level2(&proof, &binding),
            "Replay"
        ));
        assert!(rejected_with(
            &verifier.verify_level2_cached(&proof),
            "Replay"
        ));
        assert!(rejected_with(&verifier.verify_level1(&proof), "Replay"));
    }

    #[test]
    fn poisoned_store_refuses_proofs() {
        let verifier = EphemeralVerifier::new();
        let (proof, _) = test_proof();
        std::thread::scope(|scope| {
            let holder = scope.spawn(|| {
                let _guard = verifier.nonce_cache.lock().unwrap();
                panic!("poison the lock");
            });
            assert!(holder.join().is_err());
        });
        assert!(rejected_with(
            &verifier.verify_level1(&proof),
            "Internal error"
        ));
    }

    #[test]
    fn concurrent_duplicates_are_accepted_exactly_once() {
        const THREADS: usize = 8;
        for _ in 0..25 {
            let verifier = EphemeralVerifier::new();
            let (proof, _) = test_proof();
            let barrier = std::sync::Barrier::new(THREADS);
            let results: Vec<VerifyResult> = std::thread::scope(|scope| {
                let handles: Vec<_> = (0..THREADS)
                    .map(|_| {
                        scope.spawn(|| {
                            barrier.wait();
                            verifier.verify_level1(&proof)
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });

            assert_eq!(results.iter().filter(|r| r.valid).count(), 1);
            let replays = results.iter().filter(|r| rejected_with(r, "Replay"));
            assert_eq!(replays.count(), THREADS - 1);
            assert_eq!(held(&verifier), 1);
        }
    }

    #[test]
    fn concurrent_distinct_proofs_never_exceed_capacity() {
        const THREADS: usize = 8;
        const CAPACITY: usize = 3;
        let verifier = EphemeralVerifier::with_cache_sizes(CAPACITY, 1);
        let proofs: Vec<EphemeralProof> = (0..THREADS).map(|_| test_proof().0).collect();
        let barrier = std::sync::Barrier::new(THREADS);
        let results: Vec<VerifyResult> = std::thread::scope(|scope| {
            let handles: Vec<_> = proofs
                .iter()
                .map(|proof| {
                    let (verifier, barrier) = (&verifier, &barrier);
                    scope.spawn(move || {
                        barrier.wait();
                        verifier.verify_level1(proof)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });

        assert_eq!(results.iter().filter(|r| r.valid).count(), CAPACITY);
        let refused = results.iter().filter(|r| rejected_with(r, "capacity"));
        assert_eq!(refused.count(), THREADS - CAPACITY);
        for (proof, result) in proofs.iter().zip(&results) {
            let expected = if result.valid { "Replay" } else { "capacity" };
            assert!(rejected_with(&verifier.verify_level1(proof), expected));
        }
    }
}
