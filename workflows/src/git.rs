//! Small git helpers with no knowledge of hub's domain concepts (investigations, projects).
//!
//! Git runs only through the clone lock's runner (`clone_lock/git_run.rs`). Where worktrees go
//! belongs in `fetch.rs`, and when they are removed in `worktree_cleanup.rs`.
use anyhow::{Context, Result};
use std::path::Path;

/// Reads the default branch name from a bare repo's HEAD file.
/// Returns `None` for detached HEAD or unreadable HEAD.
pub(crate) fn read_default_branch(bare: &Path) -> Option<String> {
    let head = std::fs::read_to_string(bare.join("HEAD")).ok()?;
    let branch = head.trim().strip_prefix("ref: refs/heads/")?;
    Some(branch.to_owned())
}

/// Runs `git worktree add <worktree> <branch>` in `clone`, where `branch` already
/// exists. If the add fails but the worktree directory now exists, treats it as
/// success — another process won the race. Otherwise surfaces the original git error.
pub(crate) async fn add_worktree_or_recover(
    clone: &crate::clone_lock::LockedClone,
    worktree: &Path,
    branch: &str,
    deadline: crate::deadline::Deadline,
) -> Result<()> {
    let worktree_str = worktree.to_string_lossy();
    let add = clone
        .git(
            &["worktree", "add", &worktree_str, branch],
            deadline.limit(crate::clone_lock::GIT_LOCAL_TIMEOUT),
        )
        .await
        .context("git worktree add invocation failed")?;
    if add.status.success() {
        return Ok(());
    }
    if worktree.is_dir() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&add.stderr);
    anyhow::bail!("git worktree add failed: {stderr}")
}

#[cfg(test)]
pub(crate) mod test_helpers {
    use std::path::{Path, PathBuf};
    use tokio::process::Command;

    pub(crate) async fn run_git(args: &[&str]) {
        succeeds(Command::new("git").args(args), args).await;
    }

    /// Runs git in `dir`, as `git -C <dir>` would.
    pub(crate) async fn run_git_in(dir: &Path, args: &[&str]) {
        succeeds(Command::new("git").current_dir(dir).args(args), args).await;
    }

    /// Runs `git` with an identity of its own, so a commit in any repository a test makes works
    /// on a machine with no git identity configured, such as a CI runner.
    async fn succeeds(git: &mut Command, args: &[&str]) {
        let out = git
            .env("GIT_AUTHOR_NAME", "hub test")
            .env("GIT_AUTHOR_EMAIL", "test@hub.invalid")
            .env("GIT_COMMITTER_NAME", "hub test")
            .env("GIT_COMMITTER_EMAIL", "test@hub.invalid")
            .output()
            .await
            .expect("git not found");
        assert!(
            out.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    pub(crate) async fn git_rev_parse(dir: &Path, refname: &str) -> String {
        let out = Command::new("git")
            .args(["-C", &dir.to_string_lossy(), "rev-parse", refname])
            .output()
            .await
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Creates an origin repo with one commit and a properly-configured bare clone
    /// that mirrors the production setup (refs/remotes/origin/* refspec).
    pub(crate) async fn setup_origin_and_bare(tmp: &Path) -> (PathBuf, PathBuf) {
        let origin = tmp.join("origin");
        let bare = tmp.join("bare");
        let origin_str = origin.to_string_lossy().into_owned();
        let bare_str = bare.to_string_lossy().into_owned();

        run_git(&["-c", "init.defaultBranch=main", "init", &origin_str]).await;
        run_git_in(&origin, &["config", "user.email", "t@t.com"]).await;
        run_git_in(&origin, &["config", "user.name", "Test"]).await;
        run_git_in(&origin, &["commit", "--allow-empty", "-m", "init"]).await;

        run_git(&["clone", "--bare", &origin_str, &bare_str]).await;
        run_git_in(
            &bare,
            &[
                "config",
                "remote.origin.fetch",
                "+refs/heads/*:refs/remotes/origin/*",
            ],
        )
        .await;
        run_git_in(&bare, &["fetch", "origin"]).await;

        (origin, bare)
    }

    /// Pushes an empty commit to origin and returns its SHA.
    pub(crate) async fn push_commit(origin: &Path, message: &str) -> String {
        run_git_in(origin, &["commit", "--allow-empty", "-m", message]).await;
        git_rev_parse(origin, "HEAD").await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_helpers::*;

    // ── read_default_branch ───────────────────────────────────────────────────

    #[test]
    fn read_default_branch_extracts_branch_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(read_default_branch(dir.path()).as_deref(), Some("main"));
    }

    #[test]
    fn read_default_branch_returns_none_for_detached_head() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("HEAD"), "abc1234567890abcdef\n").unwrap();
        assert!(read_default_branch(dir.path()).is_none());
    }

    // ── add_worktree_or_recover ───────────────────────────────────────────────

    #[tokio::test]
    async fn add_worktree_or_recover_succeeds_on_fresh_bare() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;

        run_git_in(&origin, &["checkout", "-b", "feat/x"]).await;
        let _ = push_commit(&origin, "x").await;
        run_git_in(&bare, &["fetch", "origin"]).await;
        run_git_in(&bare, &["branch", "pr-9", "refs/remotes/origin/feat/x"]).await;

        let worktree = bare.join("pr-9");
        add_worktree_or_recover(
            &crate::clone_lock::LockedClone::acquire(&bare, std::time::Duration::from_secs(5))
                .await
                .unwrap(),
            &worktree,
            "pr-9",
            crate::deadline::Deadline::unbounded(),
        )
        .await
        .unwrap();
        assert!(worktree.is_dir(), "worktree must be created");
    }

    #[tokio::test]
    async fn add_worktree_or_recover_returns_ok_when_directory_already_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let (_origin, bare) = setup_origin_and_bare(tmp.path()).await;

        let worktree = bare.join("pr-7");
        std::fs::create_dir(&worktree).unwrap();

        let result = add_worktree_or_recover(
            &crate::clone_lock::LockedClone::acquire(&bare, std::time::Duration::from_secs(5))
                .await
                .unwrap(),
            &worktree,
            "pr-7",
            crate::deadline::Deadline::unbounded(),
        )
        .await;
        assert!(result.is_ok(), "expected Ok, got {result:?}");
    }

    #[tokio::test]
    async fn add_worktree_or_recover_propagates_error_when_directory_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let (_origin, bare) = setup_origin_and_bare(tmp.path()).await;

        let worktree = bare.join("pr-nope");
        let result = add_worktree_or_recover(
            &crate::clone_lock::LockedClone::acquire(&bare, std::time::Duration::from_secs(5))
                .await
                .unwrap(),
            &worktree,
            "nonexistent-branch",
            crate::deadline::Deadline::unbounded(),
        )
        .await;
        assert!(result.is_err(), "expected Err, got {result:?}");
    }
}
