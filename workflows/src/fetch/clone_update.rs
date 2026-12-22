//! Updating every tracked repository's clone: fetching it, or cloning it the first time, then
//! removing its merged pull requests' worktrees and resetting its default-branch worktree.

use super::merged_worktrees::{clean_merged_worktrees, remote_heads};
use super::{
    bare_clone_path, ensure_default_branch_worktree, repos_dir, GIT_CLONE_TIMEOUT,
    GIT_FETCH_TIMEOUT,
};
use crate::clone_lock::{LockedClone, LOCK_WAIT};
use crate::deadline::Deadline;
use anyhow::{Context, Result};
use domain::RepoSlug;
use std::path::Path;

/// Creates or updates a bare clone for each project under `~/.hub/repos/<repo name>/`.
///
/// On each call, fetches latest refs and prunes deleted remote branches. After
/// fetching, removes each linked worktree whose remote tracking ref is gone
/// (a merged or closed PR branch), unless something in it would be lost.
///
/// Every project is tried, and each one whose clone or worktrees could not be updated is returned
/// with why, so one failure neither stops the rest nor goes unreported.
///
/// # Errors
/// Returns an error only when `~/.hub/repos` itself cannot be made.
pub async fn run(projects: &[(String, RepoSlug)]) -> Result<Vec<CloneUpdateFailure>> {
    run_in(&repos_dir(), projects).await
}

/// A project whose clone or worktrees could not be updated, and why.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CloneUpdateFailure {
    /// The project's name in `hub.toml`.
    pub project: String,
    /// The error, with its whole chain.
    pub reason: String,
}

/// [`run`], with the clones under `repos_dir`.
async fn run_in(
    repos_dir: &Path,
    projects: &[(String, RepoSlug)],
) -> Result<Vec<CloneUpdateFailure>> {
    tokio::fs::create_dir_all(repos_dir)
        .await
        .with_context(|| format!("failed to create {}", repos_dir.display()))?;
    let turns = std::sync::Arc::new(tokio::sync::Semaphore::new(PROJECTS_AT_ONCE));
    // A JoinSet rather than `join_all`, so a fetch that panics is reported as that project's
    // failure and the rest still update.
    let mut updates = tokio::task::JoinSet::new();
    let mut started = std::collections::HashMap::new();
    for (at, (name, repo)) in projects.iter().cloned().enumerate() {
        let turns = std::sync::Arc::clone(&turns);
        let repos_dir = repos_dir.to_path_buf();
        let task_name = name.clone();
        let task = updates.spawn(async move {
            let _turn = turns.acquire_owned().await;
            fetch_project(&task_name, &repo, &repos_dir, Deadline::unbounded()).await
        });
        let _earlier = started.insert(task.id(), (at, name));
    }
    let mut failures = Vec::new();
    while let Some(done) = updates.join_next_with_id().await {
        let (id, reason) = match done {
            Ok((_, Ok(()))) => continue,
            Ok((id, Err(err))) => (id, format!("{err:#}")),
            Err(stopped) => (stopped.id(), format!("the update stopped: {stopped}")),
        };
        if let Some((at, project)) = started.remove(&id) {
            failures.push((at, CloneUpdateFailure { project, reason }));
        }
    }
    failures.sort_by_key(|(at, _)| *at);
    Ok(failures.into_iter().map(|(_, failure)| failure).collect())
}

/// How many projects one update fetches at once. Each clone has its own lock, so they never wait
/// on each other, and a stalled network delays the report by one fetch's limit per four projects
/// rather than one per project.
const PROJECTS_AT_ONCE: usize = 4;

