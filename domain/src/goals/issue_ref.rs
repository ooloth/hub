use serde::{Deserialize, Serialize};

use crate::pr::RepoSlug;

/// Which issue this is, on whichever tracker holds it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IssueRef {
    /// A GitHub issue: its repository and number.
    GitHub {
        /// The repository the issue is in.
        repo: RepoSlug,
        /// The issue's number in that repository.
        number: u64,
    },
}

impl std::fmt::Display for IssueRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::GitHub { repo, number } => write!(f, "{repo}#{number}"),
        }
    }
}

impl std::str::FromStr for IssueRef {
    type Err = String;

    /// The GitHub issue `written` names, as `owner/repo#123`.
    fn from_str(written: &str) -> Result<Self, Self::Err> {
        let refused = || format!("{written:?} is not an issue: expected owner/repo#123");
        let (repo, number) = written.split_once('#').ok_or_else(refused)?;
        let plain = number.bytes().all(|b| b.is_ascii_digit()) && !number.starts_with('0');
        if !plain || repo.contains(char::is_whitespace) {
            return Err(refused());
        }
        Ok(Self::GitHub {
            repo: repo.parse().map_err(|_| refused())?,
            number: number.parse().map_err(|_| refused())?,
        })
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use rstest::rstest;

    use super::IssueRef;

    proptest! {
        #[test]
        fn an_issue_reads_back_as_it_was_written(
            written in "[A-Za-z0-9-]{1,12}/[A-Za-z0-9_-]{1,12}#[1-9][0-9]{0,9}",
        ) {
            prop_assert_eq!(written.parse::<IssueRef>().unwrap().to_string(), written);
        }

        #[test]
        fn whatever_is_read_reads_back_as_it_was_written(written in "[a-z/#0 +-]{0,12}") {
            if let Ok(issue) = written.parse::<IssueRef>() {
                prop_assert_eq!(issue.to_string(), written);
            }
        }
    }

    #[rstest]
    #[case::no_repo("#557")]
    #[case::no_owner("hub#557")]
    #[case::no_number("ooloth/hub#")]
    #[case::number_zero("ooloth/hub#0")]
    #[case::leading_zero("ooloth/hub#07")]
    #[case::signed("ooloth/hub#+7")]
    #[case::two_numbers("ooloth/hub#5#6")]
    #[case::spaces("ooloth/hub #557")]
    #[case::too_large("ooloth/hub#99999999999999999999")]
    #[case::url("https://github.com/ooloth/hub/issues/557")]
    fn anything_else_is_refused(#[case] written: &str) {
        assert!(written.parse::<IssueRef>().is_err());
    }
}
