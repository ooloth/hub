//! The `reviewers` rows of a pull request's detail pane: who approved, asked for changes or only
//! commented, then who is still asked.
use domain::pr_activity::{Participant, Requested};
use domain::PullRequest;
use ratatui::{
    style::Style,
    text::{Line, Span},
};

use domain::pr_reviewer::Stance;

use crate::display::stance_symbol;

use super::pr_detail_columns::{KEY_GAP, KEY_WIDTH};
use super::{dim, stance_color, YELLOW};

/// The most lines one kind of reviewer takes, so a long list cannot push the fields below the
/// reviewers off the pane, which does not scroll.
const KIND_LINES_MAX: usize = 2;

/// The symbol for someone a review is still requested from.
const WAITING_SYMBOL: &str = "●";

/// One row for each kind of reviewer, under the label `reviewers`: everyone who approved, asked
/// for changes or only commented, then everyone still asked. Each kind's first line starts with its
/// symbol, and the kind is drawn in its colour. Its names wrap rather than being cut short, over at
/// most [`KIND_LINES_MAX`] lines, the last ending `+N more` when they do not all fit.
pub(super) fn reviewer_lines(pr: &PullRequest, width: usize) -> Vec<Line<'static>> {
    let reviewers = pr.activity.reviewers();
    let reviewed = Stance::ALL.iter().map(|&stance| {
        let names: Vec<String> = reviewers
            .iter()
            .filter(|reviewer| reviewer.stance == stance)
            .map(|reviewer| participant_name(&reviewer.by))
            .collect();
        (stance_symbol(stance), stance_color(stance), names)
    });
    let waiting = (
        WAITING_SYMBOL,
        YELLOW,
        requested_names(&pr.activity.requests),
    );
    let names_width = width.saturating_sub(KEY_WIDTH + KEY_GAP.len() + 2).max(1);
    let mut lines = Vec::new();
    for (symbol, color, names) in reviewed.chain([waiting]) {
        if names.is_empty() {
            continue;
        }
        let style = Style::default().fg(color);
        for (i, text) in capped_lines(&names, names_width).into_iter().enumerate() {
            let lead = match (lines.is_empty(), i) {
                (true, 0) => format!("{:<KEY_WIDTH$}", "reviewers"),
                _ => " ".repeat(KEY_WIDTH),
            };
            let marker = match i {
                0 => format!("{symbol} "),
                _ => "  ".to_string(),
            };
            lines.push(Line::from(vec![
                Span::styled(lead, dim()),
                Span::raw(KEY_GAP),
                Span::styled(format!("{marker}{text}"), style),
            ]));
        }
    }
    lines
}

fn participant_name(participant: &Participant) -> String {
    match participant {
        Participant::Me => "you".to_string(),
        Participant::Person(login) | Participant::Bot(login) => login.clone(),
    }
}

/// Who a review is still requested from: the teams counted together first, then each person or
/// bot by login, with me as `you`. hub's token cannot read a team's name, and a reviewer it cannot
/// see at all is almost always a team, so both count as one team each.
fn requested_names(requests: &[Requested]) -> Vec<String> {
    let teams = requests
        .iter()
        .filter(|request| matches!(request, Requested::Team(_)))
        .count();
    let team_label = match teams {
        0 => None,
        1 => Some("a team".to_string()),
        n => Some(format!("{n} teams")),
    };
    let logins = requests.iter().filter_map(|request| match request {
        Requested::Person(login) | Requested::Bot(login) => Some(login.clone()),
        Requested::Me => Some("you".to_string()),
        Requested::Team(_) => None,
    });
    team_label.into_iter().chain(logins).collect()
}

/// `names` wrapped to `width` in at most [`KIND_LINES_MAX`] lines. When they need more, as many
/// names as fit come first and `+N more` counts the rest.
///
/// Trying each shorter list in turn wraps the names once per name left out, which is quadratic in
/// the names of one kind. Those are at most 100, the most any of GitHub's review connections in
/// `clients/src/github/prs/activity.rs` reads, and only the selected pull request's pane is built.
fn capped_lines(names: &[String], width: usize) -> Vec<String> {
    let all = wrap_names(names, width);
    if all.len() <= KIND_LINES_MAX {
        return all;
    }
    let with_rest_counted = |shown: usize| {
        let mut kept: Vec<String> = names.iter().take(shown).cloned().collect();
        kept.push(format!("+{} more", names.len() - shown));
        wrap_names(&kept, width)
    };
    (0..names.len())
        .rev()
        .map(with_rest_counted)
        .find(|lines| lines.len() <= KIND_LINES_MAX)
        .unwrap_or_else(|| {
            with_rest_counted(0)
                .into_iter()
                .take(KIND_LINES_MAX)
                .collect()
        })
}

