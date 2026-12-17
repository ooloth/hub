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

/// Whether automatic reviews run.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum AutoReviewMode {
    /// This process starts none, or no repository has them on.
    #[default]
    Off,
    /// The terminal has not answered yet, so hub does not know which sessions are open.
    StartingUp,
    /// They cannot run, with why, until that is resolved, which the status bar shows.
    Paused(PauseReason),
    /// They run.
    On,
}
