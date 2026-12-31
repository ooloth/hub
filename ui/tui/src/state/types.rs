use std::collections::HashSet;

use anyhow::Result;
use domain::{PrKind, PullRequest};
use workflows::status::{Refresh, StatusItem};

use crate::display::{
    flatten, Category, DisplayItem, Filter, FlatRow, GroupKey, ListSnapshot, SelectedItemKind,
};

/// Which two-key submenu is currently intercepting keypresses. At most one can
/// be active at a time — mutually exclusive states represented as an enum.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) enum SubmenuState {
    #[default]
    None,
    PrActions,
    /// The review picker, holding the PR it was opened for. Capturing the target
    /// at open time keeps a background refresh from swapping the PR out from
    /// under an armed picker — the same reason `Screen::MergingPr` snapshots its
    /// `PullRequest`.
    ReviewPicker(PrReviewTarget),
}

/// Whether a PR is mine or a peer's, which decides the reviews hub offers for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PrOwnership {
    Mine,
    Peer,
}

impl PrOwnership {
    pub(crate) const fn from_kind(kind: PrKind) -> Self {
        match kind {
            PrKind::Mine => Self::Mine,
            PrKind::ToReview | PrKind::External => Self::Peer,
        }
    }

    /// The review sessions offered for a PR with this ownership, in picker order.
    ///
    /// Single source of truth for both the status-bar label and the key handler,
    /// so the bar cannot advertise a key the handler ignores.
    pub(crate) fn review_options(self) -> &'static [ReviewOption] {
        const MINE: &[ReviewOption] = &[
            ReviewOption {
                key: 'c',
                review: PrReview::ReviewMine,
                label: "code",
            },
            ReviewOption {
                key: 'f',
                review: PrReview::FixMine,
                label: "fix",
            },
            ReviewOption {
                key: 'm',
                review: PrReview::AnswerReviewers,
                label: "comments",
            },
        ];

        // A peer's PR offers no review that edits their branch.
        const PEER: &[ReviewOption] = &[ReviewOption {
            key: 'c',
            review: PrReview::ReviewPeer,
            label: "code",
        }];

        let options = match self {
            Self::Mine => MINE,
            Self::Peer => PEER,
        };

        assert!(
            !options.is_empty(),
            "review picker offers no option for this ownership"
        );
        assert!(
            options
                .iter()
                .enumerate()
                .all(|(i, option)| options.iter().skip(i + 1).all(|o| o.key != option.key)),
            "review picker options share a key"
        );
        assert!(
            options
                .iter()
                .all(|option| option.review.ownership() == self),
            "review picker offers a review meant for a different ownership"
        );
        options
    }
}

/// What a review session does to a PR.
///
/// Flat rather than an ownership-by-mode pair so that a peer's PR combined with a
/// fixing skill is not a value anyone can write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PrReview {
    /// My PR: read it critically, change nothing.
    ReviewMine,
    /// My PR: review and fix it.
    FixMine,
    /// My PR: work through what reviewers said.
    AnswerReviewers,
    /// Someone else's PR: read it critically, change nothing.
    ReviewPeer,
}

impl PrReview {
    /// The skill the review runs, which names both its slash command and its Rex tab.
    pub(crate) const fn skill(self) -> domain::ReviewSkill {
        match self {
            Self::ReviewMine | Self::ReviewPeer => domain::ReviewSkill::ReviewCode,
            Self::FixMine => domain::ReviewSkill::ReviewConverge,
            Self::AnswerReviewers => domain::ReviewSkill::ReviewPrCommentsConverge,
        }
    }

    pub(crate) fn slash_command(self) -> String {
        self.skill().slash_command()
    }

    pub(crate) const fn ownership(self) -> PrOwnership {
        match self {
            Self::ReviewMine | Self::FixMine | Self::AnswerReviewers => PrOwnership::Mine,
            Self::ReviewPeer => PrOwnership::Peer,
        }
    }
}

/// One entry in the review picker: the key that selects it, what it launches,
/// and how the status bar names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ReviewOption {
    pub(crate) key: char,
    pub(crate) review: PrReview,
    pub(crate) label: &'static str,
}

