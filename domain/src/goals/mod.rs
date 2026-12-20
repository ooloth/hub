//! Goals: an issue with open sub-issues, the open issues under it, and which of them can start.
//!
//! Each tracker's client reads its issues' places in the tracker into [`Relations`], and the goals
//! are built from those alone, so the rules hold the same for every tracker.

mod issue_ref;
mod relations;

pub use issue_ref::IssueRef;
pub use relations::{Parent, Relations};
