//! Orchestrated workflows for the hub task and signal pipeline.
/// One git operation at a time on a bare clone, for the refresh and the launches.
pub(crate) mod clone_lock;
/// When the work a caller started must be done by.
pub mod deadline;
/// PR investigation worktree management.
pub mod fetch;
/// Whether a refresh came back with anything worth caching, for every cache writer.
pub mod freshness;
pub(crate) mod git;
/// Reading the goals `hub.toml` lists.
pub mod goals;
/// Runs the log queries `hub.toml` configures and turns what they find into signals.
pub mod monitoring;
/// Which pull requests a refresh found waiting on me.
pub mod pr_turns;
/// Asking every source at once, each within a time limit.
pub(crate) mod sources;
/// Unified status fetch across all configured signal sources.
pub mod status;
/// Removing a worktree only when nothing in it would be lost.
pub mod worktree_cleanup;

/// Private feature workflows (optional integrations).
#[cfg(feature = "private")]
// rustfmt opens this file whatever the features and fails without hub-private linked, so hub
// skips it and hub-private formats its own code.
#[rustfmt::skip]
pub mod private;
