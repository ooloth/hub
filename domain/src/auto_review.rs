//! Which requests for my review hub starts a session for on its own, and what it says about each
//! (decision 036).
//!
//! Every automatic-review decision comes from [`decide`], one pure function over a snapshot of
//! the cached pull requests, the session record, the terminal's tabs, the configuration and the
//! launches this TUI has in flight. Nothing about a session is stored that the terminal already
//! reports; [`crate::SessionRecord`] holds what is.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Utc};

use crate::pr_activity::Requested;
use crate::pr_id::PrId;
use crate::{
    AgentStep, AuthorTrust, AutoReviewConfig, AutoReviewMode, AutoReviewRules, AutoReviewSwitch,
    Disposition, LaunchOutcome, ManualReason, OffReason, PauseReason, PrKind, PullRequest,
    RecordState, ReviewRequest, SessionKey, SessionLaunchInFlight, SessionRecord, SessionTrigger,
    StartedBy, TerminalView,
};

/// What a `launching` row older than [`crate::LAUNCH_DEADLINE`] reads as: the hub process that
/// started it stopped, or gave up, before it reported back.
pub const INTERRUPTED: &str = "hub stopped before the session opened";

/// How long automatic reviews stay paused after a start could not check its window or write its
/// row.
pub const START_TROUBLE_PAUSE: std::time::Duration = std::time::Duration::from_secs(60);

/// A start that could not check its window or write its row, and when.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StartTrouble {
    /// When it happened.
    pub at: DateTime<Utc>,
    /// Why, as the error chain read.
    pub reason: String,
}

/// What [`decide`] reads about one pull request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewCandidate {
    /// Which pull request.
    pub pr: PrId,
    /// Its author's login.
    pub author: String,
    /// How it relates to me.
    pub kind: PrKind,
    /// Whether it is a draft.
    pub draft: bool,
    /// How far hub trusts its author.
    pub trust: AuthorTrust,
    /// The request for my review by name still waiting on it, if one was read.
    pub request: Option<ReviewRequest>,
    /// Whether GitHub lists me by name among the reviewers it still waits on.
    pub asked_by_name: bool,
    /// Whether GitHub lists a team, or a reviewer hub cannot see, among them.
    pub asked_through_team: bool,
    /// What the terminal would call its `review-code` window, or `None` when hub has no name for
    /// it.
    pub window_label: Option<String>,
}

impl ReviewCandidate {
    /// What [`decide`] reads about `pr`, whose `review-code` window the terminal would call
    /// `window_label`.
    #[must_use]
    pub fn of(pr: &PullRequest, window_label: Option<String>) -> Self {
        Self {
            pr: PrId::of(pr),
            author: pr.author.clone(),
            kind: pr.kind,
            draft: pr.draft,
            trust: pr.author_trust.clone(),
            request: pr.activity.pending_request_for_me().cloned(),
            asked_by_name: pr.activity.requests.contains(&Requested::Me),
            asked_through_team: pr
                .activity
                .requests
                .iter()
                .any(|requested| matches!(requested, Requested::Team(_))),
            window_label,
        }
    }
}

/// A request hub starts a session for now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AutoStart {
    /// The pull request.
    pub pr: PrId,
    /// The request.
    pub request: ReviewRequest,
    /// What the terminal will call the session's window.
    pub window_label: String,
}

impl AutoStart {
    /// What the session is recorded under.
    #[must_use]
    pub fn key(&self) -> SessionKey {
        request_key(&self.pr, &self.request)
    }
}

/// What a session for `request` on `pr` is recorded under.
fn request_key(pr: &PrId, request: &ReviewRequest) -> SessionKey {
    SessionKey {
        signal: pr.clone(),
        step: AgentStep::Review,
        trigger: SessionTrigger::ReviewRequest(request.id.clone()),
    }
}

