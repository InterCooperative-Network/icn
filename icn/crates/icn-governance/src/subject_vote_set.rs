//! Deterministic Subject vote-set commitment and unweighted tally.
//!
//! Inputs are already-authenticated [`VerifiedMemberVoteActionV1`] values. This
//! module does not verify signatures, decide an outcome, close a process, or
//! evaluate institution policy. It only commits to and counts one immutable
//! ballot per Subject for one frozen process.
//! Vote-set hashes use BLAKE3 through [`CanonicalHasher`].

use icn_identity::authority_log::SubjectId;
use icn_kernel_api::canonical::{CanonicalHasher, DomainTag};
use thiserror::Error;

use crate::member_vote_action::VerifiedMemberVoteActionV1;
use crate::voting_process::VotingProcessSnapshotV1;
use crate::VoteChoice;

/// Domain-separation tag for a Subject vote-set hash.
pub const SUBJECT_VOTE_SET_TAG: DomainTag = DomainTag::new(b"icn:gov:subject-vote-set:v1");

/// One verified ballot's fields committed by [`SubjectVoteSetV1`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectBallotFactV1 {
    subject: SubjectId,
    action_id: [u8; 32],
    choice: VoteChoice,
}

impl SubjectBallotFactV1 {
    /// Subject occupying this ballot slot.
    pub const fn subject(&self) -> &SubjectId {
        &self.subject
    }

    /// Canonical N4 action identity committed for this Subject.
    pub const fn action_id(&self) -> &[u8; 32] {
        &self.action_id
    }

    /// Verified ballot choice counted by the tally.
    pub const fn choice(&self) -> VoteChoice {
        self.choice
    }
}

/// Canonically ordered ballot facts, their commitment, and their direct tally.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectVoteSetV1 {
    process_hash: [u8; 32],
    ballots: Vec<SubjectBallotFactV1>,
    vote_set_hash: [u8; 32],
    for_votes: u64,
    against_votes: u64,
    abstain_votes: u64,
}

impl SubjectVoteSetV1 {
    /// Build one deterministic set from ballots verified for `process`.
    pub fn from_verified(
        process: &VotingProcessSnapshotV1,
        verified: Vec<VerifiedMemberVoteActionV1>,
    ) -> Result<Self, SubjectVoteSetError> {
        let mut ballots = Vec::with_capacity(verified.len());
        for vote in verified {
            if vote.process_hash() != process.process_hash() {
                return Err(SubjectVoteSetError::ProcessMismatch);
            }
            let slot_index = process
                .electorate()
                .binary_search_by(|entry| entry.subject().as_bytes().cmp(vote.subject().as_bytes()))
                .map_err(|_| SubjectVoteSetError::SubjectNotInElectorate)?;
            let slot = &process.electorate()[slot_index];
            if slot.recognition_hash() != vote.recognition_hash() {
                return Err(SubjectVoteSetError::RecognitionMismatch);
            }
            ballots.push(SubjectBallotFactV1 {
                subject: *vote.subject(),
                action_id: vote.action_id(),
                choice: vote.choice(),
            });
        }
        ballots.sort_by_key(|ballot| *ballot.subject.as_bytes());
        for pair in ballots.windows(2) {
            if pair[0].subject == pair[1].subject {
                return Err(SubjectVoteSetError::DuplicateSubject {
                    subject: pair[0].subject.to_string(),
                });
            }
        }
        let mut for_votes = 0_u64;
        let mut against_votes = 0_u64;
        let mut abstain_votes = 0_u64;
        for ballot in &ballots {
            match ballot.choice {
                VoteChoice::For => for_votes += 1,
                VoteChoice::Against => against_votes += 1,
                VoteChoice::Abstain => abstain_votes += 1,
            }
        }

        let mut hasher = CanonicalHasher::new(SUBJECT_VOTE_SET_TAG);
        hasher
            .digest(process.process_hash())
            .u64(ballots.len() as u64);
        for ballot in &ballots {
            hasher
                .digest(ballot.subject.as_bytes())
                .digest(&ballot.action_id);
        }

        Ok(Self {
            process_hash: *process.process_hash(),
            ballots,
            vote_set_hash: hasher.finish(),
            for_votes,
            against_votes,
            abstain_votes,
        })
    }

    /// Frozen process this set belongs to.
    pub const fn process_hash(&self) -> &[u8; 32] {
        &self.process_hash
    }

    /// Ballots in ascending raw `SubjectId` order.
    pub fn ballots(&self) -> &[SubjectBallotFactV1] {
        &self.ballots
    }

    /// Commitment to this exact ordered Subject/action-id set.
    pub const fn vote_set_hash(&self) -> &[u8; 32] {
        &self.vote_set_hash
    }

    /// Number of verified `For` ballots.
    pub const fn for_votes(&self) -> u64 {
        self.for_votes
    }

    /// Number of verified `Against` ballots.
    pub const fn against_votes(&self) -> u64 {
        self.against_votes
    }

    /// Number of verified `Abstain` ballots.
    pub const fn abstain_votes(&self) -> u64 {
        self.abstain_votes
    }

    /// Total verified ballots in the set.
    pub const fn total_votes(&self) -> u64 {
        self.for_votes + self.against_votes + self.abstain_votes
    }
}

/// Why verified ballots could not form one deterministic Subject vote set.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SubjectVoteSetError {
    /// A ballot was verified for another process.
    #[error("verified Subject ballot belongs to another frozen process")]
    ProcessMismatch,
    /// A ballot's Subject has no frozen electorate slot.
    #[error("verified Subject ballot has no frozen electorate slot")]
    SubjectNotInElectorate,
    /// A ballot does not carry the recognition fact frozen for its slot.
    #[error("verified Subject ballot recognition differs from its frozen electorate slot")]
    RecognitionMismatch,
    /// More than one verified ballot was supplied for one Subject.
    #[error("subject {subject} appears more than once in the verified vote set")]
    DuplicateSubject { subject: String },
}
