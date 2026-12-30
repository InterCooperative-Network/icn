//! Canonical commitment to the bounded R-136 Alpha resource action.
//!
//! This module intentionally supports exactly one payload shape: a direct
//! treasury spend. It does not use JSON canonicalization and it does not make
//! other proposal payloads part of the Subject-process rail.
//! Commitment ids use BLAKE3 through [`CanonicalHasher`].

use icn_kernel_api::canonical::{CanonicalHasher, DomainTag};
use thiserror::Error;

use crate::{ProposalPayload, TreasuryProposalOperation};

/// Domain separation for the proposal-level direct-spend commitment.
pub const SEMANTIC_PROPOSAL_COMMITMENT_TAG: DomainTag =
    DomainTag::new(b"icn:gov:semantic-proposal:treasury-spend:v1");

/// Domain separation for the one ordered effect emitted by the direct spend.
pub const SEMANTIC_EFFECT_COMMITMENT_TAG: DomainTag =
    DomainTag::new(b"icn:gov:semantic-effect:treasury-spend:v1");

const DIRECT_SPEND_VERSION: u64 = 1;
const DIRECT_SPEND_SHAPE: [u8; 1] = [1];
const NO_BUDGET: [u8; 1] = [0];

/// A proposal payload is outside the one bounded Alpha commitment profile.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SemanticProposalCommitmentError {
    /// Only a direct treasury spend is in scope for this protocol version.
    #[error("proposal payload is not the bounded Treasury Spend Alpha shape")]
    UnsupportedPayload,
    /// A typed DID failed to yield the raw principal bytes the commitment uses.
    #[error("{field} DID does not decode to principal bytes: {reason}")]
    InvalidPrincipal {
        /// Field whose identity could not be committed.
        field: &'static str,
        /// Decoder refusal, retained for diagnosis.
        reason: String,
    },
}

/// Canonical proposal and ordered-effect commitments for one direct spend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticProposalCommitmentV1 {
    proposal_hash: [u8; 32],
    ordered_effect_hashes: Vec<[u8; 32]>,
}

impl SemanticProposalCommitmentV1 {
    /// Derive the commitment from the typed proposal payload.
    ///
    /// The byte recipe is, under each distinct domain tag:
    ///
    /// ```text
    /// u64le(version)
    /// || direct-spend marker
    /// || no-budget marker
    /// || treasury principal bytes
    /// || recipient principal bytes
    /// || i64le(amount)
    /// || LP(currency)
    /// || LP(memo)
    /// || u64le(nonce)
    /// ```
    pub fn from_payload(
        payload: &ProposalPayload,
    ) -> Result<Self, SemanticProposalCommitmentError> {
        let ProposalPayload::Treasury {
            operation:
                TreasuryProposalOperation::Spend {
                    treasury_did,
                    amount,
                    currency,
                    recipient,
                    memo,
                    nonce,
                },
        } = payload
        else {
            return Err(SemanticProposalCommitmentError::UnsupportedPayload);
        };

        let treasury = treasury_did.identifier_bytes().map_err(|error| {
            SemanticProposalCommitmentError::InvalidPrincipal {
                field: "treasury",
                reason: error.to_string(),
            }
        })?;
        let recipient = recipient.identifier_bytes().map_err(|error| {
            SemanticProposalCommitmentError::InvalidPrincipal {
                field: "recipient",
                reason: error.to_string(),
            }
        })?;

        let proposal_hash = direct_spend_hash(
            SEMANTIC_PROPOSAL_COMMITMENT_TAG,
            &treasury,
            &recipient,
            *amount,
            currency,
            memo,
            *nonce,
        );
        let effect_hash = direct_spend_hash(
            SEMANTIC_EFFECT_COMMITMENT_TAG,
            &treasury,
            &recipient,
            *amount,
            currency,
            memo,
            *nonce,
        );

        Ok(Self {
            proposal_hash,
            ordered_effect_hashes: vec![effect_hash],
        })
    }

    /// Commitment to the exact bounded proposal payload.
    pub const fn proposal_hash(&self) -> &[u8; 32] {
        &self.proposal_hash
    }

    /// Ordered commitments to the exact effects this payload intends.
    pub fn ordered_effect_hashes(&self) -> &[[u8; 32]] {
        &self.ordered_effect_hashes
    }
}

fn direct_spend_hash(
    tag: DomainTag,
    treasury: &[u8; 32],
    recipient: &[u8; 32],
    amount: i64,
    currency: &str,
    memo: &str,
    nonce: u64,
) -> [u8; 32] {
    let mut hasher = CanonicalHasher::new(tag);
    hasher
        .u64(DIRECT_SPEND_VERSION)
        .fixed(&DIRECT_SPEND_SHAPE)
        .fixed(&NO_BUDGET)
        .fixed(treasury)
        .fixed(recipient)
        .fixed(&amount.to_le_bytes())
        .str(currency)
        .str(memo)
        .u64(nonce);
    hasher.finish()
}
