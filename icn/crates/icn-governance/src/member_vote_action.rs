//! N5-A — one canonical Subject ballot action over a frozen voting process.
//!
//! This module deliberately reuses N4's [`DeviceActV1`] as the signature and
//! delegated-authority envelope. The payload here binds governance meaning;
//! the surrounding device act binds the Subject, raw device Principal,
//! `Sign` capability, and relying-party evaluation position. Verification
//! checks both layers against one immutable [`VotingProcessSnapshotV1`].
//!
//! This is durable authorship at the process-selected historical position. It
//! is not current session admission, a JWT, a ballot store, tally, or closure.

use ed25519_dalek::SigningKey;
use icn_identity::authority_log::{AuthorityStore, DeviceCapability, PrincipalKey, SubjectId};
use icn_identity::device_authority::{
    sign_device_act, verify_device_act, DeviceActError, DeviceActV1, DeviceActVerifyError,
    SignedDeviceAct, VerifiedDeviceAct, MAX_DEVICE_ACT_PAYLOAD,
};
use thiserror::Error;

use crate::subject_recognition::RecognitionHash;
use crate::voting_process::VotingProcessSnapshotV1;
use crate::{GovernanceDomainId, ProposalId, VoteChoice};

/// Domain separator at the start of every canonical member-vote payload.
pub const MEMBER_VOTE_ACTION_DOMAIN: &[u8] = b"icn.n5.member-vote-action";

/// Canonical payload version.
pub const MEMBER_VOTE_ACTION_VERSION: u16 = 1;

/// Maximum UTF-8 bytes in the optional durable ballot comment.
pub const MAX_MEMBER_VOTE_COMMENT_BYTES: usize = 4096;

/// The canonical governance payload carried by an N4 device act.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberVoteActionV1 {
    domain_id: GovernanceDomainId,
    proposal_id: ProposalId,
    process_hash: [u8; 32],
    recognition_hash: RecognitionHash,
    choice: VoteChoice,
    comment: Option<String>,
}

impl MemberVoteActionV1 {
    /// Construct one payload from fields already frozen by the process.
    pub fn new(
        domain_id: GovernanceDomainId,
        proposal_id: ProposalId,
        process_hash: [u8; 32],
        recognition_hash: RecognitionHash,
        choice: VoteChoice,
        comment: Option<String>,
    ) -> Result<Self, MemberVoteActionError> {
        if domain_id.0.is_empty() {
            return Err(MemberVoteActionError::EmptyDomain);
        }
        if proposal_id.0.is_empty() {
            return Err(MemberVoteActionError::EmptyProposal);
        }
        check_lp_len("domain_id", domain_id.0.len())?;
        check_lp_len("proposal_id", proposal_id.0.len())?;
        if let Some(value) = comment.as_deref() {
            if value.len() > MAX_MEMBER_VOTE_COMMENT_BYTES {
                return Err(MemberVoteActionError::CommentTooLong(value.len()));
            }
            check_lp_len("comment", value.len())?;
        }
        let encoded_len = encoded_len(domain_id.0.len(), proposal_id.0.len(), comment.as_deref())
            .ok_or(MemberVoteActionError::PayloadTooLarge(usize::MAX))?;
        if encoded_len > MAX_DEVICE_ACT_PAYLOAD {
            return Err(MemberVoteActionError::PayloadTooLarge(encoded_len));
        }
        Ok(Self {
            domain_id,
            proposal_id,
            process_hash,
            recognition_hash,
            choice,
            comment,
        })
    }

