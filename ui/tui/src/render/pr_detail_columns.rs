use domain::pr_activity::{Participant, Requested};
use domain::{CiStatus, PullRequest, ReviewStatus};
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

use crate::display::{format_age_short, merge_blocker_word, stance_symbol, STANCES};

use super::{dim, stance_color, YELLOW};

/// Metadata lines for the right column of the two-column PR detail pane.
///
/// Returned in one order for every pull request: author, diff, status, blocker (if any), checks, a
/// reviewers row per kind of reviewer (if any), comments, updated, repo, branch — then a separator
/// and the per-file list. Files that don't fit within `available_height` are
/// clipped with a "+N more…" hint.
pub(super) fn pr_right_column_lines(
    pr: &PullRequest,
    width: usize,
    available_height: usize,
    separator_style: Style,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();

    lines.push(field_row_plain("author", &format!("@{}", pr.author)));

    let additions: u32 = pr.changed_files.iter().map(|f| f.additions).sum();
    let deletions: u32 = pr.changed_files.iter().map(|f| f.deletions).sum();
    let mut diff = diff_spans(additions, deletions);
    diff.push(Span::raw(format!(" in {} files", pr.total_changed_files)));
    lines.push(field_row_spans("diff", diff));

    lines.push(field_row_spans(
        "status",
        review_status_spans(pr.review_status(), !pr.activity.reviewers().is_empty()),
    ));

    if let Some(blocker) = pr.merge_readiness.blocker() {
        lines.push(field_row_spans(
            "blocker",
            vec![Span::styled(
                merge_blocker_word(blocker),
                Style::default().fg(Color::Red),
            )],
        ));
    }

    lines.push(field_row_spans("checks", check_status_spans(pr.ci_status)));

    lines.extend(reviewer_lines(pr, width));

    let comment_label = match pr.comment_count {
        1 => "1 comment".to_string(),
        n => format!("{n} comments"),
    };
    lines.push(field_row_plain("comments", &comment_label));

    lines.push(field_row_plain(
        "updated",
        &format!("{} ago", format_age_short(pr.age)),
    ));
    lines.push(field_row_plain("repo", &pr.repo.to_string()));
    lines.push(field_row_plain("branch", &pr.head_branch));

    // Separator + per-file list, clipped to available space.
    let separator_overhead = 2; // blank line + separator line
    let used = lines.len() + separator_overhead;
    let space_for_files = available_height.saturating_sub(used);
    if space_for_files > 0 && !pr.changed_files.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "─".repeat(width.max(1)),
            separator_style,
        )));
        let all_files = file_lines(&pr.changed_files, width);
        let total = all_files.len();
        if total <= space_for_files {
            lines.extend(all_files);
        } else {
            let visible = space_for_files.saturating_sub(1).max(1);
            lines.extend(all_files.into_iter().take(visible));
            let hidden = total - visible;
            lines.push(Line::from(Span::styled(format!("+{hidden} more…"), dim())));
        }
    }

    lines
}

/// How wide a field's label is, the longest label (`reviewers`) included.
const KEY_WIDTH: usize = 9;

/// The gap between a field's label and its value.
const KEY_GAP: &str = "   ";

fn field_row_plain(key: &str, value: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{key:<KEY_WIDTH$}"), dim()),
        Span::raw(format!("{KEY_GAP}{value}")),
    ])
}

