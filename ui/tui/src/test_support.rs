//! Fixtures shared by the TUI's tests.
use domain::pr_activity::{LatestVerdict, Opinion, Participant, PrActivity, Requested};

/// My pull request #7 on `ooloth/hub`, from `feat/thing` into `main`, opened just now, with no
/// body, reviews, CI result or activity. Tests that need other values set them with struct update.
pub(crate) fn pull_request() -> domain::PullRequest {
    domain::PullRequest {
        number: 7,
        title: "test pr".to_string(),
        repo: domain::RepoSlug::new("ooloth", "hub"),
        url: "https://github.com/ooloth/hub/pull/7".to_string(),
        age: chrono::Duration::zero(),
        urgency: domain::Urgency::Low,
        kind: domain::PrKind::Mine,
        draft: false,
        author: "ooloth".to_string(),
        author_trust: domain::AuthorTrust::default(),
        review_decision: None,
        comment_count: 0,
        head_branch: "feat/thing".to_string(),
        base_branch: "main".to_string(),
        body: None,
        ci_status: None,
        changed_files: vec![],
        total_changed_files: 0,
        review_threads: vec![],
        pr_comments: vec![],
        merge_readiness: domain::MergeReadiness::NotYetKnown,
        activity: PrActivity::default(),
    }
}

/// Two approvals, a request for changes, three who only commented, and two still asked.
pub(crate) fn every_kind_of_reviewer() -> PrActivity {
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
        ..verdicts(2, 1)
    }
}

/// Activity in which `approvals` reviewers approved and `changes_requested` others asked for
/// changes, each as their latest verdict.
pub(crate) fn verdicts(approvals: u32, changes_requested: u32) -> PrActivity {
    let verdict = |opinion: Opinion, n: u32| LatestVerdict {
        by: Participant::Person(format!("{opinion:?}-{n}")),
        opinion,
        at: chrono::DateTime::UNIX_EPOCH,
    };
    PrActivity {
        verdicts: (0..approvals)
            .map(|n| verdict(Opinion::Approved, n))
            .chain((0..changes_requested).map(|n| verdict(Opinion::ChangesRequested, n)))
            .collect(),
        ..PrActivity::default()
    }
}

/// Linear issue ENG-99, in progress, opened just now.
pub(crate) fn linear_issue() -> workflows::status::StatusItem {
    workflows::status::StatusItem::Linear(domain::LinearIssue {
        identifier: "ENG-99".to_string(),
        title: "Do the thing".to_string(),
        url: "https://linear.app/eng/issue/ENG-99".to_string(),
        state: "In Progress".to_string(),
        age: chrono::Duration::zero(),
        urgency: domain::Urgency::Medium,
    })
}

/// `ooloth/hub` issue `number` called `title`, Low, opened two days ago, under issue `parent` when
/// it names one.
pub(crate) fn hub_issue(number: u64, title: &str, parent: Option<u64>) -> domain::Issue {
    let repo = domain::RepoSlug::new("ooloth", "hub");
    domain::Issue {
        number,
        title: title.to_string(),
        repo: repo.clone(),
        url: format!("https://github.com/ooloth/hub/issues/{number}"),
        author: "ooloth".to_string(),
        age: chrono::Duration::days(2),
        urgency: domain::Urgency::Low,
        labels: vec![],
        body: Some(format!("The body of #{number}.")),
        relations: domain::goals::Relations {
            ancestors: parent
                .map(|number| domain::goals::Ancestor {
                    issue: domain::goals::IssueRef::GitHub {
                        repo: repo.clone(),
                        number,
                    },
                    state: domain::goals::IssueState::Open,
                    open_blockers: 0,
                })
                .into_iter()
                .collect(),
            ..domain::goals::Relations::default()
        },
    }
}

/// A goal in `ooloth/hub` beside issues in no goal, in no particular order: epic #327 holds
/// #361, which can start, #366, which two open issues block, task #400 with subtasks #401 and
/// #402, and #403, ranked Medium as an issue assigned to me would be. #9 and #10 are in no goal,
/// and #11, in no goal, is ranked Medium.
pub(crate) fn goal_and_loose_issues() -> Vec<workflows::status::StatusItem> {
    use workflows::status::StatusItem;
    let mut epic = hub_issue(327, "Notice when it's my turn", None);
    epic.relations.open_sub_issues = 4;
    epic.relations.sub_issue_order = [361, 366, 400, 403]
        .into_iter()
        .map(|number| domain::goals::IssueRef::GitHub {
            repo: epic.repo.clone(),
            number,
        })
        .collect();
    let mut blocked = hub_issue(366, "The TUI never fetches", Some(327));
    blocked.relations.open_blockers = 2;
    let mut task = hub_issue(400, "Notifications", Some(327));
    task.relations.open_sub_issues = 2;
    let mut mine = hub_issue(403, "Rank my turns by age", Some(327));
    mine.urgency = domain::Urgency::Medium;
    let mut also_mine = hub_issue(11, "Fix the status bar", None);
    also_mine.urgency = domain::Urgency::Medium;
    [
        also_mine,
        hub_issue(10, "Document the runtime tree", None),
        mine,
        hub_issue(402, "Name the reasons", Some(400)),
        hub_issue(401, "Count by reason", Some(400)),
        task,
        blocked,
        hub_issue(361, "Confirm the daemon started", Some(327)),
        epic,
        hub_issue(9, "Rename a parameter", None),
    ]
    .into_iter()
    .map(StatusItem::Issue)
    .collect()
}

