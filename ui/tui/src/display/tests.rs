use std::collections::HashSet;

use rstest::rstest;
use workflows::status::StatusItem;

use super::*;
#[cfg(feature = "private")]
use crate::test_support::{media_blocked, media_health, media_missing};

fn pr() -> StatusItem {
    StatusItem::Pr(review_request())
}

/// Someone else's pull request asking for my review, with no reviews yet.
fn review_request() -> domain::PullRequest {
    domain::PullRequest {
        number: 42,
        title: "Add feature".to_string(),
        repo: domain::RepoSlug::new("owner", "repo"),
        url: "https://github.com/owner/repo/pull/42".to_string(),
        urgency: domain::Urgency::Medium,
        kind: domain::PrKind::ToReview,
        author: "alice".to_string(),
        head_branch: "feat/add-feature".to_string(),
        ..crate::test_support::pull_request()
    }
}

/// A pull request of `kind` that I opened, with the reviews given.
fn reviewed(
    kind: domain::PrKind,
    approval_count: u32,
    changes_requested_count: u32,
) -> domain::PullRequest {
    domain::PullRequest {
        kind,
        author: "ooloth".to_string(),
        activity: crate::test_support::verdicts(approval_count, changes_requested_count),
        ..review_request()
    }
}

/// My own draft.
fn my_draft() -> domain::PullRequest {
    domain::PullRequest {
        draft: true,
        ..reviewed(domain::PrKind::Mine, 0, 0)
    }
}

fn issue() -> StatusItem {
    StatusItem::Issue(github_issue())
}

fn github_issue() -> domain::Issue {
    domain::Issue {
        number: 7,
        title: "Fix bug".to_string(),
        repo: domain::RepoSlug::new("owner", "repo"),
        url: "https://github.com/owner/repo/issues/7".to_string(),
        author: "alice".to_string(),
        age: chrono::Duration::zero(),
        urgency: domain::Urgency::Low,
        labels: vec![],
        body: None,
        relations: domain::goals::Relations::default(),
    }
}

fn issue_with_labels() -> StatusItem {
    StatusItem::Issue(domain::Issue {
        number: 8,
        url: "https://github.com/owner/repo/issues/8".to_string(),
        labels: vec!["bug".to_string(), "wontfix".to_string()],
        body: Some("Issue body text.".to_string()),
        ..github_issue()
    })
}

fn ci() -> StatusItem {
    StatusItem::Ci(ci_failure())
}

/// A failed workflow run, with no job, step or error named.
fn ci_failure() -> domain::CiFailure {
    domain::CiFailure {
        repo: domain::RepoSlug::new("owner", "repo"),
        workflow_name: "CI".to_string(),
        job_name: None,
        step_name: None,
        error: None,
        age: chrono::Duration::zero(),
        urgency: domain::Urgency::High,
        url: "https://github.com/owner/repo/actions/runs/1".to_string(),
    }
}

fn loki() -> StatusItem {
    StatusItem::LogError(crate::test_support::loki_error_kind())
}

fn gcp() -> StatusItem {
    StatusItem::LogError(crate::test_support::gcp_error_kind())
}

fn ci_job_step() -> StatusItem {
    StatusItem::Ci(domain::CiFailure {
        job_name: Some("Build".to_string()),
        step_name: Some("cargo check".to_string()),
        ..ci_failure()
    })
}

fn ci_full() -> StatusItem {
    StatusItem::Ci(domain::CiFailure {
        job_name: Some("Build".to_string()),
        step_name: Some("cargo check".to_string()),
        error: Some("error[E0308]: mismatched types".to_string()),
        ..ci_failure()
    })
}

fn pr_line(pr: domain::PullRequest) -> String {
    item_line(&StatusItem::Pr(pr)).flat()
}

#[test]
fn snapshot_item_lines() {
    let conflict = domain::MergeReadiness::Blocked(domain::MergeBlocker::Conflict);
    let lines = [
        format!(
            "pr_no_reviews:         {}",
            pr_line(reviewed(domain::PrKind::Mine, 0, 0))
        ),
        format!(
            "pr_approved:           {}",
            pr_line(domain::PullRequest {
                review_decision: Some(domain::ReviewDecision::Approved),
                ..reviewed(domain::PrKind::Mine, 2, 0)
            })
        ),
        format!(
            "pr_one_of_each_verdict: {}",
            pr_line(domain::PullRequest {
                review_decision: Some(domain::ReviewDecision::ChangesRequested),
                ..reviewed(domain::PrKind::Mine, 1, 1)
            })
        ),
        format!(
            "pr_approved_null_decision: {}",
            // Counts come from the reviewers, so a null reviewDecision (e.g. no
            // branch-protection policy) hides no approval.
            pr_line(reviewed(domain::PrKind::Mine, 1, 0))
        ),
        format!(
            "pr_approvals_beside_changes_requested: {}",
            // Each stance is counted on its own, so approvals still show beside changes requested.
            pr_line(reviewed(domain::PrKind::Mine, 2, 1))
        ),
        format!("pr_draft:              {}", pr_line(my_draft())),
        format!(
            "pr_conflict:           {}",
            pr_line(domain::PullRequest {
                merge_readiness: conflict,
                ..reviewed(domain::PrKind::Mine, 0, 0)
            })
        ),
        format!(
            "pr_draft_conflict:     {}",
            pr_line(domain::PullRequest {
                merge_readiness: conflict,
                ..my_draft()
            })
        ),
        format!("issue:       {}", item_line(&issue()).flat()),
        format!("issue_labels:{}", item_line(&issue_with_labels()).flat()),
        format!("ci_bare:     {}", item_line(&ci()).flat()),
        format!("ci_job_step: {}", item_line(&ci_job_step()).flat()),
        format!("ci_full:     {}", item_line(&ci_full()).flat()),
        format!(
            "linear:      {}",
            item_line(&crate::test_support::linear_issue()).flat()
        ),
        format!("loki:        {}", item_line(&loki()).flat()),
        format!("gcp:         {}", item_line(&gcp()).flat()),
        format!(
            "security:    {}",
            item_line(&crate::test_support::cross_spawn_security()).flat()
        ),
        format!(
            "security_dev_unfixed: {}",
            item_line(&dev_only_unfixed_security()).flat()
        ),
        format!(
            "security_group_2: {}",
            flat_row_line(&FlatRow::GroupHeader {
                key: GroupKey::new("dependabot · owner/repo".to_string()),
                count: 2,
                urgency: item_urgency(&crate::test_support::cross_spawn_security()),
                expanded: false,
                first_item: crate::test_support::cross_spawn_security(),
                parent_key: None,
                depth: 0,
                is_last: false,
                head: None,
            })
            .flat()
        ),
    ]
    .join("\n");
    insta::assert_snapshot!(lines);
}

