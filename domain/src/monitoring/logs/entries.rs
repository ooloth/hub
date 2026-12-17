//! The entries a log query returned, and whether they were all it matched.
//!
//! Occurrences are assembled from these.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::untrusted::UntrustedText;

/// Which stream of output a log line was written to: one container's stderr, say.
///
/// The lines of one error are written to one stream, one after another, so only lines with the
/// same key can belong to the same occurrence. Two pods writing tracebacks at the same moment
/// have different keys, and their lines never merge.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StreamKey(String);

impl StreamKey {
    /// The stream named by `key`, built by the client from whatever identifies a stream in its
    /// source, such as a container's resource labels and its log name.
    #[must_use]
    pub fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }
}

/// What a log line says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineBody {
    /// Text a program wrote, such as one line of a traceback on stderr. Several lines of it can
    /// belong to one occurrence.
    Text(UntrustedText),
    /// An entry the program logged as a structured record, which is a whole occurrence on its own.
    Structured {
        /// The record's message, which names its kind.
        message: UntrustedText,
        /// The whole record, shown as the occurrence's example.
        entry: UntrustedText,
    },
}

/// One entry a log query returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    /// When the entry was written.
    pub at: DateTime<Utc>,
    /// The stream it was written to.
    pub stream: StreamKey,
    /// What it says.
    pub body: LineBody,
}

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