/// Jira issue `key`, Ready, a Medium-priority task assigned to nobody, created two days ago, first
/// in its team's order.
pub(crate) fn jira_issue(key: &str) -> domain::JiraIssue {
    let key = domain::JiraIssueKey::parse(key).unwrap();
    domain::JiraIssue {
        url: format!("https://example.atlassian.net/browse/{key}"),
        key,
        summary: "Do the thing".to_string(),
        status: domain::JiraStatus {
            name: "Ready".to_string(),
            category: domain::JiraStatusCategory::ToDo,
        },
        issue_type: "Task".to_string(),
        priority: Some("Medium".to_string()),
        labels: vec![],
        parent: None,
        due: None,
        age: chrono::Duration::days(2),
        assignee: domain::JiraAssignee::Nobody,
        team_order: domain::JiraTeamOrder::Ranked(0),
    }
}

/// A media item whose import is blocked.
#[cfg(feature = "private")]
pub(crate) fn media_blocked() -> workflows::status::StatusItem {
    workflows::status::StatusItem::MediaBlocked(workflows::private::status::BlockedItem {
        source: "Media".to_string(),
        urgency: domain::Urgency::High,
        age: chrono::Duration::zero(),
        title: domain::UntrustedText::new("Item A"),
        error: domain::UntrustedText::new("Import failed"),
        url: "http://media-server/a".to_string(),
    })
}

/// A wanted media item that is missing.
#[cfg(feature = "private")]
pub(crate) fn media_missing() -> workflows::status::StatusItem {
    workflows::status::StatusItem::MediaMissing(workflows::private::status::MissingItem {
        source: "Media".to_string(),
        urgency: domain::Urgency::Medium,
        age: chrono::Duration::zero(),
        title: "Item B".to_string(),
        air_date: "2024-01-01".to_string(),
        url: "http://media-server/b".to_string(),
    })
}

/// A media source with items waiting in its backlog.
#[cfg(feature = "private")]
pub(crate) fn media_backlog() -> workflows::status::StatusItem {
    workflows::status::StatusItem::MediaBacklog {
        source: "Media".to_string(),
        count: 3,
    }
}

/// A media server's health warning.
#[cfg(feature = "private")]
pub(crate) fn media_health() -> workflows::status::StatusItem {
    workflows::status::StatusItem::MediaHealth(workflows::private::status::HealthItem {
        source: "Media".to_string(),
        urgency: domain::Urgency::Low,
        age: chrono::Duration::zero(),
        message: "Source unavailable".to_string(),
        url: "https://wiki.example.com/status".to_string(),
    })
}

/// One alert about the npm package `package`, numbered `number`, opened 2026-12-01.
pub(crate) fn dependabot_alert(
    package: &str,
    number: u64,
    severity: domain::AlertSeverity,
    scope: domain::DependencyScope,
    fixed_in: Option<&str>,
) -> domain::DependabotAlert {
    domain::DependabotAlert {
        number: domain::AlertNumber::new(number),
        package: domain::VulnerablePackageName::new("npm", package).unwrap(),
        severity,
        scope,
        fixed_in: fixed_in.map(str::to_string),
        opened_at: chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .to_utc(),
        advisory: domain::Advisory {
            summary: domain::UntrustedText::new(format!("{package} {number} summary")),
            description: domain::UntrustedText::new(format!("{package} {number} description")),
        },
    }
}

/// The row `alerts` make in `repo`, all about one package, seen at 2026-12-15T00:00Z.
pub(crate) fn security_package(
    repo: &domain::RepoSlug,
    alerts: Vec<domain::DependabotAlert>,
) -> domain::VulnerablePackage {
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-15T00:00:00Z")
        .unwrap()
        .to_utc();
    let rows = domain::vulnerable_packages(repo, alerts, now);
    assert_eq!(rows.len(), 1, "the alerts are about one package");
    rows.into_iter().next().unwrap()
}

