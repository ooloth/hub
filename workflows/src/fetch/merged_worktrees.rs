//! Removing each worktree whose pull request's branch is gone from origin, when nothing in it
//! would be lost (`crate::worktree_cleanup`).

use super::{pull_request_number, GIT_FETCH_TIMEOUT};
use crate::clone_lock::{LockedClone, GIT_LOCAL_TIMEOUT};
use crate::deadline::Deadline;
use crate::worktree_cleanup::{remove_when_clear, unpushed_commits, worktree_evidence};
use anyhow::{Context, Result};
use domain::{keep_or_remove, only_unpushed_keeps, Check, KeepOrRemove, WorktreeEvidence};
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

/// Fetches pull request `number`'s head, which GitHub keeps once its branch is gone, into a ref
/// of hub's own, `refs/hub/pull/<number>`, and returns that ref. The caller deletes it once it has
/// decided.
///
/// # Errors
/// Returns git's message, or why git could not run, when the fetch does not succeed within
/// `limit`, whatever the cause: origin may have no such pull request, or may not have answered.
async fn fetch_pull_request_head(
    clone: &LockedClone,
    number: u64,
    limit: std::time::Duration,
) -> Result<String> {
    let local = format!("refs/hub/pull/{number}");
    let refspec = format!("+refs/pull/{number}/head:{local}");
    let out = clone
        .git(&["fetch", "--no-prune", "origin", &refspec], limit)
        .await?;
    if !out.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(local)
}

/// Removes each worktree whose branch is gone from origin, when nothing in it would be lost.
/// `known_heads` are commits origin held before the fetch pruned its deleted branches, which
/// count as pushed.
///
/// `pull_heads` bounds every fetch of a pull request's head this call makes, together.
pub(super) async fn clean_merged_worktrees(
    clone: &LockedClone,
    known_heads: &[String],
    pull_heads: Deadline,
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
            let _ = remove_gone_worktree(
                clone,
                Path::new(&wt_path),
                &branch,
                known_heads,
                pull_heads,
                deadline,
            )
            .await?;
        }
    }

    Ok(())
}

/// Removes `worktree`, on `branch`, whose branch is gone from origin, when nothing in it would be
/// lost, and returns what it decided.
///
/// It looks at the worktree first. Only when commits no remote holds are the sole reason to keep
/// it, and `branch` is a pull request's, does it fetch that pull request's head within
/// `pull_heads`, and count its commits as pushed too, since a squash merge leaves them nowhere
/// else. A fetch that fails, or that `pull_heads` leaves no time for, keeps the worktree until a
/// later refresh can tell.
///
/// # Errors
/// Returns an error when git cannot be run to remove it.
async fn remove_gone_worktree(
    clone: &LockedClone,
    worktree: &Path,
    branch: &str,
    known_heads: &[String],
    pull_heads: Deadline,
    deadline: Deadline,
) -> Result<KeepOrRemove> {
    let evidence = worktree_evidence(clone, worktree, known_heads, deadline).await;
    let evidence = match (only_unpushed_keeps(&evidence), pull_request_number(branch)) {
        (true, Some(number)) => WorktreeEvidence {
            unpushed: unpushed_beyond_pull_head(
                clone,
                worktree,
                number,
                known_heads,
                pull_heads,
                deadline,
            )
            .await,
            ..evidence
        },
        _ => evidence,
    };
    remove_when_clear(clone, worktree, keep_or_remove(&evidence), deadline).await
}

