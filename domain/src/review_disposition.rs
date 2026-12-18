//! Whether hub will start a review session for a request on its own, and if not, why.
//!
//! A pull request's row and the detail pane show it.

use crate::{AgentStatus, GitHubAssociation, StartedBy};

/// Why hub leaves a request for me to start from the review picker `v` opens.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManualReason {
    /// The request reached me through a team, not by name (decision 036).
    Team,
    /// The pull request is a draft.
    Draft,
    /// Its author is not one hub trusts ([`crate::AuthorTrust`]), with their login and what GitHub
    /// reported they are.
    Author(String, GitHubAssociation),
    /// Automatic reviews are paused.
    Paused,
    /// hub has no window name for the pull request, such as when its author's login is not one
    /// a tab label may hold.
    NoWindow,
    /// No request for my review by name has been read; the GitHub client's
    /// `latest_request_naming` says when that happens.
    NoRequestRead,
}

/// What hub does about one request for my review in a repository with automatic reviews on.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Disposition {
    /// hub leaves it for me, with why, and what the agent is doing when a `review-code` tab is
    /// open on the pull request all the same, such as one I started with `v`.
    Manual {
        /// Why hub leaves it for me.
        reason: ManualReason,
        /// What the agent in its open tab is doing, if one is open.
        session: Option<AgentStatus>,
    },
    /// It waits for a free session, `position` in line, from 1.
    Queued {
        /// Its place in line, from 1.
        position: usize,
    },
    /// hub is starting its session now.
    Starting,
    /// A session's tab is open on the pull request, with what its agent is doing, and who started
    /// it when the record says: `None` when the tab is not this request's, such as an earlier
    /// request's session, which this request waits on.
    Open {
        /// What its agent is doing.
        status: AgentStatus,
        /// Who started the session, when it is this request's.
        by: Option<StartedBy>,
    },
    /// Its session did not start, with who started it and why. The review picker `v` opens starts
    /// one.
    Failed {
        /// Who started the session that failed.
        by: StartedBy,
        /// Why it did not start.
        reason: String,
    },
    /// Its session ran and its tab is closed.
    Closed {
        /// Who started it.
        by: StartedBy,
    },
}

impl Disposition {
    /// hub leaves the request for me with no tab open on it, for `reason`.
    #[must_use]
    pub const fn manual(reason: ManualReason) -> Self {
        Self::Manual {
            reason,
            session: None,
        }
    }

    /// What a pull request's row shows in place of its turn reason, or `None` to keep the turn
    /// reason, as a closed session does.
    #[must_use]
    pub fn row_text(&self) -> Option<String> {
        match self {
            Self::Manual { session: None, .. } => Some("review requested · manual".to_string()),
            Self::Queued { position } => Some(format!("agent queue #{position}")),
            Self::Starting => Some("agent starting".to_string()),
            Self::Open { status, by: None } => Some(format!("{} · next waits", status.label())),
            Self::Open {
                status,
                by: Some(_),
            }
            | Self::Manual {
                session: Some(status),
                ..
            } => Some(status.label().to_string()),
            Self::Failed { .. } => Some("agent failed · v retries".to_string()),
            Self::Closed { .. } => None,
        }
    }

    /// What the detail pane's `review` field says.
    #[must_use]
    pub fn detail_text(&self) -> String {
        match self {
            Self::Manual { reason, .. } => match reason {
                ManualReason::Team => "manual (requested through a team)".to_string(),
                ManualReason::Draft => "manual (draft)".to_string(),
                ManualReason::Author(login, association) => {
                    format!("manual ({login}: {association})")
                }
                ManualReason::Paused => "manual (automatic reviews paused)".to_string(),
                ManualReason::NoWindow => "manual (no window name for it)".to_string(),
                ManualReason::NoRequestRead => "manual (no request by name read yet)".to_string(),
            },
            Self::Queued { position } => format!("automatic, {} in queue", ordinal(*position)),
            Self::Starting => "automatic, starting".to_string(),
            Self::Open {
                by: Some(StartedBy::Manual),
                ..
            }
            | Self::Closed {
                by: StartedBy::Manual,
            } => "started with v".to_string(),
            Self::Open {
                status,
                by: Some(StartedBy::Auto),
            } => format!("automatic, {}", status_words(*status)),
            Self::Open { status, by: None } => format!(
                "automatic, waits for the open session to close, which {}",
                open_session_words(*status)
            ),
            Self::Failed {
                by: StartedBy::Auto,
                reason,
            } => format!("automatic, failed: {reason}. v starts it again"),
            Self::Failed {
                by: StartedBy::Manual,
                reason,
            } => format!("started with v, failed: {reason}. v starts it again"),
            Self::Closed {
                by: StartedBy::Auto,
            } => "automatic, closed".to_string(),
        }
    }
}

