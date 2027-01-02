//! Enrollment Service - End-to-end enrollment orchestration
//!
//! This module provides the high-level enrollment service that coordinates:
//! 1. Proof-of-personhood verification
//! 2. Multi-steward ceremony coordination
//! 3. VUI computation via a threshold PRF with shared keys
//! 4. Uniqueness verification against registry
//! 5. Issuance of a token signed by the steward
//!
//! # Protocol Overview
//!
//! ```text
//! User                     Steward Network
//! ────                     ───────────────
//!   │                            │
//!   │─── EnrollmentRequest ─────>│  (VUI commitment, pathway proof)
//!   │                            │
//!   │<── CeremonyStarted ────────│  (ceremony_id, participating stewards)
//!   │                            │
//!   │                      ┌─────┴─────┐
//!   │                      │  Stewards │
//!   │                      │  compute  │
//!   │                      │  PRF      │
//!   │                      │  partials │
//!   │                      └─────┬─────┘
//!   │                            │
//!   │<── StewardAnswers ─────────│  (encrypted answers from t stewards)
//!   │                            │
//!   │                      ┌─────┴─────┐
//!   │                      │  Check    │
//!   │                      │  VUI      │
//!   │                      │  unique   │
//!   │                      └─────┬─────┘
//!   │                            │
//!   │<── EnrollmentToken ────────│  (if VUI is unique)
//!   │                            │
//!   └────────────────────────────┘
//! ```

use anyhow::{bail, Result};
use icn_crypto_pq::{combine_answers, CombinedPrf, Committee, StewardAnswer, StewardKeys};
use icn_identity::{Did, KeyPair};
use serde::{Deserialize, Serialize};
use sha3::{Digest, Sha3_256};
use std::collections::HashMap;
use std::time::Duration;

use crate::ceremony::enrollment::{
    EnrollmentCeremony, EnrollmentPhase, EnrollmentResult, ShareContribution,
};
use crate::ceremony::CeremonyId;
use crate::token::EnrollmentToken;
use crate::vui_registry::{LocalCheckResult, VuiRegistry};

/// Configuration for the enrollment service
#[derive(Debug, Clone)]
pub struct EnrollmentConfig {
    /// Threshold of stewards required (t in t-of-n)
    pub threshold: u32,
    /// Total number of stewards (n in t-of-n)
    pub total_stewards: u32,
    /// Maximum time for ceremony completion
    pub ceremony_timeout: Duration,
    /// Token validity period
    pub token_validity: Duration,
}

impl EnrollmentConfig {
    /// The t-of-n committee this configuration describes
    pub fn committee(&self) -> Result<Committee> {
        let (Ok(threshold), Ok(stewards)) = (
            u8::try_from(self.threshold),
            u8::try_from(self.total_stewards),
        ) else {
            bail!("Steward committee is too large");
        };
        Ok(Committee::new(threshold, stewards)?)
    }
}

impl Default for EnrollmentConfig {
    fn default() -> Self {
        Self {
            threshold: 3,
            total_stewards: 5,
            ceremony_timeout: Duration::from_secs(3600), // 1 hour
            token_validity: Duration::from_secs(7 * 24 * 3600), // 7 days
        }
    }
}

/// Request to start an enrollment
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnrollmentRequest {
    /// VUI commitment: H(id_data_hash || salt)
    pub vui_commitment: [u8; 32],
    /// Pathway proof hash (proof-of-personhood type)
    pub pathway_hash: [u8; 8],
    /// Salt for VUI commitment (revealed after ceremony)
    pub commitment_salt: [u8; 16],
    /// Optional: specific stewards to request
    pub preferred_stewards: Vec<Did>,
}

impl EnrollmentRequest {
    /// Create a new enrollment request
    pub fn new(id_data_hash: &[u8; 32], pathway_hash: [u8; 8]) -> Self {
        let mut commitment_salt = [0u8; 16];
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut commitment_salt);

        let vui_commitment = Self::compute_commitment(id_data_hash, &commitment_salt);

        Self {
            vui_commitment,
            pathway_hash,
            commitment_salt,
            preferred_stewards: Vec::new(),
        }
    }

    /// Compute VUI commitment from id_data_hash and salt
    fn compute_commitment(id_data_hash: &[u8; 32], salt: &[u8; 16]) -> [u8; 32] {
        let mut hasher = Sha3_256::new();
        hasher.update(b"icn-vui-commitment-v1");
        hasher.update(id_data_hash);
        hasher.update(salt);
        let result = hasher.finalize();

        let mut commitment = [0u8; 32];
        commitment.copy_from_slice(&result);
        commitment
    }

    /// Verify commitment matches revealed data
    pub fn verify_commitment(&self, id_data_hash: &[u8; 32]) -> bool {
        let expected = Self::compute_commitment(id_data_hash, &self.commitment_salt);
        expected == self.vui_commitment
    }
}