fn field_row_spans(key: &str, value_spans: Vec<Span<'static>>) -> Line<'static> {
    let mut spans = vec![
        Span::styled(format!("{key:<KEY_WIDTH$}"), dim()),
        Span::raw(KEY_GAP),
    ];
    spans.extend(value_spans);
    Line::from(spans)
}

/// One row for each kind of reviewer, under the label `reviewers`: everyone who approved, asked
/// for changes or only commented, then everyone still asked. Each row starts with its kind's
/// symbol, is drawn in its kind's colour, and wraps its names rather than cutting them short.
fn reviewer_lines(pr: &PullRequest, width: usize) -> Vec<Line<'static>> {
    let reviewers = pr.activity.reviewers();
    let reviewed = STANCES.iter().map(|&stance| {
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
        for (i, text) in wrap_names(&names, names_width).into_iter().enumerate() {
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

/// The symbol for someone a review is still requested from.
const WAITING_SYMBOL: &str = "●";

fn participant_name(participant: &Participant) -> String {
    match participant {
        Participant::Me => "you".to_string(),
        Participant::Person(login) | Participant::Bot(login) => login.clone(),
    }
}

/// Who a review is still requested from: the teams counted together first, then each person or
/// bot by login, with me as `you`. hub's token cannot read a team's name, and a reviewer it cannot see at all is
/// almost always a team, so both count as one team each.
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

/// `names` joined by `, ` into lines at most `width` characters wide, breaking between names, and
/// inside a name only when it is wider than a whole line.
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

fn diff_spans(additions: u32, deletions: u32) -> Vec<Span<'static>> {
    vec![
        Span::styled(format!("+{additions}"), Style::default().fg(Color::Green)),
        Span::raw(" "),
        Span::styled(format!("−{deletions}"), Style::default().fg(Color::Red)),
    ]
}

fn check_status_spans(ci: Option<CiStatus>) -> Vec<Span<'static>> {
    match ci {
        Some(CiStatus::Success) => {
            vec![Span::styled("✓ passing", Style::default().fg(Color::Green))]
        }
        Some(CiStatus::Failure) => vec![Span::styled("✗ failing", Style::default().fg(Color::Red))],
        Some(CiStatus::Pending) => vec![Span::styled(
            "⏳ pending",
            Style::default().fg(Color::Yellow),
        )],
        Some(CiStatus::Neutral) => vec![Span::styled("○ neutral", dim())],
        None => vec![Span::styled("(none)", dim())],
    }
}

/// The `status` row: GitHub's verdict on the pull request, or, when nobody has given one, whether
/// anyone has `reviewed` it at all.
fn review_status_spans(status: ReviewStatus, reviewed: bool) -> Vec<Span<'static>> {
    match status {
        ReviewStatus::Approved => {
            vec![Span::styled("Approved", Style::default().fg(Color::Green))]
        }
        ReviewStatus::ChangesRequested => {
            vec![Span::styled(
                "Changes requested",
                Style::default().fg(Color::Red),
            )]
        }
        ReviewStatus::NoReviews if reviewed => vec![Span::styled("Not approved", dim())],
        ReviewStatus::NoReviews => vec![Span::styled("0 reviews", dim())],
    }
}

fn file_lines(files: &[domain::ChangedFile], width: usize) -> Vec<Line<'static>> {
    if files.is_empty() {
        return vec![Line::from(Span::styled("(no files)", dim()))];
    }
    let max_path_len = files
        .iter()
        .map(|f| f.path.chars().count())
        .max()
        .unwrap_or(0);
    let path_col = max_path_len.min(width.saturating_sub(20).max(20));
    files
        .iter()
        .map(|f| {
            let path = truncate(&f.path, path_col);
            let mut spans = vec![Span::raw(format!("{path:<path_col$}  "))];
            spans.extend(diff_spans(f.additions, f.deletions));
            Line::from(spans)
        })
        .collect()
}

fn truncate(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        s.to_string()
    } else if max <= 1 {
        s.chars().take(max).collect()
    } else {
        let mut t: String = chars.get(..max - 1).unwrap_or_default().iter().collect();
        t.push('…');
        t
    }
}

#[cfg(test)]
mod tests {
    use super::{diff_spans, dim, file_lines, pr_right_column_lines, truncate};
    use chrono::Duration;
    use domain::pr_activity::{Participant, PrActivity, Requested};
    use domain::{
        ChangedFile, CiStatus, MergeBlocker, MergeReadiness, PrKind, PullRequest, ReviewDecision,
        Urgency,
    };
    use ratatui::{style::Color, text::Line};
    use rstest::rstest;

    fn line_text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn diff_spans_additions_are_green_and_deletions_are_red() {
        let spans = diff_spans(10, 5);
        assert_eq!(spans[0].content, "+10");
        assert_eq!(spans[0].style.fg, Some(Color::Green));
        assert_eq!(spans[2].content, "−5");
        assert_eq!(spans[2].style.fg, Some(Color::Red));
    }

    #[test]
    fn truncate_returns_original_when_fits() {
        assert_eq!(truncate("hello", 10), "hello");
    }

    #[test]
    fn truncate_uses_ellipsis_when_too_long() {
        assert_eq!(truncate("hello world", 8), "hello w…");
    }

    #[test]
    fn file_lines_returns_placeholder_when_no_files() {
        let lines = file_lines(&[], 80);
        assert_eq!(lines.len(), 1);
        assert!(line_text(&lines[0]).contains("(no files)"));
    }

    #[test]
    fn file_lines_renders_path_and_diff_totals() {
        let files = vec![ChangedFile {
            path: "workflows/src/agent.rs".to_string(),
            additions: 24,
            deletions: 3,
            patch: domain::FilePatch::NoDiff,
        }];
        let lines = file_lines(&files, 80);
        let text = line_text(&lines[0]);
        assert!(text.contains("workflows/src/agent.rs"));
        assert!(text.contains("+24 −3"));
    }

    // --- pr_right_column_lines ---