/// Everything [`decide`] reads.
#[derive(Clone, Debug, Default)]
pub struct AutoReviewSnapshot {
    /// The cached pull requests.
    pub candidates: Vec<ReviewCandidate>,
    /// How automatic reviews are configured.
    pub config: AutoReviewConfig,
    /// What the terminal last said about its tabs.
    pub terminal: TerminalView,
    /// What the session record held.
    pub record: RecordState,
    /// The sessions this TUI is launching: whose launch has not reported back, or reported its
    /// window open before a listing of the terminal taken since could show the tab.
    pub in_flight: HashMap<SessionKey, SessionLaunchInFlight>,
    /// When `decide` runs, against which a `launching` row's age is read.
    pub now: DateTime<Utc>,
    /// The last start that could not check its window or write its row, if any.
    pub start_trouble: Option<StartTrouble>,
}

/// What [`decide`] concluded.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AutoReviewView {
    /// Whether automatic reviews run.
    pub mode: AutoReviewMode,
    /// What hub does about each request for my review in a repository with them on.
    pub dispositions: HashMap<PrId, Disposition>,
    /// The requests to start sessions for now, oldest request first.
    pub starts: Vec<AutoStart>,
}

/// Why automatic reviews are off, or nothing when they may run. With no repository opted in, the
/// switch changes nothing anyone sees, so that reason comes first.
fn off_reason(switch: AutoReviewSwitch, rules: &AutoReviewRules) -> Option<OffReason> {
    if !rules.is_on_anywhere() {
        return Some(OffReason::NoRepository);
    }
    match switch {
        AutoReviewSwitch::Enabled => None,
        AutoReviewSwitch::DevProfile => Some(OffReason::DevProfile),
        AutoReviewSwitch::TurnedOff => Some(OffReason::TurnedOff),
    }
}

/// What hub does about the requests for my review, given `snapshot`.
///
/// While starts are paused or ready, each request's disposition comes from [`verdict`], and the
/// gate decides only whether an eligible request starts, queues or is left for me. Off or
/// starting up, no request has one. A pause only keeps the requests that could start from
/// starting.
///
/// # Panics
/// Panics if an assertion in `check` fails, which only a bug here can cause.
#[must_use]
pub fn decide(snapshot: &AutoReviewSnapshot) -> AutoReviewView {
    let rules = &snapshot.config.rules;
    if let Some(reason) = off_reason(snapshot.config.switch, rules) {
        return AutoReviewView {
            mode: AutoReviewMode::Off(reason),
            ..AutoReviewView::default()
        };
    }
    let Some(gate) = gate(snapshot) else {
        return AutoReviewView {
            mode: AutoReviewMode::StartingUp,
            ..AutoReviewView::default()
        };
    };
    let candidates: Vec<&ReviewCandidate> = snapshot
        .candidates
        .iter()
        .filter(|candidate| candidate.kind == PrKind::ToReview && rules.covers(&candidate.pr.repo))
        .collect();
    let records = match &snapshot.record {
        RecordState::Readable(records) => records.as_slice(),
        RecordState::Unreadable(_) => &[],
    };
    let tabs = match &snapshot.terminal {
        TerminalView::Known(tabs) => Some(tabs),
        TerminalView::Unknown | TerminalView::Unavailable(_) => None,
    };
    let by_key: HashMap<&SessionKey, &SessionRecord> =
        records.iter().map(|record| (&record.key, record)).collect();
    let places = places(records, tabs, snapshot);

    let mut dispositions = HashMap::new();
    let mut eligible: Vec<AutoStart> = Vec::new();
    for candidate in &candidates {
        let recorded = candidate
            .request
            .as_ref()
            .and_then(|request| by_key.get(&request_key(&candidate.pr, request)).copied());
        match verdict(candidate, recorded, tabs, &places) {
            Verdict::Settled(disposition) => {
                let _ = dispositions.insert(candidate.pr.clone(), disposition);
            }
            Verdict::Eligible(start) => eligible.push(start),
        }
    }

    match gate {
        Gate::Paused(reason) => {
            for waiting in eligible {
                let _ = dispositions.insert(waiting.pr, Disposition::manual(ManualReason::Paused));
            }
            AutoReviewView {
                mode: AutoReviewMode::Paused(reason),
                dispositions,
                starts: Vec::new(),
            }
        }
        Gate::Ready => {
            eligible.sort_by(|a, b| {
                (a.request.requested_at, &a.pr).cmp(&(b.request.requested_at, &b.pr))
            });
            let max = rules.max_sessions().get();
            let room = max.saturating_sub(places.open);
            let queued = eligible.split_off(room.min(eligible.len()));
            let starts = eligible;
            for start in &starts {
                let _ = dispositions.insert(start.pr.clone(), Disposition::Starting);
            }
            for (index, waiting) in queued.iter().enumerate() {
                let _ = dispositions.insert(
                    waiting.pr.clone(),
                    Disposition::Queued {
                        position: index + 1,
                    },
                );
            }
            check(
                &starts,
                &queued,
                room,
                places.open,
                &by_key,
                &candidates,
                &dispositions,
                snapshot,
            );
            AutoReviewView {
                mode: AutoReviewMode::On,
                dispositions,
                starts,
            }
        }
    }
}