/// Response when ceremony is started
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CeremonyStartResponse {
    /// Ceremony identifier
    pub ceremony_id: CeremonyId,
    /// Participating stewards
    pub stewards: Vec<Did>,
    /// Expected completion time
    pub expected_completion: u64,
}

/// PRF answer from a steward (encrypted to user)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedStewardAnswer {
    /// Steward who computed this answer
    pub steward_did: Did,
    /// Steward number for combination
    pub steward_index: u8,
    /// Encrypted answer (encrypted to user's public key)
    pub encrypted_answer: Vec<u8>,
    /// Commitment to the steward's keys, for verification
    pub commitment: [u8; 32],
    /// Signature over the answer
    pub signature: Vec<u8>,
}

/// Enrollment service state
pub struct EnrollmentService {
    /// Configuration
    config: EnrollmentConfig,
    /// This steward's DID
    steward_did: Did,
    /// This steward's shared PRF keys
    steward_keys: Option<StewardKeys>,
    /// This steward's signing key, for enrollment tokens
    signing_key: Option<KeyPair>,
    /// Active ceremonies
    ceremonies: HashMap<CeremonyId, EnrollmentCeremony>,
    /// VUI registry for uniqueness checking
    vui_registry: VuiRegistry,
    /// Issued tokens (for revocation tracking)
    issued_tokens: HashMap<[u8; 32], EnrollmentToken>,
}

impl EnrollmentService {
    /// Create a new enrollment service
    pub fn new(steward_did: Did, config: EnrollmentConfig) -> Self {
        Self {
            config,
            steward_did,
            steward_keys: None,
            signing_key: None,
            ceremonies: HashMap::new(),
            vui_registry: VuiRegistry::with_defaults(),
            issued_tokens: HashMap::new(),
        }
    }

    /// Install this steward's shared PRF keys
    ///
    /// Refuses keys made for a different committee than the configured one.
    pub fn set_steward_keys(&mut self, keys: StewardKeys) -> Result<()> {
        if keys.committee() != self.config.committee()? {
            bail!("Shared keys belong to a different steward committee");
        }
        self.steward_keys = Some(keys);
        Ok(())
    }

    /// Install the key that signs enrollment tokens
    ///
    /// Refuses a key that does not belong to this steward's DID.
    pub fn set_signing_key(&mut self, key: KeyPair) -> Result<()> {
        if key.did() != &self.steward_did {
            bail!("Signing key does not belong to this steward");
        }
        self.signing_key = Some(key);
        Ok(())
    }

    /// Public commitment to this steward's shared keys
    pub fn key_commitment(&self) -> Option<[u8; 32]> {
        self.steward_keys.as_ref().map(StewardKeys::commitment)
    }

    /// Get this steward's DID
    pub fn steward_did(&self) -> &Did {
        &self.steward_did
    }

    /// Start a new enrollment ceremony (coordinator role)
    pub fn start_ceremony(&mut self, request: &EnrollmentRequest) -> Result<CeremonyStartResponse> {
        self.config.committee()?;

        let now = icn_time::current_timestamp_secs();

        // Generate ceremony ID
        let ceremony_id = EnrollmentCeremony::generate_ceremony_id(&request.vui_commitment, now);

        // Check for duplicate
        if self.ceremonies.contains_key(&ceremony_id) {
            bail!("Ceremony already exists for this commitment");
        }

        // Create ceremony
        let ceremony = EnrollmentCeremony::new(
            ceremony_id,
            self.steward_did.clone(),
            request.vui_commitment,
            request.pathway_hash,
            self.config.threshold,
        );

        let expected_completion = now + self.config.ceremony_timeout.as_secs();

        self.ceremonies.insert(ceremony_id, ceremony);

        Ok(CeremonyStartResponse {
            ceremony_id,
            stewards: vec![self.steward_did.clone()], // Will be populated via gossip
            expected_completion,
        })
    }

    /// Compute this steward's PRF answer for a ceremony (participant role)
    pub fn compute_answer(
        &self,
        ceremony_id: &CeremonyId,
        id_data_hash: &[u8; 32],
    ) -> Result<StewardAnswer> {
        let keys = self
            .steward_keys
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Shared keys not initialized"))?;

        // Verify ceremony exists and is in correct phase
        let ceremony = self
            .ceremonies
            .get(ceremony_id)
            .ok_or_else(|| anyhow::anyhow!("Ceremony not found"))?;

        if ceremony.state.is_expired() {
            bail!("Ceremony has expired");
        }

        Ok(keys.answer(id_data_hash))
    }