    fn pr_with_all_fields() -> PullRequest {
        PullRequest {
            number: 42,
            title: "feat: add two-column PR detail".to_string(),
            url: "https://github.com/ooloth/hub/pull/42".to_string(),
            age: Duration::days(3),
            urgency: Urgency::High,
            kind: PrKind::ToReview,
            author: "alice".to_string(),
            review_decision: Some(ReviewDecision::Approved),
            comment_count: 5,
            head_branch: "feat/two-col".to_string(),
            body: Some("Some description.".to_string()),
            ci_status: Some(CiStatus::Success),
            changed_files: vec![
                ChangedFile {
                    path: "ui/tui/src/render/mod.rs".to_string(),
                    additions: 30,
                    deletions: 10,
                    patch: domain::FilePatch::NoDiff,
                },
                ChangedFile {
                    path: "ui/tui/src/render/pr_detail_columns.rs".to_string(),
                    additions: 80,
                    deletions: 5,
                    patch: domain::FilePatch::NoDiff,
                },
            ],
            total_changed_files: 2,
            merge_readiness: MergeReadiness::Blocked(MergeBlocker::Conflict),
            activity: every_kind_of_reviewer(),
            ..crate::test_support::pull_request()
        }
    }

    /// Two approvals, a request for changes, three who only commented, and two still asked.
    fn every_kind_of_reviewer() -> PrActivity {
        PrActivity {
            commenters: vec![
                Participant::Bot("copilot-pull-request-reviewer".to_string()),
                Participant::Me,
                Participant::Person("grace".to_string()),
            ],
            requests: vec![
                Requested::Person("tidy-dev".to_string()),
                Requested::Team("Team".to_string()),
            ],
            ..crate::test_support::verdicts(2, 1)
        }
    }

    /// The reviewer rows of the right column for `pr`, `width` wide, each as its text and colour.
    fn reviewer_rows(pr: &PullRequest, width: usize) -> Vec<(String, Option<Color>)> {
        pr_right_column_lines(pr, width, H, dim())
            .iter()
            .skip_while(|line| !line_text(line).starts_with("reviewers"))
            .take_while(|line| {
                let text = line_text(line);
                text.starts_with("reviewers") || text.starts_with(' ')
            })
            .map(|line| {
                let color = line.spans.iter().rev().find_map(|span| span.style.fg);
                (line_text(line).trim_end().to_string(), color)
            })
            .collect()
    }

    const W: usize = 40;
    const H: usize = 40;

