//! What the terminal around the TUI last said about the tabs open in it.

use std::collections::BTreeMap;

use crate::AgentStatus;

/// Why the terminal's tabs could not be read, such as there being no tmux or Rex around the TUI,
/// or the terminal's own error.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TerminalProblem(String);

impl TerminalProblem {
    /// The problem `reason` describes.
    #[must_use]
    pub fn new(reason: impl Into<String>) -> Self {
        Self(reason.into())
    }

    /// The TUI runs in neither tmux nor Rex, so there is nowhere to look.
    #[must_use]
    pub fn no_terminal() -> Self {
        Self::new("no tmux or Rex")
    }
}

impl std::fmt::Display for TerminalProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Every tab open in every session of the terminal around the TUI, with what its agent is doing where the terminal said.
///
/// Each is named as the terminal calls it: its tmux name in tmux, its label in Rex. A tab whose
/// status was not asked for, or whose ask failed, has none.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OpenTabs(BTreeMap<String, Option<AgentStatus>>);

impl OpenTabs {
    /// The tabs `tabs` names.
    #[must_use]
    pub fn new(tabs: impl IntoIterator<Item = (String, Option<AgentStatus>)>) -> Self {
        Self(tabs.into_iter().collect())
    }

    /// Whether a tab called `label` is open.
    #[must_use]
    pub fn contains(&self, label: &str) -> bool {
        self.0.contains_key(label)
    }

    /// What the agent in the tab called `label` is doing, `None` when no such tab is open. An open
    /// tab whose state the terminal did not report reads as open.
    #[must_use]
    pub fn status(&self, label: &str) -> Option<AgentStatus> {
        self.0
            .get(label)
            .map(|status| status.unwrap_or(AgentStatus::Open))
    }
}

/// What the terminal last said about its tabs.
///
/// "No terminal" and "the ask failed" are `Unavailable`, never an empty `Known`, so neither can
/// read as nothing open and start a session.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum TerminalView {
    /// The terminal has not answered yet.
    #[default]
    Unknown,
    /// The terminal could not be asked, with why.
    Unavailable(TerminalProblem),
    /// The tabs open in every session of the terminal around the TUI.
    Known(OpenTabs),
}