#[cfg(feature = "private")]
#[test]
fn snapshot_item_lines_private() {
    let lines = [
        format!("media_blocked:  {}", item_line(&media_blocked()).flat()),
        format!("media_missing:  {}", item_line(&media_missing()).flat()),
        format!("media_health:   {}", item_line(&media_health()).flat()),
    ]
    .join("\n");
    insta::assert_snapshot!(lines);
}

#[rstest]
#[case::ci(ci(), Category::Errors)]
#[case::pr(pr(), Category::Prs)]
#[case::issue(issue(), Category::Issues)]
#[case::linear(crate::test_support::linear_issue(), Category::Issues)]
#[case::jira(
    StatusItem::Jira(crate::test_support::jira_issue("PROJ-1")),
    Category::Issues
)]
#[case::gcp(gcp(), Category::Errors)]
#[case::security(crate::test_support::cross_spawn_security(), Category::Issues)]
fn each_signal_is_listed_under_its_category(#[case] item: StatusItem, #[case] category: Category) {
    assert_eq!(item_category(&item), category);
}

/// `glob` in `owner/repo`: one critical alert in a development-only dependency, with no fix yet.
fn dev_only_unfixed_security() -> StatusItem {
    crate::test_support::security(
        &domain::RepoSlug::new("owner", "repo"),
        vec![crate::test_support::dependabot_alert(
            "glob",
            12,
            domain::AlertSeverity::Critical,
            domain::DependencyScope::Development,
            None,
        )],
    )
}

fn security_in(owner: &str, repo: &str, package: &str) -> StatusItem {
    crate::test_support::security(
        &domain::RepoSlug::new(owner, repo),
        vec![crate::test_support::dependabot_alert(
            package,
            1,
            domain::AlertSeverity::High,
            domain::DependencyScope::Runtime,
            None,
        )],
    )
}

/// A row for `package` in `owner/repo` whose one alert opened `days_ago` days before the
/// helper's 2026-12-15.
fn security_opened(
    package: &str,
    severity: domain::AlertSeverity,
    scope: domain::DependencyScope,
    days_ago: i64,
) -> StatusItem {
    let alert = domain::DependabotAlert {
        opened_at: chrono::DateTime::parse_from_rfc3339("2026-12-15T00:00:00Z")
            .unwrap()
            .to_utc()
            - chrono::Duration::days(days_ago),
        ..crate::test_support::dependabot_alert(package, 1, severity, scope, None)
    };
    crate::test_support::security(&domain::RepoSlug::new("owner", "repo"), vec![alert])
}

/// Medium and low alerts share the `Low` tier, so the list's own order, oldest first, does not
/// put the most severe first. Inside a repo's group it comes first, then oldest first.
#[test]
fn a_repos_group_lists_its_most_severe_package_first_and_its_header_says_so() {
    use domain::{AlertSeverity, DependencyScope};
    // Neither by severity nor oldest first, so the group's own ordering decides every place.
    let grouped = aggregate(vec![
        security_opened(
            "glob",
            AlertSeverity::Medium,
            DependencyScope::Development,
            30,
        ),
        security_opened(
            "minimatch",
            AlertSeverity::Low,
            DependencyScope::Runtime,
            20,
        ),
        security_opened(
            "basic-ftp",
            AlertSeverity::Medium,
            DependencyScope::Development,
            25,
        ),
        security_opened("next", AlertSeverity::Medium, DependencyScope::Runtime, 10),
    ]);

    let rows: Vec<String> = flatten(
        &grouped,
        &HashSet::from([GroupKey::new("dependabot · owner/repo".to_string())]),
    )
    .iter()
    .map(|row| flat_row_line(row).flat())
    .collect();
    assert_eq!(
        rows,
        vec![
            "repo · medium · 4 packages",
            "next · medium · 1 alert · no fix yet",
            "glob · medium dev · 1 alert · no fix yet",
            "basic-ftp · medium dev · 1 alert · no fix yet",
            "minimatch · low · 1 alert · no fix yet",
        ]
    );
}

/// A critical development-only package ranks with a high runtime one, so GitHub's severity
/// decides which leads the group and which severity its header names, whichever is older.
#[test]
fn a_critical_development_package_leads_a_high_runtime_one_in_its_group() {
    use domain::{AlertSeverity, DependencyScope};
    let grouped = aggregate(vec![
        security_opened("next", AlertSeverity::High, DependencyScope::Runtime, 30),
        security_opened(
            "glob",
            AlertSeverity::Critical,
            DependencyScope::Development,
            10,
        ),
    ]);

    let rows: Vec<String> = flatten(
        &grouped,
        &HashSet::from([GroupKey::new("dependabot · owner/repo".to_string())]),
    )
    .iter()
    .map(|row| flat_row_line(row).flat())
    .collect();
    assert_eq!(
        rows,
        vec![
            "repo · critical dev · 2 packages",
            "glob · critical dev · 1 alert · no fix yet",
            "next · high · 1 alert · no fix yet",
        ]
    );
}

#[test]
fn a_repos_vulnerable_packages_share_one_group() {
    let grouped = aggregate(vec![
        security_in("owner", "repo", "glob"),
        security_in("owner", "repo", "minimatch"),
        security_in("owner", "other", "glob"),
    ]);

    let shapes: Vec<(Option<String>, usize)> = grouped
        .iter()
        .map(|item| match item {
            DisplayItem::Group {
                label, children, ..
            } => (Some(label.to_string()), children.len()),
            DisplayItem::Single(_) => (None, 1),
        })
        .collect();
    assert_eq!(
        shapes,
        vec![(Some("dependabot · owner/repo".to_string()), 2), (None, 1)]
    );
}