/// Whether `worktree` holds a commit that no remote branch, `known_heads` nor pull request
/// `number`'s head holds, fetching that head within `pull_heads` and deleting it afterwards.
async fn unpushed_beyond_pull_head(
    clone: &LockedClone,
    worktree: &Path,
    number: u64,
    known_heads: &[String],
    pull_heads: Deadline,
    deadline: Deadline,
) -> Check {
    let limit = deadline.limit(pull_heads.limit(GIT_FETCH_TIMEOUT));
    let cannot_fetch = |why: String| {
        Check::CannotTell(format!(
            "could not fetch pull request #{number}'s head: {why}"
        ))
    };
    if limit.is_zero() {
        return cannot_fetch("the refresh's time for fetching pull request heads ran out".into());
    }
    let pull_head = match fetch_pull_request_head(clone, number, limit).await {
        Ok(pull_head) => pull_head,
        Err(err) => return cannot_fetch(format!("{err:#}")),
    };
    let also_pushed: Vec<String> = known_heads
        .iter()
        .cloned()
        .chain([pull_head.clone()])
        .collect();
    let unpushed = unpushed_commits(clone, worktree, &also_pushed, deadline).await;
    let _ = clone
        .git(
            &["update-ref", "-d", &pull_head],
            deadline.limit(GIT_LOCAL_TIMEOUT),
        )
        .await;
    unpushed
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
    use domain::WhyKept;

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

    /// A worktree of the clone that lives outside it, whose branch is gone, is kept, and the update
    /// goes on to remove a merged worktree listed after it.
    #[tokio::test]
    async fn a_worktree_outside_the_clone_is_kept_without_stopping_the_update() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let inside = pr_worktree_tracking(&origin, &bare, 41, "feat/moved").await;
        let merged = pr_worktree_tracking(&origin, &bare, 43, "feat/merged").await;
        // Named to come first however git orders its list: by path, or by the name it keeps the
        // worktree's record under, which a move leaves as `pr-41`.
        let outside = tmp.path().join("a-elsewhere");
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
        merge_on_origin(&origin, "feat/moved").await;
        merge_on_origin(&origin, "feat/merged").await;
        run_git(&["-C", &bare_str, "fetch", "--prune", "origin"]).await;
        let listed = listed_worktrees(&bare).await;
        let at = |wt: &Path| {
            let wt = wt.canonicalize().unwrap();
            listed
                .iter()
                .position(|path| Path::new(path).canonicalize().unwrap() == wt)
                .unwrap()
        };
        assert!(
            at(&outside) < at(&merged),
            "setup: git lists the outside worktree after the merged one: {listed:?}"
        );

        clean(&bare, &[]).await;

        assert!(
            outside.is_dir(),
            "the worktree outside the clone was removed"
        );
        assert!(
            !merged.is_dir(),
            "the update stopped at the worktree outside the clone"
        );
    }

    /// The paths of the clone's linked worktrees, in the order git lists them.
    async fn listed_worktrees(bare: &Path) -> Vec<String> {
        let out = tokio::process::Command::new("git")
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
        parse_worktree_list(&String::from_utf8_lossy(&out.stdout))
            .into_iter()
            .skip(1)
            .map(|(path, _)| path)
            .collect()
    }

    /// The `pr-42` worktree of a pull request whose branch an earlier fetch pruned before the
    /// refresh could note its head, so only GitHub's `refs/pull/42/head` still holds its commits.
    /// Returns the origin, the clone and the worktree.
    async fn pr_42_with_its_branch_pruned(tmp: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let (origin, bare) = setup_origin_and_bare(tmp).await;
        let wt = pr_worktree_tracking_feat_my_pr(&origin, &bare).await;
        merge_on_origin(&origin, "feat/my-pr").await;
        run_git(&["-C", &bare.to_string_lossy(), "fetch", "--prune", "origin"]).await;
        (origin, bare, wt)
    }

    /// Decides `wt`, on `pr-42`, whose branch is gone, as the refresh does.
    async fn decide(bare: &Path, wt: &Path, known_heads: &[String]) -> KeepOrRemove {
        decide_within(bare, wt, known_heads, Deadline::unbounded()).await
    }

    /// [`decide`], with `pull_heads` for fetching pull request heads.
    async fn decide_within(
        bare: &Path,
        wt: &Path,
        known_heads: &[String],
        pull_heads: Deadline,
    ) -> KeepOrRemove {
        let clone =
            crate::clone_lock::LockedClone::acquire(bare, std::time::Duration::from_secs(5))
                .await
                .unwrap();
        remove_gone_worktree(
            &clone,
            wt,
            "pr-42",
            known_heads,
            pull_heads,
            Deadline::unbounded(),
        )
        .await
        .unwrap()
    }

    /// Every ref under `refs/hub/` in the clone.
    async fn hub_refs(bare: &Path) -> String {
        let out = tokio::process::Command::new("git")
            .args(["-C", &bare.to_string_lossy(), "for-each-ref", "refs/hub/"])
            .output()
            .await
            .unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    async fn commit_in(wt: &Path, file: &str) {
        std::fs::write(wt.join(file), "a fix").unwrap();
        run_git_in(wt, &["add", file]).await;
        run_git_in(wt, &["commit", "-q", "-m", file]).await;
    }

    /// A commit made in a PR's worktree beyond the pull request's head is on no remote, so the
    /// worktree is kept for it, even though the pull request's head holds everything else.
    #[tokio::test]
    async fn a_commit_beyond_the_pull_requests_head_keeps_its_worktree_as_unpushed() {
        let tmp = tempfile::tempdir().unwrap();
        let (_origin, bare, wt) = pr_42_with_its_branch_pruned(tmp.path()).await;
        commit_in(&wt, "fix.txt").await;

        let decided = decide(&bare, &wt, &[]).await;

        assert_eq!(decided, KeepOrRemove::Keep(WhyKept::Unpushed));
        assert!(wt.join("fix.txt").is_file());
    }

    /// The head a branch held before the refresh pruned it counts as pushed on its own, so a
    /// merged PR's worktree is removed with no pull request ref on origin to fetch.
    #[tokio::test]
    async fn a_merged_worktree_is_removed_by_its_branchs_last_head_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare, wt, known_heads) = merged_pr_worktree_and_origin(tmp.path()).await;
        run_git_in(&origin, &["update-ref", "-d", "refs/pull/42/head"]).await;

        let decided = decide(&bare, &wt, &known_heads).await;

        assert_eq!(decided, KeepOrRemove::Remove);
        assert!(!wt.is_dir(), "the merged PR's worktree was kept");
    }

    /// The ref hub fetches a pull request's head into lasts one decision, whichever way it goes.
    #[rstest]
    #[case::removed(false)]
    #[case::kept(true)]
    #[tokio::test]
    async fn no_fetched_pull_request_head_outlives_its_decision(#[case] holds_a_fix: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let (_origin, bare, wt) = pr_42_with_its_branch_pruned(tmp.path()).await;
        if holds_a_fix {
            commit_in(&wt, "fix.txt").await;
        }

        let decided = decide(&bare, &wt, &[]).await;

        assert_eq!(decided == KeepOrRemove::Remove, !holds_a_fix, "{decided:?}");
        assert_eq!(hub_refs(&bare).await, "");
    }

    /// A pull request head that could not be fetched leaves its worktree kept because hub could
    /// not tell, naming the fetch, rather than claiming the worktree holds unpushed work.
    #[tokio::test]
    async fn a_pull_request_head_that_cannot_be_fetched_keeps_its_worktree_naming_the_fetch() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare, wt) = pr_42_with_its_branch_pruned(tmp.path()).await;
        run_git_in(&origin, &["update-ref", "-d", "refs/pull/42/head"]).await;

        let decided = decide(&bare, &wt, &[]).await;

        let KeepOrRemove::Keep(WhyKept::CannotTell(why)) = decided else {
            panic!("kept for the wrong reason, or removed: {decided:?}");
        };
        assert!(
            why.starts_with("could not fetch pull request #42's head: "),
            "{why}"
        );
        assert!(wt.is_dir());
    }

    /// Once the refresh's shared time for fetching pull request heads is spent, a worktree that
    /// needs one is kept until a later refresh, saying so.
    #[tokio::test]
    async fn a_spent_pull_head_budget_keeps_the_worktree_until_a_later_refresh() {
        let tmp = tempfile::tempdir().unwrap();
        let (_origin, bare, wt) = pr_42_with_its_branch_pruned(tmp.path()).await;

        let decided =
            decide_within(&bare, &wt, &[], Deadline::after(std::time::Duration::ZERO)).await;

        let KeepOrRemove::Keep(WhyKept::CannotTell(why)) = decided else {
            panic!("kept for the wrong reason, or removed: {decided:?}");
        };
        assert!(why.ends_with("ran out"), "{why}");
        assert_eq!(hub_refs(&bare).await, "");
    }

    /// A worktree another reason keeps, such as uncommitted work, costs the refresh no fetch of its
    /// pull request's head, which could not change the verdict.
    #[tokio::test]
    async fn a_worktree_kept_for_uncommitted_work_costs_no_fetch() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, bare, wt) = pr_42_with_its_branch_pruned(tmp.path()).await;
        let fetched = tmp.path().join("fetched");
        run_git_in(&bare, &["config", "protocol.ext.allow", "always"]).await;
        let remote = format!(
            "ext::sh -c touch% {fetched};% exec% git-upload-pack% {origin}",
            fetched = fetched.display(),
            origin = origin.display(),
        );
        run_git_in(&bare, &["remote", "set-url", "origin", &remote]).await;
        std::fs::write(wt.join("draft.txt"), "not committed").unwrap();

        let decided = decide(&bare, &wt, &[]).await;

        assert_eq!(decided, KeepOrRemove::Keep(WhyKept::Uncommitted));
        assert!(
            !fetched.exists(),
            "the refresh fetched the pull request's head"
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
            Deadline::unbounded(),
        )
        .await
        .unwrap();

        assert!(
            !wt.is_dir(),
            "pr worktree must be removed after head branch is deleted"
        );
    }

    /// A merged PR's worktree whose branch is gone, as the update finds it, and the head its branch
    /// held before the update pruned it.
    async fn merged_pr_worktree(tmp: &Path) -> (PathBuf, PathBuf, Vec<String>) {
        let (_origin, bare, wt, known_heads) = merged_pr_worktree_and_origin(tmp).await;
        (bare, wt, known_heads)
    }

    /// [`merged_pr_worktree`], with origin first.
    async fn merged_pr_worktree_and_origin(tmp: &Path) -> (PathBuf, PathBuf, PathBuf, Vec<String>) {
        let (origin, bare) = setup_origin_and_bare(tmp).await;
        let wt = pr_worktree_tracking_feat_my_pr(&origin, &bare).await;
        let known_heads = vec![git_rev_parse(&bare, "refs/remotes/origin/feat/my-pr").await];
        let origin_str = origin.to_string_lossy().into_owned();
        run_git(&["-C", &origin_str, "checkout", "main"]).await;
        run_git(&["-C", &origin_str, "branch", "-D", "feat/my-pr"]).await;
        run_git(&["-C", &bare.to_string_lossy(), "fetch", "--prune", "origin"]).await;
        (origin, bare, wt, known_heads)
    }

    async fn clean(bare: &Path, known_heads: &[String]) {
        let clone =
            crate::clone_lock::LockedClone::acquire(bare, std::time::Duration::from_secs(5))
                .await
                .unwrap();
        clean_merged_worktrees(
            &clone,
            known_heads,
            Deadline::unbounded(),
            Deadline::unbounded(),
        )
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
