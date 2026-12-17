//! The commit-msg check: a commit's message names no term banned from hub.
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{bail, Context, Result};

use crate::banned_terms::{self, banned_terms_path, BannedTerms, Hit, TermList};
use crate::scanned_text::{ScannedText, TextOrigin};

/// The part of a commit message file that can be published: everything above the scissors line
/// `git commit -v` adds. Lines starting with `#` are kept, because `git commit -m` and `-F` keep
/// them.
fn kept_message(file: &str) -> String {
    file.lines()
        .take_while(|line| !line.starts_with("# ------------------------ >8"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every banned term in the message `file` holds, read from `path`.
fn hits(terms: &BannedTerms, path: &Path, file: &str) -> Vec<Hit> {
    terms.find_hits(&[ScannedText {
        origin: TextOrigin::File(path.to_path_buf()),
        text: kept_message(file),
    }])
}

/// Checks the commit message at `message` against the list for the repository in `repo`.
///
/// # Errors
/// Returns an error when git cannot say where the repository is, or a file cannot be read.
fn check(repo: &Path, message: &Path) -> Result<Vec<Hit>> {
    let output = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(repo)
        .output()
        .context("failed to run git rev-parse")?;
    if !output.status.success() {
        bail!(
            "git rev-parse failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let common_dir = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    let TermList::Present(terms) = banned_terms::load(&banned_terms_path(&common_dir))? else {
        return Ok(Vec::new());
    };
    let file = std::fs::read_to_string(message)
        .with_context(|| format!("failed to read the commit message at {}", message.display()))?;
    Ok(hits(&terms, message, &file))
}

/// Runs the check on the message file git hands the commit-msg hook.
pub(crate) fn run(message: &Path) -> ExitCode {
    let outcome = std::env::current_dir()
        .context("failed to read the current directory")
        .and_then(|dir| check(&dir, message));
    match outcome {
        Ok(hits) if hits.is_empty() => ExitCode::SUCCESS,
        Ok(hits) => {
            eprintln!("error: the commit message contains a term banned from the public hub repo:");
            for hit in &hits {
                eprintln!("  \"{}\"", hit.term);
            }
            eprintln!("  replace it with a generic word, such as PROJ for a project key");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("error: could not check the commit message for banned terms: {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(list: &str, file: &str) -> Vec<String> {
        hits(&BannedTerms::parse(list), Path::new("COMMIT_EDITMSG"), file)
            .iter()
            .map(|hit| hit.term.to_string())
            .collect()
    }

    #[test]
    fn a_message_naming_a_banned_term_is_refused_naming_the_term() {
        assert_eq!(
            found(
                "example.atlassian\nexact:PROJ\n",
                "seen live: jira issues (PROJ) failed\n"
            ),
            ["PROJ"]
        );
    }

    #[test]
    fn a_message_holding_an_exact_term_only_inside_a_word_or_in_another_case_passes() {
        assert_eq!(
            found("exact:PROJ\n", "HashPROJs and proj\n"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn the_diff_below_the_scissors_is_not_the_message() {
        let file = "a clean subject\n# ------------------------ >8 ------------------------\n+ PROJ in the diff\n";
        assert_eq!(found("exact:PROJ\n", file), Vec::<String>::new());
    }

    /// `git commit -m` and `-F` keep a line that starts with `#`, so it can be published.
    #[test]
    fn a_banned_term_on_a_line_starting_with_a_hash_is_refused() {
        let file = "a clean subject\n\n# PROJ named in a heading\n";
        assert_eq!(found("exact:PROJ\n", file), ["PROJ"]);
    }

    #[test]
    fn without_a_list_nothing_is_banned() {
        let dir = tempfile::tempdir().unwrap();
        let message = dir.path().join("COMMIT_EDITMSG");
        std::fs::write(&message, "PROJ\n").unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let init = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(init.success());

        assert_eq!(check(&repo, &message).unwrap(), Vec::<Hit>::new());
    }
}
