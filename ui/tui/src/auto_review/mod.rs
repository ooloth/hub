//! The review sessions the TUI starts: on its own for each request for my review in a repository
//! that opts in (decision 036), and with `v` (decision 037).
//!
//! Every automatic decision is `domain::decide`'s. This module reads what it needs (the terminal's
//! tabs, the record and the listed pull requests), carries out its starts, and records each
//! launch's outcome.

mod executor;
mod manual;
mod poll;
mod snapshot;

pub(crate) use executor::{run, superseded_notice, LaunchReport, StartRefused, StartResult};
pub(crate) use manual::start_by_hand;
pub(crate) use poll::{spawn_poll, wanted_labels, POLL_INTERVAL};
