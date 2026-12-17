//! The log queries `hub.toml` configures for each environment, one file per service.

/// GCP Cloud Logging queries (`gcp-logs`).
pub mod gcp;
/// Loki queries (`loki-logs`).
pub mod loki;
