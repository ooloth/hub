//! What one log query returned, and whether it returned everything it matched.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::log_line::LogLine;

/// Whether a query's read reached every entry the query matched in its lookback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Coverage {
    /// Every entry the query matched was read.
    Complete,
    /// The query matched more entries than hub reads in one pass. Hub read the newest ones, back
    /// to `oldest_read`, and nothing older.
    Capped {
        /// The time of the oldest entry hub read.
        oldest_read: DateTime<Utc>,
    },
}

/// What one log query returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogRead {
    /// The entries read, newest first.
    pub lines: Vec<LogLine>,
    /// Whether they are everything the query matched.
    pub coverage: Coverage,
    /// Entries skipped because their time could not be read. An entry without a time cannot be
    /// placed in its stream, so it is left out rather than given a time it did not have.
    pub unreadable: usize,
}
