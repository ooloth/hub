//! Whether hub trusts a pull request's author enough to start a review session on its own.

use serde::{Deserialize, Serialize};

/// An author whose pull requests hub may start a review session for without a keypress
/// (decision 036).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TrustedAuthor {
    /// GitHub's `OWNER`: the owner of the repository.
    Owner,
    /// GitHub's `MEMBER`: a member of the organization that owns the repository.
    Member,
    /// GitHub's `COLLABORATOR`: invited to collaborate on the repository.
    Collaborator,
    /// Dependabot, which GitHub reports as a `CONTRIBUTOR` (read on hub#452, 2026-12-16), so it is
    /// recognised by its account instead.
    Dependabot,
}

/// What GitHub reports a pull request's author is to its repository, as `authorAssociation`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum GitHubAssociation {
    /// The value GitHub reported, such as `CONTRIBUTOR`.
    Reported(String),
    /// A pull request cached before hub read the association.
    NotRead,
}

impl std::fmt::Display for GitHubAssociation {
    /// The association as the detail pane names it, such as `contributor` or
    /// `first time contributor`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Reported(raw) => f.write_str(&raw.to_lowercase().replace('_', " ")),
            Self::NotRead => f.write_str("association not read"),
        }
    }
}

/// How far hub trusts a pull request's author.
///
/// Parsed where GitHub's answer is read. An association hub does not know reads as untrusted, so
/// a value GitHub adds later cannot start a session (decision 036).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum AuthorTrust {
    /// An owner, member or collaborator of the repository, or Dependabot.
    Trusted(TrustedAuthor),
    /// Anyone else, with what GitHub reported, for the detail pane.
    Untrusted(GitHubAssociation),
}

impl Default for AuthorTrust {
    /// A pull request cached before hub read its author's association, which reads as untrusted
    /// until the next refresh reads it.
    fn default() -> Self {
        Self::Untrusted(GitHubAssociation::NotRead)
    }
}

/// The login GraphQL gives Dependabot's app, without the `[bot]` the REST API adds.
const DEPENDABOT: &str = "dependabot";

impl AuthorTrust {
    /// The trust GitHub's answer gives an author: their `authorAssociation`, and their account's
    /// `__typename` and `login`, `None` for a deleted account.
    #[must_use]
    pub fn parse(association: &str, author: Option<(&str, &str)>) -> Self {
        if let Some(("Bot", login)) = author {
            if login.eq_ignore_ascii_case(DEPENDABOT) {
                return Self::Trusted(TrustedAuthor::Dependabot);
            }
        }
        match association {
            "OWNER" => Self::Trusted(TrustedAuthor::Owner),
            "MEMBER" => Self::Trusted(TrustedAuthor::Member),
            "COLLABORATOR" => Self::Trusted(TrustedAuthor::Collaborator),
            other => Self::Untrusted(GitHubAssociation::Reported(other.to_string())),
        }
    }

    /// Whether hub may start a review session on this author's pull request on its own.
    #[must_use]
    pub const fn is_trusted(&self) -> bool {
        matches!(self, Self::Trusted(_))
    }
}

#[cfg(test)]
mod tests {
    use super::{AuthorTrust, GitHubAssociation, TrustedAuthor};
    use rstest::rstest;

    #[rstest]
    #[case::owner("OWNER", Some(("User", "ooloth")), AuthorTrust::Trusted(TrustedAuthor::Owner))]
    #[case::member("MEMBER", Some(("User", "alice")), AuthorTrust::Trusted(TrustedAuthor::Member))]
    #[case::collaborator(
        "COLLABORATOR",
        Some(("User", "bob")),
        AuthorTrust::Trusted(TrustedAuthor::Collaborator)
    )]
    #[case::dependabot(
        "CONTRIBUTOR",
        Some(("Bot", "dependabot")),
        AuthorTrust::Trusted(TrustedAuthor::Dependabot)
    )]
    #[case::a_contributor(
        "CONTRIBUTOR",
        Some(("User", "carol")),
        AuthorTrust::Untrusted(GitHubAssociation::Reported("CONTRIBUTOR".to_string()))
    )]
    #[case::a_user_named_dependabot(
        "NONE",
        Some(("User", "dependabot")),
        AuthorTrust::Untrusted(GitHubAssociation::Reported("NONE".to_string()))
    )]
    #[case::another_bot(
        "CONTRIBUTOR",
        Some(("Bot", "renovate")),
        AuthorTrust::Untrusted(GitHubAssociation::Reported("CONTRIBUTOR".to_string()))
    )]
    #[case::an_unknown_value(
        "MAINTAINER",
        Some(("User", "dave")),
        AuthorTrust::Untrusted(GitHubAssociation::Reported("MAINTAINER".to_string()))
    )]
    #[case::a_deleted_account(
        "NONE",
        None,
        AuthorTrust::Untrusted(GitHubAssociation::Reported("NONE".to_string()))
    )]
    fn an_author_is_trusted_only_as_an_owner_member_collaborator_or_dependabot(
        #[case] association: &str,
        #[case] author: Option<(&str, &str)>,
        #[case] expected: AuthorTrust,
    ) {
        assert_eq!(AuthorTrust::parse(association, author), expected);
    }

    #[test]
    fn a_pull_request_cached_before_hub_read_its_author_is_untrusted() {
        let trust: AuthorTrust = serde_json::from_str("\"NotRead\"").unwrap_or_default();
        assert!(!trust.is_trusted());
        assert!(!AuthorTrust::default().is_trusted());
    }

    #[rstest]
    #[case(GitHubAssociation::Reported("CONTRIBUTOR".to_string()), "contributor")]
    #[case(
        GitHubAssociation::Reported("FIRST_TIME_CONTRIBUTOR".to_string()),
        "first time contributor"
    )]
    #[case(GitHubAssociation::NotRead, "association not read")]
    fn an_association_reads_as_the_detail_pane_names_it(
        #[case] association: GitHubAssociation,
        #[case] expected: &str,
    ) {
        assert_eq!(association.to_string(), expected);
    }
}