    /// Exact deterministic payload bytes placed inside [`DeviceActV1::payload`].
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let comment_len = self.comment.as_ref().map_or(0, String::len);
        let mut out = Vec::with_capacity(
            4 + MEMBER_VOTE_ACTION_DOMAIN.len()
                + 2
                + 4
                + self.domain_id.0.len()
                + 4
                + self.proposal_id.0.len()
                + 32
                + 32
                + 1
                + 1
                + if self.comment.is_some() {
                    4 + comment_len
                } else {
                    0
                },
        );
        push_lp(&mut out, MEMBER_VOTE_ACTION_DOMAIN);
        out.extend_from_slice(&MEMBER_VOTE_ACTION_VERSION.to_be_bytes());
        push_lp(&mut out, self.domain_id.0.as_bytes());
        push_lp(&mut out, self.proposal_id.0.as_bytes());
        out.extend_from_slice(&self.process_hash);
        out.extend_from_slice(self.recognition_hash.as_bytes());
        out.push(choice_tag(self.choice));
        match self.comment.as_deref() {
            None => out.push(0),
            Some(comment) => {
                out.push(1);
                push_lp(&mut out, comment.as_bytes());
            }
        }
        out
    }

    /// Strictly decode one canonical payload.
    pub fn decode(bytes: &[u8]) -> Result<Self, MemberVoteActionError> {
        let mut cursor = Cursor::new(bytes);
        if cursor.lp("domain separator")? != MEMBER_VOTE_ACTION_DOMAIN {
            return Err(MemberVoteActionError::WrongDomainSeparator);
        }
        let version = cursor.u16("version")?;
        if version != MEMBER_VOTE_ACTION_VERSION {
            return Err(MemberVoteActionError::UnsupportedVersion(version));
        }
        let domain_id = parse_utf8("domain_id", cursor.lp("domain_id")?)?;
        let proposal_id = parse_utf8("proposal_id", cursor.lp("proposal_id")?)?;
        let process_hash = cursor.b32("process_hash")?;
        let recognition_hash = RecognitionHash::from_bytes(cursor.b32("recognition_hash")?);
        let choice = choice_from_tag(cursor.u8("choice")?)?;
        let comment = match cursor.u8("comment presence")? {
            0 => None,
            1 => {
                let raw = cursor.lp("comment")?;
                if raw.len() > MAX_MEMBER_VOTE_COMMENT_BYTES {
                    return Err(MemberVoteActionError::CommentTooLong(raw.len()));
                }
                Some(parse_utf8("comment", raw)?)
            }
            tag => return Err(MemberVoteActionError::InvalidCommentPresence(tag)),
        };
        cursor.finish()?;
        Self::new(
            GovernanceDomainId::new(domain_id),
            ProposalId(proposal_id),
            process_hash,
            recognition_hash,
            choice,
            comment,
        )
    }

    /// Governance domain bound by the payload.
    pub fn domain_id(&self) -> &GovernanceDomainId {
        &self.domain_id
    }

    /// Proposal bound by the payload.
    pub fn proposal_id(&self) -> &ProposalId {
        &self.proposal_id
    }

    /// Frozen process hash bound by the payload.
    pub const fn process_hash(&self) -> &[u8; 32] {
        &self.process_hash
    }

    /// Frozen recognition hash bound by the payload.
    pub const fn recognition_hash(&self) -> &RecognitionHash {
        &self.recognition_hash
    }

    /// Ballot choice.
    pub const fn choice(&self) -> VoteChoice {
        self.choice
    }

    /// Optional durable comment.
    pub fn comment(&self) -> Option<&str> {
        self.comment.as_deref()
    }
}

/// A member vote whose canonical payload, device signature, delegated
/// authority, and frozen process references all verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedMemberVoteActionV1 {
    action: MemberVoteActionV1,
    verified_device_act: VerifiedDeviceAct,
}

impl VerifiedMemberVoteActionV1 {
    /// Subject occupying the verified frozen electorate slot.
    pub fn subject(&self) -> &SubjectId {
        &self.verified_device_act.evidence().subject
    }

    /// Raw device Principal whose signature and grant verified.
    pub fn device(&self) -> &PrincipalKey {
        &self.verified_device_act.evidence().device
    }

    /// Content identity of the complete N4 device act.
    pub fn action_id(&self) -> [u8; 32] {
        self.verified_device_act.act_id()
    }

    /// Frozen process hash.
    pub const fn process_hash(&self) -> &[u8; 32] {
        self.action.process_hash()
    }

    /// Recognition fact frozen for this Subject slot.
    pub const fn recognition_hash(&self) -> &RecognitionHash {
        self.action.recognition_hash()
    }

    /// Relying-party-selected historical authority position.
    pub fn evaluation_position(&self) -> u64 {
        self.verified_device_act.evidence().evaluation_position
    }

    /// Verified ballot choice.
    pub const fn choice(&self) -> VoteChoice {
        self.action.choice()
    }

    /// Verified optional comment.
    pub fn comment(&self) -> Option<&str> {
        self.action.comment()
    }
}