    /// Add a share contribution to a ceremony
    pub fn add_contribution(
        &mut self,
        ceremony_id: &CeremonyId,
        contribution: ShareContribution,
    ) -> Result<()> {
        let ceremony = self
            .ceremonies
            .get_mut(ceremony_id)
            .ok_or_else(|| anyhow::anyhow!("Ceremony not found"))?;

        ceremony.add_share_contribution(contribution)?;
        Ok(())
    }

    /// Complete VUI computation phase
    ///
    /// Check [`CombinedPrf::cross_checked`] to learn whether one dishonest
    /// steward could have changed the result.
    pub fn complete_vui_computation(
        &mut self,
        ceremony_id: &CeremonyId,
        answers: &[StewardAnswer],
    ) -> Result<CombinedPrf> {
        // Combine answers to compute VUI (refuses fewer than `threshold` stewards)
        let vui = combine_answers(self.config.committee()?, answers)?;

        // Update ceremony state
        let ceremony = self
            .ceremonies
            .get_mut(ceremony_id)
            .ok_or_else(|| anyhow::anyhow!("Ceremony not found"))?;

        ceremony.begin_vui_computation()?;
        ceremony.set_vui_hash(vui.value)?;

        Ok(vui)
    }

    /// Check if VUI is unique and proceed to token issuance
    pub fn verify_uniqueness(&mut self, ceremony_id: &CeremonyId) -> Result<bool> {
        let ceremony = self
            .ceremonies
            .get_mut(ceremony_id)
            .ok_or_else(|| anyhow::anyhow!("Ceremony not found"))?;

        let vui_hash = ceremony
            .vui_hash
            .ok_or_else(|| anyhow::anyhow!("VUI not computed"))?;

        // Check against registry
        match self.vui_registry.check_local(&vui_hash) {
            LocalCheckResult::Registered(_) => {
                // VUI exists - enrollment rejected
                ceremony.fail("VUI already exists - duplicate enrollment attempt".to_string());
                return Ok(false);
            }
            LocalCheckResult::PossiblyRegistered => {
                // Another steward may have registered this person: VUIs learned by
                // sync are only in the Bloom filter. Rare false positives are
                // refused too, until stewards can ask each other.
                bail!("VUI may already be registered with another steward");
            }
            LocalCheckResult::NotRegistered => {
                // Definitely unique
            }
        }

        // VUI is unique - proceed
        ceremony.confirm_uniqueness()?;
        Ok(true)
    }

    /// Register the VUI and issue the signed enrollment token
    pub fn issue_token(&mut self, ceremony_id: &CeremonyId) -> Result<EnrollmentResult> {
        let signing_key = self
            .signing_key
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Steward signing key not initialized"))?;
        let ceremony = self
            .ceremonies
            .get_mut(ceremony_id)
            .ok_or_else(|| anyhow::anyhow!("Ceremony not found"))?;

        if ceremony.state.is_expired() {
            bail!("Ceremony has expired");
        }
        if ceremony.phase != EnrollmentPhase::IssuingToken {
            bail!("Uniqueness has not been confirmed for this ceremony");
        }
        let vui = ceremony
            .vui_hash
            .ok_or_else(|| anyhow::anyhow!("VUI not computed"))?;

        // Register first. Another ceremony for the same person may have finished
        // since uniqueness was confirmed, and only one of them may get a token.
        if let Err(e) = self.vui_registry.register(
            vui,
            self.steward_did.clone(), // registered_by (coordinator in this case)
            self.steward_did.clone(), // witnessing_steward
        ) {
            ceremony.fail(format!("VUI registration refused: {e}"));
            bail!("VUI registration refused: {e}");
        }

        let token = EnrollmentToken::issue(
            signing_key,
            &vui,
            icn_time::current_timestamp_secs(),
            self.config.token_validity.as_secs(),
        );
        let result = ceremony.complete(token.clone())?;
        self.issued_tokens.insert(token.token_id, token);
        Ok(result)
    }

    /// Get ceremony status
    pub fn get_ceremony(&self, ceremony_id: &CeremonyId) -> Option<&EnrollmentCeremony> {
        self.ceremonies.get(ceremony_id)
    }

    /// Get enrollment statistics
    pub fn stats(&self) -> EnrollmentStats {
        EnrollmentStats {
            active_ceremonies: self.ceremonies.len(),
            registered_vuis: self.vui_registry.len(),
            issued_tokens: self.issued_tokens.len(),
        }
    }