/// Each kind of error a log query found is a row of its own, never a group.
#[test]
fn a_kind_of_log_error_never_groups() {
    assert_eq!(group_key(&gcp()), None);
}

#[rstest]
#[case::exact(
    domain::monitoring::logs::tally::OccurrenceCount::Exact(6),
    "something broke · 6×"
)]
#[case::a_lower_bound(
    domain::monitoring::logs::tally::OccurrenceCount::AtLeast(494),
    "something broke · ≥494×"
)]
fn a_kind_of_log_error_says_how_often_it_occurred_after_what_it_is(
    #[case] count: domain::monitoring::logs::tally::OccurrenceCount,
    #[case] expected: &str,
) {
    let mut kind = crate::test_support::gcp_error_kind();
    kind.tally.count = count;

    let line = item_line(&StatusItem::LogError(kind));

    assert_eq!(line.flat(), expected);
    assert_eq!(line.source.as_deref(), Some("errors · web-app:neuro"));
    assert!(
        matches!(line.separator, RowSeparator::Bullet),
        "a kind never shows a toggle"
    );
}

#[rstest]
#[case::my_review_is_requested(
    domain::PrKind::ToReview,
    false,
    0,
    0,
    domain::MergeReadiness::NotYetKnown,
    Some("review requested")
)]
#[case::someone_elses_draft_asking_for_my_review(
    domain::PrKind::ToReview,
    true,
    0,
    0,
    domain::MergeReadiness::NotYetKnown,
    None
)]
#[case::mine_approved_and_nothing_blocks_the_merge(
    domain::PrKind::Mine,
    false,
    1,
    0,
    domain::MergeReadiness::Ready,
    Some("ready to merge")
)]
#[case::mine_approved_before_github_decides_the_merge(
    domain::PrKind::Mine,
    false,
    1,
    0,
    domain::MergeReadiness::NotYetKnown,
    None
)]
#[case::mine_approved_with_a_conflict(
    domain::PrKind::Mine,
    false,
    1,
    0,
    domain::MergeReadiness::Blocked(domain::MergeBlocker::Conflict),
    Some("conflicts")
)]
#[case::mine_with_no_review_requested(
    domain::PrKind::Mine,
    false,
    0,
    0,
    domain::MergeReadiness::Ready,
    Some("no review requested")
)]
#[case::mine_with_changes_requested(
    domain::PrKind::Mine,
    false,
    1,
    1,
    domain::MergeReadiness::Ready,
    Some("feedback")
)]
#[case::my_draft(
    domain::PrKind::Mine,
    true,
    1,
    0,
    domain::MergeReadiness::Ready,
    Some("draft")
)]
#[case::someone_elses_not_awaiting_my_review(
    domain::PrKind::External,
    false,
    1,
    0,
    domain::MergeReadiness::Ready,
    None
)]
fn a_pr_row_names_why_it_is_my_turn_exactly_when_it_is(
    #[case] kind: domain::PrKind,
    #[case] draft: bool,
    #[case] approvals: u32,
    #[case] changes_requested: u32,
    #[case] merge: domain::MergeReadiness,
    #[case] expected: Option<&str>,
) {
    let line = item_line(&StatusItem::Pr(domain::PullRequest {
        draft,
        merge_readiness: merge,
        ..reviewed(kind, approvals, changes_requested)
    }));

    assert_eq!(line.subcategory.as_deref(), expected);
}

#[test]
fn searching_for_a_reason_finds_only_the_rows_that_show_it() {
    let ready = StatusItem::Pr(domain::PullRequest {
        merge_readiness: domain::MergeReadiness::Ready,
        ..reviewed(domain::PrKind::Mine, 1, 0)
    });
    let waiting = StatusItem::Pr(domain::PullRequest {
        merge_readiness: domain::MergeReadiness::Ready,
        ..reviewed(domain::PrKind::Mine, 0, 0)
    });

    let result = build_unified(
        vec![ready, waiting],
        &Filter {
            category: None,
            query: Some("ready to merge".to_string()),
        },
        |_| None,
    );

    assert_eq!(result.len(), 1);
    assert!(matches!(
        &result[0],
        DisplayItem::Single(crate::display::ListRow { item: StatusItem::Pr(pr), .. })
            if pr.activity.count(domain::pr_activity::Opinion::Approved) == 1
    ));
}

/// Search matches what a row shows: a pull request whose row reads its automatic review's state
/// is found by that state's words, and no longer by the turn reason the row stopped showing.
#[rstest]
#[case::the_words_on_the_row("agent queue", true)]
#[case::the_turn_reason_it_no_longer_shows("ready to merge", false)]
fn search_matches_a_pull_requests_review_state(#[case] query: &str, #[case] found: bool) {
    let item = StatusItem::Pr(domain::PullRequest {
        merge_readiness: domain::MergeReadiness::Ready,
        ..reviewed(domain::PrKind::Mine, 1, 0)
    });
    let shown = |_: &domain::PullRequest| Some("agent queue #2".to_string());

    let result = build_unified(
        vec![item],
        &Filter {
            category: None,
            query: Some(query.to_string()),
        },
        shown,
    );

    assert_eq!(result.len(), usize::from(found));
}

#[rstest]
#[case::pr(pr(), "https://github.com/owner/repo/pull/42")]
#[case::ci(ci(), "https://github.com/owner/repo/actions/runs/1")]
#[case::issue(issue(), "https://github.com/owner/repo/issues/7")]
#[case::gcp(gcp(), "https://console.cloud.google.com/logs/query")]
#[case::jira(
    StatusItem::Jira(crate::test_support::jira_issue("PROJ-1")),
    "https://example.atlassian.net/browse/PROJ-1"
)]
#[case::security_opens_its_most_urgent_alert(
    crate::test_support::cross_spawn_security(),
    "https://github.com/owner/repo/security/dependabot/200"
)]
fn each_signal_opens_its_own_url(#[case] item: StatusItem, #[case] url: &str) {
    assert_eq!(item_url(&item), Some(url));
}

