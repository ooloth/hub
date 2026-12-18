//! Bare clones and the worktrees investigations run in.
//!
//! This covers fetching each tracked repository, its default-branch worktree,
//! PR worktrees, and detached investigation worktrees.
//!
//! A PR worktree is removed when its remote head branch is deleted, and an
//! investigation worktree by its window's command when the agent exits, each
//! only when nothing in it would be lost (`crate::worktree_cleanup`).
//! See `docs/architecture/worktrees.md`.

use crate::clone_lock::{LockedClone, GIT_LOCAL_TIMEOUT, LOCK_WAIT};
use crate::deadline::Deadline;
use crate::git::{add_worktree_or_recover, read_default_branch};
use anyhow::{Context, Result};
use domain::RepoSlug;
use std::{path::Path, path::PathBuf};

/// The `~/.hub/repos` directory where bare git repositories are stored.
///
/// Private so that nothing outside this module can build a clone path from
/// anything but a repository: [`bare_clone`] is the only way in.
fn repos_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join(".hub").join("repos")
}

/// The bare clone of `repo`: where [`run`] clones it, and where every
/// investigation looks for it.
#[must_use]
pub fn bare_clone(repo: &RepoSlug) -> PathBuf {
    bare_clone_path(&repos_dir(), repo)
}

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

fn bare_clone_path(repos_dir: &Path, repo: &RepoSlug) -> PathBuf {
    let path = repos_dir.join(repo.repo_name());
    // Parsing refuses the slugs that would break these, so either firing
    // means `RepoSlug` let one through.
    assert_eq!(
        path.parent(),
        Some(repos_dir),
        "clone of {repo} is not directly inside {}",
        repos_dir.display()
    );
    assert_eq!(
        path.file_name().and_then(|name| name.to_str()),
        Some(repo.repo_name()),
        "clone of {repo} is not named after the repository"
    );
    path
}

