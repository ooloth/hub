//! Which requests for my review hub starts a session for on its own (decision 036).

use std::collections::{BTreeSet, HashSet};
use std::num::NonZeroU8;

use crate::pr_id::PrId;
use crate::{
    AgentStep, PrKind, PullRequest, RepoSlug, ReviewRequestId, SessionKey, SessionTrigger,
};

/// How many automatic review sessions may be open at once, from `[prs] auto_review_max_sessions`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AutoReviewMaxSessions(NonZeroU8);

impl AutoReviewMaxSessions {
    /// The limit `hub.toml` gives, or why it cannot be one: it is at least 1 and at most 255.
    ///
    /// # Errors
    /// Returns why `raw` is not a limit.
    pub fn parse(raw: u64) -> Result<Self, String> {
        match u8::try_from(raw).ok().and_then(NonZeroU8::new) {
            Some(limit) => Ok(Self(limit)),
            None => Err(format!("must be from 1 to 255, got {raw}")),
        }
    }

    /// The limit as a count.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0.get() as usize
    }
}

impl Default for AutoReviewMaxSessions {
    /// 3, the number decided for #468.
    fn default() -> Self {
        Self(NonZeroU8::MIN.saturating_add(2))
    }
}

/// Where hub starts review sessions on its own, and how many may be open at once.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AutoReview {
    repos: BTreeSet<RepoSlug>,
    max_sessions: AutoReviewMaxSessions,
}

impl AutoReview {
    /// Automatic reviews in `repos`, with at most `max_sessions` open at once.
    #[must_use]
    pub const fn new(repos: BTreeSet<RepoSlug>, max_sessions: AutoReviewMaxSessions) -> Self {
        Self {
            repos,
            max_sessions,
        }
    }

    /// Whether any repository has automatic reviews on.
    #[must_use]
    pub fn is_on_anywhere(&self) -> bool {
        !self.repos.is_empty()
    }

    /// Whether `repo` has automatic reviews on.
    #[must_use]
    pub fn covers(&self, repo: &RepoSlug) -> bool {
        self.repos.contains(repo)
    }

    /// How many automatic review sessions may be open at once.
    #[must_use]
    pub const fn max_sessions(&self) -> AutoReviewMaxSessions {
        self.max_sessions
    }
}

/// A request for my review by name that is still waiting, on a pull request in a repository with
/// automatic reviews on.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PendingReview {
    /// The pull request.
    pub pr: PrId,
    /// The request.
    pub request: ReviewRequestId,
}

impl PendingReview {
    /// What a session for this request is recorded under.
    #[must_use]
    pub fn key(&self) -> SessionKey {
        SessionKey {
            signal: self.pr.clone(),
            step: AgentStep::Review,
            trigger: SessionTrigger::ReviewRequest(self.request.clone()),
        }
    }
}

/// Each request for my review by name still waiting on `prs`, for the repositories `auto` covers.
/// A draft, a pull request of mine, and a request through a team are left out.
#[must_use]
pub fn pending_reviews(prs: &[PullRequest], auto: &AutoReview) -> Vec<PendingReview> {
    prs.iter()
        .filter(|pr| pr.kind == PrKind::ToReview && !pr.draft && auto.covers(&pr.repo))
        .filter_map(|pr| {
            Some(PendingReview {
                pr: PrId::of(pr),
                request: pr.activity.pending_request_for_me()?.clone(),
            })
        })
        .collect()
}

/// The requests in `pending` whose pull request has no review tab open.
///
/// A request made again while an earlier session's tab is still open waits until that tab closes,
/// so a new session never opens on top of an old one, and no row names a session that never
/// started.
#[must_use]
pub fn without_open_tabs<S: std::hash::BuildHasher>(
    pending: Vec<PendingReview>,
    open: &HashSet<PrId, S>,
) -> Vec<PendingReview> {
    pending
        .into_iter()
        .filter(|request| !open.contains(&request.pr))
        .collect()
}

/// Where a recorded session came from, as far as automatic reviews care.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordedOrigin {
    /// A request that was already waiting when automatic reviews first ran.
    Baseline,
    /// A session hub started on its own.
    Auto,
    /// A session started with a keypress.
    Manual,
}

/// What hub does about the requests waiting for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AutoReviewPlan {
    /// Automatic reviews have never run here, so every waiting request is skipped, and recorded
    /// so, and only requests made afterwards start sessions.
    FirstRun {
        /// The requests to skip.
        skip: Vec<PendingReview>,
    },
    /// Start a session for each of `start`. `held_back` more wait for an open session to close.
    Start {
        /// The requests to start sessions for, at most as many as the limit leaves room for.
        start: Vec<PendingReview>,
        /// How many recorded nowhere wait because the limit is reached.
        held_back: usize,
    },
}

/// What to do about `pending`, given what the record holds, how many automatic sessions are open,
/// and the limit.
///
/// Automatic reviews have run before once any `auto` or `baseline` row exists. A request already
/// recorded, under any origin, starts nothing. When nothing is waiting at the first run, nothing
/// marks it, so the first request to arrive afterwards is skipped the same way; that one missed
/// start was accepted for #468 rather than a second table.
///
/// # Panics
/// Panics if the plan it reached would pass the limit or start a recorded request, which only a
/// bug here can cause.
#[must_use]
pub fn plan(
    pending: &[PendingReview],
    recorded: &[(SessionKey, RecordedOrigin)],
    open_auto: usize,
    max: AutoReviewMaxSessions,
) -> AutoReviewPlan {
    let has_run = recorded
        .iter()
        .any(|(_, origin)| matches!(origin, RecordedOrigin::Auto | RecordedOrigin::Baseline));
    if !has_run {
        return AutoReviewPlan::FirstRun {
            skip: pending.to_vec(),
        };
    }
    let keys: HashSet<&SessionKey> = recorded.iter().map(|(key, _)| key).collect();
    let unrecorded: Vec<PendingReview> = pending
        .iter()
        .filter(|request| !keys.contains(&request.key()))
        .cloned()
        .collect();
    let room = max.get().saturating_sub(open_auto);
    let start: Vec<PendingReview> = unrecorded.iter().take(room).cloned().collect();
    let held_back = unrecorded.len() - start.len();

    assert!(
        start.len() <= room,
        "a plan starts {} sessions with room for {room}",
        start.len()
    );
    assert!(
        start.iter().all(|request| !keys.contains(&request.key())),
        "a plan starts a session for a request already recorded"
    );
    AutoReviewPlan::Start { start, held_back }
}

/// How many of the pull requests with a review tab open have a session hub started on its own.
#[must_use]
pub fn open_auto_sessions<S: std::hash::BuildHasher>(
    recorded: &[(SessionKey, RecordedOrigin)],
    open: &HashSet<PrId, S>,
) -> usize {
    let started: HashSet<&PrId> = recorded
        .iter()
        .filter(|(_, origin)| *origin == RecordedOrigin::Auto)
        .map(|(key, _)| &key.signal)
        .collect();
    open.iter().filter(|pr| started.contains(pr)).count()
}

#[cfg(test)]
mod tests;
