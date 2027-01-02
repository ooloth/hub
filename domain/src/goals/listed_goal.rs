use serde::{Deserialize, Serialize};

use super::IssueRef;
use crate::jira::JiraIssueKey;

/// One entry of the goals list in `hub.toml`, as far as its text says which epic it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListedGoal {
    /// A GitHub issue, such as `owner/repo#123`.
    GitHub(IssueRef),
    /// A Jira issue, such as `PROJ-12`, which hub can't read as a goal yet.
    Jira(JiraIssueKey),
    /// Anything else: a string as written, or another value as TOML prints it.
    Unrecognized(String),
}

impl ListedGoal {
    /// What `written` names.
    #[must_use]
    pub fn parse(written: &str) -> Self {
        if let Ok(issue) = written.parse::<IssueRef>() {
            return Self::GitHub(issue);
        }
        match JiraIssueKey::parse(written) {
            Ok(key) => Self::Jira(key),
            Err(_) => Self::Unrecognized(written.to_string()),
        }
    }
}

impl std::fmt::Display for ListedGoal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::GitHub(issue) => issue.fmt(f),
            Self::Jira(key) => key.fmt(f),
            Self::Unrecognized(written) => f.write_str(written),
        }
    }
}

/// Why the goals list in `hub.toml` could not be read at all.
///
/// It holds nothing the file says, because the file can hold credentials and this reaches the
/// cache and the screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GoalListProblem {
    /// The file could not be read.
    FileUnreadable {
        /// Why, as the failed read said.
        reason: String,
    },
    /// The file is not valid TOML.
    InvalidToml {
        /// Where the parser stopped, counted from 1. The mistake can be on an earlier line.
        line: usize,
    },
    /// `[goals]` is not a table with a list called `active`.
    WrongShape,
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::pr::RepoSlug;

    #[rstest]
    #[case::github("ooloth/hub#557", ListedGoal::GitHub(IssueRef::GitHub {
        repo: RepoSlug::new("ooloth", "hub"),
        number: 557,
    }))]
    #[case::jira("PROJ-12", ListedGoal::Jira(JiraIssueKey::parse("PROJ-12").unwrap()))]
    #[case::no_number("ooloth/hub", ListedGoal::Unrecognized("ooloth/hub".to_string()))]
    #[case::words("hub 557", ListedGoal::Unrecognized("hub 557".to_string()))]
    #[case::empty("", ListedGoal::Unrecognized(String::new()))]
    fn an_entry_names_the_issue_its_text_does(#[case] written: &str, #[case] goal: ListedGoal) {
        assert_eq!(ListedGoal::parse(written), goal);
        assert_eq!(goal.to_string(), written);
    }
}
