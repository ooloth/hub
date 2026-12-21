//! Goals: an issue that heads a tree of open sub-issues hub reads, the open issues under it, and
//! which of them can start.
//!
//! A tracker's client reads its issues' places in the tracker into [`Relations`], and goals are
//! built from those alone, so the rules hold the same for any tracker whose client does.

mod find;
mod goal;
mod issue_ref;
mod relations;
mod tracked_issue;

pub use find::find;
pub use goal::{Goal, Goals, Part, PulledOut};
pub use issue_ref::IssueRef;
pub use relations::{Ancestor, IssueState, Relations};
pub use tracked_issue::{Attention, TrackedIssue};
