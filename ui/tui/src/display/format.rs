use domain::pr_reviewer::{Reviewer, Stance};
use domain::MergeBlocker;
use workflows::status::StatusItem;

use super::types::{
    Category, FlatRow, GoalMark, GroupKey, InlinePiece, InlineSegment, LineParts, ListRow, Nesting,
    RowSeparator,
};

pub(crate) const fn merge_blocker_word(b: MergeBlocker) -> &'static str {
    match b {
        MergeBlocker::Conflict => "conflict",
        MergeBlocker::Behind => "behind",
        MergeBlocker::Blocked => "blocked",
    }
}

pub(crate) fn item_url(item: &StatusItem) -> Option<&str> {
    match item {
        StatusItem::Pr(pr) => Some(&pr.url),
        StatusItem::Issue(i) => Some(&i.url),
        StatusItem::Ci(c) => Some(&c.url),
        StatusItem::Linear(l) => Some(&l.url),
        StatusItem::Jira(j) => Some(&j.url),
        StatusItem::LogError(k) => Some(k.url.as_str()).filter(|u| !u.is_empty()),
        StatusItem::Security(v) => Some(v.url()),
        #[cfg(feature = "private")]
        StatusItem::MediaBlocked(b) => Some(&b.url),
        #[cfg(feature = "private")]
        StatusItem::MediaMissing(m) => Some(&m.url),
        #[cfg(feature = "private")]
        StatusItem::MediaHealth(h) => Some(&h.url),
        #[cfg(feature = "private")]
        StatusItem::MediaBacklog { .. } => None,
    }
}

pub(crate) fn steps_left_note(steps: u32) -> String {
    match steps {
        1 => "1 step left".to_string(),
        steps => format!("{steps} steps left"),
    }
}

pub(crate) fn format_age_short(d: chrono::Duration) -> String {
    let secs = d.num_seconds();

    if secs < 60 {
        "now".to_string()
    } else if secs < 3600 {
        format!("{}m", d.num_minutes())
    } else if secs < 86400 {
        format!("{}h", d.num_hours())
    } else {
        format!("{}d", d.num_days())
    }
}

pub(crate) fn truncate_to_width(s: &str, w: usize) -> String {
    if columns(s) <= w {
        return s.to_string();
    }
    if w == 0 {
        return String::new();
    }
    let mut kept = String::new();
    let mut used = 0;
    for character in s.chars() {
        used += columns(&character.to_string());
        if used >= w {
            break;
        }
        kept.push(character);
    }
    kept + "…"
}

/// How many columns a terminal draws `text` in, where an emoji takes two.
pub(crate) fn columns(text: &str) -> usize {
    ratatui::text::Span::raw(text).width()
}

/// Each of `texts` as a row part of its own.
fn texts(texts: Vec<String>) -> Vec<InlineSegment> {
    texts.into_iter().map(Into::into).collect()
}

/// How many reviewers stand where, such as `✓ 1  ○ 2`, led by GitHub's review decision whenever no
/// counted verdict accounts for it, such as when the verdict behind it came from a deleted account,
/// and by `no reviews` when nobody has reviewed it.
fn review_counts(pr: &domain::PullRequest, reviewers: &[Reviewer]) -> InlineSegment {
    let lead = match pr.review_decision {
        Some(domain::ReviewDecision::Approved) if !holds(reviewers, Stance::Approved) => {
            Some("approved")
        }
        Some(domain::ReviewDecision::ChangesRequested)
            if !holds(reviewers, Stance::ChangesRequested) =>
        {
            Some("changes requested")
        }
        _ if reviewers.is_empty() => Some("no reviews"),
        _ => None,
    };
    let decision = lead.map(|text| InlinePiece {
        text: text.to_string(),
        stance: None,
    });
    let counts = Stance::ALL.iter().filter_map(|&stance| {
        let count = reviewers.iter().filter(|r| r.stance == stance).count();
        (count > 0).then(|| InlinePiece {
            text: format!("{} {count}", stance_symbol(stance)),
            stance: Some(stance),
        })
    });
    let gap = InlinePiece {
        text: COUNT_GAP.to_string(),
        stance: None,
    };
    let pieces = decision
        .into_iter()
        .chain(counts)
        .enumerate()
        .flat_map(|(i, piece)| match i {
            0 => vec![piece],
            _ => vec![gap.clone(), piece],
        })
        .collect();
    InlineSegment { pieces }
}

