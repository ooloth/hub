use domain::pr_reviewer::{Reviewer, Stance};
use domain::MergeBlocker;
use workflows::status::StatusItem;

use super::types::{
    Category, FlatRow, GroupKey, InlinePiece, InlineSegment, LineParts, LogDetailView, LogLine,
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
        StatusItem::Loki(l) => Some(l.url.as_str()).filter(|u| !u.is_empty()),
        StatusItem::Gcp(g) => Some(g.url.as_str()).filter(|u| !u.is_empty()),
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
    let chars: Vec<char> = s.chars().collect();

    if chars.len() <= w {
        return s.to_string();
    }

    if w == 0 {
        return String::new();
    }

    chars
        .get(..w.saturating_sub(1))
        .unwrap_or_default()
        .iter()
        .collect::<String>()
        + "…"
}

/// Serialise log lines to a compact JSON array string for investigation agents.
/// Json lines are included as-is; Raw lines are wrapped in JSON strings.
pub(crate) fn lines_to_compact_json(lines: &[LogLine]) -> String {
    let arr: Vec<serde_json::Value> = lines
        .iter()
        .map(|l| match l {
            LogLine::Json(v) => v.clone(),
            LogLine::Raw(s) => serde_json::Value::String(s.clone()),
        })
        .collect();
    serde_json::to_string(&serde_json::Value::Array(arr)).unwrap_or_else(|_| "[]".to_string())
}

pub(crate) fn log_detail_view_from_item(item: &StatusItem) -> Option<LogDetailView> {
    match item {
        StatusItem::Gcp(g) => Some(LogDetailView::Gcp {
            project: g.project.clone(),
            env: g.env.clone(),
            title: g.title.clone(),
            message: g.message.expose().to_string(),
            lines: vec![LogLine::parse(g.line.expose())],
        }),
        StatusItem::Loki(l) => Some(LogDetailView::Loki {
            project: l.project.clone(),
            env: l.env.clone(),
            title: l.title.clone(),
            message: l.message.expose().to_string(),
            lines: vec![LogLine::parse(l.line.expose())],
        }),
        _ => None,
    }
}

pub(crate) fn log_detail_view_from_group(items: &[StatusItem]) -> Option<LogDetailView> {
    let first = items
        .iter()
        .find(|i| matches!(i, StatusItem::Gcp(_) | StatusItem::Loki(_)))?;
    match first {
        StatusItem::Gcp(g) => Some(LogDetailView::Gcp {
            project: g.project.clone(),
            env: g.env.clone(),
            title: g.title.clone(),
            message: g.message.expose().to_string(),
            lines: items
                .iter()
                .filter_map(|i| match i {
                    StatusItem::Gcp(entry) => Some(LogLine::parse(entry.line.expose())),
                    _ => None,
                })
                .collect(),
        }),
        StatusItem::Loki(l) => Some(LogDetailView::Loki {
            project: l.project.clone(),
            env: l.env.clone(),
            title: l.title.clone(),
            message: l.message.expose().to_string(),
            lines: items
                .iter()
                .filter_map(|i| match i {
                    StatusItem::Loki(entry) => Some(LogLine::parse(entry.line.expose())),
                    _ => None,
                })
                .collect(),
        }),
        _ => unreachable!(),
    }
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
        StatusItem::Loki(l) => LineParts {
            separator: RowSeparator::Bullet,
            primary: texts(vec![l.title.clone(), l.message.expose().to_string()]),
            secondary: vec![],
            source: Some(format!("{}:{}", l.project, l.env)),
            search_only: vec![],
            category: "Loki".to_string(),
            subcategory: None,
            age: format_age_short(l.age),
        },
        StatusItem::Gcp(g) => LineParts {
            separator: RowSeparator::Bullet,
            primary: texts(vec![g.title.clone(), g.message.expose().to_string()]),
            secondary: vec![],
            source: Some(format!("{}:{}", g.project, g.env)),
            search_only: vec![],
            category: "GCP".to_string(),
            subcategory: None,
            age: format_age_short(g.age),
        },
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
        StatusItem::Loki(l) => l.urgency,
        StatusItem::Gcp(g) => g.urgency,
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
        FlatRow::Single(item) | FlatRow::GroupChild { item, .. } => item_urgency(item),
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
        FlatRow::Single(StatusItem::Pr(pr))
        | FlatRow::GroupChild {
            item: StatusItem::Pr(pr),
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
        None => statuses.get(&id).map(|status| status.label().to_string()),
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

pub(crate) fn flat_row_line(row: &FlatRow) -> LineParts {
    match row {
        FlatRow::Single(item) => item_line(item),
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
        FlatRow::GroupHeader {
            count,
            expanded,
            first_item,
            ..
        } => {
            let base = item_line(first_item);
            LineParts {
                separator: RowSeparator::Toggle(*expanded),
                secondary: vec![format!(" ({count})").into()],
                ..base
            }
        }
        FlatRow::GroupChild { item, is_last, .. } => {
            let mut parts = item_line(item);
            parts.separator = RowSeparator::TreeChild(*is_last);
            parts
        }
    }
}

pub(crate) const fn item_category(item: &StatusItem) -> Category {
    match item {
        StatusItem::Ci(_) | StatusItem::Loki(_) | StatusItem::Gcp(_) => Category::Errors,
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
    if let StatusItem::Gcp(g) = item {
        return Some(GroupKey::new(format!(
            "{} · {} — {}:{}",
            g.title,
            g.message.expose(),
            g.project,
            g.env
        )));
    }
    if let StatusItem::Loki(l) = item {
        return Some(GroupKey::new(format!(
            "{} · {} — {}:{}",
            l.title,
            l.message.expose(),
            l.project,
            l.env
        )));
    }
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
