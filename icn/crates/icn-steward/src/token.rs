//! Enrollment Token - a steward's signed statement that a person enrolled
//!
//! The steward signs the token with the ordinary Ed25519 key behind its DID.
//! The token is not anonymous: it names the steward and the time, and the
//! steward can link it to the enrollment it came from.

use anyhow::{bail, Context, Result};
use icn_identity::{Did, KeyPair};
use serde::{Deserialize, Serialize};
use sha3::{Digest, Sha3_256};

const SIGNING_DOMAIN: &[u8] = b"icn-enrollment-token-v2";

/// Enrollment token for SDIS enrollment
///
/// States that `issuing_steward` checked the person behind `vui_commitment` and
/// found no earlier enrollment. Anyone can verify it from the steward's DID.
/// Whether that steward may be trusted is for the verifier to decide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentToken {
    /// Unique random token identifier
    pub token_id: [u8; 32],

    /// Ed25519 signature by the issuing steward over [`Self::signing_message`]
    pub signature: Vec<u8>,

    /// DID of the issuing steward (public knowledge)
    pub issuing_steward: Did,

    /// Unix timestamp when token was issued
    pub issued_at: u64,

    /// Unix timestamp when token expires
    pub expires_at: u64,

    /// Commitment to the VUI this token is for (see [`Self::commit_to_vui`])
    pub vui_commitment: [u8; 32],

    /// Token version; 2 is the first version with a real signature
    pub version: u8,
}

impl EnrollmentToken {
    /// Token version
    pub const VERSION: u8 = 2;

    /// Default validity period (7 days)
    pub const DEFAULT_VALIDITY_SECS: u64 = 7 * 24 * 60 * 60;

    /// How far a steward's clock may run ahead of the verifier's
    pub const MAX_CLOCK_SKEW_SECS: u64 = 300;

    /// Commitment to a VUI that a token carries instead of the VUI itself
    pub fn commit_to_vui(vui: &[u8; 32]) -> [u8; 32] {
        let mut hasher = Sha3_256::new();
        hasher.update(b"icn-enrollment-token-vui-v1");
        hasher.update(vui);
        hasher.finalize().into()
    }

    /// Issue a token signed by `steward`
    pub fn issue(steward: &KeyPair, vui: &[u8; 32], now: u64, validity_secs: u64) -> Self {
        let mut token_id = [0u8; 32];
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut token_id);

        let mut token = Self {
            token_id,
            signature: Vec::new(),
            issuing_steward: steward.did().clone(),
            issued_at: now,
            expires_at: now.saturating_add(validity_secs),
            vui_commitment: Self::commit_to_vui(vui),
            version: Self::VERSION,
        };
        token.signature = steward.sign(&token.signing_message()).to_bytes().to_vec();
        token
    }

    /// Check version, validity period and signature at time `now`
    pub fn verify(&self, now: u64) -> Result<()> {
        if self.version != Self::VERSION {
            bail!("Unsupported enrollment token version {}", self.version);
        }
        if self.issued_at > now.saturating_add(Self::MAX_CLOCK_SKEW_SECS) {
            bail!("Enrollment token is not valid yet");
        }
        if now > self.expires_at {
            bail!("Enrollment token has expired");
        }

        let signature = ed25519_dalek::Signature::from_slice(&self.signature)
            .context("Malformed enrollment token signature")?;
        self.issuing_steward
            .to_verifying_key()
            .context("Issuing steward DID holds no public key")?
            .verify_strict(&self.signing_message(), &signature)
            .context("Enrollment token signature is invalid")
    }

    /// Get token ID as hex string
    pub fn token_id_hex(&self) -> String {
        hex::encode(self.token_id)
    }

    /// The message that the steward signs: every field except the signature
    ///
    /// The steward DID is the only variable-length field and comes last.
    pub fn signing_message(&self) -> Vec<u8> {
        let mut msg = Vec::new();
        msg.extend_from_slice(SIGNING_DOMAIN);
        msg.push(self.version);
        msg.extend_from_slice(&self.token_id);
        msg.extend_from_slice(&self.vui_commitment);
        msg.extend_from_slice(&self.issued_at.to_le_bytes());
        msg.extend_from_slice(&self.expires_at.to_le_bytes());
        msg.extend_from_slice(self.issuing_steward.as_str().as_bytes());
        msg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn token() -> EnrollmentToken {
        let steward = KeyPair::generate().unwrap();
        EnrollmentToken::issue(&steward, &[42; 32], NOW, 3600)
    }

    #[test]
    fn issued_token_verifies_until_it_expires() {
        let token = token();
        assert!(token.verify(NOW).is_ok());
        assert!(token.verify(NOW + 3600).is_ok());
        assert!(token.verify(NOW + 3601).is_err());
    }

    /// A verifier whose clock reads 0 must not treat every token as valid.
    #[test]
    fn token_from_the_future_is_refused() {
        let token = token();
        assert!(token
            .verify(NOW - EnrollmentToken::MAX_CLOCK_SKEW_SECS)
            .is_ok());
        assert!(token
            .verify(NOW - EnrollmentToken::MAX_CLOCK_SKEW_SECS - 1)
            .is_err());
        assert!(token.verify(0).is_err());
    }

    #[test]
    fn changing_any_field_breaks_the_signature() {
        let changes: [fn(&mut EnrollmentToken); 7] = [
            |t| t.token_id[0] ^= 1,
            |t| t.signature[0] ^= 1,
            |t| t.signature = vec![1, 2, 3, 4],
            |t| t.issuing_steward = KeyPair::generate().unwrap().did().clone(),
            |t| t.issued_at -= 1,
            |t| t.expires_at += 1,
            |t| t.vui_commitment[0] ^= 1,
        ];
        for (i, change) in changes.iter().enumerate() {
            let mut token = token();
            change(&mut token);
            assert!(token.verify(NOW).is_err(), "change {i}");
        }

        let mut old = token();
        old.version = 1;
        assert!(old.verify(NOW).is_err());
    }

    #[test]
    fn token_survives_serialization() {
        let token = token();
        let json = serde_json::to_string(&token).unwrap();
        let back: EnrollmentToken = serde_json::from_str(&json).unwrap();
        assert_eq!(back, token);
        assert!(back.verify(NOW).is_ok());
    }
}
