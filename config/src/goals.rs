//! The goals list, from `[goals] active` in `hub.toml`.
//!
//! It is read apart from the rest of the file, each time it is asked for, and [`crate::Config`]
//! doesn't hold it: every refresh reads it as it starts, so a change needs no restart, and an
//! entry or a table written wrongly can't stop hub starting. Only a file that isn't TOML does.

use domain::goals::{GoalListProblem, ListedGoal};

/// The goals `hub.toml` in the working directory lists, each once, in its order.
///
/// An entry that names no issue is still in the list, so it hides no other goal. No `[goals]`
/// table and an empty list both read as no goals.
///
/// # Errors
/// Returns why the list as a whole can't be read.
pub fn read() -> Result<Vec<ListedGoal>, GoalListProblem> {
    read_from("hub.toml")
}

/// Reads the goals listed in the file at `path`, as [`read`] does.
fn read_from(path: &str) -> Result<Vec<ListedGoal>, GoalListProblem> {
    let content =
        std::fs::read_to_string(path).map_err(|error| GoalListProblem::FileUnreadable {
            reason: error.to_string(),
        })?;
    listed(&content)
}

/// The goals listed in `content`, the text of a `hub.toml`.
fn listed(content: &str) -> Result<Vec<ListedGoal>, GoalListProblem> {
    let file: toml::Table = content
        .parse()
        .map_err(|error: toml::de::Error| invalid_toml(content, &error))?;
    let Some(table) = file.get("goals") else {
        return Ok(Vec::new());
    };
    let Some(entries) = table.get("active").and_then(toml::Value::as_array) else {
        return Err(GoalListProblem::WrongShape);
    };
    let mut goals = Vec::new();
    for entry in entries {
        let goal = match entry {
            toml::Value::String(written) => ListedGoal::parse(written),
            other => ListedGoal::Unrecognized(other.to_string()),
        };
        if !goals.contains(&goal) {
            goals.push(goal);
        }
    }
    Ok(goals)
}

/// Where `content` stops being TOML. The parser's own message quotes the line, which can hold a
/// credential, so only its number is kept.
fn invalid_toml(content: &str, error: &toml::de::Error) -> GoalListProblem {
    let before = match error.span() {
        Some(span) => content.get(..span.start).unwrap_or(content),
        None => content,
    };
    GoalListProblem::InvalidToml {
        line: before.matches('\n').count() + 1,
    }
}

#[cfg(test)]
mod tests {
    use domain::goals::IssueRef;
    use proptest::prelude::*;
    use rstest::rstest;

    use super::*;

    const CREDENTIALS: &str =
        "[credentials]\ngithub_token = \"tok\"\ngithub_username = \"user\"\n\n";

    fn issue(written: &str) -> ListedGoal {
        ListedGoal::GitHub(written.parse::<IssueRef>().unwrap())
    }

    fn unrecognized(written: &str) -> ListedGoal {
        ListedGoal::Unrecognized(written.to_string())
    }

    #[test]
    fn goals_are_listed_in_the_files_order() {
        assert_eq!(
            listed("[goals]\nactive = [\"o/r#2\", \"o/r#1\"]"),
            Ok(vec![issue("o/r#2"), issue("o/r#1")])
        );
    }

    #[test]
    fn a_goal_listed_twice_counts_once_whatever_its_case() {
        assert_eq!(
            listed("[goals]\nactive = [\"o/r#1\", \"O/R#1\", \"x\", \"x\"]"),
            Ok(vec![issue("o/r#1"), unrecognized("x")])
        );
    }

    #[test]
    fn an_entry_hub_cannot_use_leaves_the_others_listed() {
        assert_eq!(
            listed("[goals]\nactive = [\"hub 5\", 557, { epic = \"o/r#3\" }, \"o/r#1\"]"),
            Ok(vec![
                unrecognized("hub 5"),
                unrecognized("557"),
                unrecognized("{ epic = \"o/r#3\" }"),
                issue("o/r#1"),
            ])
        );
    }

    #[rstest]
    #[case::no_table("")]
    #[case::an_empty_list("[goals]\nactive = []")]
    fn listing_nothing_reads_as_no_goals(#[case] content: &str) {
        assert_eq!(listed(content), Ok(vec![]));
    }

    #[rstest]
    #[case::not_a_list("[goals]\nactive = \"o/r#1\"")]
    #[case::a_misspelled_key("[goals]\nactve = [\"o/r#1\"]")]
    #[case::not_a_table("goals = 3")]
    fn a_table_without_a_list_called_active_has_the_wrong_shape(#[case] content: &str) {
        assert_eq!(listed(content), Err(GoalListProblem::WrongShape));
    }

    #[rstest]
    #[case::no_quotes("a = 1\n[goals]\nactive = [o/r#1]", 3)]
    #[case::no_comma("[goals]\nactive = [\"a\" \"b\"]", 2)]
    fn broken_toml_names_its_line(#[case] content: &str, #[case] line: usize) {
        assert_eq!(listed(content), Err(GoalListProblem::InvalidToml { line }));
    }

    #[test]
    fn a_missing_file_says_why_it_cannot_be_read() {
        let Err(GoalListProblem::FileUnreadable { reason }) = read_from("/nonexistent/hub.toml")
        else {
            panic!("a missing file has no list");
        };
        assert!(reason.contains("No such file"), "{reason}");
    }

    /// Everything hub itself reads from the file still loads, so none of these stop it starting.
    #[rstest]
    #[case::misspelled_entry("[goals]\nactive = [\"hub 5\"]")]
    #[case::not_text("[goals]\nactive = [557]")]
    #[case::not_a_list("[goals]\nactive = \"o/r#1\"")]
    #[case::a_misspelled_key("[goals]\nactve = [\"o/r#1\"]")]
    fn a_mistake_in_the_list_never_stops_hub_reading_its_config(#[case] goals: &str) {
        assert!(crate::toml::parse(&format!("{CREDENTIALS}{goals}")).is_ok());
    }

    proptest! {
        /// A credential's own line, broken in different ways, reaches the problem as a number.
        #[test]
        fn no_problem_quotes_a_credential(
            secret in "[A-Za-z0-9]{16}",
            broken in prop::sample::select(vec![
                "github_token = \"SECRET", "github_token = SECRET", "SECRET", "a = [\"SECRET\"",
            ]),
        ) {
            let content = format!("[credentials]\n{}\n", broken.replace("SECRET", &secret));
            let problem = listed(&content);
            prop_assert!(matches!(problem, Err(GoalListProblem::InvalidToml { .. })), "{problem:?}");
            let shown = format!("{problem:?}");
            prop_assert!(!shown.contains(&secret));
        }
    }
}