pub(super) async fn fetch_project(
    name: &str,
    repo: &RepoSlug,
    repos_dir: &Path,
    deadline: Deadline,
) -> Result<()> {
    let dir = bare_clone_path(repos_dir, repo);
    let clone = LockedClone::acquire(&dir, deadline.limit(LOCK_WAIT)).await?;

    if dir.exists() {
        // Where each remote branch pointed before this fetch prunes the deleted ones, so a merged
        // pull request's commits still count as pushed once its branch is gone.
        let known_heads = remote_heads(&clone, deadline).await?;
        let out = clone
            .git(
                &["fetch", "--prune", "origin"],
                deadline.limit(GIT_FETCH_TIMEOUT),
            )
            .await
            .with_context(|| format!("git fetch failed for {name}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            anyhow::bail!("git fetch failed for {name}: {stderr}");
        }
        let pull_heads = Deadline::after(GIT_FETCH_TIMEOUT);
        clean_merged_worktrees(&clone, &known_heads, pull_heads, deadline).await?;
    } else {
        clone
            .clone_from(
                &format!("git@github.com:{repo}.git"),
                deadline,
                GIT_CLONE_TIMEOUT,
                GIT_FETCH_TIMEOUT,
            )
            .await
            .with_context(|| format!("cloning {name} failed"))?;
    }
    ensure_default_branch_worktree(&clone, deadline).await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_helpers::{
        git_rev_parse, push_commit, run_git, run_git_in, setup_origin_and_bare,
    };

    /// One project whose clone cannot be fetched is reported, and the next project is still
    /// updated, rather than the first failure stopping the rest.
    #[tokio::test]
    async fn every_project_is_updated_and_each_failure_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let repos = tmp.path().join("repos");
        std::fs::create_dir(&repos).unwrap();
        let (origin, _bare) = setup_origin_and_bare(&repos).await;
        let broken = repos.join("broken");
        run_git(&[
            "clone",
            "--bare",
            "-q",
            &repos.join("bare").to_string_lossy(),
            &broken.to_string_lossy(),
        ])
        .await;
        run_git_in(
            &broken,
            &["remote", "set-url", "origin", "/nonexistent/origin"],
        )
        .await;
        let newer = push_commit(&origin, "newer").await;

        let failures = run_in(
            &repos,
            &[
                ("broken".to_string(), "o/broken".parse().unwrap()),
                ("bare".to_string(), "o/bare".parse().unwrap()),
            ],
        )
        .await
        .unwrap();

        assert_eq!(
            failures
                .iter()
                .map(|failure| failure.project.as_str())
                .collect::<Vec<_>>(),
            vec!["broken"]
        );
        assert!(
            failures[0].reason.contains("git fetch failed for broken"),
            "{failures:?}"
        );
        assert_eq!(
            git_rev_parse(&repos.join("bare"), "refs/remotes/origin/main").await,
            newer,
            "the project after the failing one was not fetched"
        );
    }

    /// Projects are fetched together, so a network that stalls every fetch does not delay the
    /// report by one fetch's limit per project.
    #[tokio::test]
    async fn the_update_fetches_projects_together() {
        let tmp = tempfile::tempdir().unwrap();
        let repos = tmp.path().join("repos");
        let marks = tmp.path().join("marks");
        std::fs::create_dir_all(&repos).unwrap();
        std::fs::create_dir_all(&marks).unwrap();
        let script = tmp.path().join("transport.sh");
        std::fs::write(
            &script,
            format!(
                "touch {marks}/started.$$\n\
                 for _ in $(seq 50); do [ $(ls {marks} | grep -c started) -ge 4 ] && exit 1; sleep 0.1; done\n\
                 touch {marks}/alone.$$\nexit 1\n",
                marks = marks.display()
            ),
        )
        .unwrap();
        let projects: Vec<(String, RepoSlug)> = (1..=4)
            .map(|n| (format!("p{n}"), format!("o/p{n}").parse().unwrap()))
            .collect();
        for (_, repo) in &projects {
            let bare = repos.join(repo.repo_name());
            run_git(&["init", "--bare", "-q", bare.to_str().unwrap()]).await;
            run_git_in(&bare, &["config", "protocol.ext.allow", "always"]).await;
            run_git_in(
                &bare,
                &[
                    "remote",
                    "add",
                    "origin",
                    &format!("ext::sh {}", script.display()),
                ],
            )
            .await;
        }

        let failures = run_in(&repos, &projects).await.unwrap();

        assert_eq!(
            failures
                .iter()
                .map(|failure| failure.project.as_str())
                .collect::<Vec<_>>(),
            vec!["p1", "p2", "p3", "p4"]
        );
        let alone: Vec<String> = std::fs::read_dir(&marks)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("alone"))
            .collect();
        assert_eq!(alone, Vec::<String>::new(), "fetches ran one at a time");
    }
}