/// The PR a review picker was opened for, captured at the moment it opens.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PrReviewTarget {
    pub(crate) repo: String,
    pub(crate) number: u64,
    pub(crate) head_branch: String,
    pub(crate) ownership: PrOwnership,
    /// The login of whoever opened the PR, which its Rex tab's label names.
    pub(crate) author: String,
    /// The request for my review by name still waiting on the PR, if one is, which a review
    /// session started on it stands for (decision 037).
    pub(crate) review_request: Option<domain::ReviewRequestId>,
}

impl PrReviewTarget {
    pub(crate) fn from_pr(pr: &PullRequest) -> Self {
        Self {
            repo: pr.repo.to_string(),
            number: pr.number,
            head_branch: pr.head_branch.clone(),
            ownership: PrOwnership::from_kind(pr.kind),
            author: pr.author.clone(),
            review_request: pr
                .activity
                .pending_request_for_me()
                .map(|request| request.id.clone()),
        }
    }
}

#[cfg(test)]
mod review_option_tests {
    use rstest::rstest;

    use super::{PrOwnership, PrReview};

    #[test]
    fn peer_pr_offers_only_a_read_only_review() {
        let options = PrOwnership::Peer.review_options();
        let offered: Vec<_> = options.iter().map(|o| (o.key, o.review)).collect();
        assert_eq!(offered, vec![('c', PrReview::ReviewPeer)]);
    }

    #[test]
    fn my_pr_offers_read_only_fix_and_reviewer_replies() {
        let options = PrOwnership::Mine.review_options();
        let offered: Vec<_> = options.iter().map(|o| (o.key, o.review)).collect();
        assert_eq!(
            offered,
            vec![
                ('c', PrReview::ReviewMine),
                ('f', PrReview::FixMine),
                ('m', PrReview::AnswerReviewers),
            ]
        );
    }

    #[rstest]
    #[case(PrOwnership::Mine)]
    #[case(PrOwnership::Peer)]
    fn every_offered_review_belongs_to_the_ownership_it_is_offered_for(
        #[case] ownership: PrOwnership,
    ) {
        for option in ownership.review_options() {
            assert_eq!(option.review.ownership(), ownership, "key {}", option.key);
        }
    }

    #[rstest]
    #[case(PrReview::ReviewMine, "/review-code")]
    #[case(PrReview::ReviewPeer, "/review-code")]
    #[case(PrReview::FixMine, "/review-converge")]
    #[case(PrReview::AnswerReviewers, "/review-pr-comments-converge")]
    fn slash_command_names_the_skill_for_each_review(
        #[case] review: PrReview,
        #[case] expected: &str,
    ) {
        assert_eq!(review.slash_command(), expected);
    }
}

#[derive(Debug, Default)]
pub(crate) enum RefreshState {
    #[default]
    Idle,
    InProgress,
    /// Some sources failed. The signals shown are from the last refresh that the cache accepted,
    /// which is this one when other sources answered with signals, or an earlier one when nothing
    /// that answered had any.
    Partial(Vec<String>),
    Failed(String),
}

/// Whether the `UnifiedList` is showing a split detail pane below the list.
/// `detail_scroll` only exists inside the visible variant — a hidden pane cannot
/// have a stale scroll offset.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum DetailMode {
    #[default]
    Hidden,
    /// Split view is open showing the selected signal's detail (PR body,
    /// issue body, CI log, etc.).
    Visible { detail_scroll: u16 },
}

/// What the Signals screen shows. A screen with a number key of its own is a
/// [`super::NumberedScreen`].
#[derive(Debug)]
pub(crate) enum Screen {
    UnifiedList {
        items: Vec<DisplayItem>,
        flat_rows: Vec<FlatRow>,
        /// The selected row's index in `flat_rows`, where an expanded group's children are rows,
        /// not in `items`, where a group is one.
        selected: usize,
        filter: Filter,
        expanded_groups: HashSet<GroupKey>,
        detail_mode: DetailMode,
    },
    MergingPr {
        /// The list the prompt was opened from, which the prompt does not draw. Refreshes update
        /// it, and cancelling or committing restores it. The selection keeps its row number, so
        /// a refresh that adds or removes rows above the PR restores it on a different signal.
        parent: ListSnapshot,
        pr: PullRequest,
    },
}

