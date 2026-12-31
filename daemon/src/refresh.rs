//! Asking every source for the current state of the queue.

use anyhow::{Context, Result};
use workflows::status::{Refresh, StatusParams};

/// What a refresh needs from `config`: every credential, repository and environment it asks,
/// and the function that reads the goals list.
pub(crate) fn params(config: &config::Config) -> StatusParams {
    StatusParams {
        read_goals_list: config::goals::read,
        github_token: config.github_token.clone(),
        github_username: config.github_username.as_str().to_string(),
        pr_repos: config.github_pr_repos(),
        pr_authors_to_check: config.pr_authors_to_check(),
        issue_repos: config.github_issue_repos(),
        ci_repos: config.github_ci_repos(),
        dependabot_alert_repos: config.github_dependabot_alert_repos(),
        linear_token: config.linear_token.clone(),
        jira: config.jira.clone(),
        private_workflow_names: config.private_monitor_workflow_names(),
        loki_envs: config.loki_envs(),
        gcp_envs: config.gcp_envs(),
        extra_credentials: config.extra_credentials.clone(),
    }
}

/// Asks every configured source once and merges the answers.
///
/// This takes no database handle on purpose. `rusqlite::Connection` is not
/// `Sync`, so holding one across this await would make the surrounding future
/// non-`Send`, and a pass could then never run on a task of its own. The
/// interval loop awaits each pass on the main task, so nothing spawns one
/// today; the rule keeps spawning possible for however the TUI comes to ask
/// for a pass. Open the connection after the fetch returns.
///
/// # Errors
/// Returns an error if the refresh cannot be run at all. Individual source
/// failures are collected into `Refresh::sources` instead.
pub(crate) async fn fetch(params: StatusParams) -> Result<Refresh> {
    workflows::status::run(params)
        .await
        .context("failed to refresh hub signals")
}