fn holds(reviewers: &[Reviewer], stance: Stance) -> bool {
    reviewers.iter().any(|reviewer| reviewer.stance == stance)
}

/// The words for each stance `reviewers` hold, which a row shows only as symbols.
fn stance_words(reviewers: &[Reviewer]) -> Vec<String> {
    Stance::ALL
        .iter()
        .filter(|&&stance| holds(reviewers, stance))
        .map(|&stance| stance_word(stance).to_string())
        .collect()
}

const fn stance_word(stance: Stance) -> &'static str {
    match stance {
        Stance::Approved => "approved",
        Stance::ChangesRequested => "changes requested",
        Stance::Commented => "commented",
    }
}

/// What sits between two counts in a row, wider than the space inside a count.
const COUNT_GAP: &str = "  ";

/// The symbol for a reviewer's stance, wherever one is shown.
pub(crate) const fn stance_symbol(stance: Stance) -> &'static str {
    match stance {
        Stance::Approved => "✓",
        Stance::ChangesRequested => "✗",
        Stance::Commented => "○",
    }
}

fn pr_line(pr: &domain::PullRequest) -> LineParts {
    let reviewers = pr.activity.reviewers();
    let reviews = if pr.draft {
        "draft".to_string().into()
    } else {
        review_counts(pr, &reviewers)
    };
    let mut secondary = vec![
        format!(" #{}", pr.number).into(),
        pr.author.clone().into(),
        reviews,
    ];
    if let Some(blocker) = pr.merge_readiness.blocker() {
        secondary.push(merge_blocker_word(blocker).to_string().into());
    }
    let subcategory = match domain::pr_turn::TurnReading::of(pr) {
        domain::pr_turn::TurnReading::Turn(turn) => Some(turn.reason.label().to_string()),
        domain::pr_turn::TurnReading::NotMyTurn | domain::pr_turn::TurnReading::Undecided => None,
    };
    LineParts {
        separator: RowSeparator::Bullet,
        primary: texts(vec![pr.title.clone()]),
        secondary,
        source: Some(pr.repo.repo_name().to_string()),
        search_only: std::iter::once(pr.repo.to_string())
            .chain(stance_words(&reviewers))
            .collect(),
        category: "PR".to_string(),
        subcategory,
        age: format_age_short(pr.age),
    }
}

fn issue_line(i: &domain::Issue) -> LineParts {
    let secondary = if i.labels.is_empty() {
        vec![format!(" #{}", i.number).into()]
    } else {
        vec![format!(" #{}", i.number).into(), i.labels.join(", ").into()]
    };
    LineParts {
        separator: RowSeparator::Bullet,
        primary: texts(vec![i.title.clone()]),
        secondary,
        source: Some(i.repo.repo_name().to_string()),
        search_only: vec![i.repo.to_string()],
        category: "Issue".to_string(),
        subcategory: None,
        age: format_age_short(i.age),
    }
}

fn ci_line(c: &domain::CiFailure) -> LineParts {
    let primary = match (&c.job_name, &c.step_name, &c.error) {
        (Some(job), Some(step), Some(err)) => vec![format!("{job} / {step}"), err.clone()],
        (Some(job), Some(step), None) => vec![format!("{job} / {step}"), "failed".to_string()],
        (Some(job), None, _) => vec![job.clone(), "failed".to_string()],
        _ => vec!["failed".to_string()],
    };
    LineParts {
        separator: RowSeparator::Bullet,
        primary: texts(primary),
        secondary: vec![],
        source: Some(c.repo.repo_name().to_string()),
        search_only: vec![c.repo.to_string()],
        category: "CI".to_string(),
        subcategory: None,
        age: format_age_short(c.age),
    }
}

/// How many times a kind of error occurred, as its row says it: `6×`, or `≥494×` when hub read
/// only the newest entries its query matched.
pub(crate) fn occurrence_count_text(
    count: domain::monitoring::logs::tally::OccurrenceCount,
) -> String {
    match count {
        domain::monitoring::logs::tally::OccurrenceCount::Exact(n) => format!("{n}×"),
        domain::monitoring::logs::tally::OccurrenceCount::AtLeast(n) => format!("≥{n}×"),
    }
}

/// The service a log query ran against, as a row's category names it.
pub(crate) const fn log_origin_label(
    origin: &domain::monitoring::error_kind::LogOrigin,
) -> &'static str {
    match origin {
        domain::monitoring::error_kind::LogOrigin::Gcp { .. } => "GCP",
        domain::monitoring::error_kind::LogOrigin::Loki => "Loki",
    }
}