#[cfg(feature = "private")]
#[rstest]
#[case::media_blocked_opens_the_queue(media_blocked(), "http://media-server/a")]
#[case::media_missing_opens_wanted(media_missing(), "http://media-server/b")]
#[case::media_health_opens_the_wiki(media_health(), "https://wiki.example.com/status")]
fn each_media_signal_opens_its_own_url(#[case] item: StatusItem, #[case] url: &str) {
    assert_eq!(item_url(&item), Some(url));
}

#[test]
fn flat_row_urgency_group_header_uses_urgency_field() {
    let header = FlatRow::GroupHeader {
        key: GroupKey::new("g".to_string()),
        count: 2,
        urgency: domain::Urgency::High,
        expanded: false,
        first_item: ci(),
        parent_key: None,
        depth: 0,
        is_last: false,
        head: None,
    };
    assert_eq!(flat_row_urgency(&header), domain::Urgency::High);
}

#[test]
fn signals_without_a_group_stay_separate_items() {
    let items = vec![pr(), issue()];
    let result = aggregate(items);
    assert_eq!(result.len(), 2);
    assert!(matches!(result[0], DisplayItem::Single(_)));
    assert!(matches!(result[1], DisplayItem::Single(_)));
}

#[test]
fn no_signals_make_no_display_items() {
    assert!(aggregate(vec![]).is_empty());
}

#[test]
fn no_signals_make_no_rows() {
    assert!(build_unified(vec![], &Filter::default(), |_| None).is_empty());
}

// issue() fields: primary="Fix bug", inline=" (#7)", source="owner/repo",
// category="Issue", age=Duration::zero()->"now"
#[rstest]
#[case("Fix bug")] // primary
#[case("fix bug")] // primary, case-insensitive
#[case("#7")] // inline
#[case("owner/repo")] // source
#[case("Issue")] // category
#[case("now")] // age
fn a_query_searches_all_of_a_rows_visible_text(#[case] query: &str) {
    let result = build_unified(
        vec![issue()],
        &Filter {
            category: None,
            query: Some(query.to_string()),
        },
        |_| None,
    );
    assert!(!result.is_empty(), "query {query:?} should match issue");
}

// ── filter ───────────────────────────────────────────────────────────────

/// The category of each row a filter on `category` and `query` keeps from `ci()`, `pr()` and
/// `issue()`.
///
/// The CI failure is High, the pull request Medium and the issue Low, so the rows come back in
/// that order. `pr()` searches as "PR Add feature  #42 alice no reviews owner/repo now" and
/// `issue()` as "Issue Fix bug  #7 owner/repo now".
fn rows_kept(category: Option<Category>, query: Option<&str>) -> Vec<Category> {
    let filter = Filter {
        category,
        query: query.map(str::to_string),
    };
    build_unified(vec![ci(), pr(), issue()], &filter, |_| None)
        .iter()
        .map(|row| match row {
            DisplayItem::Single(row) => item_category(&row.item),
            DisplayItem::Group { .. } => panic!("none of these signals groups"),
        })
        .collect()
}

#[rstest]
#[case::no_filter(None, None, vec![Category::Errors, Category::Prs, Category::Issues])]
#[case::category_keeps_its_own(Some(Category::Prs), None, vec![Category::Prs])]
#[case::category_drops_the_rest(Some(Category::Errors), None, vec![Category::Errors])]
#[case::query_ignores_case(None, Some("ADD FEATURE"), vec![Category::Prs])]
#[case::query_matching_nothing(None, Some("zzznomatch"), vec![])]
#[case::category_and_query_both_apply(Some(Category::Prs), Some("Add feature"), vec![Category::Prs])]
#[case::category_and_query_that_never_overlap(Some(Category::Errors), Some("Add feature"), vec![])]
#[case::words_need_not_be_adjacent(None, Some("feature alice"), vec![Category::Prs])]
#[case::every_word_must_match(None, Some("feature zzznomatch"), vec![])]
#[case::a_negative_word_drops_its_matches(None, Some("-alice"), vec![Category::Errors, Category::Issues])]
#[case::positive_and_negative_words_combine(None, Some("owner -alice"), vec![Category::Errors, Category::Issues])]
#[case::a_negative_word_ignores_case(None, Some("-ALICE"), vec![Category::Errors, Category::Issues])]
#[case::a_bare_hyphen_is_ignored(None, Some("- fix"), vec![Category::Issues])]
#[case::a_hyphen_inside_a_word_is_literal(None, Some("fix-bug"), vec![])]
#[case::a_blank_query_keeps_everything(None, Some("   "), vec![Category::Errors, Category::Prs, Category::Issues])]
fn a_filter_keeps_only_the_rows_it_matches(
    #[case] category: Option<Category>,
    #[case] query: Option<&str>,
    #[case] expected: Vec<Category>,
) {
    assert_eq!(rows_kept(category, query), expected);
}

#[rstest]
#[case::nothing_set(Filter::default(), true)]
#[case::a_category(Filter { category: Some(Category::Prs), query: None }, false)]
#[case::a_query(Filter { category: None, query: Some("foo".to_string()) }, false)]
fn a_filter_is_empty_only_when_it_sets_nothing(#[case] filter: Filter, #[case] empty: bool) {
    assert_eq!(filter.is_empty(), empty);
}

// ── format_age_short ─────────────────────────────────────────────────────

#[rstest]
#[case::zero(0, "now")]
#[case::under_a_minute(59, "now")]
#[case::one_minute(60, "1m")]
#[case::under_an_hour(3599, "59m")]
#[case::one_hour(3600, "1h")]
#[case::under_a_day(86399, "23h")]
#[case::one_day(86400, "1d")]
#[case::ninety_nine_days(99 * 86400, "99d")]
fn an_age_is_shown_in_its_largest_whole_unit(#[case] seconds: i64, #[case] shown: &str) {
    assert_eq!(format_age_short(chrono::Duration::seconds(seconds)), shown);
}

// ── truncate_to_width ────────────────────────────────────────────────────

