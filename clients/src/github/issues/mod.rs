mod fetch;
mod labels;
mod mutations;

pub use fetch::{
    issues, IssueRead, Recovered, Renamed, RepoFailure, UnreadableIssues, UnreadableLinks,
};
pub use labels::set_issue_labels;
pub use mutations::dismiss_issue;