/// A kind of error's row: what went wrong, then how often, as a group's row gives its count,
/// with the query and environment that found it on the right.
fn log_error_line(k: &domain::monitoring::error_kind::LogErrorKind) -> LineParts {
    LineParts {
        separator: RowSeparator::Bullet,
        primary: texts(vec![k.tally.name.text().expose().to_string()]),
        secondary: vec![format!(" · {}", occurrence_count_text(k.tally.count)).into()],
        source: Some(format!("{} · {}:{}", k.title, k.project, k.env)),
        search_only: vec![],
        category: log_origin_label(&k.origin).to_string(),
        subcategory: None,
        age: format_age_short(k.age),
    }
}

pub(crate) fn item_line(item: &StatusItem) -> LineParts {
    match item {
        StatusItem::Pr(pr) => pr_line(pr),
        StatusItem::Issue(i) => issue_line(i),
        StatusItem::Ci(c) => ci_line(c),
        StatusItem::Linear(l) => LineParts {
            separator: RowSeparator::Bullet,
            primary: texts(vec![l.title.clone()]),
            secondary: vec![format!(" ({})", l.identifier).into()],
            source: None,
            search_only: vec![],
            category: "Linear".to_string(),
            subcategory: None,
            age: format_age_short(l.age),
        },
        StatusItem::LogError(k) => log_error_line(k),
        StatusItem::Security(v) => super::security::security_line(v),
        StatusItem::Jira(j) => super::jira::jira_line(j),
        #[cfg(feature = "private")]
        StatusItem::MediaBlocked(b) => LineParts {
            separator: RowSeparator::Bullet,
            primary: texts(vec![
                "Import blocked".to_string(),
                b.error.expose().to_string(),
            ]),
            secondary: vec![],
            source: Some(b.source.clone()),
            search_only: vec![],
            category: "Media".to_string(),
            subcategory: None,
            age: format_age_short(b.age),
        },
        #[cfg(feature = "private")]
        StatusItem::MediaMissing(m) => LineParts {
            separator: RowSeparator::Bullet,
            primary: texts(vec![
                "Not found".to_string(),
                m.title.clone(),
                format!("aired {}", m.air_date),
            ]),
            secondary: vec![],
            source: Some(m.source.clone()),
            search_only: vec![],
            category: "Media".to_string(),
            subcategory: None,
            age: format_age_short(m.age),
        },
        #[cfg(feature = "private")]
        StatusItem::MediaHealth(h) => LineParts {
            separator: RowSeparator::Bullet,
            primary: texts(vec![h.message.clone()]),
            secondary: vec![],
            source: Some(h.source.clone()),
            search_only: vec![],
            category: "Media".to_string(),
            subcategory: None,
            age: format_age_short(h.age),
        },
        #[cfg(feature = "private")]
        StatusItem::MediaBacklog { source, count } => LineParts {
            separator: RowSeparator::Bullet,
            primary: texts(vec![format!("{count} items in backlog")]),
            secondary: vec![],
            source: Some(source.clone()),
            search_only: vec![],
            category: "Media".to_string(),
            subcategory: None,
            age: "now".to_string(),
        },
    }
}

pub(crate) const fn item_urgency(item: &StatusItem) -> domain::Urgency {
    match item {
        StatusItem::Pr(pr) => pr.urgency,
        StatusItem::Issue(i) => i.urgency,
        StatusItem::Ci(c) => c.urgency,
        StatusItem::Linear(l) => l.urgency,
        StatusItem::Jira(j) => j.urgency(),
        StatusItem::LogError(k) => k.urgency,
        StatusItem::Security(v) => v.urgency(),
        #[cfg(feature = "private")]
        StatusItem::MediaBlocked(b) => b.urgency,
        #[cfg(feature = "private")]
        StatusItem::MediaMissing(m) => m.urgency,
        #[cfg(feature = "private")]
        StatusItem::MediaHealth(h) => h.urgency,
        #[cfg(feature = "private")]
        StatusItem::MediaBacklog { .. } => domain::Urgency::Low,
    }
}

pub(crate) const fn flat_row_urgency(row: &FlatRow) -> domain::Urgency {
    match row {
        FlatRow::GroupHeader { urgency, .. } => *urgency,
        FlatRow::Single(row) | FlatRow::GroupChild { item: row, .. } => item_urgency(&row.item),
    }
}

