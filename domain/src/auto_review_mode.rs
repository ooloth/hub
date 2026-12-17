//! Whether automatic reviews run, and if they cannot, why.

use crate::TerminalProblem;

/// Why automatic reviews are paused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PauseReason {
    /// The terminal's tabs could not be read.
    Terminal(TerminalProblem),
    /// The session record could not be read, with why.
    Record(String),
    /// A start could not check its window or write its row, with why. Starts resume a minute
    /// later.
    Start(String),
}

impl std::fmt::Display for PauseReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Terminal(problem) => write!(f, "{problem}"),
            Self::Record(reason) | Self::Start(reason) => write!(f, "{reason}"),
        }
    }
}

/// Why automatic reviews are off.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OffReason {
    /// No repository has them on, so there is nothing to say.
    #[default]
    NoRepository,
    /// A development TUI not asked to start them.
    DevProfile,
    /// `HUB_AUTO_REVIEW=0` turned them off.
    TurnedOff,
}

/// Whether automatic reviews run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AutoReviewMode {
    /// This process starts none, with why.
    Off(OffReason),
    /// The terminal has not answered yet, so hub does not know which sessions are open.
    StartingUp,
    /// They cannot run, with why, until that is resolved, which the status bar shows.
    Paused(PauseReason),
    /// They run.
    On,
}

impl Default for AutoReviewMode {
    fn default() -> Self {
        Self::Off(OffReason::NoRepository)
    }
}
