//! Removing each worktree whose pull request's branch is gone from origin, when nothing in it
//! would be lost (`crate::worktree_cleanup`).

use super::GIT_FETCH_TIMEOUT;
use crate::clone_lock::{LockedClone, GIT_LOCAL_TIMEOUT};
use crate::deadline::Deadline;
use anyhow::{Context, Result};
use std::path::Path;

/// The commit each `origin/*` branch points at, as the clone has it now.
pub(super) async fn remote_heads(clone: &LockedClone, deadline: Deadline) -> Result<Vec<String>> {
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
pub(super) async fn clean_merged_worktrees(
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
    use std::path::PathBuf;

    use rstest::rstest;

    use super::super::test_helpers::{
        merge_on_origin, pr_worktree_tracking, pr_worktree_tracking_feat_my_pr,
    };
    use super::*;
    use crate::git::test_helpers::{git_rev_parse, run_git, run_git_in, setup_origin_and_bare};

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