/// `parts` for `row`, with what hub does about a pull request's review request, or its agent's
/// status, in place of its turn reason.
///
/// A request in a repository with automatic reviews shows its disposition: its place in the
/// queue, its session starting or open, a failed start, or that hub leaves it for me, while a
/// closed session's row keeps its turn reason (`Disposition::row_text`). Any other
/// pull request with a `review-code` session open shows what its agent is doing.
///
/// Drawn over the row rather than computed into it, because neither is part of the pull request's
/// state (decision 030): they come from the terminal and the session record, not the cache. A
/// group header keeps its own text, since it stands for several rows.
pub(crate) fn with_review_state(
    parts: LineParts,
    row: &FlatRow,
    statuses: &std::collections::HashMap<domain::pr_id::PrId, domain::AgentStatus>,
    dispositions: &std::collections::HashMap<domain::pr_id::PrId, domain::Disposition>,
) -> LineParts {
    let pr = match row {
        FlatRow::Single(ListRow {
            item: StatusItem::Pr(pr),
            ..
        })
        | FlatRow::GroupChild {
            item:
                ListRow {
                    item: StatusItem::Pr(pr),
                    ..
                },
            ..
        } => pr,
        FlatRow::Single(_) | FlatRow::GroupChild { .. } | FlatRow::GroupHeader { .. } => {
            return parts;
        }
    };
    shown_with(parts, review_text(pr, statuses, dispositions))
}

/// What a pull request's row shows in place of its turn reason: its automatic review's
/// disposition in a repository with them on, else its open agent session's status, else nothing.
pub(crate) fn review_text(
    pr: &domain::PullRequest,
    statuses: &std::collections::HashMap<domain::pr_id::PrId, domain::AgentStatus>,
    dispositions: &std::collections::HashMap<domain::pr_id::PrId, domain::Disposition>,
) -> Option<String> {
    let id = domain::pr_id::PrId::of(pr);
    match dispositions.get(&id) {
        Some(disposition) => disposition.row_text(),
        None => statuses.get(&id).map(|status| status.label()),
    }
}

/// `parts` with `text`, when there is one, in place of the turn reason.
fn shown_with(parts: LineParts, text: Option<String>) -> LineParts {
    match text {
        Some(text) => LineParts {
            subcategory: Some(text),
            ..parts
        },
        None => parts,
    }
}

/// The words `item`'s row shows, for search: its line, with a pull request's review state from
/// `review_text` in place of the turn reason it hides.
pub(crate) fn shown_line(
    item: &StatusItem,
    review_text: &impl Fn(&domain::PullRequest) -> Option<String>,
) -> LineParts {
    let parts = item_line(item);
    match item {
        StatusItem::Pr(pr) => shown_with(parts, review_text(pr)),
        _ => parts,
    }
}

/// The category a goal's row shows.
const GOAL: &str = "Goal";

/// The text a search reads for `row`. `Goal` counts for every row under a goal, so a search keeps
/// or leaves out a goal as a whole. No other word on an epic counts for its steps, or leaving out
/// its label would hide steps that don't have it.
pub(crate) fn searched_text(
    row: &ListRow,
    nesting: Nesting,
    review_text: &impl Fn(&domain::PullRequest) -> Option<String>,
) -> String {
    let text = shown_row_line(row, review_text).all_text();
    match nesting {
        Nesting::UnderGoal => format!("{text} {GOAL}"),
        Nesting::NotUnderGoal => text,
    }
}

/// The words `row` shows, for search: [`shown_line`] with what it shows about its goal.
fn shown_row_line(
    row: &ListRow,
    review_text: &impl Fn(&domain::PullRequest) -> Option<String>,
) -> LineParts {
    with_goal_mark(shown_line(&row.item, review_text), row)
}

/// `parts` with what `row` shows about its goal. An epic's steps left show in its detail pane, not
/// its row.
fn with_goal_mark(mut parts: LineParts, row: &ListRow) -> LineParts {
    match &row.mark {
        Some(GoalMark::Ready) => parts.secondary.push("ready".to_string().into()),
        Some(GoalMark::InGoal { goal, title, ready }) => {
            if *ready {
                parts.secondary.push("ready".to_string().into());
            }
            parts
                .secondary
                .push(format!("in {} {title}", goal_ref_text(goal, &row.item)).into());
        }
        Some(GoalMark::Epic { .. }) => {
            // Kept searchable so `-issue` leaves out a goal and its steps together.
            let replaced = std::mem::replace(&mut parts.category, GOAL.to_string());
            parts.search_only.push(replaced);
        }
        None => {}
    }
    parts
}

