use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::scanned_text::{ScannedText, TextOrigin};

/// One term that must never appear in anything posted to hub's public GitHub, or committed to it.
///
/// Trimmed and non-empty. [`BannedTerm::parse`] is the only constructor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BannedTerm {
    /// A plain line: matched anywhere, in any case. Held lowercased.
    Anywhere(String),
    /// An `exact:` line: matched only in the case written, and only as a whole word, so a
    /// neighbouring ASCII letter or digit breaks the match. It suits a term that is also an
    /// ordinary word, such as a short project key.
    Exact(String),
}

impl BannedTerm {
    /// A term from one line of the list, or `None` for a blank line.
    pub(crate) fn parse(line: &str) -> Option<Self> {
        let line = line.trim();
        let term = match line.strip_prefix("exact:") {
            Some(exact) => Self::Exact(exact.trim().to_string()),
            None => Self::Anywhere(line.to_lowercase()),
        };
        (!term.text().is_empty()).then_some(term)
    }

    fn text(&self) -> &str {
        match self {
            Self::Anywhere(text) | Self::Exact(text) => text,
        }
    }

    /// Whether the term appears in `text`, whose lowercased form is `lowered`.
    fn is_in(&self, text: &str, lowered: &str) -> bool {
        match self {
            Self::Anywhere(term) => lowered.contains(term.as_str()),
            Self::Exact(term) => text.match_indices(term.as_str()).any(|(start, found)| {
                let before = text[..start].chars().next_back();
                let after = text[start + found.len()..].chars().next();
                !before.is_some_and(|c| c.is_ascii_alphanumeric())
                    && !after.is_some_and(|c| c.is_ascii_alphanumeric())
            }),
        }
    }
}

impl fmt::Display for BannedTerm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.text())
    }
}

/// The banned-terms list hub-private keeps beside this checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BannedTerms(Vec<BannedTerm>);

/// Whether this checkout has a list at all. Without hub-private there is nothing to ban.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TermList {
    Absent,
    Present(BannedTerms),
}

/// A banned term found in text hub would publish: a post, a staged file or a commit message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hit {
    pub(crate) term: BannedTerm,
    pub(crate) origin: TextOrigin,
}

impl BannedTerms {
    /// Parses the list's contents, one term per line.
    pub(crate) fn parse(contents: &str) -> Self {
        Self(contents.lines().filter_map(BannedTerm::parse).collect())
    }

    /// Every banned term in every piece of text, in list order then text order.
    pub(crate) fn find_hits(&self, texts: &[ScannedText]) -> Vec<Hit> {
        let lowered: Vec<(&TextOrigin, &str, String)> = texts
            .iter()
            .map(|scanned| {
                (
                    &scanned.origin,
                    scanned.text.as_str(),
                    scanned.text.to_lowercase(),
                )
            })
            .collect();
        self.0
            .iter()
            .flat_map(|term| {
                lowered
                    .iter()
                    .filter(|(_, text, lower)| term.is_in(text, lower))
                    .map(|(origin, _, _)| Hit {
                        term: term.clone(),
                        origin: (*origin).clone(),
                    })
            })
            .collect()
    }
}

/// Where the banned-terms list lives for the repository whose shared git directory is
/// `common_dir`: beside the main checkout, which a worktree's own top level is not.
pub(crate) fn banned_terms_path(common_dir: &Path) -> PathBuf {
    let checkout = common_dir.parent().unwrap_or(common_dir);
    let beside = checkout.parent().unwrap_or(checkout);
    beside.join("hub-private/scripts/blocked-terms.txt")
}