/// Whether starts may run.
enum Gate {
    /// They may.
    Ready,
    /// They may not, and why.
    Paused(PauseReason),
}

/// Whether starts may run, or `None` while the terminal has not answered and nothing else pauses
/// starts.
fn gate(snapshot: &AutoReviewSnapshot) -> Option<Gate> {
    if let Some(trouble) = recent_start_trouble(snapshot) {
        return Some(Gate::Paused(PauseReason::Start(trouble.reason.clone())));
    }
    if let RecordState::Unreadable(reason) = &snapshot.record {
        return Some(Gate::Paused(PauseReason::Record(reason.clone())));
    }
    match &snapshot.terminal {
        TerminalView::Unknown => None,
        TerminalView::Unavailable(problem) => {
            Some(Gate::Paused(PauseReason::Terminal(problem.clone())))
        }
        TerminalView::Known(_) => Some(Gate::Ready),
    }
}

/// The start trouble that still pauses automatic reviews: one less than [`START_TROUBLE_PAUSE`]
/// old.
fn recent_start_trouble(snapshot: &AutoReviewSnapshot) -> Option<&StartTrouble> {
    let trouble = snapshot.start_trouble.as_ref()?;
    // A trouble timestamped after `now`, which only a clock set back can give, still pauses.
    let recent = match snapshot.now.signed_duration_since(trouble.at).to_std() {
        Ok(age) => age < START_TROUBLE_PAUSE,
        Err(_) => true,
    };
    recent.then_some(trouble)
}

/// What the record's sessions and this TUI's launches hold right now.
struct Places {
    /// Sessions whose launch may still be running.
    starting: HashSet<SessionKey>,
    /// How many automatic sessions take a place under the limit.
    open: usize,
    /// Windows a starting launch is opening, which no second session may open under.
    launching: BTreeSet<String>,
}

/// Which sessions are starting and which places they hold.
///
/// A launch is starting while this TUI has it in flight, whether or not its row is written yet,
/// or while its row says `launching` and is younger than the launch deadline, which covers a
/// launch another hub process runs. Automatic sessions take a place under the limit while their
/// tab is open or their launch is starting, whether or not their pull request is still listed
/// (decision 036). A failed launch opened nothing, so a tab of the same name is someone else's.
fn places(
    records: &[SessionRecord],
    tabs: Option<&crate::OpenTabs>,
    snapshot: &AutoReviewSnapshot,
) -> Places {
    let starting: HashSet<SessionKey> = records
        .iter()
        .filter(|record| is_starting(record, snapshot))
        .map(|record| record.key.clone())
        .chain(snapshot.in_flight.keys().cloned())
        .collect();
    let in_flight_labels = snapshot
        .in_flight
        .values()
        .map(|launch| launch.window_label.as_str());
    let occupied: BTreeSet<&str> = records
        .iter()
        .filter(|record| record.by == StartedBy::Auto)
        .filter(|record| !matches!(record.outcome, LaunchOutcome::Failed(_)))
        .filter(|record| {
            status_of(tabs, &record.window_label).is_some() || starting.contains(&record.key)
        })
        .map(|record| record.window_label.as_str())
        .chain(in_flight_labels.clone())
        .collect();
    let open = occupied.len();
    let launching = records
        .iter()
        .filter(|record| starting.contains(&record.key))
        .map(|record| record.window_label.as_str())
        .chain(in_flight_labels)
        .map(str::to_string)
        .collect();
    Places {
        starting,
        open,
        launching,
    }
}

