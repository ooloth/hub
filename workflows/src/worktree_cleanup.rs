//! Removing a worktree only when nothing in it would be lost.
//!
//! This is the only place shipped code removes a worktree
//! (`docs/invariants/a-worktree-is-kept-while-it-holds-work-or-a-session.md`).

use std::path::Path;
use std::process::Output;
use std::time::Duration;

use anyhow::{Context, Result};
use domain::{keep_or_remove, Check, KeepOrRemove, WorktreeEvidence};

use crate::clone_lock::{LockedClone, GIT_LOCAL_TIMEOUT, LOCK_WAIT};
use crate::deadline::Deadline;

/// How long listing the processes working in a worktree may take.
const PROCESS_LISTING_TIMEOUT: Duration = Duration::from_secs(10);

/// Removes `worktree` from `bare`'s clone unless something in it would be lost.
///
/// Returns what it decided. The command an investigation's window runs when its agent exits
/// calls this through `hub-tui`.
///
/// # Errors
/// Returns an error when the clone's lock cannot be taken, or git cannot remove a worktree it was
/// to remove.
pub async fn remove_worktree_if_unused(bare: &Path, worktree: &Path) -> Result<KeepOrRemove> {
    let deadline = Deadline::unbounded();
    let clone = LockedClone::acquire(bare, deadline.limit(LOCK_WAIT)).await?;
    remove_if_unused(&clone, worktree, &[], deadline).await
}

/// [`remove_worktree_if_unused`], with the clone's lock already held. Commits in `also_pushed`
/// count as pushed besides those a remote branch holds, such as a deleted branch's last head.
///
/// # Errors
/// Returns an error when git cannot remove a worktree it was to remove.
pub(crate) async fn remove_if_unused(
    clone: &LockedClone,
    worktree: &Path,
    also_pushed: &[String],
    deadline: Deadline,
) -> Result<KeepOrRemove> {
    let mut unpushed_args = vec!["rev-list", "HEAD", "--not", "--remotes"];
    unpushed_args.extend(also_pushed.iter().map(String::as_str));
    let evidence = WorktreeEvidence {
        uncommitted: prints_anything(
            clone
                .git_in(
                    worktree,
                    &["status", "--porcelain"],
                    deadline.limit(GIT_LOCAL_TIMEOUT),
                )
                .await,
        ),
        unpushed: prints_anything(
            clone
                .git_in(worktree, &unpushed_args, deadline.limit(GIT_LOCAL_TIMEOUT))
                .await,
        ),
        in_use: processes_inside(worktree).await,
    };
    let verdict = keep_or_remove(&evidence);
    if verdict == KeepOrRemove::Remove {
        let path = worktree.to_string_lossy();
        let out = clone
            .git(
                &["worktree", "remove", &path],
                deadline.limit(GIT_LOCAL_TIMEOUT),
            )
            .await
            .with_context(|| format!("git worktree remove failed for {path}"))?;
        if !out.status.success() {
            anyhow::bail!(
                "git worktree remove failed for {path}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    }
    Ok(verdict)
}

/// Removes an investigation worktree from `bare`, whatever it holds.
///
/// Only for a launch that created the worktree and then could not open the window that was to
/// remove it, since nothing could have written there; the invariant leaves this case out. A window
/// that opened removes its worktree through [`remove_worktree_if_unused`].
///
/// # Errors
/// Returns an error if git cannot remove it, with git's stderr.
pub async fn remove_investigation_worktree(
    bare: &Path,
    worktree: &Path,
    deadline: Deadline,
) -> Result<()> {
    let clone = LockedClone::acquire(bare, deadline.limit(LOCK_WAIT)).await?;
    let path = worktree.to_string_lossy();
    let out = clone
        .git(
            &["worktree", "remove", "--force", &path],
            deadline.limit(GIT_LOCAL_TIMEOUT),
        )
        .await
        .with_context(|| format!("git worktree remove failed for {path}"))?;
    if !out.status.success() {
        anyhow::bail!(
            "git worktree remove failed for {path}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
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
/// from `lsof` elsewhere.
async fn processes_inside(worktree: &Path) -> Check {
    let worktree = match worktree.canonicalize() {
        Ok(path) => path,
        Err(err) => return Check::CannotTell(format!("{}: {err}", worktree.display())),
    };
    let directories = if cfg!(target_os = "linux") {
        proc_working_directories()
    } else {
        lsof_working_directories().await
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

/// The working directory of every process `lsof` can see.
async fn lsof_working_directories() -> Result<Vec<String>> {
    let out = tokio::time::timeout(
        PROCESS_LISTING_TIMEOUT,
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