/// `names` joined by `, ` into lines at most `width` characters wide, breaking between names, and
/// inside a name only when it is wider than a whole line.
///
/// `unified::wrap_text` breaks at any space, so it would split a name such as `2 teams` across
/// two lines.
fn wrap_names(names: &[String], width: usize) -> Vec<String> {
    let last = names.len().saturating_sub(1);
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for (i, name) in names.iter().enumerate() {
        let token = if i == last {
            name.clone()
        } else {
            format!("{name},")
        };
        let token_len = token.chars().count();
        let current_len = current.chars().count();
        if current.is_empty() {
            current = token;
        } else if current_len + 1 + token_len <= width {
            current = format!("{current} {token}");
        } else {
            lines.push(std::mem::take(&mut current));
            current = token;
        }
        while current.chars().count() > width {
            let head: String = current.chars().take(width).collect();
            let tail: String = current.chars().skip(width).collect();
            lines.push(head);
            current = tail;
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

#[cfg(test)]
mod tests {
    use domain::pr_activity::{Participant, PrActivity, Requested};
    use domain::PullRequest;
    use ratatui::{style::Color, text::Line};
    use rstest::rstest;

    use super::{reviewer_lines, wrap_names};

    /// A pull request with `activity`, and nothing else that shows.
    fn reviewed(activity: PrActivity) -> PullRequest {
        PullRequest {
            activity,
            ..crate::test_support::pull_request()
        }
    }

    /// The reviewer rows for `pr`, `width` wide, each as its text and colour.
    fn rows(pr: &PullRequest, width: usize) -> Vec<(String, Option<Color>)> {
        reviewer_lines(pr, width)
            .iter()
            .map(|line: &Line| {
                let text: String = line
                    .spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect();
                let color = line.spans.iter().rev().find_map(|span| span.style.fg);
                (text.trim_end().to_string(), color)
            })
            .collect()
    }

    fn texts(pr: &PullRequest, width: usize) -> Vec<String> {
        rows(pr, width).into_iter().map(|(text, _)| text).collect()
    }

    fn people(logins: &[&str]) -> Vec<Participant> {
        logins
            .iter()
            .map(|login| Participant::Person((*login).to_string()))
            .collect()
    }

    #[test]
    fn the_reviewer_rows_are_left_out_when_nobody_reviewed_or_is_asked() {
        assert_eq!(rows(&reviewed(PrActivity::default()), 40), vec![]);
    }

    #[test]
    fn each_kind_of_reviewer_gets_a_row_of_names_in_its_colour() {
        assert_eq!(
            rows(&reviewed(crate::test_support::every_kind_of_reviewer()), 80),
            vec![
                (
                    "reviewers   ✓ Approved-0, Approved-1".to_string(),
                    Some(Color::Green)
                ),
                (
                    "            ✗ ChangesRequested-0".to_string(),
                    Some(Color::Red)
                ),
                (
                    "            ○ copilot-pull-request-reviewer, you, grace".to_string(),
                    Some(crate::render::LAVENDER)
                ),
                (
                    "            ● a team, tidy-dev".to_string(),
                    Some(crate::render::YELLOW)
                ),
            ]
        );
    }

    #[test]
    fn names_that_do_not_fit_wrap_under_the_first_name_instead_of_being_cut_short() {
        // 40 columns leave 26 for names after the label and the symbol.
        assert_eq!(
            texts(&reviewed(crate::test_support::every_kind_of_reviewer()), 40),
            vec![
                "reviewers   ✓ Approved-0, Approved-1",
                "            ✗ ChangesRequested-0",
                "            ○ copilot-pull-request-revie",
                "              wer, you, grace",
                "            ● a team, tidy-dev",
            ]
        );
    }

    /// `ada, bob` is 8 characters: it fills a line of 8 and needs two lines of 7.
    #[rstest]
    #[case::exactly_filling_the_line(8, vec!["ada, bob"])]
    #[case::one_character_short(7, vec!["ada,", "bob"])]
    fn names_wrap_only_once_they_overflow_the_line(
        #[case] width: usize,
        #[case] expected: Vec<&str>,
    ) {
        let names = vec!["ada".to_string(), "bob".to_string()];
        assert_eq!(wrap_names(&names, width), expected);
    }

    /// 26 columns leave 12 for names: `ada, bob,` and `cy, dee,` would fill both lines with two
    /// names still to come, so the second line counts what it cannot show.
    #[test]
    fn a_kind_too_long_for_two_lines_counts_the_names_left_out() {
        let pr = reviewed(PrActivity {
            commenters: people(&["ada", "bob", "cy", "dee", "eve", "fay"]),
            ..PrActivity::default()
        });

        assert_eq!(
            texts(&pr, 26),
            vec!["reviewers   ○ ada, bob,", "              cy, +3 more"]
        );
    }

    fn unseen() -> Requested {
        Requested::Team("an unseen reviewer".to_string())
    }

    fn person(login: &str) -> Requested {
        Requested::Person(login.to_string())
    }

    /// hub's token cannot read a team's name, and a reviewer it cannot see at all is almost always
    /// a team, so each counts as one team, ahead of the people asked.
    #[rstest]
    #[case::one_team(vec![Requested::Team("Team".to_string())], "a team")]
    #[case::two_unseen_and_a_person(vec![unseen(), person("grace"), unseen()], "2 teams, grace")]
    #[case::a_team_and_an_unseen_reviewer(vec![Requested::Team("Team".to_string()), unseen()], "2 teams")]
    #[case::people_only(vec![person("ada"), Requested::Bot("Copilot".to_string())], "ada, Copilot")]
    #[case::me(vec![unseen(), person("ada"), Requested::Me], "a team, ada, you")]
    fn requested_teams_are_counted_together_ahead_of_people(
        #[case] requests: Vec<Requested>,
        #[case] expected: &str,
    ) {
        let pr = reviewed(PrActivity {
            requests,
            ..PrActivity::default()
        });

        assert_eq!(
            rows(&pr, 80),
            vec![(
                format!("reviewers   ● {expected}"),
                Some(crate::render::YELLOW)
            )]
        );
    }
}