#[rstest]
#[case::fits_exactly("hello", 5, "hello")]
#[case::fits_within("hello", 10, "hello")]
#[case::overflows("hello", 4, "hel…")]
#[case::width_one("hello", 1, "…")]
#[case::width_zero("hello", 0, "")]
#[case::empty_text("", 5, "")]
fn text_wider_than_its_width_is_cut_with_an_ellipsis(
    #[case] text: &str,
    #[case] width: usize,
    #[case] shown: &str,
) {
    assert_eq!(truncate_to_width(text, width), shown);
}

#[test]
fn the_most_urgent_signal_is_listed_first() {
    // issue=Low, pr=Medium, ci=High — input in reverse order
    let result = build_unified(vec![issue(), pr(), ci()], &Filter::default(), |_| None);
    let urgencies: Vec<_> = result
        .iter()
        .map(|item| match item {
            DisplayItem::Single(row) => item_urgency(&row.item),
            DisplayItem::Group { children, .. } => match children.first() {
                Some(DisplayItem::Single(first)) => item_urgency(&first.item),
                Some(DisplayItem::Group { .. }) | None => domain::Urgency::Low,
            },
        })
        .collect();
    assert_eq!(
        urgencies,
        vec![
            domain::Urgency::High,
            domain::Urgency::Medium,
            domain::Urgency::Low
        ]
    );
}

#[test]
fn a_selected_pr_row_offers_pr_actions() {
    let row = FlatRow::Single(pr().into());
    assert_eq!(SelectedItemKind::from_row(&row), SelectedItemKind::Pr);
}

#[test]
fn a_selected_group_header_offers_no_item_actions() {
    let row = FlatRow::GroupHeader {
        key: GroupKey::new("g".to_string()),
        count: 1,
        urgency: domain::Urgency::Low,
        expanded: true,
        first_item: pr(),
        parent_key: None,
        depth: 0,
        is_last: false,
        head: None,
    };
    assert_eq!(SelectedItemKind::from_row(&row), SelectedItemKind::Other);
}

/// The owner takes room on every row and says little once the repo is named,
/// so the row shows only the repo.
#[rstest]
#[case::pr(pr())]
#[case::issue(issue())]
#[case::ci(ci())]
fn a_repo_row_shows_only_the_repo_name(#[case] item: StatusItem) {
    assert_eq!(item_line(&item).source.as_deref(), Some("repo"));
}

/// Filtering by owner is what the owner is still for once it is hidden.
#[rstest]
#[case::pr(pr())]
#[case::issue(issue())]
#[case::ci(ci())]
fn a_repo_row_can_still_be_found_by_its_owner(#[case] item: StatusItem) {
    let line = item_line(&item);

    assert_eq!(line.search_only, vec!["owner/repo".to_string()]);
    assert!(
        line.all_text().contains("owner/repo"),
        "{}",
        line.all_text()
    );
}

#[rstest]
#[case("owner", 1)]
#[case("owner/repo", 1)]
#[case("-owner", 0)]
fn searching_by_owner_finds_rows_that_no_longer_show_it(
    #[case] query: &str,
    #[case] expected: usize,
) {
    let result = build_unified(
        vec![pr()],
        &Filter {
            category: None,
            query: Some(query.to_string()),
        },
        |_| None,
    );

    assert_eq!(result.len(), expected);
}

/// Alert rows name their project and environment, which carry no owner.
#[rstest]
#[case::loki(loki())]
#[case::gcp(gcp())]
fn an_alert_row_still_shows_its_project_and_environment(#[case] item: StatusItem) {
    let line = item_line(&item);

    assert!(
        line.source.as_deref().is_some_and(|s| s.contains(':')),
        "{:?}",
        line.source
    );
    assert_eq!(line.search_only, Vec::<String>::new());
}

/// One approval, one request for changes, and my comment review.
fn every_stance() -> domain::pr_activity::PrActivity {
    use domain::pr_activity::Participant;
    domain::pr_activity::PrActivity {
        commenters: vec![Participant::Me],
        ..crate::test_support::verdicts(1, 1)
    }
}

/// My comment reviews, and no verdict from me.
fn my_comments() -> domain::pr_activity::PrActivity {
    domain::pr_activity::PrActivity {
        commenters: vec![domain::pr_activity::Participant::Me],
        ..domain::pr_activity::PrActivity::default()
    }
}

/// The text a pull request row shows for its reviews.
fn review_text(
    activity: domain::pr_activity::PrActivity,
    decision: Option<domain::ReviewDecision>,
) -> String {
    let line = item_line(&StatusItem::Pr(domain::PullRequest {
        activity,
        review_decision: decision,
        ..reviewed(domain::PrKind::Mine, 0, 0)
    }));
    line.secondary[2].text()
}

#[rstest]
#[case::nobody(domain::pr_activity::PrActivity::default(), None, "no reviews")]
#[case::only_comment_reviews(my_comments(), None, "○ 1")]
#[case::approvals(crate::test_support::verdicts(2, 0), None, "✓ 2")]
#[case::every_stance(every_stance(), None, "✓ 1  ✗ 1  ○ 1")]
#[case::a_decision_with_nobody_counted(
    domain::pr_activity::PrActivity::default(),
    Some(domain::ReviewDecision::Approved),
    "approved"
)]
#[case::changes_decided_with_nobody_counted(
    domain::pr_activity::PrActivity::default(),
    Some(domain::ReviewDecision::ChangesRequested),
    "changes requested"
)]
// GitHub's decision stays in the row whenever no counted verdict accounts for it, such as a
// verdict from a deleted account beside someone's comment reviews.
#[case::changes_decided_with_only_comment_reviews_counted(
    my_comments(),
    Some(domain::ReviewDecision::ChangesRequested),
    "changes requested  ○ 1"
)]
#[case::approval_decided_with_only_comment_reviews_counted(
    my_comments(),
    Some(domain::ReviewDecision::Approved),
    "approved  ○ 1"
)]
#[case::a_counted_approval_while_more_reviews_are_required(
    crate::test_support::verdicts(1, 0),
    Some(domain::ReviewDecision::ReviewRequired),
    "✓ 1"
)]
#[case::changes_decided_beside_only_counted_approvals(
    crate::test_support::verdicts(1, 0),
    Some(domain::ReviewDecision::ChangesRequested),
    "changes requested  ✓ 1"
)]
#[case::a_decision_its_counted_verdicts_account_for(
    crate::test_support::verdicts(1, 1),
    Some(domain::ReviewDecision::ChangesRequested),
    "✓ 1  ✗ 1"
)]
fn a_pr_row_counts_its_reviewers_by_where_they_stand(
    #[case] activity: domain::pr_activity::PrActivity,
    #[case] decision: Option<domain::ReviewDecision>,
    #[case] expected: &str,
) {
    assert_eq!(review_text(activity, decision), expected);
}

