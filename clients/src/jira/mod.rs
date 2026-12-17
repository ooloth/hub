//! Jira Cloud REST client: every issue in a project that is not done, read through Atlassian's
//! gateway.

/// The site's cloud ID, which names it in gateway URLs.
mod cloud_id;
/// The public read: the cloud ID, then the three searches, joined.
mod fetch;
/// How the three searches' answers become issues.
mod join;
/// One project's searches, read page by page.
mod search;
/// Jira's answers as they arrive.
mod wire;

pub use fetch::{issues, DEADLINE};
pub use join::{ProjectIssues, Recovered};
