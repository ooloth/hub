//! GitHub REST and GraphQL API clients.

mod ci;
mod dependabot_alerts;
mod graphql;
mod issues;
mod prs;
mod users;

pub use ci::ci_failures;
pub use dependabot_alerts::dependabot_alerts;
pub use issues::{
    dismiss_issue, epic, issues, set_issue_labels, EpicRead, IssueRead, PageErrors, Recovered,
    Renamed, RepoFailure, UnreadableIssues,
};
pub use prs::{external_prs, merge_pull_request, my_draft_prs, my_open_prs, prs_awaiting_review};
pub use users::unknown_authors;

use chrono::Utc;

fn age(created_at: &str) -> chrono::Duration {
    let Ok(created) = chrono::DateTime::parse_from_rfc3339(created_at) else {
        return chrono::Duration::zero();
    };
    let d = Utc::now() - created.to_utc();
    if d < chrono::Duration::zero() {
        chrono::Duration::zero()
    } else {
        d
    }
}