async fn fetch_project(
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
        clean_merged_worktrees(&clone, &known_heads, deadline).await?;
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

/// Creates a linked worktree for a PR at `<bare>/pr-<number>/` and returns its path.
///
/// Always fetches all remote tracking refs first so the agent sees the current
/// state of the base branch (e.g. origin/main). On re-entry this fetch is
/// best-effort — a network failure does not block access to an existing worktree.
/// On first creation the fetch is required; it is followed by a PR-specific fetch
/// (`pull/<number>/head`), a `git worktree add`, and setting the upstream tracking
/// branch so `git push` targets the real PR branch, not a phantom `origin/pr-<number>`.
///
/// Every wait stops in time for `deadline`.
///
/// # Errors
/// Returns an error if a git operation fails.
pub async fn ensure_pr_worktree(
    bare: &Path,
    number: u64,
    head_branch: &str,
    deadline: Deadline,
) -> Result<PathBuf> {
    ensure_pr_worktree_within(bare, number, head_branch, GIT_FETCH_TIMEOUT, deadline).await
}

/// How long any `git fetch` hub runs in a bare clone may take before it fails instead of waiting
/// on a network that stopped answering: the refresh's, and a launch's. An automatic review waits
/// on it off the TUI's loop, and a `v` press on it, so it is bounded either way.
const GIT_FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// How long a first clone of a repository may take. A clone moves the whole history, so it is
/// given longer than a fetch. It holds the clone's lock while it runs, so a clone that never
/// finished would hang the refresh, and every launch in that repository would fail after
/// `clone_lock::LOCK_WAIT`.
const GIT_CLONE_TIMEOUT: std::time::Duration = std::time::Duration::from_mins(5);

/// [`ensure_pr_worktree`], with each `git fetch` given up to `limit` to finish.
async fn ensure_pr_worktree_within(
    bare: &Path,
    number: u64,
    head_branch: &str,
    limit: std::time::Duration,
    deadline: Deadline,
) -> Result<PathBuf> {
    let branch = format!("pr-{number}");
    let worktree = bare.join(&branch);
    let clone = LockedClone::acquire(bare, deadline.limit(LOCK_WAIT)).await?;

    let worktree_exists = worktree.is_dir();

    // Update all remote tracking refs. Non-fatal on re-entry: a failed fetch, or one that
    // stalls until its limit, still leaves the existing worktree to be used.
    let fetch_all = clone
        .git(&["fetch", "--no-prune", "origin"], deadline.limit(limit))
        .await;

    if worktree_exists {
        return Ok(worktree);
    }

    match fetch_all {
        Ok(out) if out.status.success() => {}
        Ok(out) => anyhow::bail!(
            "git fetch origin failed; cannot create PR #{number} worktree: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
        Err(err) => {
            return Err(err.context(format!("cannot create PR #{number} worktree")));
        }
    }

    let pull_ref = format!("pull/{number}/head:{branch}");
    let fetch = clone
        .git(&["fetch", "origin", &pull_ref], deadline.limit(limit))
        .await
        .context("git fetch PR ref failed")?;
    if !fetch.status.success() {
        let stderr = String::from_utf8_lossy(&fetch.stderr);
        anyhow::bail!("git fetch PR ref failed for #{number}: {stderr}");
    }

    add_worktree_or_recover(&clone, &worktree, &branch, deadline)
        .await
        .with_context(|| format!("git worktree add failed for PR #{number}"))?;

    // Set upstream so `git push` targets the real PR branch, not origin/pr-<number>.
    let upstream = format!("origin/{head_branch}");
    let _ = clone
        .git(
            &["branch", "--set-upstream-to", &upstream, &branch],
            deadline.limit(GIT_LOCAL_TIMEOUT),
        )
        .await;

    Ok(worktree)
}

/// Fetches the latest remote refs, then creates a fresh detached-HEAD investigation worktree.
///
/// Returns the worktree path under `bare`. The caller removes it: the investigation's window once
/// its agent exits, or the launch when that window failed to open, each unless something in it
/// would be lost (`docs/invariants/a-worktree-is-kept-while-it-holds-work-or-a-session.md`).
///
/// Every investigation that runs in a repository uses this at launch, because the agent
/// needs a stable, isolated worktree starting from the latest trunk state. Prefer this over
/// opening the default-branch worktree directly — that worktree is reset
/// unconditionally by every TUI refresh, so it is not safe for any agent that runs
/// longer than the refresh interval.
///
/// Every wait stops in time for `deadline`.
///
/// # Errors
/// Returns an error if a git or filesystem operation fails.
pub async fn fetch_and_create_investigation_worktree(
    bare: &Path,
    deadline: Deadline,
) -> Result<PathBuf> {
    let clone = LockedClone::acquire(bare, deadline.limit(LOCK_WAIT)).await?;

    let fetch = clone
        .git(
            &["fetch", "--no-prune", "origin"],
            deadline.limit(GIT_FETCH_TIMEOUT),
        )
        .await
        .context("git fetch origin failed")?;
    if !fetch.status.success() {
        let stderr = String::from_utf8_lossy(&fetch.stderr);
        anyhow::bail!("git fetch origin failed: {stderr}");
    }

    create_investigation_worktree(&clone, deadline).await
}

/// Creates the default-branch worktree if absent, then resets it to `origin/<branch>`. Only
/// [`fetch_project`] calls it, under the clone's lock it already holds.
///
/// # Errors
/// Returns an error if a git or filesystem operation fails.
async fn ensure_default_branch_worktree(clone: &LockedClone, deadline: Deadline) -> Result<()> {
    let bare = clone.path();
    let bare_str = bare.to_string_lossy().into_owned();
    let branch = read_default_branch(bare)
        .ok_or_else(|| anyhow::anyhow!("could not detect default branch in {bare_str}"))?;
    let worktree = bare.join(&branch);
    let worktree_str = worktree.to_string_lossy().into_owned();

    if !worktree.is_dir() {
        let add = clone
            .git(
                &["worktree", "add", &worktree_str, &branch],
                deadline.limit(GIT_LOCAL_TIMEOUT),
            )
            .await
            .with_context(|| format!("git worktree add failed for {branch}"))?;
        if !add.status.success() {
            let stderr = String::from_utf8_lossy(&add.stderr);
            anyhow::bail!("git worktree add failed for {branch}: {stderr}");
        }
    }

    let origin_branch = format!("origin/{branch}");
    let reset = clone
        .git_in(
            &worktree,
            &["reset", "--hard", &origin_branch],
            deadline.limit(GIT_LOCAL_TIMEOUT),
        )
        .await
        .with_context(|| format!("git reset failed for {branch} worktree"))?;
    if !reset.status.success() {
        let stderr = String::from_utf8_lossy(&reset.stderr);
        // Another git process is already updating this worktree; skip.
        if stderr.contains("index.lock") {
            return Ok(());
        }
        anyhow::bail!("git reset failed for {branch} worktree: {stderr}");
    }

    let clean = clone
        .git_in(
            &worktree,
            &["clean", "-fd"],
            deadline.limit(GIT_LOCAL_TIMEOUT),
        )
        .await
        .with_context(|| format!("git clean failed for {branch} worktree"))?;
    if !clean.status.success() {
        let stderr = String::from_utf8_lossy(&clean.stderr);
        anyhow::bail!("git clean failed for {branch} worktree: {stderr}");
    }

    Ok(())
}

/// Creates a fresh detached-HEAD investigation worktree under `bare` at a timestamped path.
///
/// Returns the worktree path, which the caller of
/// [`fetch_and_create_investigation_worktree`] removes as that function says.
///
/// # Errors
/// Returns an error if a git operation fails.
async fn create_investigation_worktree(clone: &LockedClone, deadline: Deadline) -> Result<PathBuf> {
    let bare = clone.path();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let worktree = bare.join(format!("investigation-{ts}"));
    let worktree_str = worktree.to_string_lossy().into_owned();

    let add = clone
        .git(
            &["worktree", "add", "--detach", &worktree_str],
            deadline.limit(GIT_LOCAL_TIMEOUT),
        )
        .await
        .context("git worktree add failed for investigation")?;
    if !add.status.success() {
        let stderr = String::from_utf8_lossy(&add.stderr);
        anyhow::bail!("git worktree add --detach failed: {stderr}");
    }

    Ok(worktree)
}

/// The commit each `origin/*` branch points at, as the clone has it now.
async fn remote_heads(clone: &LockedClone, deadline: Deadline) -> Result<Vec<String>> {
    let out = clone
        .git(
            &[
                "for-each-ref",
                "--format=%(objectname)",
                "refs/remotes/origin",
            ],
            deadline.limit(GIT_LOCAL_TIMEOUT),
        )
        .await
        .context("git for-each-ref failed")?;
    if !out.status.success() {
        anyhow::bail!(
            "git for-each-ref failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect())
}

/// The pull request number a `pr-<N>` branch, as hub names one, was made for.
fn pull_request_number(branch: &str) -> Option<u32> {
    branch.strip_prefix("pr-")?.parse().ok()
}

/// Fetches pull request `number`'s head, which GitHub keeps once its branch is gone, into a ref
/// of hub's own for the length of one decision, and returns that ref, or `None` when origin has
/// no such pull request.
async fn fetch_pull_request_head(
    clone: &LockedClone,
    number: u32,
    deadline: Deadline,
) -> Option<String> {
    let local = format!("refs/hub/pull/{number}");
    let refspec = format!("+refs/pull/{number}/head:{local}");
    match clone
        .git(
            &["fetch", "--no-prune", "origin", &refspec],
            deadline.limit(GIT_FETCH_TIMEOUT),
        )
        .await
    {
        Ok(out) if out.status.success() => Some(local),
        _ => None,
    }
}

/// Removes each worktree whose branch is gone from origin, when nothing in it would be lost.
/// `known_heads` are commits origin held before the fetch pruned its deleted branches, which
/// count as pushed.
async fn clean_merged_worktrees(
    clone: &LockedClone,
    known_heads: &[String],
    deadline: Deadline,
) -> Result<()> {
    let local = || deadline.limit(GIT_LOCAL_TIMEOUT);
    let out = clone
        .git(&["worktree", "list", "--porcelain"], local())
        .await
        .context("git worktree list failed")?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let worktrees = parse_worktree_list(&stdout);

    for (wt_path, branch) in worktrees.into_iter().skip(1) {
        let Some(branch) = branch else { continue };

        // Skip branches that were never pushed: no upstream means the missing
        // remote tracking ref is expected, not a signal that the branch was merged.
        let remote_key = format!("branch.{branch}.remote");
        let has_upstream = clone
            .git(&["config", &remote_key], local())
            .await
            .context("git config branch.remote check failed")?
            .status
            .success();
        if !has_upstream {
            continue;
        }

        // PR worktrees use a local name like `pr-N` but track the real head
        // branch (e.g. `origin/feat/my-pr`). Read branch.<branch>.merge to find
        // the actual tracked branch rather than assuming it matches the local name.
        let merge_key = format!("branch.{branch}.merge");
        let merge_out = clone
            .git(&["config", &merge_key], local())
            .await
            .context("git config branch.merge check failed")?;
        let tracking_branch = if merge_out.status.success() {
            let raw = String::from_utf8_lossy(&merge_out.stdout);
            match raw.trim().strip_prefix("refs/heads/") {
                Some(name) => name.to_string(),
                None => branch.clone(),
            }
        } else {
            branch.clone()
        };

        let remote_ref = format!("refs/remotes/origin/{tracking_branch}");
        let ref_gone = !clone
            .git(&["rev-parse", "--verify", &remote_ref], local())
            .await
            .context("git rev-parse failed")?
            .status
            .success();

        if ref_gone {
            let pull_head = match pull_request_number(&branch) {
                Some(number) => fetch_pull_request_head(clone, number, deadline).await,
                None => None,
            };
            let also_pushed: Vec<String> = known_heads
                .iter()
                .cloned()
                .chain(pull_head.clone())
                .collect();
            let decided = crate::worktree_cleanup::remove_if_unused(
                clone,
                Path::new(&wt_path),
                &also_pushed,
                deadline,
            )
            .await;
            if let Some(pull_head) = pull_head {
                let _ = clone.git(&["update-ref", "-d", &pull_head], local()).await;
            }
            let _ = decided?;
        }
    }

    Ok(())
}

fn parse_worktree_list(output: &str) -> Vec<(String, Option<String>)> {
    let mut result = Vec::new();
    let mut cur_path: Option<String> = None;
    let mut cur_branch: Option<String> = None;

    for line in output.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(p) = cur_path.take() {
                result.push((p, cur_branch.take()));
            }
            cur_path = Some(path.to_string());
            cur_branch = None;
        } else if let Some(branch) = line.strip_prefix("branch refs/heads/") {
            cur_branch = Some(branch.to_string());
        }
    }
    if let Some(p) = cur_path {
        result.push((p, cur_branch));
    }

    result
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::git::test_helpers::{
        git_rev_parse, push_commit, run_git, run_git_in, setup_origin_and_bare,
    };

    proptest::proptest! {
        /// Every launch finds a clone by this path, so for any repository it
        /// must be the repository's own directory, directly inside `repos_dir`,
        /// whatever the owner is called.
        #[test]
        fn bare_clone_path_is_the_repo_name_inside_repos_dir(
            owner in "[A-Za-z0-9_.-]{1,12}",
            repo in "[A-Za-z0-9_.-]{1,12}",
        ) {
            let Ok(slug) = format!("{owner}/{repo}").parse::<RepoSlug>() else {
                return Ok(());
            };
            let repos = PathBuf::from("/tmp/repos");
            proptest::prop_assert_eq!(bare_clone_path(&repos, &slug), repos.join(&repo));
        }
    }

    /// A fetch whose remote never answers ends the launch with an error once its time is up,
    /// rather than holding the launch open.
    #[tokio::test]
    async fn a_pr_fetch_that_outlives_its_timeout_fails_the_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let bare = tmp.path().join("hung.git");
        run_git(&["init", "--bare", "-q", bare.to_str().unwrap()]).await;
        run_git_in(&bare, &["config", "protocol.ext.allow", "always"]).await;
        run_git_in(&bare, &["remote", "add", "origin", "ext::sleep 30"]).await;

        let started = std::time::Instant::now();
        let result = ensure_pr_worktree_within(
            &bare,
            7,
            "feature",
            std::time::Duration::from_millis(300),
            Deadline::unbounded(),
        )
        .await;

        let message = format!("{:#}", result.unwrap_err());
        assert!(message.contains("timed out"), "{message}");
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    /// A launch whose deadline is nearer than the fetch's own limit fails at the deadline, naming
    /// the fetch, rather than running on until the launch as a whole gives up.
    #[tokio::test]
    async fn a_fetch_stops_at_the_launch_deadline_and_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let bare = tmp.path().join("hung.git");
        run_git(&["init", "--bare", "-q", bare.to_str().unwrap()]).await;
        run_git_in(&bare, &["config", "protocol.ext.allow", "always"]).await;
        run_git_in(&bare, &["remote", "add", "origin", "ext::sleep 30"]).await;

        let started = std::time::Instant::now();
        let result = ensure_pr_worktree(
            &bare,
            7,
            "feature",
            Deadline::after(std::time::Duration::from_millis(300)),
        )
        .await;

        let message = format!("{:#}", result.unwrap_err());
        assert!(message.contains("git fetch timed out"), "{message}");
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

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

    /// Each way a refresh or launch reaches a clone waits while another hub process holds the
    /// clone's lock, and says so once its deadline is up.
    #[tokio::test]
    async fn every_way_into_a_clone_waits_for_another_process_holding_its_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let (_origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let worktree = bare.join("investigation-held");
        let mut holder =
            crate::clone_lock::test_support::hold_in_another_process(&bare, tmp.path()).await;
        let soon = || Deadline::after(std::time::Duration::from_millis(300));
        let repo: RepoSlug = "o/bare".parse().unwrap();
        let refused = [
            (
                "refresh",
                fetch_project("bare", &repo, tmp.path(), soon()).await.err(),
            ),
            (
                "investigation worktree",
                fetch_and_create_investigation_worktree(&bare, soon())
                    .await
                    .err(),
            ),
            (
                "worktree removal",
                crate::worktree_cleanup::remove_worktree_if_unused(&bare, &worktree, soon())
                    .await
                    .err(),
            ),
            (
                "PR worktree",
                ensure_pr_worktree(&bare, 7, "main", soon()).await.err(),
            ),
        ];
        holder.kill().unwrap();
        let _ = holder.wait();
        for (way, error) in refused {
            let message = match error {
                Some(error) => format!("{error:#}"),
                None => String::new(),
            };
            assert!(
                message.contains("waited"),
                "{way} did not wait for the lock: {message:?}"
            );
        }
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

    /// Giving up on a fetch stops what git started too: its transport helper, such as `ssh`, would
    /// otherwise run on after the launch failed.
    #[tokio::test]
    async fn a_fetch_that_times_out_is_stopped_with_what_it_started() {
        let tmp = tempfile::tempdir().unwrap();
        let bare = tmp.path().join("hung.git");
        let pid_file = tmp.path().join("helper.pid");
        run_git(&["init", "--bare", "-q", bare.to_str().unwrap()]).await;
        run_git_in(&bare, &["config", "protocol.ext.allow", "always"]).await;
        let remote = format!(
            "ext::sh -c echo% $$% >% {}% ;% exec% sleep% 30",
            pid_file.display()
        );
        run_git_in(&bare, &["remote", "add", "origin", &remote]).await;

        let result = ensure_pr_worktree_within(
            &bare,
            7,
            "feature",
            std::time::Duration::from_millis(500),
            Deadline::unbounded(),
        )
        .await;
        assert!(result.is_err());

        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let pid = pid.trim();
        let mut alive = true;
        for _ in 0..20 {
            alive = std::process::Command::new("kill")
                .args(["-0", pid])
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success();
            if !alive {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert!(!alive, "git's transport helper {pid} is still running");
    }

    /// The fetch of the pull request's own ref has its own limit: a remote that answers the fetch
    /// of every branch but never the pull request's ref still ends the launch in time.
    #[tokio::test]
    async fn a_pr_ref_fetch_that_outlives_its_timeout_fails_the_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let marker = tmp.path().join("answered-once");
        run_git_in(&bare, &["config", "protocol.ext.allow", "always"]).await;
        let remote = format!(
            "ext::sh -c if% [% -e% {marker}% ];% then% exec% sleep% 30;% else% touch% {marker};% exec% git-upload-pack% {origin};% fi",
            marker = marker.display(),
            origin = origin.display(),
        );
        run_git_in(&bare, &["remote", "set-url", "origin", &remote]).await;

        let started = std::time::Instant::now();
        let result = ensure_pr_worktree_within(
            &bare,
            7,
            "main",
            std::time::Duration::from_secs(2),
            Deadline::unbounded(),
        )
        .await;

        let message = format!("{:#}", result.unwrap_err());
        assert!(
            marker.exists(),
            "the fetch of every branch never ran: {message}"
        );
        assert!(
            message.contains("PR ref") && message.contains("timed out"),
            "{message}"
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(15));
    }

    /// Launches that run at once in one clone take turns, so none fails on git's ref locks after
    /// the remote's refs moved (seen as `cannot lock ref`, 2026-12-16).
    #[tokio::test]
    async fn pr_worktrees_made_at_once_in_one_clone_all_succeed() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;
        for n in 1..=300 {
            run_git_in(&origin, &["branch", &format!("b{n}")]).await;
        }
        run_git_in(&bare, &["fetch", "origin"]).await;
        let _ = push_commit(&origin, "moved").await;
        for n in 1..=300 {
            run_git_in(&origin, &["branch", "-f", &format!("b{n}"), "HEAD"]).await;
        }
        for pr in 1..=6 {
            run_git_in(
                &origin,
                &["update-ref", &format!("refs/pull/{pr}/head"), "HEAD"],
            )
            .await;
        }

        let launches: Vec<_> = (1..=6)
            .map(|pr| {
                let bare = bare.clone();
                tokio::spawn(async move {
                    ensure_pr_worktree(&bare, pr, "main", Deadline::unbounded()).await
                })
            })
            .collect();
        for launch in launches {
            let worktree = launch.await.unwrap();
            assert!(worktree.is_ok(), "{:#}", worktree.unwrap_err());
        }
    }

    #[tokio::test]
    async fn a_failed_fetch_says_what_git_said() {
        let tmp = tempfile::tempdir().unwrap();
        let bare = tmp.path().join("orphan.git");
        run_git(&["init", "--bare", "-q", bare.to_str().unwrap()]).await;
        let missing = tmp.path().join("no-such-origin");
        run_git_in(
            &bare,
            &["remote", "add", "origin", missing.to_str().unwrap()],
        )
        .await;

        let message = format!(
            "{:#}",
            ensure_pr_worktree(&bare, 7, "feature", Deadline::unbounded())
                .await
                .unwrap_err()
        );
        assert!(message.contains("no-such-origin"), "{message}");
    }

    /// A launch that could not open its window removes the worktree it made, so neither the
    /// directory nor git's record of it is left behind.
    #[tokio::test]
    async fn an_investigation_worktree_is_removed_with_its_record() {
        let tmp = tempfile::tempdir().unwrap();
        let (_origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let worktree = create_investigation_worktree(
            &crate::clone_lock::LockedClone::acquire(&bare, std::time::Duration::from_secs(5))
                .await
                .unwrap(),
            Deadline::unbounded(),
        )
        .await
        .unwrap();

        let removed = crate::worktree_cleanup::remove_worktree_if_unused(
            &bare,
            &worktree,
            Deadline::unbounded(),
        )
        .await
        .unwrap();
        assert_eq!(removed, domain::KeepOrRemove::Remove);

        assert!(!worktree.exists(), "{} is still there", worktree.display());
        let list = tokio::process::Command::new("git")
            .args([
                "-C",
                &bare.to_string_lossy(),
                "worktree",
                "list",
                "--porcelain",
            ])
            .output()
            .await
            .unwrap();
        let listed = String::from_utf8_lossy(&list.stdout).into_owned();
        assert!(
            !listed.contains(&*worktree.to_string_lossy()),
            "git still lists {}:\n{listed}",
            worktree.display()
        );
    }

    #[tokio::test]
    async fn ensure_pr_worktree_reentry_fetches_remote_tracking_refs() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;

        // Simulate a previous investigation: pr-42/ dir already exists.
        std::fs::create_dir(bare.join("pr-42")).unwrap();

        // Push a new commit to origin — bare doesn't know about it yet.
        let new_sha = push_commit(&origin, "second").await;
        let before = git_rev_parse(&bare, "refs/remotes/origin/main").await;
        assert_ne!(
            before, new_sha,
            "setup: bare should be stale before the call"
        );

        let _ = ensure_pr_worktree(&bare, 42, "feat/test", Deadline::unbounded())
            .await
            .unwrap();

        let after = git_rev_parse(&bare, "refs/remotes/origin/main").await;
        assert_eq!(
            after, new_sha,
            "ensure_pr_worktree must fetch origin on re-entry"
        );
    }

    #[rstest]
    #[case::bare_only(
        "worktree /home/user/.hub/repos/hub\nHEAD abc123\nbare\n\n",
        vec![("/home/user/.hub/repos/hub".to_string(), None)]
    )]
    #[case::with_a_linked_worktree(
        concat!(
            "worktree /home/user/.hub/repos/hub\n",
            "HEAD abc123\n",
            "bare\n",
            "\n",
            "worktree /home/user/.hub/repos/hub/fix-ci-456\n",
            "HEAD def456\n",
            "branch refs/heads/fix-ci-456\n",
            "\n",
        ),
        vec![
            ("/home/user/.hub/repos/hub".to_string(), None),
            (
                "/home/user/.hub/repos/hub/fix-ci-456".to_string(),
                Some("fix-ci-456".to_string()),
            ),
        ]
    )]
    #[case::detached_head_has_no_branch(
        concat!(
            "worktree /home/user/.hub/repos/hub\n",
            "HEAD abc123\n",
            "bare\n",
            "\n",
            "worktree /home/user/.hub/repos/hub/detached-wt\n",
            "HEAD def456\n",
            "detached\n",
            "\n",
        ),
        vec![
            ("/home/user/.hub/repos/hub".to_string(), None),
            ("/home/user/.hub/repos/hub/detached-wt".to_string(), None),
        ]
    )]
    fn each_listed_worktree_is_read_with_its_branch(
        #[case] input: &str,
        #[case] expected: Vec<(String, Option<String>)>,
    ) {
        assert_eq!(parse_worktree_list(input), expected);
    }

    /// Creates `feat/my-pr` on origin and, in the bare clone, the `pr-42` worktree
    /// tracking it, as a PR investigation sets one up. Returns the worktree's path.
    async fn pr_worktree_tracking_feat_my_pr(origin: &Path, bare: &Path) -> PathBuf {
        pr_worktree_tracking(origin, bare, 42, "feat/my-pr").await
    }

    /// Creates `branch` on origin with one commit and the pull request ref GitHub keeps for
    /// `number`, and in the bare clone the `pr-<number>` worktree tracking it. Returns its path.
    async fn pr_worktree_tracking(
        origin: &Path,
        bare: &Path,
        number: u32,
        branch: &str,
    ) -> PathBuf {
        let origin_str = origin.to_string_lossy().into_owned();
        let bare_str = bare.to_string_lossy().into_owned();
        let local = format!("pr-{number}");
        run_git(&["-C", &origin_str, "checkout", "-q", "main"]).await;
        run_git(&["-C", &origin_str, "checkout", "-q", "-b", branch]).await;
        run_git(&[
            "-C",
            &origin_str,
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            branch,
        ])
        .await;
        run_git(&[
            "-C",
            &origin_str,
            "update-ref",
            &format!("refs/pull/{number}/head"),
            "HEAD",
        ])
        .await;
        run_git(&["-C", &bare_str, "fetch", "origin"]).await;
        run_git(&[
            "-C",
            &bare_str,
            "branch",
            &local,
            &format!("refs/remotes/origin/{branch}"),
        ])
        .await;
        let wt = bare.join(&local);
        run_git(&[
            "-C",
            &bare_str,
            "worktree",
            "add",
            &wt.to_string_lossy(),
            &local,
        ])
        .await;
        run_git(&[
            "-C",
            &bare_str,
            "branch",
            "--set-upstream-to",
            &format!("origin/{branch}"),
            &local,
        ])
        .await;
        wt
    }

    /// Deletes `branch` on origin, as merging its pull request does.
    async fn merge_on_origin(origin: &Path, branch: &str) {
        let origin_str = origin.to_string_lossy().into_owned();
        run_git(&["-C", &origin_str, "checkout", "-q", "main"]).await;
        run_git(&["-C", &origin_str, "branch", "-q", "-D", branch]).await;
    }

    /// A squash-merged PR's commits are only in GitHub's ref for the pull request once its branch
    /// is gone, so a worktree whose branch an earlier plain fetch already pruned, with no head
    /// noted, is still removed.
    #[tokio::test]
    async fn a_merged_prs_worktree_is_removed_by_its_pull_requests_head_once_its_branch_is_pruned()
    {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let wt = pr_worktree_tracking_feat_my_pr(&origin, &bare).await;
        merge_on_origin(&origin, "feat/my-pr").await;
        run_git(&["-C", &bare.to_string_lossy(), "fetch", "--prune", "origin"]).await;

        clean(&bare, &[]).await;

        assert!(!wt.is_dir(), "the merged PR's worktree was kept");
    }

    /// A launch's fetch leaves a deleted branch's ref for the refresh to note before it prunes,
    /// even where git is set to prune on every fetch.
    #[tokio::test]
    async fn a_launch_fetch_leaves_a_deleted_branch_for_the_refresh_to_prune() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let _wt = pr_worktree_tracking_feat_my_pr(&origin, &bare).await;
        run_git_in(&bare, &["config", "fetch.prune", "true"]).await;
        merge_on_origin(&origin, "feat/my-pr").await;

        let _pr = ensure_pr_worktree(&bare, 42, "feat/my-pr", Deadline::unbounded())
            .await
            .unwrap();
        let investigation = fetch_and_create_investigation_worktree(&bare, Deadline::unbounded())
            .await
            .unwrap();

        let refs = tokio::process::Command::new("git")
            .args([
                "-C",
                &bare.to_string_lossy(),
                "for-each-ref",
                "refs/remotes/origin/",
            ])
            .output()
            .await
            .unwrap();
        assert!(
            String::from_utf8_lossy(&refs.stdout).contains("refs/remotes/origin/feat/my-pr"),
            "a launch fetch pruned the deleted branch"
        );
        let _ = std::fs::remove_dir_all(investigation);
    }

    /// A worktree git refuses to remove, such as a locked one, is kept with git's reason, and the
    /// update goes on to the worktrees after it.
    #[tokio::test]
    async fn a_worktree_git_refuses_to_remove_is_kept_and_the_update_goes_on() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let locked = pr_worktree_tracking(&origin, &bare, 41, "feat/locked").await;
        let clean_one = pr_worktree_tracking(&origin, &bare, 43, "feat/other").await;
        run_git_in(&bare, &["worktree", "lock", &locked.to_string_lossy()]).await;
        merge_on_origin(&origin, "feat/locked").await;
        merge_on_origin(&origin, "feat/other").await;
        run_git(&["-C", &bare.to_string_lossy(), "fetch", "--prune", "origin"]).await;

        clean(&bare, &[]).await;

        assert!(locked.is_dir(), "the locked worktree was removed");
        assert!(
            !clean_one.is_dir(),
            "the update stopped before the clean worktree"
        );
    }

    /// A worktree git refuses to remove says that git refused, not that hub could not tell what it
    /// holds.
    #[tokio::test]
    async fn a_worktree_git_refuses_to_remove_says_git_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let locked = pr_worktree_tracking(&origin, &bare, 41, "feat/locked").await;
        run_git_in(&bare, &["worktree", "lock", &locked.to_string_lossy()]).await;

        let decided = crate::worktree_cleanup::remove_worktree_if_unused(
            &bare,
            &locked,
            Deadline::unbounded(),
        )
        .await
        .unwrap();

        let domain::KeepOrRemove::Keep(why) = decided else {
            panic!("the locked worktree was removed");
        };
        let shown = why.to_string();
        assert!(shown.starts_with("git would not remove it: "), "{shown}");
    }

    /// A worktree of the clone that lives outside it, whose branch is gone, is kept rather than
    /// stopping the update.
    #[tokio::test]
    async fn a_worktree_outside_the_clone_is_kept_without_stopping_the_update() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let inside = pr_worktree_tracking(&origin, &bare, 42, "feat/my-pr").await;
        let outside = tmp.path().join("elsewhere");
        let bare_str = bare.to_string_lossy().into_owned();
        run_git(&[
            "-C",
            &bare_str,
            "worktree",
            "move",
            &inside.to_string_lossy(),
            &outside.to_string_lossy(),
        ])
        .await;
        merge_on_origin(&origin, "feat/my-pr").await;
        run_git(&["-C", &bare_str, "fetch", "--prune", "origin"]).await;

        clean(&bare, &[]).await;

        assert!(
            outside.is_dir(),
            "the worktree outside the clone was removed"
        );
    }

    #[tokio::test]
    async fn clean_merged_worktrees_preserves_pr_worktree_while_head_branch_alive() {
        let known_heads: Vec<String> = Vec::new();
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let wt = pr_worktree_tracking_feat_my_pr(&origin, &bare).await;

        clean_merged_worktrees(
            &crate::clone_lock::LockedClone::acquire(&bare, std::time::Duration::from_secs(5))
                .await
                .unwrap(),
            &known_heads,
            Deadline::unbounded(),
        )
        .await
        .unwrap();

        assert!(
            wt.is_dir(),
            "pr worktree must survive while head branch exists on origin"
        );
    }

    #[tokio::test]
    async fn clean_merged_worktrees_removes_pr_worktree_after_head_branch_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let wt = pr_worktree_tracking_feat_my_pr(&origin, &bare).await;
        let origin_str = origin.to_string_lossy().into_owned();
        let bare_str = bare.to_string_lossy().into_owned();

        let known_heads = vec![git_rev_parse(&bare, "refs/remotes/origin/feat/my-pr").await];
        // Merge the PR: delete the head branch on origin and fetch --prune.
        run_git(&["-C", &origin_str, "checkout", "main"]).await;
        run_git(&["-C", &origin_str, "branch", "-D", "feat/my-pr"]).await;
        run_git(&["-C", &bare_str, "fetch", "--prune", "origin"]).await;

        clean_merged_worktrees(
            &crate::clone_lock::LockedClone::acquire(&bare, std::time::Duration::from_secs(5))
                .await
                .unwrap(),
            &known_heads,
            Deadline::unbounded(),
        )
        .await
        .unwrap();

        assert!(
            !wt.is_dir(),
            "pr worktree must be removed after head branch is deleted"
        );
    }

    /// A merged PR's worktree whose branch is gone, as the update finds it, with its lock held.
    async fn merged_pr_worktree(tmp: &Path) -> (PathBuf, PathBuf, Vec<String>) {
        let (origin, bare) = setup_origin_and_bare(tmp).await;
        let wt = pr_worktree_tracking_feat_my_pr(&origin, &bare).await;
        let known_heads = vec![git_rev_parse(&bare, "refs/remotes/origin/feat/my-pr").await];
        let origin_str = origin.to_string_lossy().into_owned();
        run_git(&["-C", &origin_str, "checkout", "main"]).await;
        run_git(&["-C", &origin_str, "branch", "-D", "feat/my-pr"]).await;
        run_git(&["-C", &bare.to_string_lossy(), "fetch", "--prune", "origin"]).await;
        (bare, wt, known_heads)
    }

    async fn clean(bare: &Path, known_heads: &[String]) {
        let clone =
            crate::clone_lock::LockedClone::acquire(bare, std::time::Duration::from_secs(5))
                .await
                .unwrap();
        clean_merged_worktrees(&clone, known_heads, Deadline::unbounded())
            .await
            .unwrap();
    }

    /// A merged PR's worktree that still holds a change, or a commit no remote holds, is kept: a
    /// session's fix in it would otherwise be lost.
    #[rstest]
    #[case::uncommitted_file(false)]
    #[case::unpushed_commit(true)]
    #[tokio::test]
    async fn a_merged_prs_worktree_holding_work_is_kept(#[case] commit_it: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let (bare, wt, known_heads) = merged_pr_worktree(tmp.path()).await;
        std::fs::write(wt.join("fix.txt"), "a fix").unwrap();
        if commit_it {
            run_git_in(&wt, &["add", "fix.txt"]).await;
            run_git_in(&wt, &["commit", "-q", "-m", "fix"]).await;
        }
        clean(&bare, &known_heads).await;
        assert!(
            wt.join("fix.txt").is_file(),
            "the worktree holding work was removed"
        );
    }

    /// A merged PR's worktree with a process working inside it, such as a session still running,
    /// is kept.
    #[tokio::test]
    async fn a_merged_prs_worktree_a_process_works_in_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let (bare, wt, known_heads) = merged_pr_worktree(tmp.path()).await;
        let mut inside = std::process::Command::new("sleep")
            .arg("30")
            .current_dir(&wt)
            .spawn()
            .unwrap();
        clean(&bare, &known_heads).await;
        let kept = wt.is_dir();
        inside.kill().unwrap();
        let _ = inside.wait();
        assert!(kept, "the worktree a process works in was removed");
    }
}
