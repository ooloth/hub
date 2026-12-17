//! Runs the log queries `hub.toml` configures, one file per kind of workflow.

/// Runs each `gcp-logs` query and tallies what it finds into kinds of error.
pub mod gcp_logs;
/// Runs each `loki-logs` query and turns each line it finds into a signal.
pub mod loki_logs;