/// A security row for `repo`, holding `alerts`, all about one package.
pub(crate) fn security(
    repo: &domain::RepoSlug,
    alerts: Vec<domain::DependabotAlert>,
) -> workflows::status::StatusItem {
    workflows::status::StatusItem::Security(security_package(repo, alerts))
}

/// `cross-spawn` in `repo`: two alerts on one package at different severities, a high runtime
/// one fixed in 7.1.1 and a medium one fixed in 7.1.0.
pub(crate) fn cross_spawn_package(repo: &domain::RepoSlug) -> domain::VulnerablePackage {
    use domain::{AlertSeverity, DependencyScope};
    security_package(
        repo,
        vec![
            dependabot_alert(
                "cross-spawn",
                200,
                AlertSeverity::High,
                DependencyScope::Runtime,
                Some("7.1.1"),
            ),
            dependabot_alert(
                "cross-spawn",
                196,
                AlertSeverity::Medium,
                DependencyScope::Runtime,
                Some("7.1.0"),
            ),
        ],
    )
}

/// [`cross_spawn_package`] in `owner/repo`, as a row in the list.
pub(crate) fn cross_spawn_security() -> workflows::status::StatusItem {
    workflows::status::StatusItem::Security(cross_spawn_package(&domain::RepoSlug::new(
        "owner", "repo",
    )))
}

/// The claim a real record makes for a started session `session`, since only a claim can
/// make one.
pub(crate) fn claimed_session(session: &str) -> store::agent_sessions::ClaimedSession {
    let conn = store::Connection::open_in_memory().unwrap();
    let _ = store::agent_sessions::ensure_table(&conn).unwrap();
    let record = domain::NewSession {
        key: domain::SessionKey {
            signal: domain::pr_id::PrId {
                repo: domain::RepoSlug::new("ooloth", "hub"),
                number: 7,
            },
            step: domain::AgentStep::Review,
            trigger: domain::SessionTrigger::ReviewRequest(
                domain::ReviewRequestId::parse("RRE_abc").unwrap(),
            ),
        },
        by: domain::StartedBy::Manual,
        session: domain::AgentSessionId::parse(session).unwrap(),
        window_label: "hub#7: review-code".to_string(),
    };
    match store::agent_sessions::claim(
        &conn,
        &record,
        chrono::Utc::now(),
        store::agent_sessions::Replace::Nothing,
    )
    .unwrap()
    {
        store::agent_sessions::Claim::Claimed(claimed) => claimed,
        other => panic!("a fresh table claims a started record, not {other:?}"),
    }
}

/// A kind of error a GCP query found in `web-app`'s `staging` environment, last seen just now:
/// `something broke`, written once as a one-line record.
pub(crate) fn gcp_error_kind() -> domain::monitoring::error_kind::LogErrorKind {
    let at: chrono::DateTime<chrono::Utc> = "2026-12-17T02:00:00Z".parse().unwrap_or_default();
    let occurrence = domain::monitoring::logs::occurrences::Occurrence {
        stream: domain::monitoring::logs::entries::StreamKey::new(
            "k8s_container{pod_name=web-1}stderr",
        ),
        first_at: at,
        last_at: at,
        lines: vec![domain::UntrustedText::new(
            r#"{"message":"something broke","code":500}"#,
        )],
        line_count: 1,
        record_message: Some(domain::UntrustedText::new("something broke")),
        exception_lines: domain::monitoring::logs::exception_lines::ExceptionLines::InRead,
        final_exception_line: None,
    };
    let tally = domain::monitoring::logs::tally::tally(
        vec![occurrence],
        domain::monitoring::logs::entries::Coverage::Complete,
    )
    .into_iter()
    .next()
    .unwrap_or_else(|| unreachable!("one occurrence makes one kind"));
    domain::monitoring::error_kind::LogErrorKind {
        origin: domain::monitoring::error_kind::LogOrigin::Gcp {
            gcp_project: "web-app-staging-abc123".to_string(),
        },
        title: "errors".to_string(),
        project: "web-app".to_string(),
        repo: domain::RepoSlug::new("owner", "web-app"),
        env: "staging".to_string(),
        lookback: "7d".to_string(),
        url: "https://console.cloud.google.com/logs/query".to_string(),
        urgency: domain::Urgency::High,
        age: chrono::Duration::zero(),
        tally,
        coverage: domain::monitoring::logs::entries::Coverage::Complete,
    }
}

/// The same kind of error as [`gcp_error_kind`], found by a Loki query instead.
pub(crate) fn loki_error_kind() -> domain::monitoring::error_kind::LogErrorKind {
    domain::monitoring::error_kind::LogErrorKind {
        origin: domain::monitoring::error_kind::LogOrigin::Loki,
        url: "https://grafana.example.com/explore".to_string(),
        ..gcp_error_kind()
    }
}

