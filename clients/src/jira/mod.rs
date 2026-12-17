//! Jira Cloud REST client: every unresolved issue in a project, read through Atlassian's gateway.

/// The searches one project's issues are read with, and how their answers become issues.
mod fetch;

pub use fetch::issues;
