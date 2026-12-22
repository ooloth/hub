//! Removing a worktree only when nothing in it would be lost.
//!
//! This is the only place shipped code removes a worktree
//! (`docs/invariants/a-worktree-is-kept-while-it-holds-work-or-a-session.md`).

use std::path::Path;
use std::process::Output;
use std::time::Duration;

use anyhow::{Context, Result};
use domain::{keep_or_remove, Check, KeepOrRemove, WhyKept, WorktreeEvidence};

use crate::clone_lock::{LockedClone, GIT_LOCAL_TIMEOUT, LOCK_WAIT};
use crate::deadline::Deadline;

/// How long listing the processes working in a worktree may take.
const PROCESS_LISTING_TIMEOUT: Duration = Duration::from_secs(10);

/// Removes `worktree` from `bare`'s clone unless something in it would be lost.
///
/// Returns what it decided. The command an investigation's window runs when its agent exits
/// calls this through `hub-tui`, and so does a launch whose window failed to open.
///
/// # Errors
/// Returns an error when the clone's lock cannot be taken by `deadline`, or git cannot be run to
/// remove the worktree.
pub async fn remove_worktree_if_unused(
    bare: &Path,
    worktree: &Path,
    deadline: Deadline,
) -> Result<KeepOrRemove> {
    let clone = LockedClone::acquire(bare, deadline.limit(LOCK_WAIT)).await?;
    let evidence = worktree_evidence(&clone, worktree, &[], deadline).await;
    remove_when_clear(&clone, worktree, keep_or_remove(&evidence), deadline).await
}

/// What `worktree` holds, read from the worktree alone, with no network: changes git has not
/// committed, commits no remote holds and processes working in it. Commits in `also_pushed`
/// count as pushed besides those a remote branch holds, such as a deleted branch's last head.
pub(crate) async fn worktree_evidence(
    clone: &LockedClone,
    worktree: &Path,
    also_pushed: &[String],
    deadline: Deadline,
) -> WorktreeEvidence {
    WorktreeEvidence {
        // Without `--no-optional-locks`, `status` refreshes a stale index and takes the index's
        // lock to write it, which can fail a session committing in the worktree at that moment.
        uncommitted: prints_anything(
            clone
                .git_in(
                    worktree,
                    &["--no-optional-locks", "status", "--porcelain"],
                    deadline.limit(GIT_LOCAL_TIMEOUT),
                )
                .await,
        ),
        unpushed: unpushed_commits(clone, worktree, also_pushed, deadline).await,
        in_use: processes_inside(worktree, deadline).await,
    }
}

/// Whether `worktree` holds a commit that neither a remote branch nor `also_pushed` holds.
pub(crate) async fn unpushed_commits(
    clone: &LockedClone,
    worktree: &Path,
    also_pushed: &[String],
    deadline: Deadline,
) -> Check {
    let mut args = vec!["rev-list", "HEAD", "--not", "--remotes"];
    args.extend(also_pushed.iter().map(String::as_str));
    prints_anything(
        clone
            .git_in(worktree, &args, deadline.limit(GIT_LOCAL_TIMEOUT))
            .await,
    )
}

/// Removes `worktree` when `verdict` says to, and returns the verdict that stands. A worktree git
/// refuses to remove, such as a locked one or one with submodules, is kept with git's reason.
///
/// # Errors
/// Returns an error when git cannot be run to remove it.
pub(crate) async fn remove_when_clear(
    clone: &LockedClone,
    worktree: &Path,
    verdict: KeepOrRemove,
    deadline: Deadline,
) -> Result<KeepOrRemove> {
    if verdict != KeepOrRemove::Remove {
        return Ok(verdict);
    }
    let path = worktree.to_string_lossy();
    let out = clone
        .git(
            &["worktree", "remove", &path],
            deadline.limit(GIT_LOCAL_TIMEOUT),
        )
        .await
        .with_context(|| format!("git worktree remove failed for {path}"))?;
    if !out.status.success() {
        return Ok(KeepOrRemove::Keep(WhyKept::GitRefused(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        )));
    }
    Ok(KeepOrRemove::Remove)
}

