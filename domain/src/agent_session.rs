//! What hub records about each agent session it starts (decision 037).

use crate::pr_id::PrId;
use crate::ReviewRequestId;

/// The id hub gives an agent session when it starts one, and passes to the agent tool, such as
/// Claude Code's `--session-id`, so the record, the window and the transcript name one session.
///
/// A UUID. hub makes one at random in the TUI, since `domain` reads no clock and no randomness.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct AgentSessionId(uuid::Uuid);

impl AgentSessionId {
    /// The session id `uuid` stands for.
    #[must_use]
    pub const fn from_uuid(uuid: uuid::Uuid) -> Self {
        Self(uuid)
    }

    /// Reads a session id as hub writes it, or `None` when it is not a UUID.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        uuid::Uuid::parse_str(raw).ok().map(Self)
    }
}

impl std::fmt::Display for AgentSessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.hyphenated())
    }
}

/// hub's name for what an agent does, whatever instructions carry it out.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AgentStep {
    /// Review a pull request and report what it finds, changing nothing.
    Review,
}

impl AgentStep {
    /// The step as the record stores it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Review => "review",
        }
    }
}

/// What started a session.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum SessionTrigger {
    /// A request for my review, by GitHub's id for it.
    ReviewRequest(ReviewRequestId),
    /// A keypress with no request behind it, by the session it started, so each one is its own.
    Keypress(AgentSessionId),
}

impl SessionTrigger {
    /// What starts a review session `session` on a pull request: its pending request for my
    /// review when it has one, so a session started by hand stands for that request too, and
    /// otherwise the keypress alone.
    #[must_use]
    pub fn for_review(request: Option<&ReviewRequestId>, session: AgentSessionId) -> Self {
        match request {
            Some(request) => Self::ReviewRequest(request.clone()),
            None => Self::Keypress(session),
        }
    }

    /// The kind of trigger, as the record stores it.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::ReviewRequest(_) => "review_request",
            Self::Keypress(_) => "keypress",
        }
    }

    /// The trigger's id, as the record stores it.
    #[must_use]
    pub fn id(&self) -> String {
        match self {
            Self::ReviewRequest(request) => request.as_str().to_string(),
            Self::Keypress(session) => session.to_string(),
        }
    }
}

/// What a record is unique on: the signal, the step and the trigger. The instructions and the
/// agent tool are left out, so changing either never makes an old trigger look new.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SessionKey {
    /// The pull request the session is about.
    pub signal: PrId,
    /// What the agent does.
    pub step: AgentStep,
    /// What started it.
    pub trigger: SessionTrigger,
}

impl SessionKey {
    /// The signal as the record stores it, such as `pr:ooloth/hub#12`, so other kinds of signal
    /// can share the column later.
    #[must_use]
    pub fn signal_text(&self) -> String {
        format!("pr:{}", self.signal)
    }

    /// The key a stored row holds, or `None` for a row this build cannot read, such as one a
    /// later build wrote for another kind of signal or step.
    #[must_use]
    pub fn from_stored(
        signal: &str,
        step: &str,
        trigger_kind: &str,
        trigger_id: &str,
    ) -> Option<Self> {
        let (repo, number) = signal.strip_prefix("pr:")?.rsplit_once('#')?;
        let step = match step {
            "review" => AgentStep::Review,
            _ => return None,
        };
        let trigger = match trigger_kind {
            "review_request" => SessionTrigger::ReviewRequest(ReviewRequestId::parse(trigger_id)?),
            "keypress" => SessionTrigger::Keypress(AgentSessionId::parse(trigger_id)?),
            _ => return None,
        };
        Some(Self {
            signal: PrId {
                repo: repo.parse().ok()?,
                number: number.parse().ok()?,
            },
            step,
            trigger,
        })
    }
}

/// The agent tool a session ran in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentKind {
    /// Claude Code.
    ClaudeCode,
}

impl AgentKind {
    /// The tool as the record stores it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
        }
    }
}

/// Who started a session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartedBy {
    /// hub, without a keypress (decision 036).
    Auto,
    /// I did, with a keypress.
    Manual,
}