/// What an agent is doing, without the `agent ` the row puts before it.
const fn status_words(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Reviewing => "reviewing",
        AgentStatus::NeedsYou => "needs you",
        AgentStatus::ReviewReady => "review ready",
        AgentStatus::Open => "session open",
    }
}

/// What the open session a request waits behind is doing, after "which".
const fn open_session_words(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Reviewing => "is reviewing",
        AgentStatus::NeedsYou => "needs you",
        AgentStatus::ReviewReady => "has its review ready",
        AgentStatus::Open => "is open",
    }
}

/// `1st`, `2nd`, `3rd`, `4th`, … `11th`, `12th`, `13th`, `21st`.
fn ordinal(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::{ordinal, Disposition, ManualReason};
    use crate::{AgentStatus, GitHubAssociation, StartedBy};
    use rstest::rstest;

    #[rstest]
    #[case(Disposition::Queued { position: 2 }, Some("agent queue #2"))]
    #[case(Disposition::Starting, Some("agent starting"))]
    #[case(Disposition::Open { status: AgentStatus::Reviewing, by: Some(StartedBy::Auto) }, Some("agent reviewing"))]
    #[case(Disposition::Failed { by: StartedBy::Auto, reason: "x".to_string() }, Some("agent failed · v retries"))]
    #[case(Disposition::Failed { by: StartedBy::Manual, reason: "x".to_string() }, Some("agent failed · v retries"))]
    #[case(Disposition::Open { status: AgentStatus::Reviewing, by: None }, Some("agent reviewing · next waits"))]
    #[case(Disposition::Open { status: AgentStatus::NeedsYou, by: None }, Some("agent needs you · next waits"))]
    #[case(Disposition::Open { status: AgentStatus::ReviewReady, by: None }, Some("agent review ready · next waits"))]
    #[case(Disposition::Open { status: AgentStatus::Open, by: None }, Some("agent session open · next waits"))]
    #[case(
        Disposition::manual(ManualReason::Draft),
        Some("review requested · manual")
    )]
    #[case(Disposition::Closed { by: StartedBy::Auto }, None)]
    #[case(Disposition::Manual { reason: ManualReason::Draft, session: Some(AgentStatus::NeedsYou) }, Some("agent needs you"))]
    fn each_disposition_has_the_words_its_row_shows(
        #[case] disposition: Disposition,
        #[case] expected: Option<&str>,
    ) {
        assert_eq!(disposition.row_text().as_deref(), expected);
    }

    #[rstest]
    #[case(Disposition::Queued { position: 2 }, "automatic, 2nd in queue")]
    #[case(Disposition::Starting, "automatic, starting")]
    #[case(Disposition::Open { status: AgentStatus::Reviewing, by: Some(StartedBy::Auto) }, "automatic, reviewing")]
    #[case(Disposition::Open { status: AgentStatus::NeedsYou, by: Some(StartedBy::Manual) }, "started with v")]
    #[case(Disposition::Failed { by: StartedBy::Auto, reason: "rex window new failed".to_string() }, "automatic, failed: rex window new failed. v starts it again")]
    #[case(Disposition::Failed { by: StartedBy::Manual, reason: "no clone".to_string() }, "started with v, failed: no clone. v starts it again")]
    #[case(Disposition::Closed { by: StartedBy::Auto }, "automatic, closed")]
    #[case(Disposition::Closed { by: StartedBy::Manual }, "started with v")]
    #[case(Disposition::manual(ManualReason::Author("alice".to_string(), GitHubAssociation::Reported("CONTRIBUTOR".to_string()))), "manual (alice: contributor)")]
    #[case(
        Disposition::manual(ManualReason::Team),
        "manual (requested through a team)"
    )]
    #[case(Disposition::manual(ManualReason::Draft), "manual (draft)")]
    #[case(
        Disposition::manual(ManualReason::Paused),
        "manual (automatic reviews paused)"
    )]
    fn each_disposition_has_the_words_the_detail_pane_shows(
        #[case] disposition: Disposition,
        #[case] expected: &str,
    ) {
        assert_eq!(disposition.detail_text(), expected);
    }

    #[rstest]
    #[case(1, "1st")]
    #[case(2, "2nd")]
    #[case(3, "3rd")]
    #[case(4, "4th")]
    #[case(11, "11th")]
    #[case(12, "12th")]
    #[case(13, "13th")]
    #[case(21, "21st")]
    #[case(112, "112th")]
    fn a_queue_position_reads_as_an_ordinal(#[case] n: usize, #[case] expected: &str) {
        assert_eq!(ordinal(n), expected);
    }

    /// A request waiting behind an open review says what that review is doing.
    #[test]
    fn a_waiting_requests_detail_names_the_open_sessions_status() {
        assert_eq!(
            Disposition::Open {
                status: AgentStatus::NeedsYou,
                by: None
            }
            .detail_text(),
            "automatic, waits for the open session to close, which needs you"
        );
    }
}
