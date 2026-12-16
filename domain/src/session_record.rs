//! One recorded agent session, as automatic reviews read it back (decision 037).

use crate::{AgentSessionId, SessionKey, StartedBy};

/// What became of a recorded session's launch, the one fact about a session nothing but the
/// record knows. Whether its tab is open is the terminal's to say.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LaunchOutcome {
    /// Its row was written and its launch had not reported back when the row was last written.
    Launching,
    /// Its window opened.
    Opened,
    /// Its window did not open, with why.
    Failed(String),
}

impl LaunchOutcome {
    /// The outcome as the record stores it.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Launching => "launching",
            Self::Opened => "opened",
            Self::Failed(_) => "failed",
        }
    }

    /// Why the launch failed, for a failed one.
    #[must_use]
    pub fn failure(&self) -> Option<&str> {
        match self {
            Self::Failed(reason) => Some(reason),
            Self::Launching | Self::Opened => None,
        }
    }
}

/// A session hub is about to start, as its row is first written.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewSession {
    /// What the row is unique on.
    pub key: SessionKey,
    /// Who started it.
    pub by: StartedBy,
    /// The id hub gives it.
    pub session: AgentSessionId,
    /// What the terminal calls the window it opens in: its tmux name in tmux, its label in Rex.
    pub window_label: String,
}

/// One row of the record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionRecord {
    /// What the row is unique on.
    pub key: SessionKey,
    /// Who started it.
    pub by: StartedBy,
    /// The id hub gave it.
    pub session: AgentSessionId,
    /// What the terminal calls the window it opened in, by which hub finds its tab.
    pub window_label: String,
    /// What became of its launch.
    pub outcome: LaunchOutcome,
}

/// What the record held when it was last read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecordState {
    /// Every row this build can read.
    Readable(Vec<SessionRecord>),
    /// The record could not be read, with why, so automatic reviews pause.
    Unreadable(String),
}
