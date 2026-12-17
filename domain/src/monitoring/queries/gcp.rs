//! The GCP Cloud Logging queries `hub.toml` configures for each environment.

use serde::{Deserialize, Serialize};

/// A GCP Cloud Logging query to run for one monitoring scenario.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GcpQuery {
    /// Human-readable label shown in the TUI for this query.
    pub title: String,
    /// Raw GCP Logging filter string, fully user-controlled.
    pub query: String,
    /// How far back to query (e.g. "15m", "1h").
    pub lookback: String,
    /// JSON payload key whose value names an entry. An entry that has it is a whole occurrence
    /// on its own; one without it is read as text, or failing that as its request's status and
    /// URL, then as its raw JSON. Defaults to `"message"`.
    pub message_field: String,
}

/// All GCP Cloud Logging queries configured for one deployment environment.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GcpEnv {
    /// Hub project name (e.g. "myapp"), shown with each kind of error the queries find.
    pub project: String,
    /// Repository of the project this belongs to, which locates its clone.
    pub repo: crate::RepoSlug,
    /// Deployment environment label (e.g. "prod", "staging").
    pub env: String,
    /// GCP project ID, used as the `resourceNames` scope for API calls.
    pub gcp_project: String,
    /// GCP region — used for GCP Console log links. Optional.
    pub gcp_region: Option<String>,
    /// Queries to run against this environment.
    pub queries: Vec<GcpQuery>,
}
