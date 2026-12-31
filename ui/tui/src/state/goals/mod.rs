//! The Goals screen's own state, and what its keys do.

mod keys;
mod launch;
mod view;

pub(crate) use keys::{goals_key, GoalsAction, GoalsKey, GoalsKeyPress, GOALS_KEYS};
pub(crate) use launch::{goals_launch, goals_url, why_unread, GoalsLaunch};
#[cfg(test)]
pub(crate) use view::Move;
pub(crate) use view::{named, GoalsFound, GoalsView};
