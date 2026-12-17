//! What hub watches in production.
//!
//! The queries `hub.toml` configures, how the log entries they return become kinds of error, and
//! the rows those kinds become.

/// The signal a kind of log error becomes: one row in the list.
pub mod error_kind;
/// Log entries joined back into occurrences, grouped into kinds and counted.
pub mod logs;
/// The log queries `hub.toml` configures for each environment, by service.
pub mod queries;
