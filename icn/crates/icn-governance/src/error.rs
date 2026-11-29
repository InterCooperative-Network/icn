//! Error types for ICN Governance.

use thiserror::Error;

/// Why the institutional evidence path cannot currently admit a terminal
/// governance transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum EvidenceUnavailableReason {
    /// Startup wiring and durable close recovery have not completed yet.
    Pending,
    /// The configured evidence path failed to initialize.
    Failed,
}

impl EvidenceUnavailableReason {
    /// Stable machine-readable representation used by HTTP and JSON-RPC.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Failed => "failed",
        }
    }
}

/// Result type for governance operations
pub type Result<T> = std::result::Result<T, GovernanceError>;

/// Errors that can occur in governance operations
#[derive(Debug, Error)]
pub enum GovernanceError {
    /// Domain not found
    #[error("domain not found: {0}")]
    DomainNotFound(String),

    /// Proposal not found
    #[error("proposal not found: {0}")]
    ProposalNotFound(String),

    /// Charter not found
    #[error("charter not found: {0}")]
    CharterNotFound(String),

    /// Steward not found
    #[error("steward not found: {0}")]
    StewardNotFound(String),

    /// Not a member
    #[error("not a member of domain: {0}")]
    NotAMember(String),

    /// Already voted
    #[error("already voted on proposal: {0}")]
    AlreadyVoted(String),

    /// Voter DID does not decode to a cryptographic principal
    #[error("invalid voter: {0}")]
    InvalidVoter(String),

    /// One voting principal has conflicting stored acts on a proposal
    #[error("conflicting vote records: {0}")]
    ConflictingVoteRecords(String),

    /// One voting principal holds competing delegations under different DID spellings
    #[error("competing delegations: {0}")]
    CompetingDelegations(String),

    /// Proposal not open for voting
    #[error("proposal not open for voting: {0}")]
    ProposalNotOpen(String),

    /// Voting period ended
    #[error("voting period ended for proposal: {0}")]
    VotingPeriodEnded(String),

    /// A scheduled close arrived before the proposal's voting deadline
    #[error("close not due: {0}")]
    CloseNotDue(String),

    /// The configured evidence path is initializing or has failed.
    /// Ordinary terminal transitions require that path to be available.
    #[error("governance evidence unavailable: {detail}")]
    EvidenceUnavailable {
        reason: EvidenceUnavailableReason,
        detail: String,
    },

    /// A requested period would put a deadline beyond what governance state can
    /// represent (a technical limit, not an institutional voting duration)
    #[error("unrepresentable deadline: {0}")]
    UnrepresentableDeadline(String),

    /// Insufficient quorum
    #[error("insufficient quorum: got {actual}, required {required}")]
    InsufficientQuorum { actual: u64, required: u64 },

    /// Amendment error
    #[error("amendment error: {0}")]
    Amendment(String),

    /// Appeal error
    #[error("appeal error: {0}")]
    Appeal(String),

    /// Invalid state transition
    #[error("invalid state transition: {0}")]
    InvalidStateTransition(String),

    /// Authorization failed
    #[error("authorization failed: {0}")]
    AuthorizationFailed(String),

    /// Configuration error
    #[error("configuration error: {0}")]
    Configuration(String),

    /// Storage error
    #[error("storage error: {0}")]
    Storage(String),

    /// Serialization error
    #[error("serialization error: {0}")]
    Serialization(String),

    /// Internal error
    #[error("internal error: {0}")]
    Internal(String),

    /// Lock poisoned (concurrent access failure)
    #[error("lock poisoned: {0}")]
    LockPoisoned(String),

    /// Action item not found
    #[error("action item not found: {0}")]
    ActionItemNotFound(String),
}

impl From<serde_json::Error> for GovernanceError {
    fn from(e: serde_json::Error) -> Self {
        GovernanceError::Serialization(e.to_string())
    }
}
