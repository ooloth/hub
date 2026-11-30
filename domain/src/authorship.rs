//! Whether a pull request or issue is mine or someone else's, as a tab label shows it.

use crate::GitHubLogin;

/// Who opened a pull request or issue, relative to the `github_username` in `hub.toml`.
///
/// A Rex tab's label names the author only when it is someone else, because in my own
/// repositories it is always me (decision 035). Deciding that here, where both logins are known,
/// means a label can't show my own name, and can't swap the two logins.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Authorship {
    /// I opened it.
    Mine,
    /// Someone else opened it.
    Theirs(GitHubLogin),
}

impl Authorship {
    /// Whether `author` is `me`.
    ///
    /// GitHub logins are case-insensitive, so `Ooloth` in `hub.toml` is the account GitHub
    /// spells `ooloth`.
    #[must_use]
    pub fn of(author: GitHubLogin, me: &GitHubLogin) -> Self {
        if author.as_str().eq_ignore_ascii_case(me.as_str()) {
            Self::Mine
        } else {
            Self::Theirs(author)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Authorship;
    use crate::GitHubLogin;
    use rstest::rstest;

    fn login(raw: &str) -> GitHubLogin {
        GitHubLogin::parse(raw).unwrap()
    }

    #[rstest]
    #[case("ooloth")]
    #[case("Ooloth")]
    #[case("OOLOTH")]
    fn my_own_login_in_any_case_is_mine(#[case] author: &str) {
        assert_eq!(
            Authorship::of(login(author), &login("ooloth")),
            Authorship::Mine
        );
    }

    #[rstest]
    #[case("alice")]
    #[case("ooloth-bot")]
    #[case("oolot")]
    fn another_login_is_theirs(#[case] author: &str) {
        assert_eq!(
            Authorship::of(login(author), &login("ooloth")),
            Authorship::Theirs(login(author))
        );
    }
}
