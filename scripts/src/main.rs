//! Hub's own dev and ops tooling. See docs/decisions/025-hub-tooling-is-rust-in-the-scripts-crate.md
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// The terms banned from hub, and finding them in text.
mod banned_terms;
/// The commit-msg check of a commit's message.
mod commit_msg;
/// Running hub-daemon under launchd.
mod daemon_agent;
mod gh_post_guard;
/// Clippy in every configuration the checkout can build.
mod lint_configurations;
/// Whether the git hooks prek.toml declares are installed.
mod prek_hooks;
/// Where the checkout this binary was built from lives.
mod repo_root;
#[cfg(test)]
mod repo_state;
/// Text gathered for scanning, and where it came from.
mod scanned_text;
/// Linking hub-private into this checkout.
mod setup_private;
/// The commit-time check of staged content.
mod staged_terms;
#[cfg(test)]
mod test_support;

/// Hub's dev and ops tooling.
#[derive(Parser)]
#[command(about = "Hub's dev and ops tooling")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Claude Code `PreToolUse` hook: refuse a `gh` call that would publish a banned term.
    ///
    /// Reads the hook's JSON from stdin. Prints a deny decision to stdout when the call
    /// would publish a term from the list, and nothing otherwise. Allows everything when
    /// the list does not exist, which is every checkout without hub-private beside it.
    GuardGhPosts {
        /// The banned-terms list, one term per line.
        #[arg(long)]
        banned_terms: PathBuf,
    },
    /// Pre-commit check: refuse a commit whose staged content holds a banned term.
    ///
    /// Reads the staged content of the repository in the current directory, including from a
    /// worktree, and finds the list beside the main checkout. Passes when there is no list.
    CheckStagedTerms,
    /// Commit-msg check: refuse a commit whose message holds a banned term.
    ///
    /// Reads the message file git hands the hook, without its comment lines or the diff
    /// `git commit -v` adds, and finds the list beside the main checkout. Passes when there is no
    /// list.
    CheckCommitMsg {
        /// The commit message file.
        message: PathBuf,
    },
    /// What `just check` runs first: fail when a git hook `prek.toml` declares is not installed
    /// in this clone.
    ///
    /// Reads `default_install_hook_types`, or only `pre-commit` when it is unset, and checks each
    /// one in the hooks directory git reports, which follows worktrees and `core.hooksPath`.
    CheckPrekHooks,
    /// Run hub-daemon under launchd for the `default` profile: what the `just daemon-*` recipes
    /// call.
    Daemon {
        #[command(subcommand)]
        command: daemon_agent::DaemonCommand,
    },
    /// Clippy with `-D warnings` on every target, tests included, in every configuration this
    /// checkout can build: always without hub-private, and with each hub-private module whose
    /// sources are linked in.
    ///
    /// Runs every configuration even after one fails, then names the failures.
    LintConfigurations,
    /// Link hub-private's sources and a device's config into this checkout.
    ///
    /// Safe to rerun: an existing link is left alone, a link pointing at another checkout is
    /// reported and left alone, and anything that is not a symlink stops the setup untouched.
    SetupPrivate {
        /// The device, matching hub-private/devices/<device>.toml. Omit it to list them.
        device: Option<String>,
        /// The hub-private checkout, relative to this one.
        #[arg(default_value = "../hub-private")]
        hub_private: PathBuf,
    },
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::GuardGhPosts { banned_terms } => gh_post_guard::run(&banned_terms),
        Command::CheckStagedTerms => staged_terms::run(),
        Command::CheckCommitMsg { message } => commit_msg::run(&message),
        Command::CheckPrekHooks => prek_hooks::run(),
        Command::Daemon { command } => daemon_agent::run(&command),
        Command::LintConfigurations => lint_configurations::run(),
        Command::SetupPrivate {
            device,
            hub_private,
        } => setup_private::run(device.as_deref(), &hub_private),
    }
}