/// The status of the tab called `label`, or `None` when it is not open or the tabs are unknown.
fn status_of(tabs: Option<&crate::OpenTabs>, label: &str) -> Option<crate::AgentStatus> {
    tabs.and_then(|tabs| tabs.status(label))
}

/// What hub concludes about one request before the gate says whether anything may start.
enum Verdict {
    /// What it does about the request, whatever the gate says.
    Settled(Disposition),
    /// The request could start now.
    Eligible(AutoStart),
}

/// What hub concludes about `candidate`'s request, from its row, the tabs (`None` when unknown)
/// and the places sessions hold.
fn verdict(
    candidate: &ReviewCandidate,
    recorded: Option<&SessionRecord>,
    tabs: Option<&crate::OpenTabs>,
    places: &Places,
) -> Verdict {
    match recorded {
        Some(record) => Verdict::Settled(settled(candidate, record, tabs, places)),
        None => match unrecorded(candidate) {
            Err(reason) => Verdict::Settled(Disposition::Manual {
                reason,
                session: candidate
                    .window_label
                    .as_deref()
                    .and_then(|label| status_of(tabs, label)),
            }),
            Ok(start) => match held_back(&start, tabs, &places.launching) {
                Some(disposition) => Verdict::Settled(disposition),
                None if places.starting.contains(&start.key()) => {
                    Verdict::Settled(Disposition::Starting)
                }
                None => Verdict::Eligible(start),
            },
        },
    }
}

/// Whether `record`'s launch may still be running: in flight in this TUI, or `launching` and
/// younger than the launch deadline, in whichever hub process started it.
fn is_starting(record: &SessionRecord, snapshot: &AutoReviewSnapshot) -> bool {
    match record.outcome {
        LaunchOutcome::Launching | LaunchOutcome::Opened
            if snapshot.in_flight.contains_key(&record.key) =>
        {
            true
        }
        LaunchOutcome::Launching => record.may_still_be_launching(snapshot.now),
        LaunchOutcome::Failed(_) | LaunchOutcome::Opened => false,
    }
}

/// The disposition of a request the record holds a session for.
///
/// A tab open on the pull request reads as open whatever the outcome says, attributed to the
/// record only when it carries the record's window label. A window a starting launch is opening
/// reads as starting. A session that opened reads as closed only when the tabs are known.
fn settled(
    candidate: &ReviewCandidate,
    record: &SessionRecord,
    tabs: Option<&crate::OpenTabs>,
    places: &Places,
) -> Disposition {
    if let Some(label) = &candidate.window_label {
        if let Some(status) = status_of(tabs, label) {
            let by = (&record.window_label == label).then_some(record.by);
            return Disposition::Open { status, by };
        }
        if places.launching.contains(label.as_str()) {
            return Disposition::Starting;
        }
    }
    if let Some(status) = status_of(tabs, &record.window_label) {
        return Disposition::Open {
            status,
            by: Some(record.by),
        };
    }
    if places.starting.contains(&record.key) {
        return Disposition::Starting;
    }
    match (&record.outcome, tabs) {
        (LaunchOutcome::Launching, _) => Disposition::Failed {
            by: record.by,
            reason: INTERRUPTED.to_string(),
        },
        (LaunchOutcome::Opened, Some(_)) => Disposition::Closed { by: record.by },
        (LaunchOutcome::Opened, None) => Disposition::manual(ManualReason::Paused),
        (LaunchOutcome::Failed(reason), _) => Disposition::Failed {
            by: record.by,
            reason: reason.clone(),
        },
    }
}