/// `goal` as `#N` when it is in `item`'s repository, and as `owner/repo#N` otherwise.
fn goal_ref_text(goal: &domain::goals::IssueRef, item: &StatusItem) -> String {
    match (goal, item) {
        (domain::goals::IssueRef::GitHub { repo, number }, StatusItem::Issue(issue))
            if repo == &issue.repo =>
        {
            format!("#{number}")
        }
        (goal, _) => goal.to_string(),
    }
}

/// The separator of a row `depth` groups deep: a top-level header's toggle, or a tree branch.
const fn nested_separator(depth: usize, last: bool, toggle: Option<bool>) -> RowSeparator {
    match (depth, toggle) {
        (0, Some(expanded)) => RowSeparator::Toggle(expanded),
        (0, None) => RowSeparator::Bullet,
        (depth, toggle) => RowSeparator::Tree {
            depth,
            last,
            toggle,
        },
    }
}

pub(crate) fn flat_row_line(row: &FlatRow) -> LineParts {
    match row {
        FlatRow::Single(row) => with_goal_mark(item_line(&row.item), row),
        FlatRow::GroupHeader {
            count,
            expanded,
            depth,
            is_last,
            head: Some(head),
            ..
        } => {
            let base = with_goal_mark(item_line(&head.item), head);
            let mut secondary = vec![format!(" ({count})").into()];
            secondary.extend(base.secondary.iter().map(|segment| {
                match segment.text().strip_prefix(' ') {
                    Some(text) => text.to_string().into(),
                    None => segment.clone(),
                }
            }));
            LineParts {
                separator: nested_separator(*depth, *is_last, Some(*expanded)),
                secondary,
                ..base
            }
        }
        FlatRow::GroupHeader {
            count,
            expanded,
            first_item: StatusItem::Security(most_urgent),
            ..
        } => super::security::repo_security_line(most_urgent, *count, *expanded),
        FlatRow::GroupHeader {
            count,
            expanded,
            first_item: StatusItem::Jira(first),
            ..
        } => super::jira::jira_group_line(first, *count, *expanded),
        // A repository's Low issues in no goal, folded together: named for what they share,
        // since no one issue stands for the rest.
        FlatRow::GroupHeader {
            count,
            expanded,
            first_item: StatusItem::Issue(first),
            ..
        } => LineParts {
            separator: RowSeparator::Toggle(*expanded),
            primary: texts(vec!["No goal".to_string()]),
            secondary: vec![format!(" ({count})").into()],
            ..item_line(&StatusItem::Issue(first.clone()))
        },
        FlatRow::GroupHeader {
            count,
            expanded,
            first_item,
            depth,
            is_last,
            ..
        } => {
            let base = item_line(first_item);
            LineParts {
                separator: nested_separator(*depth, *is_last, Some(*expanded)),
                secondary: vec![format!(" ({count})").into()],
                ..base
            }
        }
        FlatRow::GroupChild {
            item,
            is_last,
            depth,
            ..
        } => {
            let mut parts = with_goal_mark(item_line(&item.item), item);
            parts.separator = nested_separator(*depth, *is_last, None);
            parts
        }
    }
}

pub(crate) const fn item_category(item: &StatusItem) -> Category {
    match item {
        StatusItem::Ci(_) | StatusItem::LogError(_) => Category::Errors,
        StatusItem::Pr(_) => Category::Prs,
        StatusItem::Issue(_)
        | StatusItem::Linear(_)
        | StatusItem::Jira(_)
        | StatusItem::Security(_) => Category::Issues,
        #[cfg(feature = "private")]
        StatusItem::MediaBlocked(_)
        | StatusItem::MediaMissing(_)
        | StatusItem::MediaHealth(_)
        | StatusItem::MediaBacklog { .. } => Category::Errors,
    }
}

pub(crate) fn group_key(item: &StatusItem) -> Option<GroupKey> {
    if let StatusItem::Security(v) = item {
        return Some(GroupKey::new(format!("dependabot · {}", v.repo())));
    }
    if let StatusItem::Jira(issue) = item {
        return super::jira::jira_group_key(issue);
    }
    #[cfg(feature = "private")]
    if let StatusItem::MediaBlocked(b) = item {
        return Some(GroupKey::new(format!(
            "Import blocked · {}",
            b.error.expose()
        )));
    }
    None
}
