//! Bare clones and the worktrees investigations run in.
//!
//! This covers each tracked repository's bare clone, its default-branch worktree, PR worktrees,
//! and detached investigation worktrees. Updating every clone is in [`clone_update`], and removing
//! the worktrees of merged pull requests in [`merged_worktrees`].
//!
//! A PR worktree is removed when its remote head branch is deleted, and an
//! investigation worktree by its window's command when the agent exits, each
//! only when nothing in it would be lost (`crate::worktree_cleanup`).
//! See `docs/architecture/worktrees.md`.

/// Updating every tracked repository's clone, one refresh at a time.
mod clone_update;
/// Removing the worktrees whose pull request's branch is gone, when nothing in them would be lost.
mod merged_worktrees;

pub use clone_update::{run, CloneUpdateFailure};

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

/// The local branch, and the worktree's directory, hub makes for pull request `number`.
fn pr_branch(number: u64) -> String {
    format!("pr-{number}")
}

/// The pull request number a branch [`pr_branch`] made was made for, and `None` for any other
/// branch.
fn pull_request_number(branch: &str) -> Option<u64> {
    let number = branch.strip_prefix("pr-")?.parse().ok()?;
    // `parse` also takes spellings `pr_branch` never writes, such as `pr-007` or `pr-+7`.
    (pr_branch(number) == branch).then_some(number)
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

// A refresh holds the clone's lock through its fetch and then through its fetches of pull request
// heads, which share one `GIT_FETCH_TIMEOUT` between them, so a launch waiting on it outlasts both.
// The 30 s is a margin for the local git commands around them, which keep their own limits, so a
// refresh of many worktrees can still hold the lock longer.
const _: () = assert!(LOCK_WAIT.as_secs() >= 2 * GIT_FETCH_TIMEOUT.as_secs() + 30);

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
    let branch = pr_branch(number);
    let worktree = bare.join(&branch);
    let clone = LockedClone::acquire(bare, deadline.limit(LOCK_WAIT)).await?;

    let worktree_exists = worktree.is_dir();

    // Update all remote tracking refs. Non-fatal on re-entry: a failed fetch, or one that
    // stalls until its limit, still leaves the existing worktree to be used.
    let fetch_all = fetch_origin_for_launch(&clone, limit, deadline).await;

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

/// Fetches the latest remote refs and moves the default-branch worktree to them, then creates a
/// fresh detached-HEAD investigation worktree at the same commit.
///
/// Returns the worktree path under `bare`. The caller removes it: the investigation's window once
/// its agent exits, or the launch when that window failed to open, each unless something in it
/// would be lost (`docs/invariants/a-worktree-is-kept-while-it-holds-work-or-a-session.md`).
///
/// Every investigation that runs in a repository uses this at launch, because the agent
/// needs a stable, isolated worktree starting from the latest trunk state. Prefer this over
/// opening the default-branch worktree directly — that worktree is reset
/// unconditionally by every clone update and launch, so it is not safe for any agent that runs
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

    let fetch = fetch_origin_for_launch(&clone, GIT_FETCH_TIMEOUT, deadline)
        .await
        .context("git fetch origin failed")?;
    if !fetch.status.success() {
        let stderr = String::from_utf8_lossy(&fetch.stderr);
        anyhow::bail!("git fetch origin failed: {stderr}");
    }

    // The new worktree starts at the clone's local default branch, which a fetch does not move.
    ensure_default_branch_worktree(&clone, deadline).await?;

    create_investigation_worktree(&clone, deadline).await
}

/// Fetches every branch of origin for a launch, each attempt within `limit` and `deadline`.
///
/// A launch leaves deleted branches' refs in place, so the refresh can note where they pointed
/// before it prunes them, and a merged pull request's commits still count as pushed. A stale ref
/// can block a new one, though: once origin replaces a deleted `foo` with `foo/bar`, git cannot
/// write `origin/foo/bar` beside the stale `origin/foo`, and says it was "unable to update local
/// ref". Only then is the fetch run again with pruning, so the launch goes ahead, at the cost of
/// the refresh not seeing the deleted branches' heads.
///
/// # Errors
/// Returns an error when git cannot start or outlives its limit.
async fn fetch_origin_for_launch(
    clone: &LockedClone,
    limit: std::time::Duration,
    deadline: Deadline,
) -> Result<std::process::Output> {
    let out = clone
        .git(&["fetch", "--no-prune", "origin"], deadline.limit(limit))
        .await?;
    if out.status.success()
        || !String::from_utf8_lossy(&out.stderr).contains("unable to update local ref")
    {
        return Ok(out);
    }
    clone
        .git(&["fetch", "--prune", "origin"], deadline.limit(limit))
        .await
}

