//! Goals: an issue with open sub-issues, the open issues under it, and which of them can start.
//!
//! A tracker's client reads its issues' places in the tracker into [`Relations`], and goals are
//! built from those alone, so the rules hold the same for any tracker whose client does. GitHub's
//! issue client is the one that does.

mod find;
mod issue_ref;
mod relations;

pub use find::{find, Goal, Goals, NeedsMe, Part, TrackedIssue};
pub use issue_ref::IssueRef;
pub use relations::{Parent, Relations};
