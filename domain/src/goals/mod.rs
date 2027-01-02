//! Goals: an issue that heads a tree of open sub-issues hub reads, the open issues under it, and
//! which of them can start.
//!
//! A tracker's client reads its issues' places in the tracker into [`Relations`], and [`find`] builds
//! these goals from those alone, so the rules hold the same for any tracker whose client does.
//!
//! An [`ActiveGoal`] is what a refresh found for one entry of the goals list in `hub.toml`, a
//! [`ListedGoal`]: an [`Epic`] with how many of its tickets landed, or why there is none.

mod active_goal;
mod epic;
mod find;
mod goal;
mod issue_ref;
mod listed_goal;
mod relations;
mod tracked_issue;

pub use active_goal::{ActiveGoal, GoalsFound};
pub use epic::{Epic, EpicLookup, TicketCounts, TicketStatus};
pub use find::find;
pub use goal::{Goals, OpenIssue, Readiness};
pub use issue_ref::IssueRef;
pub use listed_goal::{GoalListProblem, ListedGoal};
pub use relations::{Ancestor, IssueState, Relations};
pub use tracked_issue::TrackedIssue;