/// Creates the default-branch worktree if absent, then resets it to `origin/<branch>`, which moves
/// the clone's local default branch too. Its callers already hold the clone's lock.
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

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::clone_update::fetch_project;
    use super::test_helpers::{merge_on_origin, pr_worktree_tracking_feat_my_pr};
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

    #[rstest]
    #[case::one(1)]
    #[case::typical(42)]
    #[case::past_u32(u64::from(u32::MAX) + 1)]
    #[case::largest(u64::MAX)]
    fn a_pr_branch_names_its_pull_request(#[case] number: u64) {
        assert_eq!(pull_request_number(&pr_branch(number)), Some(number));
    }

    #[rstest]
    #[case::not_hubs("feat/my-pr")]
    #[case::no_number("pr-")]
    #[case::leading_zero("pr-007")]
    #[case::signed("pr-+7")]
    #[case::suffixed("pr-7-fix")]
    fn a_branch_hub_did_not_name_for_a_pull_request_has_no_number(#[case] branch: &str) {
        assert_eq!(pull_request_number(branch), None);
    }

    /// A launch's fetch still succeeds after origin replaced a deleted branch `foo` with `foo/bar`,
    /// whose ref cannot be written beside the clone's stale `origin/foo` until that is pruned.
    #[rstest]
    #[case::investigation(true)]
    #[case::pull_request(false)]
    #[tokio::test]
    async fn a_launch_fetch_succeeds_after_a_branch_name_clash(#[case] investigation: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;
        run_git_in(&origin, &["branch", "foo"]).await;
        run_git_in(&bare, &["fetch", "origin"]).await;
        run_git_in(&origin, &["branch", "-D", "foo"]).await;
        run_git_in(&origin, &["branch", "foo/bar"]).await;
        run_git_in(&origin, &["update-ref", "refs/pull/7/head", "HEAD"]).await;

        let made = if investigation {
            fetch_and_create_investigation_worktree(&bare, Deadline::unbounded()).await
        } else {
            ensure_pr_worktree(&bare, 7, "main", Deadline::unbounded()).await
        };

        assert!(made.is_ok(), "{:#}", made.unwrap_err());
        assert_eq!(
            git_rev_parse(&bare, "refs/remotes/origin/foo/bar").await,
            git_rev_parse(&origin, "HEAD").await
        );
    }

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
    async fn an_investigation_and_the_checkout_start_at_a_commit_that_just_landed() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let repo: RepoSlug = "o/bare".parse().unwrap();
        fetch_project("bare", &repo, tmp.path(), Deadline::unbounded())
            .await
            .unwrap();
        let landed = push_commit(&origin, "landed after the last clone update").await;

        let worktree = fetch_and_create_investigation_worktree(&bare, Deadline::unbounded())
            .await
            .unwrap();

        assert_eq!(git_rev_parse(&worktree, "HEAD").await, landed);
        assert_eq!(git_rev_parse(&bare.join("main"), "HEAD").await, landed);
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
}

/// Fixtures the tests of this module and its submodules share.
#[cfg(test)]
mod test_helpers {
    use std::path::{Path, PathBuf};

    use crate::git::test_helpers::run_git;

    /// Creates `feat/my-pr` on origin and, in the bare clone, the `pr-42` worktree
    /// tracking it, as a PR investigation sets one up. Returns the worktree's path.
    pub(super) async fn pr_worktree_tracking_feat_my_pr(origin: &Path, bare: &Path) -> PathBuf {
        pr_worktree_tracking(origin, bare, 42, "feat/my-pr").await
    }

    /// Creates `branch` on origin with one commit and the pull request ref GitHub keeps for
    /// `number`, and in the bare clone the `pr-<number>` worktree tracking it. Returns its path.
    pub(super) async fn pr_worktree_tracking(
        origin: &Path,
        bare: &Path,
        number: u64,
        branch: &str,
    ) -> PathBuf {
        let origin_str = origin.to_string_lossy().into_owned();
        let bare_str = bare.to_string_lossy().into_owned();
        let local = super::pr_branch(number);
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
    pub(super) async fn merge_on_origin(origin: &Path, branch: &str) {
        let origin_str = origin.to_string_lossy().into_owned();
        run_git(&["-C", &origin_str, "checkout", "-q", "main"]).await;
        run_git(&["-C", &origin_str, "branch", "-q", "-D", branch]).await;
    }
}