/// What holds back an eligible request: a tab already open on its pull request, such as an
/// earlier request's session, or a window a starting launch is opening. A new session never
/// opens on top of an old one.
fn held_back(
    start: &AutoStart,
    tabs: Option<&crate::OpenTabs>,
    launching: &BTreeSet<String>,
) -> Option<Disposition> {
    if let Some(status) = status_of(tabs, &start.window_label) {
        return Some(Disposition::Open { status, by: None });
    }
    launching
        .contains(start.window_label.as_str())
        .then_some(Disposition::Starting)
}

/// The start an unrecorded request would be, or why hub leaves it for me.
fn unrecorded(candidate: &ReviewCandidate) -> Result<AutoStart, ManualReason> {
    let Some(request) = &candidate.request else {
        return Err(
            match (candidate.asked_by_name, candidate.asked_through_team) {
                (false, true) => ManualReason::Team,
                (true, _) | (false, false) => ManualReason::NoRequestRead,
            },
        );
    };
    if candidate.draft {
        return Err(ManualReason::Draft);
    }
    if let AuthorTrust::Untrusted(association) = &candidate.trust {
        return Err(ManualReason::Author(
            candidate.author.clone(),
            association.clone(),
        ));
    }
    let Some(window_label) = &candidate.window_label else {
        return Err(ManualReason::NoWindow);
    };
    Ok(AutoStart {
        pr: candidate.pr.clone(),
        request: request.clone(),
        window_label: window_label.clone(),
    })
}

/// The assertions only a bug in [`decide`] can break, one condition each.
#[allow(clippy::too_many_arguments)] // each is one fact an assertion reads
fn check(
    starts: &[AutoStart],
    queued: &[AutoStart],
    room: usize,
    open: usize,
    recorded: &HashMap<&SessionKey, &SessionRecord>,
    candidates: &[&ReviewCandidate],
    dispositions: &HashMap<PrId, Disposition>,
    snapshot: &AutoReviewSnapshot,
) {
    assert!(
        starts.len() <= room,
        "decide starts {} sessions with room for {room}",
        starts.len()
    );
    assert!(
        starts
            .iter()
            .all(|start| !recorded.contains_key(&start.key())),
        "decide starts a session for a request already recorded"
    );
    assert!(
        starts
            .iter()
            .all(|start| !snapshot.in_flight.contains_key(&start.key())),
        "decide starts a session for a request this TUI is launching"
    );
    assert!(
        open >= snapshot.in_flight.len(),
        "decide counts {open} places with {} launches in flight",
        snapshot.in_flight.len()
    );
    for start in starts {
        let Some(candidate) = candidates.iter().find(|candidate| candidate.pr == start.pr) else {
            unreachable!("decide starts a session for a pull request it was not given");
        };
        assert!(
            candidate.trust.is_trusted(),
            "decide starts a session for an untrusted author"
        );
        assert!(!candidate.draft, "decide starts a session for a draft");
        assert!(
            candidate.request.as_ref() == Some(&start.request),
            "decide starts a session for a request through a team"
        );
    }
    assert!(
        starts
            .iter()
            .chain(queued)
            .zip(starts.iter().chain(queued).skip(1))
            .all(|(a, b)| (a.request.requested_at, &a.pr) <= (b.request.requested_at, &b.pr)),
        "decide starts requests out of order"
    );
    let mut positions: Vec<usize> = dispositions
        .values()
        .filter_map(|disposition| match disposition {
            Disposition::Queued { position } => Some(*position),
            _ => None,
        })
        .collect();
    positions.sort_unstable();
    assert!(
        positions.iter().copied().eq(1..=positions.len()),
        "decide numbers the queue with a gap: {positions:?}"
    );
}

#[cfg(test)]
mod sequence_tests;
#[cfg(test)]
mod tests;
