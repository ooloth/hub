use serde::{Deserialize, Serialize};

use super::{IssueRef, IssueState};

/// An epic `hub.toml` lists as a goal, with what became of every ticket directly under it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Epic {
    /// Which issue this is, as `hub.toml` names it.
    pub issue: IssueRef,
    /// Its title.
    pub title: String,
    /// Whether it is open.
    pub state: IssueState,
    /// Every ticket directly under it, in the tracker's order.
    pub tickets: Vec<TicketStatus>,
}

/// What a tracker says has become of a ticket.
///
/// Each tracker's client reads its own close reason into this, so no rule or screen does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TicketStatus {
    /// Still to do.
    Open,
    /// Closed because it was done.
    Landed,
    /// Closed without being done, such as a duplicate.
    ClosedWithoutLanding,
}

/// What a tracker answered when asked for an epic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EpicLookup {
    /// The epic, whole.
    Found(Epic),
    /// The tracker says it has no such issue, or none it lets hub see.
    NoSuchIssue,
}

impl Epic {
    /// How many of its tickets are `status`.
    #[must_use]
    pub fn count(&self, status: TicketStatus) -> usize {
        self.tickets.iter().filter(|each| **each == status).count()
    }
}
