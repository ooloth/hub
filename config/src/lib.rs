//! Configuration loading for hub — reads `hub.toml`, resolves credentials, and
//! exposes a typed [`Config`] used by the TUI and the daemon.

/// Raw TOML types that mirror the structure of `hub.toml`.
pub mod toml;

/// The workflows a project entry in `hub.toml` names, and the keys each one reads.
pub mod workflow_config;

/// The `[investigation]` section: what every investigation on this device receives.
pub mod investigation;

/// `hub.toml` as read, before any credential is resolved.
pub mod config_file;

/// The `[jira]` table and the credentials it needs.
pub mod jira;

/// Starting `op` as an ordinary child or as one that answers for itself.
mod op_process;

/// Reading one credential through `op`, and the fallback to a disclaimed `op`.
mod op_read;

/// How the `op` processes one resolution starts may answer to macOS.
pub mod op_responsibility;

/// What is on screen when an `op read` reaches its deadline.
mod screen_look;

/// Projects with every label settled, as the rest of hub sees them.
pub mod project;

/// Resolved, credential-injected configuration used at runtime.
pub mod resolved;

/// Whose pull requests each repository shows, settled from `hub.toml`'s author lists.
pub mod pr_authors;

/// Reads `HUB_PROFILE` from the environment.
pub mod profile;

/// Where hub starts review sessions on its own, from `hub.toml`.
mod auto_review;

/// Reads `HUB_AUTO_REVIEW` from the environment.
pub mod auto_review_switch;

pub use config_file::ConfigFile;
pub use op_responsibility::OpResponsibility;
pub use pr_authors::PrAuthors;
pub use project::{Project, Projects};
pub use resolved::{Config, Resolved};
/// Every `"default"` keyword in the schema is the default the code uses.
#[cfg(test)]
mod schema_defaults;
