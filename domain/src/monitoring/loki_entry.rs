//! One Loki log line as a signal of its own.
//!
//! It lasts until Loki queries are tallied into kinds as GCP queries are (#442).

use chrono::Duration;
use serde::{Deserialize, Serialize};

use crate::untrusted::UntrustedText;
use crate::urgency::Urgency;

/// One log entry returned by a Loki query.
/// Emitted once per raw log line; the display layer groups by `message`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LokiEntry {
    /// Human-readable label for the query that produced this entry.
    pub title: String,
    /// Hub project name this entry belongs to.
    pub project: String,
    /// Repository of the project this entry belongs to, which locates its clone.
    pub repo: crate::RepoSlug,
    /// Deployment environment this entry came from (e.g. "prod").
    pub env: String,
    /// The `message` stream label — stable error category, used as the grouping key.
    pub message: UntrustedText,
    /// Raw JSON log line, passed to investigation agents for context.
    pub line: UntrustedText,
    /// Lookback window that produced this entry (e.g. "15m").
    pub lookback: String,
    /// How long ago this log entry was emitted.
    #[serde(with = "crate::serde_helpers::duration_secs")]
    pub age: Duration,
    /// Computed urgency for ranking this entry against other signals.
    pub urgency: Urgency,
    /// Link to the Grafana explore view for this log entry.
    pub url: String,
}
