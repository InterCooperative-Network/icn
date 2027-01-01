//! Explicit Subject admission for Subject-mode governance.
//!
//! Recognition and admission are deliberately separate. A
//! [`SubjectRecognitionV1`](crate::SubjectRecognitionV1) proves one context-scoped Subject was
//! recognised by a domain under a declared recognition basis. It never authorizes membership.
//! This module records the later, institution-policy decision that admits that Subject.
//!
//! No permissive production admission policy is shipped here. Construction requires a
//! [`SubjectAdmissionPolicy`] supplied by the application or institution package. The record is
//! content-addressed evidence of that decision, not a signature and not a policy engine.
//! Admission ids use BLAKE3 through [`CanonicalHasher`].

use icn_identity::authority_log::SubjectId;
use icn_kernel_api::canonical::{CanonicalHasher, DomainTag};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::domain::GovernanceDomainId;
use crate::subject_recognition::{RecognitionHash, SubjectRecognitionV1};

/// Domain-separation tag for an admission record's content hash.
pub const SUBJECT_ADMISSION_TAG: DomainTag = DomainTag::new(b"icn:gov:subject-admission:v1");

/// Opaque commitment to the institution-policy decision that authorized admission.
///
/// The governance substrate does not interpret this digest. The policy supplied to
/// [`SubjectAdmissionV1::admit`] must establish that it names a sufficient basis for this exact
/// recognition. Wrapping bytes alone grants no authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AdmissionBasisHash([u8; 32]);

impl AdmissionBasisHash {
    /// Wrap raw basis bytes. This is a reference, not authorization.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Raw digest bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Content hash identifying one immutable admission fact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AdmissionHash([u8; 32]);

impl AdmissionHash {
    /// Wrap raw admission-hash bytes.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Raw digest bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Institution/package policy boundary for Subject admission.
///
/// Implementations decide whether `basis` is sufficient for the exact recognition. This generic
/// crate intentionally supplies no allow-all implementation and no production issuer.
pub trait SubjectAdmissionPolicy {
    /// Whether the basis authorizes admitting this exact recognized Subject.
    fn permits(&self, recognition: &SubjectRecognitionV1, basis: &AdmissionBasisHash) -> bool;
}

/// Why an admission record was refused or could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SubjectAdmissionError {
    /// The supplied institutional policy did not authorize this admission.
    #[error("subject admission policy refused the recognition and basis")]
    PolicyRefused,
    /// A persisted record names an empty domain.
    #[error("subject admission domain id must not be empty")]
    EmptyDomain,
    /// Persisted fields do not reproduce the stored content hash.
    #[error("subject admission content hash does not match its committed fields")]
    HashMismatch,
}

/// Immutable evidence that an institution-policy decision admitted one recognized Subject.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "SubjectAdmissionWire", into = "SubjectAdmissionWire")]
pub struct SubjectAdmissionV1 {
    domain_id: GovernanceDomainId,
    subject: SubjectId,
    recognition_hash: RecognitionHash,
    admission_basis_hash: AdmissionBasisHash,
    admission_hash: AdmissionHash,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SubjectAdmissionWire {
    domain_id: GovernanceDomainId,
    subject: [u8; 32],
    recognition_hash: [u8; 32],
    admission_basis_hash: [u8; 32],
    admission_hash: [u8; 32],
}

impl SubjectAdmissionV1 {
    /// Admit a recognized Subject only after the supplied policy authorizes the external basis.
    pub fn admit(
        recognition: &SubjectRecognitionV1,
        basis: AdmissionBasisHash,
        policy: &impl SubjectAdmissionPolicy,
    ) -> Result<Self, SubjectAdmissionError> {
        if !policy.permits(recognition, &basis) {
            return Err(SubjectAdmissionError::PolicyRefused);
        }
        let admission_hash = compute_admission_hash(
            &recognition.domain_id().0,
            recognition.subject(),
            recognition.recognition_hash(),
            &basis,
        );
        Ok(Self {
            domain_id: recognition.domain_id().clone(),
            subject: *recognition.subject(),
            recognition_hash: *recognition.recognition_hash(),
            admission_basis_hash: basis,
            admission_hash,
        })
    }

    /// Governance domain whose policy admitted the Subject.
    pub fn domain_id(&self) -> &GovernanceDomainId {
        &self.domain_id
    }

    /// Admitted context-scoped Subject.
    pub fn subject(&self) -> &SubjectId {
        &self.subject
    }

    /// Recognition fact on which admission was evaluated.
    pub fn recognition_hash(&self) -> &RecognitionHash {
        &self.recognition_hash
    }

    /// External institution-policy decision commitment.
    pub fn admission_basis_hash(&self) -> &AdmissionBasisHash {
        &self.admission_basis_hash
    }

    /// Content hash of this admission fact.
    pub fn admission_hash(&self) -> &AdmissionHash {
        &self.admission_hash
    }
}

/// Compute the content hash for an already-authorized admission.
pub fn compute_admission_hash(
    domain_id: &str,
    subject: &SubjectId,
    recognition_hash: &RecognitionHash,
    basis: &AdmissionBasisHash,
) -> AdmissionHash {
    let mut hasher = CanonicalHasher::new(SUBJECT_ADMISSION_TAG);
    hasher
        .str(domain_id)
        .digest(subject.as_bytes())
        .digest(recognition_hash.as_bytes())
        .digest(basis.as_bytes());
    AdmissionHash(hasher.finish())
}

impl From<SubjectAdmissionV1> for SubjectAdmissionWire {
    fn from(value: SubjectAdmissionV1) -> Self {
        Self {
            domain_id: value.domain_id,
            subject: *value.subject.as_bytes(),
            recognition_hash: *value.recognition_hash.as_bytes(),
            admission_basis_hash: *value.admission_basis_hash.as_bytes(),
            admission_hash: *value.admission_hash.as_bytes(),
        }
    }
}

impl TryFrom<SubjectAdmissionWire> for SubjectAdmissionV1 {
    type Error = SubjectAdmissionError;

    fn try_from(value: SubjectAdmissionWire) -> Result<Self, Self::Error> {
        if value.domain_id.0.is_empty() {
            return Err(SubjectAdmissionError::EmptyDomain);
        }
        let subject = SubjectId::from_bytes(value.subject);
        let recognition_hash = RecognitionHash::from_bytes(value.recognition_hash);
        let admission_basis_hash = AdmissionBasisHash::from_bytes(value.admission_basis_hash);
        let admission_hash = AdmissionHash::from_bytes(value.admission_hash);
        let expected = compute_admission_hash(
            &value.domain_id.0,
            &subject,
            &recognition_hash,
            &admission_basis_hash,
        );
        if expected != admission_hash {
            return Err(SubjectAdmissionError::HashMismatch);
        }
        Ok(Self {
            domain_id: value.domain_id,
            subject,
            recognition_hash,
            admission_basis_hash,
            admission_hash,
        })
    }
}
