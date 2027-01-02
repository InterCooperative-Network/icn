//! Secret sharing primitives for SDIS
//!
//! Splitting a secret into shares and committing to them. These shares only
//! rebuild the secret itself. To compute a VUI without rebuilding anything, see
//! [`crate::shared_key_prf`].

use sha3::Sha3_256;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{CryptoError, Result};

/// A share of the enrollment pepper
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct PepperShare {
    /// Share index (1-indexed, for Lagrange interpolation)
    #[zeroize(skip)]
    pub index: u8,
    /// The share value (32 bytes)
    pub value: [u8; 32],
}

impl PepperShare {
    /// Create a new pepper share
    pub fn new(index: u8, value: [u8; 32]) -> Self {
        Self { index, value }
    }

    /// Create from bytes
    pub fn from_bytes(index: u8, bytes: &[u8]) -> Result<Self> {
        if bytes.len() != 32 {
            return Err(CryptoError::InvalidKey(format!(
                "Pepper share must be 32 bytes, got {}",
                bytes.len()
            )));
        }
        let mut value = [0u8; 32];
        value.copy_from_slice(bytes);
        Ok(Self { index, value })
    }
}

/// Simple secret sharing for pepper distribution
///
/// This implements additive secret sharing where:
/// - n-1 shares are random
/// - The nth share is pepper XOR (share_1 XOR share_2 XOR ... XOR share_{n-1})
///
/// For a more robust t-of-n scheme, use Shamir's Secret Sharing
/// (available via the vsss-rs crate when the threshold feature is enabled).
pub struct AdditiveSecretSharing;

impl AdditiveSecretSharing {
    /// Split a secret into n additive shares
    ///
    /// ALL shares are required to reconstruct (n-of-n scheme).
    /// For t-of-n, use Shamir's Secret Sharing.
    pub fn split(secret: &[u8; 32], n: u8) -> Result<Vec<PepperShare>> {
        if n < 2 {
            return Err(CryptoError::InvalidKey(
                "At least 2 shares are required".to_string(),
            ));
        }

        let mut shares = Vec::with_capacity(n as usize);
        let mut xor_sum = *secret;

        // Generate n-1 random shares
        for i in 1..n {
            let mut share_value = [0u8; 32];
            rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut share_value);

            // XOR into running sum
            for (j, byte) in share_value.iter().enumerate() {
                xor_sum[j] ^= byte;
            }

            shares.push(PepperShare::new(i, share_value));
        }

        // The nth share is what's needed to get back to the secret
        shares.push(PepperShare::new(n, xor_sum));

        Ok(shares)
    }

    /// Reconstruct a secret from all shares
    ///
    /// ALL shares must be provided (n-of-n).
    pub fn reconstruct(shares: &[PepperShare]) -> Result<[u8; 32]> {
        if shares.is_empty() {
            return Err(CryptoError::InvalidKey(
                "At least one share is required".to_string(),
            ));
        }

        let mut secret = [0u8; 32];
        for share in shares {
            for (i, byte) in share.value.iter().enumerate() {
                secret[i] ^= byte;
            }
        }

        Ok(secret)
    }
}

/// Commitment to a pepper share (for verification)
///
/// Lets a share be checked later without revealing it now.
#[derive(Clone)]
pub struct ShareCommitment {
    /// Hash of the pepper share
    pub commitment: [u8; 32],
    /// Share index
    pub index: u8,
}

impl ShareCommitment {
    /// Create a commitment to a pepper share
    pub fn commit(share: &PepperShare) -> Self {
        use sha3::Digest;
        let mut hasher = Sha3_256::new();
        hasher.update([share.index]);
        hasher.update(share.value);
        let result = hasher.finalize();

        let mut commitment = [0u8; 32];
        commitment.copy_from_slice(&result);

        Self {
            commitment,
            index: share.index,
        }
    }

    /// Verify a share against this commitment
    pub fn verify(&self, share: &PepperShare) -> bool {
        if share.index != self.index {
            return false;
        }

        use sha3::Digest;
        let mut hasher = Sha3_256::new();
        hasher.update([share.index]);
        hasher.update(share.value);
        let result = hasher.finalize();

        result[..] == self.commitment
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_additive_secret_sharing() {
        let secret = [42u8; 32];

        // Split into 3 shares
        let shares = AdditiveSecretSharing::split(&secret, 3).unwrap();
        assert_eq!(shares.len(), 3);

        // All shares are required to reconstruct
        let reconstructed = AdditiveSecretSharing::reconstruct(&shares).unwrap();
        assert_eq!(reconstructed, secret);
    }

    #[test]
    fn test_additive_sharing_partial_fails() {
        let secret = [42u8; 32];

        let shares = AdditiveSecretSharing::split(&secret, 3).unwrap();

        // Missing shares gives wrong result
        let partial = AdditiveSecretSharing::reconstruct(&shares[0..2]).unwrap();
        assert_ne!(partial, secret);
    }

    #[test]
    fn test_additive_sharing_randomness() {
        let secret = [42u8; 32];

        // Two splits should give different shares
        let shares1 = AdditiveSecretSharing::split(&secret, 3).unwrap();
        let shares2 = AdditiveSecretSharing::split(&secret, 3).unwrap();

        // At least one share should be different
        let different = shares1
            .iter()
            .zip(shares2.iter())
            .any(|(a, b)| a.value != b.value);
        assert!(different);

        // But both should reconstruct to the same secret
        let r1 = AdditiveSecretSharing::reconstruct(&shares1).unwrap();
        let r2 = AdditiveSecretSharing::reconstruct(&shares2).unwrap();
        assert_eq!(r1, secret);
        assert_eq!(r2, secret);
    }

    #[test]
    fn test_share_commitment() {
        let share = PepperShare::new(1, [42u8; 32]);
        let commitment = ShareCommitment::commit(&share);

        // Verify correct share
        assert!(commitment.verify(&share));

        // Wrong value fails
        let wrong_share = PepperShare::new(1, [43u8; 32]);
        assert!(!commitment.verify(&wrong_share));

        // Wrong index fails
        let wrong_index = PepperShare::new(2, [42u8; 32]);
        assert!(!commitment.verify(&wrong_index));
    }
}
