//! Error types for clock synchronization

use thiserror::Error;

#[derive(Debug, Error)]
pub enum TimeError {
    #[error("Timestamp out of acceptable range: {0}ms skew (max: {1}ms)")]
    TimestampOutOfRange(u64, u64),

    #[error("Clock sync failed: {0}")]
    SyncFailed(String),

    #[error("No time servers responded successfully")]
    NoServersAvailable,

    #[error("Insufficient responses for median calculation (got {0}, need {1})")]
    InsufficientResponses(usize, usize),

    #[error("Network error: {0}")]
    Network(#[from] std::io::Error),

    #[error("Rough Time protocol error: {0}")]
    Protocol(String),

    #[error("Clock not synchronized yet")]
    NotSynchronized,

    #[error("System clock error: time before UNIX epoch")]
    SystemClockError,

    #[error("System clock error: time too large for a millisecond timestamp")]
    SystemClockOverflow,

    #[error("Network time out of range: local clock {local_millis}ms, offset {offset_millis}ms")]
    NetworkTimeOutOfRange {
        local_millis: u64,
        offset_millis: i64,
    },

    #[error("Invalid timestamp: {0}ms exceeds safe range for offset calculation")]
    InvalidTimestamp(u64),
}

pub type Result<T> = std::result::Result<T, TimeError>;
