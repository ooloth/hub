//! Runs the log queries `hub.toml` configures, one file per kind of workflow.

/// Fetches the lines GKE logs apart from a traceback, so each example names its exception.
pub mod gcp_detached_lines;
/// Runs each `gcp-logs` query and tallies what it finds into kinds of error.
pub mod gcp_logs;
/// Runs each `loki-logs` query and tallies what it finds into kinds of error.
pub mod loki_logs;