impl StartedBy {
    /// The origin as the record stores it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Manual => "manual",
        }
    }
}

/// Where a record came from. Only a started session holds a session, a tool, instructions and a
/// window, so a baseline row holding one, or a started row without one, cannot be built.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionOrigin {
    /// A trigger that was already waiting when automatic sessions first turned on, set aside
    /// without a session.
    Baseline,
    /// A session hub started.
    Started {
        /// Who started it.
        by: StartedBy,
        /// The id hub gave it.
        session: AgentSessionId,
        /// The tool it ran in.
        agent: AgentKind,
        /// What carried the step out, such as `skill:review-code`.
        instructions: String,
        /// The label of the window it opened in.
        window_label: String,
    },
}

/// One row of the record: a session hub started, or a trigger set aside without one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentSessionRecord {
    /// What the row is unique on.
    pub key: SessionKey,
    /// Where it came from.
    pub origin: SessionOrigin,
}

#[cfg(test)]
mod tests {
    use super::{AgentSessionId, AgentStep, SessionKey, SessionTrigger};
    use crate::pr_id::PrId;
    use crate::{RepoSlug, ReviewRequestId};

    fn session() -> AgentSessionId {
        AgentSessionId::parse("6f1c1f6e-3b1e-4c6a-9a51-2f8a3c1d9e70").unwrap()
    }

    #[test]
    fn a_session_started_on_a_pending_request_stands_for_that_request() {
        let request = ReviewRequestId::parse("RRE_abc").unwrap();
        let trigger = SessionTrigger::for_review(Some(&request), session());
        assert_eq!(trigger.kind(), "review_request");
        assert_eq!(trigger.id(), "RRE_abc");
    }

    #[test]
    fn a_session_with_no_request_behind_it_is_its_own_trigger() {
        let trigger = SessionTrigger::for_review(None, session());
        assert_eq!(trigger.kind(), "keypress");
        assert_eq!(trigger.id(), "6f1c1f6e-3b1e-4c6a-9a51-2f8a3c1d9e70");
    }

    #[test]
    fn a_pull_request_is_stored_as_a_signal_other_kinds_can_share_the_column_with() {
        let key = SessionKey {
            signal: PrId {
                repo: RepoSlug::new("ooloth", "hub"),
                number: 12,
            },
            step: AgentStep::Review,
            trigger: SessionTrigger::for_review(None, session()),
        };
        assert_eq!(key.signal_text(), "pr:ooloth/hub#12");
    }

    #[test]
    fn a_session_id_reads_back_as_hub_wrote_it() {
        assert_eq!(
            session().to_string(),
            "6f1c1f6e-3b1e-4c6a-9a51-2f8a3c1d9e70"
        );
        assert_eq!(AgentSessionId::parse("not a uuid"), None);
    }

    #[test]
    fn a_stored_key_reads_back_as_the_key_that_was_stored() {
        let key = SessionKey {
            signal: PrId {
                repo: RepoSlug::new("ooloth", "hub"),
                number: 12,
            },
            step: AgentStep::Review,
            trigger: SessionTrigger::ReviewRequest(ReviewRequestId::parse("RRE_abc").unwrap()),
        };
        let read = SessionKey::from_stored(
            &key.signal_text(),
            key.step.as_str(),
            key.trigger.kind(),
            &key.trigger.id(),
        );
        assert_eq!(read, Some(key));
    }

    #[rstest::rstest]
    #[case::another_kind_of_signal("ci:ooloth/hub#12", "review", "review_request", "RRE_abc")]
    #[case::another_step("pr:ooloth/hub#12", "answer-feedback", "review_request", "RRE_abc")]
    #[case::another_trigger("pr:ooloth/hub#12", "review", "schedule", "x")]
    #[case::a_keypress_without_a_session_id("pr:ooloth/hub#12", "review", "keypress", "x")]
    fn a_row_this_build_cannot_read_has_no_key(
        #[case] signal: &str,
        #[case] step: &str,
        #[case] kind: &str,
        #[case] id: &str,
    ) {
        assert_eq!(SessionKey::from_stored(signal, step, kind, id), None);
    }
}
