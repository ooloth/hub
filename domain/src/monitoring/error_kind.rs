//! One kind of error a log query found, as the list shows it.

use chrono::Duration;
use serde::{Deserialize, Serialize};

use crate::monitoring::logs::entries::Coverage;
use crate::monitoring::logs::tally::KindTally;
use crate::urgency::Urgency;

/// Which log service the query ran against.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogOrigin {
    /// GCP Cloud Logging.
    Gcp {
        /// The GCP project the query read, such as `my-org-prod`, as distinct from hub's name
        /// for the project.
        gcp_project: String,
    },
    /// Loki, read through its HTTP API.
    Loki,
}

/// One kind of error a configured log query found in its lookback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogErrorKind {
    /// Which log service found it.
    pub origin: LogOrigin,
    /// The title of the query that found it, from `hub.toml`.
    pub title: String,
    /// Hub's name for the project it belongs to.
    pub project: String,
    /// Repository of the project it belongs to, which locates its clone.
    pub repo: crate::RepoSlug,
    /// The environment the query read, such as `prod`.
    pub env: String,
    /// How far back the query looked, such as `7d`.
    pub lookback: String,
    /// A link to the query in its log service's console.
    pub url: String,
    /// How urgently it ranks.
    pub urgency: Urgency,
    /// How long before the refresh its newest occurrence happened.
    #[serde(with = "crate::serde_helpers::duration_secs")]
    pub age: Duration,
    /// How often it occurred, and examples of it.
    pub tally: KindTally,
    /// Whether hub read everything the query matched.
    pub coverage: Coverage,
}
