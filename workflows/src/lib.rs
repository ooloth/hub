//! Orchestrated workflows for the hub task and signal pipeline.
/// One git operation at a time on a bare clone, for the refresh and the launches.
pub(crate) mod clone_lock;
/// When the work a caller started must be done by.
pub mod deadline;
/// PR investigation worktree management.
pub mod fetch;
/// Whether a refresh came back with anything worth caching, for every cache writer.
pub mod freshness;
/// GCP Logging query and entry parsing.
pub mod gcp;
pub(crate) mod git;
/// The one way hub runs git: bounded, and killed with what it started.
pub(crate) mod git_run;
/// Loki log query and entry parsing.
pub mod loki;
/// Which pull requests a refresh found waiting on me.
pub mod pr_turns;
/// Asking every source at once, each within a time limit.
pub(crate) mod sources;
/// Unified status fetch across all configured signal sources.
pub mod status;

/// Private feature workflows (optional integrations).
#[cfg(feature = "private")]
pub mod private;