impl Default for Screen {
    fn default() -> Self {
        Self::UnifiedList {
            items: vec![],
            flat_rows: vec![],
            selected: 0,
            filter: Filter::default(),
            expanded_groups: HashSet::new(),
            detail_mode: DetailMode::Hidden,
        }
    }
}

impl Screen {
    /// The unified list a snapshot was taken from, with its rows flattened from the snapshot's
    /// own items and expanded groups.
    pub(crate) fn from_snapshot(snapshot: ListSnapshot) -> Self {
        let flat_rows = flatten(&snapshot.items, &snapshot.expanded_groups);
        assert!(
            snapshot.selected < flat_rows.len().max(1),
            "restored selection {} is past the last of {} rows",
            snapshot.selected,
            flat_rows.len()
        );
        Self::UnifiedList {
            flat_rows,
            items: snapshot.items,
            selected: snapshot.selected,
            filter: snapshot.filter,
            expanded_groups: snapshot.expanded_groups,
            detail_mode: snapshot.detail_mode,
        }
    }

    pub(crate) fn selected_status_item(&self) -> Option<StatusItem> {
        self.selected_row().map(|row| row.item)
    }

    /// The selected signal as its row shows it, with what the row shows about its goal.
    pub(crate) fn selected_row(&self) -> Option<crate::display::ListRow> {
        match self {
            Self::UnifiedList {
                flat_rows,
                selected,
                ..
            } => flat_rows.get(*selected)?.signal().cloned(),
            Self::MergingPr { pr, .. } => Some(StatusItem::Pr(pr.clone()).into()),
        }
    }

    /// Returns the `SelectedItemKind` for the currently selected row.
    pub(crate) fn selected_item_kind(&self) -> SelectedItemKind {
        match self {
            Self::UnifiedList {
                flat_rows,
                selected,
                ..
            } => match flat_rows.get(*selected) {
                Some(row) => SelectedItemKind::from_row(row),
                None => SelectedItemKind::Other,
            },
            Self::MergingPr { .. } => SelectedItemKind::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Quit,
    /// Show the screen a number key names.
    ShowScreen(super::NumberedScreen),
    /// What a key asks of the Goals screen.
    Goals(super::goals::GoalsAction),
    ToggleHelp,
    CloseHelp,
    Back,
    MoveUp,
    MoveDown,
    MoveToTop,
    MoveToBottom,
    MovePageUp,
    MovePageDown,
    PendingG,
    Enter,
    ExpandGroup,
    CollapseGroup,
    Investigate,
    /// Bring the selected pull request's agent session into view.
    ShowSession,
    OpenReviewPicker,
    CommitReview(PrReview),
    CancelReview,
    OpenUrl,
    PrActionSubmenu,
    CancelPrSubmenu,
    OpenPrDiffInDelta,
    Refresh,
    ApproveForAgent,
    MergePr,
    OpenInOcto,
    OpenInLazygit,
    CommitMerge,
    CancelMerge,
    ScrollDetailDown,
    ScrollDetailUp,
    // Filter actions — only take effect from UnifiedList in normal mode.
    FilterCategory(Category),
    ClearFilter,
    StartQuery,
    AppendQuery(char),
    BackspaceQuery,
    CommitQuery,
    CancelQuery,
}

pub(crate) enum Effect {
    Quit,
    OpenUrl(String),
    OpenPrDiffInDelta {
        repo: String,
        number: u64,
        author: String,
    },
    SetIssueLabels {
        repo: String,
        number: u64,
        labels: Vec<String>,
    },
    MergePullRequest {
        repo: String,
        number: u64,
    },
    /// An agent session to open in a window of its own, which a key the user pressed asked for.
    Launch(Launch, crate::input::KeyPress),
    /// Bring this pull request's open agent session into view.
    ShowSession(PrReviewTarget),
    /// Decide what automatic reviews do now, and start what they say to (decision 036).
    AutoReview,
    /// Record what became of a launch that ran off the loop, against the session it recorded.
    RecordOutcome {
        key: domain::SessionKey,
        session: domain::AgentSessionId,
        outcome: domain::LaunchOutcome,
    },
    OpenInOcto {
        repo: String,
        number: u64,
        author: String,
        head_branch: String,
    },
    OpenInLazygit {
        repo: String,
        number: u64,
        author: String,
        head_branch: String,
    },
    StartRefresh,
    /// Update every project's repository clone and its default-branch checkout, without fetching
    /// signals.
    UpdateClones,
    /// Replace the cache with a refresh the shared rule accepted.
    WriteCache(workflows::freshness::FreshPayload),
}

/// An agent session hub opens in a window of its own, with what it needs to open it.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Launch {
    Ci {
        repo: String,
        workflow: String,
        run_url: String,
    },
    /// A session that recommends a goal's next step.
    Goal {
        epic: domain::goals::IssueRef,
        /// Who opened the goal's epic.
        author: String,
    },
    Issue {
        repo: String,
        number: u64,
        author: String,
    },
    /// An investigation of one kind of error a log query found.
    LogError {
        kind: domain::monitoring::error_kind::LogErrorKind,
    },
    Pr {
        repo: String,
        number: u64,
        ownership: PrOwnership,
        author: String,
        head_branch: String,
    },
    Review {
        target: PrReviewTarget,
        review: PrReview,
    },
    Security {
        package: domain::VulnerablePackage,
    },
    #[cfg(feature = "private")]
    MediaBlocked {
        title: domain::UntrustedText,
        error: domain::UntrustedText,
    },
}

impl Launch {
    /// What the key hint beside `i` says this launch does.
    pub(crate) const fn hint(&self) -> &'static str {
        match self {
            Self::Goal { .. } => "next step",
            Self::Pr { .. } => "ask",
            Self::Review { .. } => "review",
            Self::Ci { .. }
            | Self::Issue { .. }
            | Self::LogError { .. }
            | Self::Security { .. } => "investigate",
            #[cfg(feature = "private")]
            Self::MediaBlocked { .. } => "investigate",
        }
    }
}