    /// Cleanup expired ceremonies
    pub fn cleanup_expired(&mut self) -> usize {
        let before = self.ceremonies.len();
        self.ceremonies.retain(|_, c| !c.state.is_expired());
        before - self.ceremonies.len()
    }
}

/// Enrollment service statistics
#[derive(Debug, Clone)]
pub struct EnrollmentStats {
    /// Number of active ceremonies
    pub active_ceremonies: usize,
    /// Number of registered VUIs
    pub registered_vuis: usize,
    /// Number of issued tokens
    pub issued_tokens: usize,
}

/// Client-side enrollment helper
pub struct EnrollmentClient {
    /// User's identity data hash
    id_data_hash: [u8; 32],
    /// Active enrollment request
    request: Option<EnrollmentRequest>,
    /// Collected steward answers
    answers: Vec<StewardAnswer>,
    /// Computed VUI
    vui: Option<[u8; 32]>,
}

impl EnrollmentClient {
    /// Create a new enrollment client
    pub fn new(id_data_hash: [u8; 32]) -> Self {
        Self {
            id_data_hash,
            request: None,
            answers: Vec::new(),
            vui: None,
        }
    }

    /// Create enrollment request
    pub fn create_request(&mut self, pathway_hash: [u8; 8]) -> &EnrollmentRequest {
        let request = EnrollmentRequest::new(&self.id_data_hash, pathway_hash);
        self.request = Some(request);
        // SAFETY: We just set self.request to Some above
        #[allow(clippy::unwrap_used)]
        self.request.as_ref().unwrap()
    }

    /// Add a steward's answer
    pub fn add_answer(&mut self, answer: StewardAnswer) {
        self.answers.push(answer);
    }

    /// Check if we have enough answers
    pub fn has_enough_answers(&self, threshold: usize) -> bool {
        self.answers.len() >= threshold
    }

    /// Compute VUI from the collected answers
    pub fn compute_vui(&mut self, committee: Committee) -> Result<CombinedPrf> {
        let vui = combine_answers(committee, &self.answers)?;
        self.vui = Some(vui.value);
        Ok(vui)
    }