    /// The right column for `pr` at height `height`, one line of text per row.
    fn column_text(pr: &PullRequest, height: usize) -> String {
        pr_right_column_lines(pr, W, height, dim())
            .iter()
            .map(line_text)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn pr_right_column_lines_snapshot_fully_populated_pr() {
        insta::assert_snapshot!(column_text(&pr_with_all_fields(), H));
    }

    #[test]
    fn the_reviewer_rows_are_left_out_when_nobody_reviewed_or_is_asked() {
        let pr = PullRequest {
            activity: PrActivity::default(),
            review_decision: None,
            ..pr_with_all_fields()
        };

        assert_eq!(reviewer_rows(&pr, W), vec![]);
    }

    #[test]
    fn each_kind_of_reviewer_gets_a_row_of_names_in_its_colour() {
        assert_eq!(
            reviewer_rows(&pr_with_all_fields(), 80),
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
            reviewer_rows(&pr_with_all_fields(), W)
                .into_iter()
                .map(|(text, _)| text)
                .collect::<Vec<_>>(),
            vec![
                "reviewers   ✓ Approved-0, Approved-1",
                "            ✗ ChangesRequested-0",
                "            ○ copilot-pull-request-revie",
                "              wer, you, grace",
                "            ● a team, tidy-dev",
            ]
        );
    }

    /// The text of the right column's `status` row for `pr`.
    fn status_row(pr: &PullRequest) -> String {
        pr_right_column_lines(pr, W, H, dim())
            .iter()
            .map(line_text)
            .find(|text| text.starts_with("status"))
            .unwrap()
    }

    #[rstest]
    #[case::nobody_reviewed(PrActivity::default(), "status      0 reviews")]
    #[case::only_comment_reviews(
        PrActivity { commenters: vec![Participant::Me], ..PrActivity::default() },
        "status      Not approved"
    )]
    #[case::only_asked(
        PrActivity { requests: vec![Requested::Person("ada".to_string())], ..PrActivity::default() },
        "status      0 reviews"
    )]
    fn the_status_row_says_not_approved_once_someone_reviewed_without_a_verdict(
        #[case] activity: PrActivity,
        #[case] expected: &str,
    ) {
        let pr = PullRequest {
            activity,
            review_decision: None,
            ..pr_with_all_fields()
        };

        assert_eq!(status_row(&pr), expected);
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
    #[case::two_unseen_and_a_person(vec![unseen(), person("AFTownsend"), unseen()], "2 teams, AFTownsend")]
    #[case::a_team_and_an_unseen_reviewer(vec![Requested::Team("Team".to_string()), unseen()], "2 teams")]
    #[case::people_only(vec![person("ada"), Requested::Bot("Copilot".to_string())], "ada, Copilot")]
    #[case::me(vec![unseen(), person("RPSeq"), Requested::Me], "a team, RPSeq, you")]
    fn requested_teams_are_counted_together_ahead_of_people(
        #[case] requests: Vec<Requested>,
        #[case] expected: &str,
    ) {
        let pr = PullRequest {
            activity: PrActivity {
                requests,
                ..PrActivity::default()
            },
            ..pr_with_all_fields()
        };

        assert_eq!(
            reviewer_rows(&pr, 80),
            vec![(
                format!("reviewers   ● {expected}"),
                Some(crate::render::YELLOW)
            )]
        );
    }

    #[rstest]
    #[case::a_peers_pr(PrKind::ToReview)]
    #[case::my_pr(PrKind::Mine)]
    fn the_fields_follow_one_order_for_every_pr(#[case] kind: PrKind) {
        let pr = PullRequest {
            kind,
            ..pr_with_all_fields()
        };
        let labels: Vec<String> = pr_right_column_lines(&pr, W, H, dim())
            .iter()
            .map(line_text)
            .take_while(|text| !text.is_empty())
            .filter_map(|text| text.split_whitespace().next().map(str::to_string))
            .filter(|word| word.chars().all(|c| c.is_ascii_lowercase()))
            .collect();

        assert_eq!(
            labels,
            vec![
                "author",
                "diff",
                "status",
                "blocker",
                "checks",
                "reviewers",
                "comments",
                "updated",
                "repo",
                "branch",
            ]
        );
    }

    #[test]
    fn the_status_row_shows_changes_requested_alongside_approvals() {
        let pr = PullRequest {
            activity: crate::test_support::verdicts(1, 1),
            ..pr_with_all_fields()
        };
        let all_text = column_text(&pr, H);
        assert!(
            all_text.contains("Changes requested"),
            "expected the status row to say 'Changes requested':\n{all_text}"
        );
    }

    #[test]
    fn the_blocker_row_is_left_out_when_nothing_blocks_the_merge() {
        let pr = PullRequest {
            merge_readiness: MergeReadiness::Ready,
            ..pr_with_all_fields()
        };
        let all_text = column_text(&pr, H);
        assert!(
            !all_text.contains("blocker"),
            "expected no blocker row, got:\n{all_text}"
        );
    }

    #[rstest]
    #[case::conflict(MergeBlocker::Conflict, "conflict")]
    #[case::behind(MergeBlocker::Behind, "behind")]
    #[case::blocked(MergeBlocker::Blocked, "blocked")]
    fn the_blocker_row_names_what_blocks_the_merge(
        #[case] blocker: MergeBlocker,
        #[case] expected_word: &str,
    ) {
        let pr = PullRequest {
            merge_readiness: MergeReadiness::Blocked(blocker),
            ..pr_with_all_fields()
        };
        let all_text = column_text(&pr, H);
        assert!(
            all_text.contains(expected_word),
            "expected '{expected_word}' in:\n{all_text}"
        );
    }

    #[test]
    fn the_file_section_is_separated_when_space_allows() {
        let lines = pr_right_column_lines(&pr_with_all_fields(), W, H, dim());
        let has_separator = lines.iter().any(|l| line_text(l).contains('─'));
        assert!(
            has_separator,
            "expected separator line indicating file section"
        );
    }

    #[test]
    fn the_file_list_is_left_out_when_there_is_no_space() {
        let all_text = column_text(&pr_with_all_fields(), 5);
        assert!(
            !all_text.contains("mod.rs"),
            "expected no file list when height is tiny:\n{all_text}"
        );
    }

    #[test]
    fn a_file_list_too_long_for_the_space_ends_with_a_more_hint() {
        let pr = PullRequest {
            changed_files: (0..10)
                .map(|i| ChangedFile {
                    path: format!("file{i}.rs"),
                    additions: 1,
                    deletions: 0,
                    patch: domain::FilePatch::NoDiff,
                })
                .collect(),
            total_changed_files: 10,
            ..pr_with_all_fields()
        };
        let field_count = 14;
        let height = field_count + 2 + 3;
        let all_text = column_text(&pr, height);
        assert!(
            all_text.contains("more…"),
            "expected overflow hint:\n{all_text}"
        );
    }
}