pub(crate) enum Msg {
    /// What a key asked for, with the proof that a key asked for it.
    Action(Action, crate::input::KeyPress),
    Tick,
    FetchResult(Result<Refresh>),
    /// What a read of the database found, or why it failed.
    DatabaseRead(Result<store::snapshot::Snapshot, String>),
    /// What the terminal said about the tabs open in every session of it, in the listing numbered
    /// `poll` in the order they started.
    TerminalPolled {
        poll: u64,
        view: domain::TerminalView,
    },
    /// An automatic start that ran off the loop reported back.
    LaunchFinished(crate::auto_review::LaunchReport),
    /// A launch a key started off the loop reported back.
    KeyLaunchFinished(super::key_launch::KeyLaunchReport),
    /// `s` finished trying to bring a session into view, with what the status bar says, if
    /// anything.
    SessionShown(Option<String>),
    /// An update of the repository clones and their worktrees finished: the projects that failed,
    /// or why none could be tried.
    ClonesUpdated(Result<Vec<workflows::fetch::CloneUpdateFailure>, String>),
}

#[cfg(test)]
mod review_target_tests {
    use super::PrReviewTarget;
    use chrono::{TimeZone, Utc};

    fn asking_me(request: Option<domain::ReviewRequest>) -> domain::PullRequest {
        let mut pr = crate::test_support::pull_request();
        pr.kind = domain::PrKind::ToReview;
        pr.activity.requests = vec![domain::pr_activity::Requested::Me];
        pr.activity.my_request = request;
        pr
    }

    /// A review started on a pull request stands for its pending request for my review, so the
    /// record keeps hub from starting a second session on it (decision 037).
    #[test]
    fn a_review_target_carries_its_pending_request() {
        let request = domain::ReviewRequest {
            id: domain::ReviewRequestId::parse("RRE_abc").unwrap(),
            requested_at: Utc.with_ymd_and_hms(2026, 12, 15, 12, 0, 0).unwrap(),
        };
        let target = PrReviewTarget::from_pr(&asking_me(Some(request.clone())));
        assert_eq!(target.review_request, Some(request.id));
    }

    #[test]
    fn a_review_target_without_a_pending_request_carries_none() {
        let target = PrReviewTarget::from_pr(&asking_me(None));
        assert_eq!(target.review_request, None);
    }
}