/// The row shows counts as symbols, so the words for each stance shown are what `/` matches.
#[rstest]
#[case::approvals("approved")]
#[case::requests_for_changes("changes requested")]
#[case::comment_reviews("commented")]
fn the_filter_finds_a_pr_by_the_stances_its_row_counts(#[case] query: &str) {
    let line = item_line(&StatusItem::Pr(domain::PullRequest {
        activity: every_stance(),
        ..reviewed(domain::PrKind::Mine, 0, 0)
    }));

    assert!(
        line.all_text().contains(query),
        "{query:?} not in {:?}",
        line.all_text()
    );
}

#[test]
fn each_count_carries_the_stance_it_counts() {
    use domain::pr_reviewer::Stance;
    let line = item_line(&StatusItem::Pr(domain::PullRequest {
        activity: every_stance(),
        ..reviewed(domain::PrKind::Mine, 0, 0)
    }));

    let pieces: Vec<(String, Option<Stance>)> = line.secondary[2]
        .pieces
        .iter()
        .map(|piece| (piece.text.clone(), piece.stance))
        .collect();
    assert_eq!(
        pieces,
        vec![
            ("✓ 1".to_string(), Some(Stance::Approved)),
            ("  ".to_string(), None),
            ("✗ 1".to_string(), Some(Stance::ChangesRequested)),
            ("  ".to_string(), None),
            ("○ 1".to_string(), Some(Stance::Commented)),
        ]
    );
}

#[test]
fn a_draft_row_says_draft_whoever_reviewed_it() {
    let line = item_line(&StatusItem::Pr(domain::PullRequest {
        activity: every_stance(),
        ..my_draft()
    }));

    assert_eq!(line.secondary[2].text(), "draft");
}

// ── with_review_state ────────────────────────────────────────────────────────

fn agent_on_42(
    status: domain::AgentStatus,
) -> std::collections::HashMap<domain::pr_id::PrId, domain::AgentStatus> {
    std::collections::HashMap::from([(domain::pr_id::PrId::of(&review_request()), status)])
}

#[rstest]
#[case(domain::AgentStatus::Reviewing, "agent reviewing")]
#[case(domain::AgentStatus::NeedsYou, "agent needs you")]
#[case(domain::AgentStatus::ReviewReady, "agent review ready")]
#[case(domain::AgentStatus::Open, "agent session open")]
fn a_pull_request_with_an_agent_shows_its_status_in_place_of_its_turn(
    #[case] status: domain::AgentStatus,
    #[case] expected: &str,
) {
    let row = FlatRow::Single(pr().into());
    let parts = with_review_state(
        flat_row_line(&row),
        &row,
        &agent_on_42(status),
        &std::collections::HashMap::new(),
    );
    assert_eq!(parts.subcategory.as_deref(), Some(expected));
}

#[test]
fn a_pull_request_without_an_agent_keeps_its_turn_reason() {
    let row = FlatRow::Single(pr().into());
    let parts = with_review_state(
        flat_row_line(&row),
        &row,
        &std::collections::HashMap::new(),
        &std::collections::HashMap::new(),
    );
    assert_eq!(parts.subcategory.as_deref(), Some("review requested"));
}

#[test]
fn another_pull_request_s_agent_leaves_this_row_alone() {
    let other = domain::PullRequest {
        number: 43,
        ..review_request()
    };
    let row = FlatRow::Single(StatusItem::Pr(other).into());
    let parts = with_review_state(
        flat_row_line(&row),
        &row,
        &agent_on_42(domain::AgentStatus::Reviewing),
        &std::collections::HashMap::new(),
    );
    assert_eq!(parts.subcategory.as_deref(), Some("review requested"));
}

#[test]
fn a_pull_request_in_a_group_shows_its_agent_status() {
    let row = FlatRow::GroupChild {
        parent_key: GroupKey::new("g".to_string()),
        depth: 1,
        item: pr().into(),
        is_last: true,
    };
    let parts = with_review_state(
        flat_row_line(&row),
        &row,
        &agent_on_42(domain::AgentStatus::NeedsYou),
        &std::collections::HashMap::new(),
    );
    assert_eq!(parts.subcategory.as_deref(), Some("agent needs you"));
}

// ── goals ─────────────────────────────────────────────────────────────────────

