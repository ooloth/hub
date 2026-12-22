//! `hub-tui`'s arguments, parsed before anything loads, so an argument it does not know stops it
//! instead of starting the dashboard.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::investigations::launch::REMOVE_WORKTREE_ARG;
use crate::investigations::unattended::HOOK_ARG;

/// Hub's terminal dashboard: signals from every source ranked together, and agent sessions to act
/// on them. Run with no arguments.
#[derive(Parser, Debug)]
#[command(version)]
pub(crate) struct Arguments {
    /// What to run instead of the dashboard.
    #[command(subcommand)]
    pub(crate) command: Option<Command>,
}

/// What hub-tui runs for the agent sessions it starts, instead of the dashboard.
#[derive(Subcommand, Debug)]
pub(crate) enum Command {
    /// Answers Claude Code's hook before each Bash or MCP call an automatic session makes, asking
    /// for approval before a send (decision 036). Reads the call from stdin.
    #[command(name = HOOK_ARG, hide = true)]
    AskBeforeSending,
    /// Removes an investigation's worktree when nothing in it would be lost and no process works
    /// in it, and otherwise says why it kept it and exits 1.
    #[command(name = REMOVE_WORKTREE_ARG, hide = true)]
    RemoveWorktreeIfUnused {
        /// The bare clone the worktree belongs to.
        bare: PathBuf,
        /// The worktree.
        worktree: PathBuf,
    },
}
