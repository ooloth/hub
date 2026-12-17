//! Bare clones and the worktrees investigations run in.
//!
//! This covers fetching each tracked repository, its default-branch worktree,
//! PR worktrees, and detached investigation worktrees.
//!
//! A PR worktree is removed when its remote head branch is deleted. An
//! investigation worktree is removed by its window's command when the agent
//! exits and it holds no uncommitted or unpushed work, or by
//! `remove_investigation_worktree` when the window never opened.
//! See `docs/architecture/worktrees.md`.

use anyhow::{Context, Result};
use domain::RepoSlug;
use std::{path::Path, path::PathBuf};
use tokio::process::Command;

use crate::clone_lock::{CloneLock, LOCK_WAIT};
use crate::git::{add_worktree_or_recover, read_default_branch};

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
/// fetching, removes any linked worktrees whose remote tracking ref is gone
/// (indicating a merged or closed PR branch).
///
/// # Errors
/// Returns an error if any git operation fails.
pub async fn run(projects: &[(String, RepoSlug)]) -> Result<()> {
    let dir = repos_dir();
    tokio::fs::create_dir_all(&dir)
        .await
        .context("failed to create ~/.hub/repos")?;

    for (name, repo) in projects {
        fetch_project(name, repo, &dir).await?;
    }

    Ok(())
}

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