/// Each row of `items` as its depth below the heads above it and the number of the issue it shows,
/// in order, with every group expanded. A headless group's rows sit at its own depth.
fn shape(items: &[DisplayItem]) -> Vec<(usize, u64)> {
    fn number(row: &ListRow) -> u64 {
        match &row.item {
            StatusItem::Issue(issue) => issue.number,
            other => panic!("only issues are built here, got {other:?}"),
        }
    }
    fn walk(item: &DisplayItem, depth: usize, out: &mut Vec<(usize, u64)>) {
        match item {
            DisplayItem::Single(row) => out.push((depth, number(row))),
            DisplayItem::Group { head, children, .. } => {
                let inner = match head {
                    Some(head) => {
                        out.push((depth, number(head)));
                        depth + 1
                    }
                    None => depth,
                };
                for child in children {
                    walk(child, inner, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    for item in items {
        walk(item, 0, &mut out);
    }
    out
}

#[test]
fn a_search_that_matches_a_step_shows_it_under_its_epic() {
    let filter = Filter {
        category: None,
        query: Some("count by reason".to_string()),
    };
    let shown = build_unified(
        crate::test_support::goal_and_loose_issues(),
        &filter,
        |_| None,
    );
    assert_eq!(shape(&shown), vec![(0, 327), (1, 400), (2, 401)]);
}

#[test]
fn a_search_that_matches_an_epic_keeps_its_whole_goal() {
    let filter = Filter {
        category: None,
        query: Some("notice when".to_string()),
    };
    let shown = build_unified(
        crate::test_support::goal_and_loose_issues(),
        &filter,
        |_| None,
    );
    assert_eq!(
        shape(&shown),
        vec![
            // #403 ranks above Low, and its own row shows its epic's title.
            (0, 403),
            (0, 327),
            (1, 361),
            (1, 366),
            (1, 400),
            (2, 402),
            (2, 401),
        ]
    );
}

#[test]
fn a_ready_step_on_a_row_of_its_own_still_shows_ready() {
    let epic = crate::test_support::hub_issue(1, "Epic", None);
    let mut mine = crate::test_support::hub_issue(2, "Mine", Some(1));
    mine.urgency = domain::Urgency::Medium;
    let other = crate::test_support::hub_issue(3, "Other", Some(1));
    let shown = build_unified(
        vec![
            StatusItem::Issue(epic),
            StatusItem::Issue(mine),
            StatusItem::Issue(other),
        ],
        &Filter::default(),
        |_| None,
    );
    let rows = flatten(&shown, &HashSet::new());
    let text = flat_row_line(&rows[0]).all_text();
    assert!(text.contains("#2"), "{text}");
    assert!(text.contains("ready"), "{text}");
    assert!(text.contains("in #1 Epic"), "{text}");
}

/// The list for epic #429, whose only open issue, #430, needs me.
fn goal_whose_only_open_issue_needs_me() -> Vec<DisplayItem> {
    let epic = crate::test_support::hub_issue(429, "Every key works", None);
    let mut mine = crate::test_support::hub_issue(430, "Fix the help popup", Some(429));
    mine.urgency = domain::Urgency::Medium;
    build_unified(
        vec![StatusItem::Issue(mine), StatusItem::Issue(epic)],
        &Filter::default(),
        |_| None,
    )
}

#[test]
fn a_goal_whose_only_open_issue_needs_me_is_a_row_of_its_own_beside_it() {
    let shown = goal_whose_only_open_issue_needs_me();
    assert_eq!(shape(&shown), vec![(0, 430), (0, 429)]);
    let DisplayItem::Single(epic_row) = &shown[1] else {
        panic!("expected the epic as a row of its own, got {:?}", shown[1]);
    };
    assert!(matches!(&epic_row.mark, Some(GoalMark::Epic(goal)) if goal.steps_left() == 1));
}

#[test]
fn a_goal_with_no_nested_rows_is_still_labelled_goal() {
    let shown = goal_whose_only_open_issue_needs_me();
    let rows = flatten(&shown, &HashSet::new());
    let categories: Vec<String> = rows.iter().map(|row| flat_row_line(row).category).collect();
    assert_eq!(categories, vec!["Issue", "Goal"]);
}

#[test]
fn a_search_that_leaves_out_issues_leaves_out_goals() {
    let filter = Filter {
        category: None,
        query: Some("-issue".to_string()),
    };
    let shown = build_unified(
        crate::test_support::goal_and_loose_issues(),
        &filter,
        |_| None,
    );
    assert_eq!(shape(&shown), Vec::<(usize, u64)>::new());
}

/// The rows a search for `query` keeps from a goal with nested rows, #327, labelled `feature`, a
/// goal with none, #429, whose only open issue, #430, needs me, and issues in no goal.
fn rows_kept_from_two_goals(query: &str) -> Vec<(usize, u64)> {
    let mut items: Vec<StatusItem> = crate::test_support::goal_and_loose_issues()
        .into_iter()
        .map(|item| match item {
            StatusItem::Issue(mut issue) if issue.number == 327 => {
                issue.labels = vec!["feature".to_string()];
                StatusItem::Issue(issue)
            }
            other => other,
        })
        .collect();
    let mut mine = crate::test_support::hub_issue(430, "Fix the help popup", Some(429));
    mine.urgency = domain::Urgency::Medium;
    items.push(StatusItem::Issue(crate::test_support::hub_issue(
        429,
        "Every key works",
        None,
    )));
    items.push(StatusItem::Issue(mine));
    let filter = Filter {
        category: None,
        query: Some(query.to_string()),
    };
    shape(&build_unified(items, &filter, |_| None))
}

#[test]
fn a_search_that_leaves_out_goals_leaves_out_their_nested_rows() {
    assert_eq!(
        rows_kept_from_two_goals("-goal"),
        // #403 and #430 need me, so each is on a row of its own rather than in its goal.
        vec![(0, 11), (0, 403), (0, 430), (0, 10), (0, 9)]
    );
}

#[test]
fn a_search_for_ready_steps_in_goals_shows_them_under_their_epic() {
    assert_eq!(
        rows_kept_from_two_goals("goal ready"),
        vec![(0, 327), (1, 361), (1, 400), (2, 402), (2, 401)]
    );
}

#[test]
fn a_search_that_leaves_out_an_epics_label_keeps_its_steps() {
    let kept = rows_kept_from_two_goals("-feature");
    for step in [(1, 361), (1, 366), (1, 400), (2, 402), (2, 401)] {
        assert!(kept.contains(&step), "{step:?} is missing from {kept:?}");
    }
}

#[test]
fn a_goal_rows_keys_act_on_its_epic() {
    let shown = build_unified(
        crate::test_support::goal_and_loose_issues(),
        &Filter::default(),
        |_| None,
    );
    let rows = flatten(&shown, &HashSet::new());
    let header = rows
        .iter()
        .find(|row| matches!(row, FlatRow::GroupHeader { head: Some(_), .. }))
        .unwrap();
    assert_eq!(SelectedItemKind::from_row(header), SelectedItemKind::Issue);
    let url = header.signal().and_then(|row| item_url(&row.item));
    assert_eq!(url, Some("https://github.com/ooloth/hub/issues/327"));
}

/// What each top-level entry of `items` is, by its first signal's urgency and kind, so two lists
/// can be compared for rank and grouping.
fn ranked_shape(items: &[DisplayItem]) -> Vec<String> {
    fn first(item: &DisplayItem) -> &StatusItem {
        match item {
            DisplayItem::Single(row)
            | DisplayItem::Group {
                head: Some(row), ..
            } => &row.item,
            DisplayItem::Group { children, .. } => first(&children[0]),
        }
    }
    items
        .iter()
        .map(|item| {
            let signal = first(item);
            let rows = match item {
                DisplayItem::Single(_) => 1,
                DisplayItem::Group { children, .. } => children.len(),
            };
            format!(
                "{:?} {} ×{rows}",
                item_urgency(signal),
                item_line(signal).flat()
            )
        })
        .collect()
}

fn package_in(repo: &str, package: &str, severity: domain::AlertSeverity) -> StatusItem {
    let (owner, name) = repo.split_once('/').unwrap();
    crate::test_support::security(
        &domain::RepoSlug::new(owner, name),
        vec![crate::test_support::dependabot_alert(
            package,
            1,
            severity,
            domain::DependencyScope::Runtime,
            None,
        )],
    )
}

fn medium_issue(number: u64, title: &str) -> StatusItem {
    StatusItem::Issue(domain::Issue {
        urgency: domain::Urgency::Medium,
        ..crate::test_support::hub_issue(number, title, None)
    })
}

/// A search that leaves a repo's Low package but not its Critical one ranks the Low row below a
/// Medium issue the search also keeps, as it would rank without the Critical package.
#[test]
fn a_search_ranks_what_it_keeps_by_what_it_keeps() {
    use domain::AlertSeverity;
    let items = vec![
        package_in("owner/repo", "alpha-pkg", AlertSeverity::Critical),
        package_in("owner/repo", "zeta-pkg", AlertSeverity::Low),
        medium_issue(7, "zeta mine"),
    ];
    let shown = build_unified(
        items,
        &Filter {
            category: None,
            query: Some("zeta".to_string()),
        },
        |_| None,
    );

    let urgencies: Vec<domain::Urgency> = ranked_shape(&shown)
        .iter()
        .map(|line| match line.split_once(' ') {
            Some(("Medium", _)) => domain::Urgency::Medium,
            Some(("Low", _)) => domain::Urgency::Low,
            _ => panic!("unexpected row {line}"),
        })
        .collect();
    assert_eq!(
        urgencies,
        vec![domain::Urgency::Medium, domain::Urgency::Low]
    );
}

proptest::proptest! {
    /// Rows that are not goals rank and group as the list ranked them before goals existed: the
    /// filter first, then a stable sort by urgency, then the groups where their first row lands.
    #[test]
    fn rows_that_are_not_goals_rank_as_filtering_first_ranks_them(
        packages in proptest::collection::vec(
            (0_usize..2, 0_usize..4, 0_usize..4),
            0..10,
        ),
        issues in proptest::collection::vec(0_usize..4, 0..4),
        query in proptest::option::of(proptest::sample::select(vec!["a", "b", "c", "d"])),
    ) {
        use domain::AlertSeverity;
        let repos = ["owner/one", "owner/two"];
        let names = ["a-pkg", "b-pkg", "c-pkg", "d-pkg"];
        let severities = [
            AlertSeverity::Critical,
            AlertSeverity::High,
            AlertSeverity::Medium,
            AlertSeverity::Low,
        ];
        let mut seen = HashSet::new();
        let mut items: Vec<StatusItem> = packages
            .into_iter()
            .filter(|(repo, name, _)| seen.insert((*repo, *name)))
            .map(|(repo, name, severity)| package_in(repos[repo], names[name], severities[severity]))
            .collect();
        let titles = ["a issue", "b issue", "c issue", "d issue"];
        items.extend(
            issues
                .into_iter()
                .enumerate()
                .map(|(at, title)| medium_issue(100 + at as u64, titles[title])),
        );
        let filter = Filter {
            category: None,
            query: query.map(str::to_string),
        };

        let mut expected: Vec<StatusItem> = items
            .iter()
            .filter(|item| match &filter.query {
                Some(q) => QueryTerms::parse(q)
                    .matches(&item_line(item).all_text().to_lowercase()),
                None => true,
            })
            .cloned()
            .collect();
        expected.sort_by_key(item_urgency);

        proptest::prop_assert_eq!(
            ranked_shape(&build_unified(items, &filter, |_| None)),
            ranked_shape(&aggregate(expected)),
        );
    }
}

/// Low issues in no goal fold into one group per repository, and a repository with only one keeps
/// it as a row of its own.
#[test]
fn low_issues_in_no_goal_fold_per_repository_and_a_lone_one_stays_a_row() {
    let low_in = |owner: &str, name: &str, number: u64| {
        StatusItem::Issue(domain::Issue {
            repo: domain::RepoSlug::new(owner, name),
            ..crate::test_support::hub_issue(number, "t", None)
        })
    };
    let shown = build_unified(
        vec![
            low_in("o", "one", 1),
            low_in("o", "two", 2),
            low_in("o", "one", 3),
            low_in("o", "two", 4),
            low_in("o", "three", 5),
        ],
        &Filter::default(),
        |_| None,
    );
    let shape: Vec<String> = shown
        .iter()
        .map(|item| match item {
            DisplayItem::Group {
                label, children, ..
            } => format!("{label:?} ×{}", children.len()),
            DisplayItem::Single(row) => match &row.item {
                StatusItem::Issue(issue) => format!("#{}", issue.number),
                _ => "other".to_string(),
            },
        })
        .collect();
    assert_eq!(
        shape,
        vec![
            format!("{:?} ×2", GroupKey::new("Issues · o/one".to_string())),
            format!("{:?} ×2", GroupKey::new("Issues · o/two".to_string())),
            "#5".to_string(),
        ]
    );
}

#[rstest]
#[case::none(0, "0 steps left")]
#[case::one(1, "1 step left")]
#[case::several(5, "5 steps left")]
fn a_goal_says_how_many_steps_are_left(#[case] steps: u32, #[case] note: &str) {
    assert_eq!(steps_left_note(steps), note);
}
