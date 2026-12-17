//! Where hub starts review sessions on its own, from `hub.toml` (decision 036).

use std::collections::BTreeSet;

use anyhow::{anyhow, Result};

use crate::toml;

/// The repositories whose `github-prs` workflow sets `auto_review = true`, with the limit
/// `[prs] auto_review_max_sessions` sets, or [`domain::AutoReviewMaxSessions::default`] when it
/// sets none.
///
/// # Errors
/// Returns an error naming the setting when [`domain::AutoReviewMaxSessions::parse`] refuses it.
pub(crate) fn resolve(
    prs: &toml::PrsToml,
    projects: &crate::Projects,
) -> Result<domain::AutoReviewRules> {
    let max_sessions = match prs.auto_review_max_sessions {
        Some(raw) => domain::AutoReviewMaxSessions::parse(raw)
            .map_err(|reason| anyhow!("[prs] auto_review_max_sessions {reason}"))?,
        None => domain::AutoReviewMaxSessions::default(),
    };
    let repos: BTreeSet<domain::RepoSlug> = projects
        .as_slice()
        .iter()
        .filter(|project| {
            project.workflow.iter().any(|workflow| {
                matches!(
                    workflow,
                    toml::WorkflowConfig::GithubPrs {
                        auto_review: true,
                        ..
                    }
                )
            })
        })
        .map(|project| project.repo.clone())
        .collect();
    Ok(domain::AutoReviewRules::new(repos, max_sessions))
}