/// What a check that lists what it found says: nothing printed is clear, anything printed is
/// found, and a command that did not succeed cannot tell.
fn prints_anything(out: Result<Output>) -> Check {
    match out {
        Ok(out) if out.status.success() && out.stdout.trim_ascii().is_empty() => Check::Clear,
        Ok(out) if out.status.success() => Check::Found,
        Ok(out) => Check::CannotTell(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        Err(err) => Check::CannotTell(format!("{err:#}")),
    }
}

/// Whether a process has its working directory inside `worktree`: read from `/proc` on Linux and
/// from `lsof` elsewhere, which may take until `deadline`.
async fn processes_inside(worktree: &Path, deadline: Deadline) -> Check {
    let worktree = match worktree.canonicalize() {
        Ok(path) => path,
        Err(err) => return Check::CannotTell(format!("{}: {err}", worktree.display())),
    };
    let directories = if cfg!(target_os = "linux") {
        proc_working_directories()
    } else {
        lsof_working_directories(deadline.limit(PROCESS_LISTING_TIMEOUT)).await
    };
    match directories {
        Ok(directories)
            if directories
                .iter()
                .any(|dir| Path::new(dir).starts_with(&worktree)) =>
        {
            Check::Found
        }
        Ok(_) => Check::Clear,
        Err(err) => Check::CannotTell(format!("{err:#}")),
    }
}

/// The working directory of every process `lsof` can see, listed within `limit`.
async fn lsof_working_directories(limit: Duration) -> Result<Vec<String>> {
    let out = tokio::time::timeout(
        limit,
        tokio::process::Command::new("lsof")
            .args(["-a", "-d", "cwd", "-F", "n"])
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("lsof timed out")?
    .context("failed to run lsof")?;
    // lsof exits 1 when some process could not be read, and still lists the rest.
    if out.stdout.is_empty() {
        anyhow::bail!(
            "lsof listed nothing: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.strip_prefix('n'))
        .map(str::to_string)
        .collect())
}

/// The working directory of every process `/proc` lets this user read.
fn proc_working_directories() -> Result<Vec<String>> {
    let entries = std::fs::read_dir("/proc").context("failed to read /proc")?;
    Ok(entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .bytes()
                .all(|b| b.is_ascii_digit())
        })
        .filter_map(|entry| std::fs::read_link(entry.path().join("cwd")).ok())
        .map(|path| path.to_string_lossy().into_owned())
        .collect())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::git::test_helpers::{run_git_in, setup_origin_and_bare};

    /// A worktree of `bare` holding one committed file, `notes.md`.
    async fn worktree_with_a_tracked_file(bare: &Path) -> std::path::PathBuf {
        let worktree = bare.join("investigation-1");
        run_git_in(
            bare,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                &worktree.to_string_lossy(),
            ],
        )
        .await;
        std::fs::write(worktree.join("notes.md"), "notes").unwrap();
        run_git_in(&worktree, &["add", "notes.md"]).await;
        run_git_in(
            &worktree,
            &[
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=T",
                "commit",
                "-q",
                "-m",
                "notes",
            ],
        )
        .await;
        worktree
    }

    /// Checking a worktree leaves its index as it found it, so a session committing there never
    /// meets the lock a refresh of the index would take.
    #[tokio::test]
    async fn checking_a_worktree_leaves_a_stale_index_unrefreshed() {
        let tmp = tempfile::tempdir().unwrap();
        let (_origin, bare) = setup_origin_and_bare(tmp.path()).await;
        let worktree = worktree_with_a_tracked_file(&bare).await;
        let index = bare.join("worktrees").join("investigation-1").join("index");
        assert!(index.is_file(), "setup: no index at {}", index.display());
        let file = std::fs::File::options()
            .write(true)
            .open(worktree.join("notes.md"))
            .unwrap();
        file.set_modified(std::time::SystemTime::now() + Duration::from_secs(3600))
            .unwrap();
        let before = std::fs::read(&index).unwrap();

        let clone = LockedClone::acquire(&bare, Duration::from_secs(5))
            .await
            .unwrap();
        let evidence = worktree_evidence(&clone, &worktree, &[], Deadline::unbounded()).await;

        assert_eq!(evidence.uncommitted, Check::Clear);
        assert!(
            std::fs::read(&index).unwrap() == before,
            "checking the worktree rewrote its index"
        );
    }

    /// Listing the processes in a worktree stops at the caller's deadline rather than taking the
    /// listing's own limit.
    #[cfg(not(target_os = "linux"))]
    #[tokio::test]
    async fn listing_processes_stops_at_the_deadline() {
        let tmp = tempfile::tempdir().unwrap();

        let in_use = processes_inside(tmp.path(), Deadline::after(Duration::ZERO)).await;

        let Check::CannotTell(why) = in_use else {
            panic!("the listing ran past its deadline: {in_use:?}");
        };
        assert!(why.contains("lsof timed out"), "{why}");
    }
}
