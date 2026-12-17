//! The Loki queries `hub.toml` configures for each environment.

use secrecy::Secret;
use serde::{Deserialize, Serialize};

/// A Loki query to run for one monitoring scenario (e.g. app errors, worker panics).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LokiQuery {
    /// Human-readable label shown in the TUI for this query.
    pub title: String,
    /// `LogQL` query string.
    pub query: String,
    /// How far back to query (e.g. "15m", "1h").
    pub lookback: String,
    /// Stream label, or JSON field of the line, whose value names a line. A line named by it, or
    /// by the message after a structlog console level, is a whole occurrence on its own; any other
    /// line is read as text, such as one line of a traceback. Defaults to `"message"`.
    pub message_field: String,
}

/// All Loki queries configured for one deployment environment.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LokiEnv {
    /// Hub project name (e.g. "myapp"), shown with each kind of error the queries find.
    pub project: String,
    /// Repository of the project this belongs to, which locates its clone.
    pub repo: crate::RepoSlug,
    /// Deployment environment label (e.g. "prod", "staging").
    pub env: String,
    /// Loki push/query endpoint URL.
    pub endpoint: String,
    /// Bearer token for authenticating with the Loki endpoint.
    #[serde(skip)]
    pub token: Option<Secret<String>>,
    /// Grafana base URL used for building deep-link URLs. Optional.
    pub grafana_url: Option<String>,
    /// Queries to run against this environment.
    pub queries: Vec<LokiQuery>,
}