/// A Loki kind of error whose name and newest example are `text`, which hub did not write.
pub(crate) fn loki_error_kind_saying(text: &str) -> domain::monitoring::error_kind::LogErrorKind {
    let mut kind = loki_error_kind();
    kind.tally.name = serde_json::from_value(serde_json::Value::String(text.to_string()))
        .unwrap_or_else(|_| unreachable!("a kind's name reads from any string"));
    kind.tally.examples =
        kind.tally.examples.map(
            |example| domain::monitoring::logs::occurrences::Occurrence {
                lines: vec![domain::UntrustedText::new(text)],
                record_message: None,
                ..example
            },
        );
    kind
}

/// Every row `items` shows, heads of groups included, at any depth.
pub(crate) fn rows(items: &[crate::display::DisplayItem]) -> Vec<crate::display::ListRow> {
    items
        .iter()
        .flat_map(|item| match item {
            crate::display::DisplayItem::Single(row) => vec![row.clone()],
            crate::display::DisplayItem::Group { head, children, .. } => {
                head.iter().cloned().chain(rows(children)).collect()
            }
        })
        .collect()
}

/// `ooloth/hub#<number>`.
pub(crate) fn hub_ref(number: u64) -> domain::goals::IssueRef {
    domain::goals::IssueRef::GitHub {
        repo: domain::RepoSlug::new("ooloth", "hub"),
        number,
    }
}

/// The open epic `ooloth/hub#<number>` called `title`, holding one ticket per status, numbered on
/// from the epic.
pub(crate) fn epic(
    number: u64,
    title: &str,
    statuses: &[domain::goals::TicketStatus],
) -> domain::goals::Epic {
    domain::goals::Epic {
        issue: hub_ref(number),
        title: title.to_string(),
        url: format!("https://github.com/ooloth/hub/issues/{number}"),
        author: "ooloth".to_string(),
        state: domain::goals::IssueState::Open,
        tickets: (number + 1..)
            .zip(statuses)
            .map(|(number, status)| domain::goals::Ticket {
                issue: hub_ref(number),
                title: format!("Ticket {number}"),
                url: format!("https://github.com/ooloth/hub/issues/{number}"),
                author: "ooloth".to_string(),
                status: *status,
            })
            .collect(),
    }
}

/// One goal of every kind: an epic with work left, one closed with none, one with no tickets, and
/// each reason a goal can have none to show.
pub(crate) fn every_kind_of_goal() -> Vec<domain::goals::ActiveGoal> {
    use domain::goals::{ActiveGoal, Epic, IssueState, TicketStatus};
    let open = TicketStatus::Open { open_blockers: 0 };
    let blocked = TicketStatus::Open { open_blockers: 1 };
    let landed = TicketStatus::Landed;
    let dropped = TicketStatus::ClosedWithoutLanding;
    vec![
        ActiveGoal::Read(epic(
            557,
            "My active goal always has its next ticket ready for me",
            &[open, blocked, landed, dropped],
        )),
        ActiveGoal::Read(Epic {
            state: IssueState::Closed,
            ..epic(327, "Notice when it's my turn", &[landed, landed])
        }),
        ActiveGoal::Read(epic(600, "Nobody has broken this down", &[])),
        ActiveGoal::NotFound(hub_ref(9999)),
        ActiveGoal::ReadFailed(hub_ref(525)),
        ActiveGoal::JiraUnsupported(domain::JiraIssueKey::parse("PROJ-12").unwrap()),
        ActiveGoal::Unrecognized("hub 557".to_string()),
    ]
}

/// Serialise the entire buffer as a multi-line string (one line per row).
/// Each line loses its trailing spaces, which the pre-commit hook would strip from a snapshot.
pub(crate) fn screen_text(buf: &ratatui::buffer::Buffer) -> String {
    let w = buf.area.width as usize;
    let h = buf.area.height as usize;
    (0..h)
        .map(|y| {
            buf.content[y * w..(y + 1) * w]
                .iter()
                .map(|cell| {
                    if cell.symbol().is_empty() {
                        " "
                    } else {
                        cell.symbol()
                    }
                })
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A daemon whose last pass started just now, so the status bar says nothing about it. The
/// screens below are about other things, and a warning would crowd out what they show.
pub(crate) fn current_daemon() -> domain::daemon_health::DaemonRecord {
    use domain::daemon_health::{DaemonHealth, DaemonRecord, LastActivity, Schedule};
    use domain::daemon_pass::PassStatus;
    DaemonRecord::Recorded(DaemonHealth {
        started_at: chrono::Utc::now(),
        schedule: Schedule::every(std::time::Duration::from_mins(15)),
        activity: LastActivity::Pass(PassStatus::Ok),
    })
}
