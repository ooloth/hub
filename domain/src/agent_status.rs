//! What a pull request's agent session is doing, as its row shows it.

/// What an agent session open on a pull request is doing, as far as the terminal reports it.
///
/// Rex reports each Claude Code tab's state through `program_status`. tmux reports nothing, so a
/// tmux window says only that a session is open.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentStatus {
    /// The agent is working.
    Reviewing,
    /// The agent may be waiting on me: its tab reports any state but working or done, or none,
    /// as [`AgentStatus::of_rex_state`] maps it.
    NeedsYou,
    /// The agent finished its turn.
    ReviewReady,
    /// A session is open, and the terminal says nothing about what it is doing.
    Open,
}

impl AgentStatus {
    /// The status a Rex tab's `program_status` state stands for. `None` is a tab that reports no
    /// state, and reads as waiting on me. That an exited Claude Code reports none is an assumption
    /// nobody has observed yet (#468): a shell tab reports none.
    ///
    /// Every state but `working` and `done` reads as waiting on me, never as working, including
    /// one hub does not know, so a new state Rex adds can only make a row ask for my attention.
    #[must_use]
    pub fn of_rex_state(state: Option<&str>) -> Self {
        match state {
            Some("working") => Self::Reviewing,
            Some("done") => Self::ReviewReady,
            Some(_) | None => Self::NeedsYou,
        }
    }

    /// What the agent is doing, in words that follow `agent `.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Reviewing => "reviewing",
            Self::NeedsYou => "needs you",
            Self::ReviewReady => "review ready",
            Self::Open => "session open",
        }
    }

    /// The words a pull request's row shows in place of its turn reason.
    #[must_use]
    pub fn label(self) -> String {
        format!("agent {}", self.words())
    }
}

#[cfg(test)]
mod tests {
    use super::AgentStatus;
    use rstest::rstest;

    #[rstest]
    #[case::working(Some("working"), AgentStatus::Reviewing)]
    #[case::done(Some("done"), AgentStatus::ReviewReady)]
    #[case::blocked(Some("blocked"), AgentStatus::NeedsYou)]
    #[case::no_state(None, AgentStatus::NeedsYou)]
    #[case::an_unknown_state(Some("sleeping"), AgentStatus::NeedsYou)]
    fn a_rex_state_names_what_the_agent_is_doing(
        #[case] state: Option<&str>,
        #[case] expected: AgentStatus,
    ) {
        assert_eq!(AgentStatus::of_rex_state(state), expected);
    }

    #[rstest]
    #[case(AgentStatus::Reviewing, "reviewing")]
    #[case(AgentStatus::NeedsYou, "needs you")]
    #[case(AgentStatus::ReviewReady, "review ready")]
    #[case(AgentStatus::Open, "session open")]
    fn each_status_has_the_words_that_say_what_its_agent_is_doing(
        #[case] status: AgentStatus,
        #[case] expected: &str,
    ) {
        assert_eq!(status.words(), expected);
    }

    #[rstest]
    #[case(AgentStatus::Reviewing, "agent reviewing")]
    #[case(AgentStatus::NeedsYou, "agent needs you")]
    #[case(AgentStatus::ReviewReady, "agent review ready")]
    #[case(AgentStatus::Open, "agent session open")]
    fn each_status_has_the_words_its_row_shows(
        #[case] status: AgentStatus,
        #[case] expected: &str,
    ) {
        assert_eq!(status.label(), expected);
    }
}