async fn fetch_project(name: &str, repo: &RepoSlug, repos_dir: &Path) -> Result<()> {
    let dir = bare_clone_path(repos_dir, repo);
    let dir_str = dir.to_string_lossy().into_owned();
    let _lock = CloneLock::acquire(&dir, LOCK_WAIT).await?;

    if dir.exists() {
        let out = output_within(
            Command::new("git").args(["-C", &dir_str, "fetch", "--prune", "origin"]),
            GIT_FETCH_TIMEOUT,
        )
        .await
        .with_context(|| format!("git fetch failed for {name}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            anyhow::bail!("git fetch failed for {name}: {stderr}");
        }
        clean_merged_worktrees(&dir_str).await?;
    } else {
        let ssh_url = format!("git@github.com:{repo}.git");
        let out = output_within(
            Command::new("git").args(["clone", "--bare", &ssh_url, &dir_str]),
            GIT_CLONE_TIMEOUT,
        )
        .await
        .with_context(|| format!("git clone failed for {name}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            anyhow::bail!("git clone failed for {name}: {stderr}");
        }
        // Reconfigure the refspec so subsequent fetches go into refs/remotes/origin/*
        // rather than refs/heads/*. This avoids git refusing to update a branch that
        // is checked out in the default-branch worktree.
        let cfg = Command::new("git")
            .args([
                "-C",
                &dir_str,
                "config",
                "remote.origin.fetch",
                "+refs/heads/*:refs/remotes/origin/*",
            ])
            .output()
            .await
            .with_context(|| format!("git config refspec failed for {name}"))?;
        if !cfg.status.success() {
            let stderr = String::from_utf8_lossy(&cfg.stderr);
            anyhow::bail!("git config refspec failed for {name}: {stderr}");
        }
        // Populate refs/remotes/origin/* with the new refspec.
        let fetch = output_within(
            Command::new("git").args(["-C", &dir_str, "fetch", "origin"]),
            GIT_FETCH_TIMEOUT,
        )
        .await
        .with_context(|| format!("initial git fetch failed for {name}"))?;
        if !fetch.status.success() {
            let stderr = String::from_utf8_lossy(&fetch.stderr);
            anyhow::bail!("initial git fetch failed for {name}: {stderr}");
        }
    }
    ensure_default_branch_worktree(&dir).await?;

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
/// # Errors
/// Returns an error if a git operation fails.
pub async fn ensure_pr_worktree(bare: &Path, number: u64, head_branch: &str) -> Result<PathBuf> {
    ensure_pr_worktree_within(bare, number, head_branch, GIT_FETCH_TIMEOUT).await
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

/// [`ensure_pr_worktree`], with each `git fetch` given `limit` to finish.
async fn ensure_pr_worktree_within(
    bare: &Path,
    number: u64,
    head_branch: &str,
    limit: std::time::Duration,
) -> Result<PathBuf> {
    let bare_str = bare.to_string_lossy().into_owned();
    let branch = format!("pr-{number}");
    let worktree = bare.join(&branch);
    let _lock = CloneLock::acquire(bare, LOCK_WAIT).await?;

    let worktree_exists = worktree.is_dir();

    // Update all remote tracking refs. Non-fatal on re-entry: a failed fetch, or one that
    // stalls for up to `GIT_FETCH_TIMEOUT`, still leaves the existing worktree to be used.
    let fetch_all = output_within(
        Command::new("git").args(["-C", &bare_str, "fetch", "origin"]),
        limit,
    )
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

    let fetch = output_within(
        Command::new("git").args([
            "-C",
            &bare_str,
            "fetch",
            "origin",
            &format!("pull/{number}/head:{branch}"),
        ]),
        limit,
    )
    .await
    .context("git fetch PR ref failed")?;
    if !fetch.status.success() {
        let stderr = String::from_utf8_lossy(&fetch.stderr);
        anyhow::bail!("git fetch PR ref failed for #{number}: {stderr}");
    }

    add_worktree_or_recover(&bare_str, &worktree, &branch)
        .await
        .with_context(|| format!("git worktree add failed for PR #{number}"))?;

    // Set upstream so `git push` targets the real PR branch, not origin/pr-<number>.
    let upstream = format!("origin/{head_branch}");
    let _ = Command::new("git")
        .args([
            "-C",
            &bare_str,
            "branch",
            "--set-upstream-to",
            &upstream,
            &branch,
        ])
        .output()
        .await;

    Ok(worktree)
}

/// Runs `command` to the end, or stops it and fails once `limit` has passed. The TUI's blocking
/// twin is `output_within` in `ui/tui/src/terminal/process.rs`.
///
/// git runs in a process group of its own, so stopping it also stops what it started, such as
/// `ssh`, which would otherwise run on after the launch had failed.
async fn output_within(
    command: &mut Command,
    limit: std::time::Duration,
) -> Result<std::process::Output> {
    let child = command
        .process_group(0)
        .kill_on_drop(true)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("failed to run git")?;
    let group = child.id();
    match tokio::time::timeout(limit, child.wait_with_output()).await {
        Ok(out) => out.context("failed to run git"),
        Err(_) => {
            if let Some(group) = group {
                stop_group(group).await;
            }
            anyhow::bail!("git timed out after {}s", limit.as_secs_f32())
        }
    }
}

/// Sends SIGKILL to every process in group `group`. A group that has already exited leaves
/// nothing to stop, so a failure is not reported.
async fn stop_group(group: u32) {
    let _ = Command::new("kill")
        .args(["-KILL", "--", &format!("-{group}")])
        .stderr(std::process::Stdio::null())
        .status()
        .await;
}

/// Fetches the latest remote refs, then creates a fresh detached-HEAD investigation worktree.
///
/// Returns the worktree path under `bare`. The caller removes it: the investigation's window once
/// its agent exits, unless it holds work that is not pushed
/// (`docs/invariants/an-investigation-worktree-is-kept-while-it-holds-unpushed-work.md`), or
/// [`remove_investigation_worktree`] when that window never opened.
///
/// Every investigation that runs in a repository uses this at launch, because the agent
/// needs a stable, isolated worktree starting from the latest trunk state. Prefer this over
/// opening the default-branch worktree directly — that worktree is reset
/// unconditionally by every TUI refresh, so it is not safe for any agent that runs
/// longer than the refresh interval.
///
/// # Errors
/// Returns an error if a git or filesystem operation fails.
pub async fn fetch_and_create_investigation_worktree(bare: &Path) -> Result<PathBuf> {
    let bare_str = bare.to_string_lossy().into_owned();
    let _lock = CloneLock::acquire(bare, LOCK_WAIT).await?;

    let fetch = output_within(
        Command::new("git").args(["-C", &bare_str, "fetch", "origin"]),
        GIT_FETCH_TIMEOUT,
    )
    .await
    .context("git fetch origin failed")?;
    if !fetch.status.success() {
        let stderr = String::from_utf8_lossy(&fetch.stderr);
        anyhow::bail!("git fetch origin failed: {stderr}");
    }

    create_investigation_worktree(bare).await
}

/// Creates the default-branch worktree if absent, then resets it to `origin/<branch>`. Only
/// [`fetch_project`] calls it, under the clone's lock it already holds.
///
/// # Errors
/// Returns an error if a git or filesystem operation fails.
async fn ensure_default_branch_worktree(bare: &Path) -> Result<()> {
    let bare_str = bare.to_string_lossy().into_owned();
    let branch = read_default_branch(bare)
        .ok_or_else(|| anyhow::anyhow!("could not detect default branch in {bare_str}"))?;
    let worktree = bare.join(&branch);
    let worktree_str = worktree.to_string_lossy().into_owned();

    if !worktree.is_dir() {
        let add = Command::new("git")
            .args(["-C", &bare_str, "worktree", "add", &worktree_str, &branch])
            .output()
            .await
            .with_context(|| format!("git worktree add failed for {branch}"))?;
        if !add.status.success() {
            let stderr = String::from_utf8_lossy(&add.stderr);
            anyhow::bail!("git worktree add failed for {branch}: {stderr}");
        }
    }

    let reset = Command::new("git")
        .args([
            "-C",
            &worktree_str,
            "reset",
            "--hard",
            &format!("origin/{branch}"),
        ])
        .output()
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

    let clean = Command::new("git")
        .args(["-C", &worktree_str, "clean", "-fd"])
        .output()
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
async fn create_investigation_worktree(bare: &Path) -> Result<PathBuf> {
    let bare_str = bare.to_string_lossy().into_owned();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let worktree = bare.join(format!("investigation-{ts}"));
    let worktree_str = worktree.to_string_lossy().into_owned();

    let add = Command::new("git")
        .args([
            "-C",
            &bare_str,
            "worktree",
            "add",
            "--detach",
            &worktree_str,
        ])
        .output()
        .await
        .context("git worktree add failed for investigation")?;
    if !add.status.success() {
        let stderr = String::from_utf8_lossy(&add.stderr);
        anyhow::bail!("git worktree add --detach failed: {stderr}");
    }

    Ok(worktree)
}

/// Removes an investigation worktree from `bare`, whatever it holds.
///
/// Only for a launch that created the worktree and then could not open the window that was to
/// remove it, since nothing could have been written there. A window that opened removes its
/// worktree only when it holds no unpushed work.
///
/// # Errors
/// Returns an error if git cannot remove it, with git's stderr.
pub async fn remove_investigation_worktree(bare: &Path, worktree: &Path) -> Result<()> {
    let _lock = CloneLock::acquire(bare, LOCK_WAIT).await?;
    let out = Command::new("git")
        .arg("-C")
        .arg(bare)
        .args(["worktree", "remove", "--force"])
        .arg(worktree)
        .output()
        .await
        .with_context(|| format!("git worktree remove failed for {}", worktree.display()))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!(
            "git worktree remove failed for {}: {}",
            worktree.display(),
            stderr.trim()
        );
    }
    Ok(())
}

async fn clean_merged_worktrees(bare_dir: &str) -> Result<()> {
    let out = Command::new("git")
        .args(["-C", bare_dir, "worktree", "list", "--porcelain"])
        .output()
        .await
        .context("git worktree list failed")?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let worktrees = parse_worktree_list(&stdout);

    for (wt_path, branch) in worktrees.into_iter().skip(1) {
        let Some(branch) = branch else { continue };

        // Skip branches that were never pushed: no upstream means the missing
        // remote tracking ref is expected, not a signal that the branch was merged.
        let has_upstream = Command::new("git")
            .args(["-C", bare_dir, "config", &format!("branch.{branch}.remote")])
            .output()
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
        let merge_out = Command::new("git")
            .args(["-C", bare_dir, "config", &format!("branch.{branch}.merge")])
            .output()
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
        let ref_gone = !Command::new("git")
            .args(["-C", bare_dir, "rev-parse", "--verify", &remote_ref])
            .output()
            .await
            .context("git rev-parse failed")?
            .status
            .success();

        if ref_gone {
            let _ = Command::new("git")
                .args(["-C", bare_dir, "worktree", "remove", "--force", &wt_path])
                .output()
                .await
                .context("git worktree remove failed")?;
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

    /// Every git command hub bounds reads the same way when it runs out of time, a clone as much
    /// as a fetch, and the caller's context names which one it was.
    #[tokio::test]
    async fn a_git_command_past_its_limit_says_git_timed_out() {
        let err = output_within(
            Command::new("sleep").arg("5"),
            std::time::Duration::from_millis(100),
        )
        .await
        .unwrap_err();
        assert_eq!(err.to_string(), "git timed out after 0.1s");
    }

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
        let result =
            ensure_pr_worktree_within(&bare, 7, "feature", std::time::Duration::from_millis(300))
                .await;

        let message = format!("{:#}", result.unwrap_err());
        assert!(message.contains("timed out"), "{message}");
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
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

        let result =
            ensure_pr_worktree_within(&bare, 7, "feature", std::time::Duration::from_millis(500))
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
        let result =
            ensure_pr_worktree_within(&bare, 7, "main", std::time::Duration::from_secs(2)).await;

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
                tokio::spawn(async move { ensure_pr_worktree(&bare, pr, "main").await })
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
            ensure_pr_worktree(&bare, 7, "feature").await.unwrap_err()
        );
        assert!(message.contains("no-such-origin"), "{message}");
    }

    /// A launch that could not open its window removes the worktree it made, so neither the
    /// directory nor git's record of it is left behind.
    #[tokio::test]
    async fn an_investigation_worktree_is_removed_with_its_record() {
        let tmp = tempfile::tempdir().unwrap();
        let (_origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let worktree = create_investigation_worktree(&bare).await.unwrap();

        remove_investigation_worktree(&bare, &worktree)
            .await
            .unwrap();

        assert!(!worktree.exists(), "{} is still there", worktree.display());
        let list = Command::new("git")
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

        let _ = ensure_pr_worktree(&bare, 42, "feat/test").await.unwrap();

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
        let origin_str = origin.to_string_lossy().into_owned();
        let bare_str = bare.to_string_lossy().into_owned();
        run_git(&["-C", &origin_str, "checkout", "-b", "feat/my-pr"]).await;
        run_git(&["-C", &origin_str, "commit", "--allow-empty", "-m", "pr"]).await;
        run_git(&["-C", &bare_str, "fetch", "origin"]).await;
        run_git(&[
            "-C",
            &bare_str,
            "branch",
            "pr-42",
            "refs/remotes/origin/feat/my-pr",
        ])
        .await;
        let wt = bare.join("pr-42");
        run_git(&[
            "-C",
            &bare_str,
            "worktree",
            "add",
            &wt.to_string_lossy(),
            "pr-42",
        ])
        .await;
        run_git(&[
            "-C",
            &bare_str,
            "branch",
            "--set-upstream-to",
            "origin/feat/my-pr",
            "pr-42",
        ])
        .await;
        wt
    }

    #[tokio::test]
    async fn clean_merged_worktrees_preserves_pr_worktree_while_head_branch_alive() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let wt = pr_worktree_tracking_feat_my_pr(&origin, &bare).await;

        clean_merged_worktrees(&bare.to_string_lossy())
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

        // Merge the PR: delete the head branch on origin and fetch --prune.
        run_git(&["-C", &origin_str, "checkout", "main"]).await;
        run_git(&["-C", &origin_str, "branch", "-D", "feat/my-pr"]).await;
        run_git(&["-C", &bare_str, "fetch", "--prune", "origin"]).await;

        clean_merged_worktrees(&bare_str).await.unwrap();

        assert!(
            !wt.is_dir(),
            "pr worktree must be removed after head branch is deleted"
        );
    }
}