    /// Get computed VUI
    pub fn vui(&self) -> Option<[u8; 32]> {
        self.vui
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use icn_crypto_pq::SharedKey;

    fn deal(committee: Committee) -> Vec<StewardKeys> {
        let keys: Vec<_> = committee
            .key_ids()
            .map(|id| (id, SharedKey::generate()))
            .collect();
        (1..=committee.stewards())
            .map(|s| {
                let own = keys.iter().filter(|(id, _)| id.is_held_by(s)).cloned();
                StewardKeys::new(committee, s, own).unwrap()
            })
            .collect()
    }

    /// A 3-of-5 coordinator (steward 1) and the keys of all five stewards
    fn setup() -> (EnrollmentService, Vec<StewardKeys>) {
        let steward = KeyPair::generate().unwrap();
        let config = EnrollmentConfig::default();
        let keys = deal(config.committee().unwrap());
        let mut service = EnrollmentService::new(steward.did().clone(), config);
        service.set_steward_keys(keys[0].clone()).unwrap();
        service.set_signing_key(steward).unwrap();
        (service, keys)
    }

    /// Run a ceremony for `person` up to the uniqueness check
    fn compute(
        service: &mut EnrollmentService,
        keys: &[StewardKeys],
        person: [u8; 32],
        pathway: u8,
    ) -> CeremonyId {
        let request = EnrollmentRequest::new(&person, [pathway; 8]);
        let id = service.start_ceremony(&request).unwrap().ceremony_id;
        for k in keys {
            let contribution = ShareContribution {
                steward_did: KeyPair::generate().unwrap().did().clone(),
                encrypted_share: vec![1],
                share_commitment: k.commitment(),
                signature: vec![],
            };
            service.add_contribution(&id, contribution).unwrap();
        }
        let answers: Vec<_> = keys.iter().map(|k| k.answer(&person)).collect();
        service.complete_vui_computation(&id, &answers).unwrap();
        id
    }

    #[test]
    fn test_enrollment_request_creation() {
        let id_data_hash = [42u8; 32];
        let request = EnrollmentRequest::new(&id_data_hash, [1u8; 8]);

        assert!(request.verify_commitment(&id_data_hash));
        assert!(!request.verify_commitment(&[0u8; 32])); // Wrong data fails
    }

    #[test]
    fn test_enrollment_service_creation() {
        let (service, _) = setup();
        let stats = service.stats();
        assert_eq!(stats.active_ceremonies, 0);
        assert_eq!(stats.registered_vuis, 0);
        assert!(service.key_commitment().is_some());
    }

    #[test]
    fn test_compute_answer() {
        let (mut service, keys) = setup();
        let person = [42u8; 32];
        let id = service
            .start_ceremony(&EnrollmentRequest::new(&person, [1u8; 8]))
            .unwrap()
            .ceremony_id;
        assert_eq!(
            service.compute_answer(&id, &person).unwrap(),
            keys[0].answer(&person)
        );
    }

    #[test]
    fn test_full_enrollment_flow() {
        let (mut service, keys) = setup();
        let person = [42u8; 32];

        let id = compute(&mut service, &keys[..3], person, 1);
        assert!(service.verify_uniqueness(&id).unwrap());
        let result = service.issue_token(&id).unwrap();

        // The token is verifiable and names this person's VUI
        let now = icn_time::current_timestamp_secs();
        result.token.verify(now).unwrap();
        assert_eq!(&result.token.issuing_steward, service.steward_did());
        assert_eq!(
            result.token.vui_commitment,
            EnrollmentToken::commit_to_vui(&result.vui_hash)
        );
        assert_eq!(service.stats().registered_vuis, 1);
        assert_eq!(service.stats().issued_tokens, 1);

        // A finished ceremony gives no second token
        assert!(service.issue_token(&id).is_err());

        // The same person is recognised through a completely different majority
        let again = compute(&mut service, &keys[2..], person, 2);
        assert!(!service.verify_uniqueness(&again).unwrap());
        assert!(service.issue_token(&again).is_err());

        // Someone else can enroll
        let other = compute(&mut service, &keys[1..4], [43u8; 32], 1);
        assert!(service.verify_uniqueness(&other).unwrap());
        assert!(service.issue_token(&other).is_ok());
        assert_eq!(service.stats().registered_vuis, 2);
    }

    /// Two ceremonies for one person can both pass the uniqueness check while
    /// neither is registered. Only the first may get a token.
    #[test]
    fn test_parallel_ceremonies_for_one_person_give_one_token() {
        let (mut service, keys) = setup();
        let a = compute(&mut service, &keys[..3], [42u8; 32], 1);
        let b = compute(&mut service, &keys[..3], [42u8; 32], 2);
        assert!(service.verify_uniqueness(&a).unwrap());
        assert!(service.verify_uniqueness(&b).unwrap());

        assert!(service.issue_token(&a).is_ok());
        assert!(service.issue_token(&b).is_err());
        assert_eq!(service.stats().issued_tokens, 1);
    }

    /// A person registered with another steward, known here only through sync,
    /// must not pass as new.
    #[test]
    fn test_person_known_only_through_sync_is_refused() {
        let (mut service, keys) = setup();
        let id = compute(&mut service, &keys[..3], [42u8; 32], 1);
        let vui = service.get_ceremony(&id).unwrap().vui_hash.unwrap();
        service.vui_registry.apply_sync_batch(&[vui]);

        assert!(service.verify_uniqueness(&id).is_err());
        assert!(service.issue_token(&id).is_err());
    }

    #[test]
    fn test_token_needs_uniqueness_check_and_signing_key() {
        let (mut service, keys) = setup();
        let id = compute(&mut service, &keys[..3], [42u8; 32], 1);
        assert!(service.issue_token(&id).is_err());

        assert!(service.verify_uniqueness(&id).unwrap());
        let key = service.signing_key.take().unwrap();
        assert!(service.issue_token(&id).is_err());
        assert_eq!(service.stats().registered_vuis, 0);

        service.set_signing_key(key).unwrap();
        assert!(service.issue_token(&id).is_ok());
    }

    #[test]
    fn test_foreign_keys_are_refused() {
        let (mut service, _) = setup();
        assert!(service
            .set_signing_key(KeyPair::generate().unwrap())
            .is_err());
        let other = deal(Committee::new(2, 3).unwrap());
        assert!(service.set_steward_keys(other[0].clone()).is_err());
    }

    #[test]
    fn test_invalid_committee_is_refused() {
        for (threshold, total_stewards) in [(0, 5), (6, 5), (3, 13), (3, 300)] {
            let config = EnrollmentConfig {
                threshold,
                total_stewards,
                ..Default::default()
            };
            let did = KeyPair::generate().unwrap().did().clone();
            let mut service = EnrollmentService::new(did, config);
            let request = EnrollmentRequest::new(&[42u8; 32], [1u8; 8]);
            assert!(service.start_ceremony(&request).is_err());
        }
    }
}