/// Why construction or verification of a member vote failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MemberVoteActionError {
    /// The action domain id is empty.
    #[error("member-vote domain id must not be empty")]
    EmptyDomain,
    /// The proposal id is empty.
    #[error("member-vote proposal id must not be empty")]
    EmptyProposal,
    /// A length-prefixed field exceeds the u32 framing bound.
    #[error("member-vote field '{field}' has {len} bytes, exceeding the u32 framing bound")]
    FieldTooLong { field: &'static str, len: usize },
    /// The optional comment exceeds the protocol bound.
    #[error("member-vote comment has {0} bytes, exceeding the {MAX_MEMBER_VOTE_COMMENT_BYTES}-byte bound")]
    CommentTooLong(usize),
    /// The complete canonical payload cannot fit inside an N4 device act.
    #[error("member-vote payload has {0} bytes, exceeding the N4 device-act payload bound")]
    PayloadTooLarge(usize),
    /// The payload ended before a named field was complete.
    #[error("member-vote payload is truncated at {0}")]
    Truncated(&'static str),
    /// The payload domain separator belongs to another protocol.
    #[error("member-vote payload has the wrong domain separator")]
    WrongDomainSeparator,
    /// Only v1 is accepted.
    #[error("unsupported member-vote payload version {0}")]
    UnsupportedVersion(u16),
    /// A text field is not UTF-8.
    #[error("member-vote field '{0}' is not valid UTF-8")]
    InvalidUtf8(&'static str),
    /// The vote choice tag is outside the v1 set.
    #[error("unsupported member-vote choice tag {0:#04x}")]
    InvalidChoice(u8),
    /// Optional-comment presence is neither absent nor present.
    #[error("invalid member-vote comment-presence tag {0:#04x}")]
    InvalidCommentPresence(u8),
    /// Strict decoding found uncommitted trailing bytes.
    #[error("member-vote payload has {0} trailing bytes")]
    TrailingBytes(usize),
    /// The Subject has no slot in the immutable process electorate.
    #[error("member-vote subject is not in the frozen electorate")]
    SubjectNotInElectorate,
    /// Domain, proposal, or process hash differs from the supplied snapshot.
    #[error("member-vote payload does not name the supplied frozen process")]
    ProcessMismatch,
    /// The payload's recognition hash differs from the Subject's frozen slot.
    #[error("member-vote recognition hash differs from the frozen electorate slot")]
    RecognitionMismatch,
    /// The act did not bind the evaluation position selected by the process.
    #[error("member-vote act binds position {act}, frozen process requires {process}")]
    EvaluationPositionMismatch { act: u64, process: u64 },
    /// A member ballot must exercise the narrow N1 `Sign` capability.
    #[error("member-vote act must exercise the Sign capability")]
    WrongCapability,
    /// The N4 act could not be built or signed.
    #[error("member-vote device act could not be signed: {0}")]
    DeviceAct(#[from] DeviceActError),
    /// N4 refused authorship or delegated authority.
    #[error("member-vote device act did not verify: {0}")]
    DeviceActVerify(#[from] DeviceActVerifyError),
}

/// Build and sign a member vote using the Subject's exact frozen electorate slot.
pub fn sign_member_vote_action(
    snapshot: &VotingProcessSnapshotV1,
    subject: SubjectId,
    device: PrincipalKey,
    device_key: &SigningKey,
    choice: VoteChoice,
    comment: Option<String>,
) -> Result<SignedDeviceAct, MemberVoteActionError> {
    let entry = snapshot
        .electorate()
        .iter()
        .find(|entry| entry.subject() == &subject)
        .ok_or(MemberVoteActionError::SubjectNotInElectorate)?;
    let action = MemberVoteActionV1::new(
        snapshot.domain_id().clone(),
        snapshot.proposal_id().clone(),
        *snapshot.process_hash(),
        *entry.recognition_hash(),
        choice,
        comment,
    )?;
    let act = DeviceActV1::new(
        subject,
        device,
        DeviceCapability::Sign,
        entry.evaluation_position(),
        action.canonical_bytes(),
    )?;
    Ok(sign_device_act(&act, device_key)?)
}

/// Verify one signed action against the exact frozen process and retained N1 facts.
pub fn verify_member_vote_action(
    signed: &SignedDeviceAct,
    snapshot: &VotingProcessSnapshotV1,
    authority: &AuthorityStore,
) -> Result<VerifiedMemberVoteActionV1, MemberVoteActionError> {
    signed.act.validate()?;
    if signed.act.capability != DeviceCapability::Sign {
        return Err(MemberVoteActionError::WrongCapability);
    }
    let entry = snapshot
        .electorate()
        .iter()
        .find(|entry| entry.subject() == &signed.act.subject)
        .ok_or(MemberVoteActionError::SubjectNotInElectorate)?;
    if signed.act.evaluation_position != entry.evaluation_position() {
        return Err(MemberVoteActionError::EvaluationPositionMismatch {
            act: signed.act.evaluation_position,
            process: entry.evaluation_position(),
        });
    }
    let verified_device_act = verify_device_act(
        signed,
        signed.act.subject,
        authority,
        entry.evaluation_position(),
    )?;
    // Only interpret the application payload after N4 has authenticated the
    // exact bytes and established the named device's delegated authority.
    let action = MemberVoteActionV1::decode(&signed.act.payload)?;
    if action.domain_id() != snapshot.domain_id()
        || action.proposal_id() != snapshot.proposal_id()
        || action.process_hash() != snapshot.process_hash()
    {
        return Err(MemberVoteActionError::ProcessMismatch);
    }
    if action.recognition_hash() != entry.recognition_hash() {
        return Err(MemberVoteActionError::RecognitionMismatch);
    }
    Ok(VerifiedMemberVoteActionV1 {
        action,
        verified_device_act,
    })
}

fn choice_tag(choice: VoteChoice) -> u8 {
    match choice {
        VoteChoice::For => 1,
        VoteChoice::Against => 2,
        VoteChoice::Abstain => 3,
    }
}

fn choice_from_tag(tag: u8) -> Result<VoteChoice, MemberVoteActionError> {
    match tag {
        1 => Ok(VoteChoice::For),
        2 => Ok(VoteChoice::Against),
        3 => Ok(VoteChoice::Abstain),
        other => Err(MemberVoteActionError::InvalidChoice(other)),
    }
}

fn check_lp_len(field: &'static str, len: usize) -> Result<(), MemberVoteActionError> {
    if u32::try_from(len).is_err() {
        return Err(MemberVoteActionError::FieldTooLong { field, len });
    }
    Ok(())
}

fn encoded_len(domain_len: usize, proposal_len: usize, comment: Option<&str>) -> Option<usize> {
    let fixed = 4usize
        .checked_add(MEMBER_VOTE_ACTION_DOMAIN.len())?
        .checked_add(2)?
        .checked_add(4)?
        .checked_add(4)?
        .checked_add(32)?
        .checked_add(32)?
        .checked_add(1)?
        .checked_add(1)?;
    let with_ids = fixed.checked_add(domain_len)?.checked_add(proposal_len)?;
    match comment {
        Some(value) => with_ids.checked_add(4)?.checked_add(value.len()),
        None => Some(with_ids),
    }
}

fn push_lp(out: &mut Vec<u8>, value: &[u8]) {
    // All call sites pass fields checked by `MemberVoteActionV1::new`, and the
    // protocol's fixed domain literal is far below the bound.
    let len = value.len() as u32;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(value);
}

fn parse_utf8(field: &'static str, bytes: &[u8]) -> Result<String, MemberVoteActionError> {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| MemberVoteActionError::InvalidUtf8(field))
}

struct Cursor<'a> {
    input: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    const fn new(input: &'a [u8]) -> Self {
        Self { input, offset: 0 }
    }

    fn take(&mut self, len: usize, field: &'static str) -> Result<&'a [u8], MemberVoteActionError> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or(MemberVoteActionError::Truncated(field))?;
        let value = self
            .input
            .get(self.offset..end)
            .ok_or(MemberVoteActionError::Truncated(field))?;
        self.offset = end;
        Ok(value)
    }

    fn u8(&mut self, field: &'static str) -> Result<u8, MemberVoteActionError> {
        self.take(1, field)?
            .first()
            .copied()
            .ok_or(MemberVoteActionError::Truncated(field))
    }

    fn u16(&mut self, field: &'static str) -> Result<u16, MemberVoteActionError> {
        let bytes = self.take(2, field)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn lp(&mut self, field: &'static str) -> Result<&'a [u8], MemberVoteActionError> {
        let raw_len = self.take(4, field)?;
        let len = u32::from_be_bytes([raw_len[0], raw_len[1], raw_len[2], raw_len[3]]) as usize;
        self.take(len, field)
    }

    fn b32(&mut self, field: &'static str) -> Result<[u8; 32], MemberVoteActionError> {
        let bytes = self.take(32, field)?;
        let mut out = [0_u8; 32];
        out.copy_from_slice(bytes);
        Ok(out)
    }

    fn finish(self) -> Result<(), MemberVoteActionError> {
        let remaining = self.input.len().saturating_sub(self.offset);
        if remaining == 0 {
            Ok(())
        } else {
            Err(MemberVoteActionError::TrailingBytes(remaining))
        }
    }
}