/// Reads the list at `path`.
///
/// # Errors
/// Returns an error when the list exists but cannot be read. A missing list is
/// [`TermList::Absent`], not an error.
pub(crate) fn load(path: &Path) -> Result<TermList> {
    match std::fs::read_to_string(path) {
        Ok(contents) => Ok(TermList::Present(BannedTerms::parse(&contents))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(TermList::Absent),
        Err(error) => Err(error)
            .with_context(|| format!("failed to read the banned-terms list at {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_lives_beside_the_checkout_that_owns_the_git_directory() {
        assert_eq!(
            banned_terms_path(Path::new("/code/hub/.git")),
            PathBuf::from("/code/hub-private/scripts/blocked-terms.txt")
        );
    }

    fn command_text(text: &str) -> ScannedText {
        ScannedText {
            origin: TextOrigin::Command,
            text: text.to_string(),
        }
    }

    fn term(s: &str) -> BannedTerm {
        BannedTerm::parse(s).unwrap()
    }

    #[test]
    fn the_list_skips_blank_lines_and_folds_case() {
        let terms = BannedTerms::parse("Alpha\n\n  beta  \n\t\n");

        assert_eq!(terms, BannedTerms(vec![term("alpha"), term("beta")]));
    }

    #[test]
    fn a_blank_line_is_not_a_term() {
        assert_eq!(BannedTerm::parse("   "), None);
        assert_eq!(BannedTerm::parse("exact:  "), None);
    }

    #[test]
    fn an_exact_line_keeps_its_case() {
        assert_eq!(
            BannedTerm::parse("  exact:PROJ "),
            Some(BannedTerm::Exact("PROJ".to_string()))
        );
    }

    fn hits(list: &str, text: &str) -> usize {
        BannedTerms::parse(list)
            .find_hits(&[command_text(text)])
            .len()
    }

    #[rstest::rstest]
    #[case::alone("PROJ", 1)]
    #[case::in_parentheses("jira issues (PROJ) failed", 1)]
    #[case::before_a_hyphen("PROJ-12", 1)]
    #[case::inside_a_longer_word("HashPROJs", 0)]
    #[case::after_a_digit("2PROJ", 0)]
    #[case::other_case("proj", 0)]
    #[case::second_occurrence_whole("PROJECT and PROJ", 1)]
    fn an_exact_term_matches_only_as_a_whole_word_in_its_case(
        #[case] text: &str,
        #[case] expected: usize,
    ) {
        assert_eq!(hits("exact:PROJ", text), expected);
    }

    #[test]
    fn a_plain_term_still_matches_anywhere_in_any_case() {
        assert_eq!(hits("alpha", "XALPHAX"), 1);
    }

    #[test]
    fn a_missing_list_means_nothing_is_banned() {
        let dir = tempfile::tempdir().unwrap();

        let list = load(&dir.path().join("blocked-terms.txt")).unwrap();

        assert_eq!(list, TermList::Absent);
    }

    #[test]
    fn a_list_that_exists_but_cannot_be_read_is_an_error() {
        let dir = tempfile::tempdir().unwrap();

        assert!(load(dir.path()).is_err());
    }

    #[test]
    fn a_present_list_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blocked-terms.txt");
        std::fs::write(&path, "alpha\n").unwrap();

        let list = load(&path).unwrap();

        assert_eq!(list, TermList::Present(BannedTerms(vec![term("alpha")])));
    }

    #[test]
    fn a_term_is_found_whatever_its_case_in_the_text() {
        let terms = BannedTerms::parse("alpha");

        let hits = terms.find_hits(&[command_text("posting about ALPHA today")]);

        assert_eq!(
            hits,
            vec![Hit {
                term: term("alpha"),
                origin: TextOrigin::Command,
            }]
        );
    }

    #[test]
    fn a_hit_says_which_file_it_came_from() {
        let terms = BannedTerms::parse("alpha");
        let file = ScannedText {
            origin: TextOrigin::File("/tmp/body.md".into()),
            text: "alpha".to_string(),
        };

        let hits = terms.find_hits(&[command_text("clean"), file]);

        assert_eq!(
            hits.iter().map(|h| h.origin.clone()).collect::<Vec<_>>(),
            vec![TextOrigin::File("/tmp/body.md".into())]
        );
    }

    #[test]
    fn clean_text_has_no_hits() {
        let terms = BannedTerms::parse("alpha\nbeta");

        assert_eq!(
            terms.find_hits(&[command_text("nothing to see")]),
            Vec::<Hit>::new()
        );
    }
}
