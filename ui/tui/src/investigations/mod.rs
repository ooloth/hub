//! Agent sessions the TUI opens in a window of their own: investigations and reviews a key starts,
//! and the review sessions hub starts on its own (decision 036).
//!
//! This module handles **investigation sessions** — short-lived, interactive Claude Code
//! sessions launched from TUI signal items (PRs, issues, CI failures, Loki and GCP alerts,
//! vulnerable packages, and blocked media), and the session that recommends a goal's next step,
//! launched from a goal's row.
//! The human presses `i` on a signal item and a tmux window or Rex tab opens, named after that
//! signal by `domain::InvestigationWindow`. The TUI keeps its own window, and several
//! investigations run side by side. In tmux each one joins the TUI's window list, and in Rex
//! each one opens in the background beside the TUI, in the session that holds its pane
//! (decision 035).

pub(crate) mod ci;
pub(crate) mod command;
/// The session that recommends a goal's next step.
pub(crate) mod goal;
pub(crate) mod issue;
pub(crate) mod launch;
/// The investigation of one kind of error a GCP or Loki log query found.
pub(crate) mod log_error;
pub(crate) mod pr;
pub(crate) mod security;
pub(crate) mod unattended;
// Device-specific: the real module is a hub-private symlink present only where the
// `media` feature is on. Every other `private` build compiles the stub, which keeps
// the same signature. See docs/invariants/hub-builds-with-and-without-each-private-module.md
//
// Keep both paths in `cfg_attr`. rustfmt then formats whichever file exists and skips a
// missing `media.rs`, where a plain `#[cfg] mod media;` makes it fail on every device
// without the symlink.
#[cfg(feature = "private")]
#[cfg_attr(feature = "media", path = "media.rs")]
#[cfg_attr(not(feature = "media"), path = "media_stub.rs")]
pub(crate) mod media;

pub(crate) use launch::launch;
pub(crate) use launch::{
    open_in_lazygit, open_in_octo, LaunchConfig, LaunchedBy, SupportingData, WorktreeSpec,
};
