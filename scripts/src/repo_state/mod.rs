//! Checks over the repository's own state, run by `just test`. See Decision 025.

/// Every workspace member has a README.
mod crate_readmes;
/// Only the store names the daemon health table.
mod daemon_health_writer;
/// The daemon's launchd PATH reaches every program the daemon runs.
mod daemon_tools;
/// No two decision records share a number.
mod decision_numbers;
/// No superseded decision is listed as a design to build.
mod decision_status;
/// `domain/` reads no ambient state.
mod domain_purity;
/// Only the clone lock's git runner starts git in code that ships.
mod git_runner;
/// Only `config` reads a `HUB_` environment variable in code that ships.
mod hub_env_reads;
/// Every workspace member inherits the workspace lints.
mod lint_inheritance;
/// Debug builds pack their debug information, so rebuilds leave no object files behind.
mod packed_debug_info;
/// Which files count as code that ships, for the checks over it.
mod shipped_code;
/// Every snapshot file is produced by a test.
mod snapshot_coverage;
/// No git hook's environment reaches the tests.
mod test_isolation;
/// The workspace's members, as cargo sees them.
mod workspace;
/// Only the worktree cleanup removes a worktree in code that ships.
mod worktree_removal;
