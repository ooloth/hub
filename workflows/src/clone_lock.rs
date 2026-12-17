//! One git operation at a time on a bare clone, for the refresh and the launches of every hub
//! process.
//!
//! Two `git fetch` runs in one clone fail with `cannot lock ref … is at X but expected Y` once the
//! remote's refs have moved, and a launch whose fetch fails that way cannot make its PR worktree.
//! The TUI's refresh and every launch take this lock first, so they run one after another, and
//! git reaches a clone only through the [`LockedClone`] the lock returns.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, Instant};

use crate::deadline::Deadline;

/// The one way hub runs git, which only a [`LockedClone`] reaches.
mod git_run;

pub(crate) use git_run::GIT_LOCAL_TIMEOUT;

/// How often a waiting operation tries the lock again.
const RETRY: Duration = Duration::from_millis(100);

/// How long a git operation waits for another to finish with the same clone. Two fetches of
/// `GIT_FETCH_TIMEOUT` each, and a little more, fit inside it.
pub(crate) const LOCK_WAIT: Duration = Duration::from_mins(3);

/// The right to run git in one bare clone, held until dropped, and the only way to run git on it
/// (`docs/standards/processes.md`).
#[derive(Debug)]
pub(crate) struct LockedClone {
    _file: std::fs::File,
    path: PathBuf,
}

/// The lock file for `bare`: beside the clone rather than in it, so a clone not made yet can be
/// locked while it is made.
pub(crate) fn lock_path(bare: &Path) -> PathBuf {
    let name = match bare.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => unreachable!("a bare clone's path always ends in its name"),
    };
    bare.with_file_name(format!("{name}.lock"))
}

impl LockedClone {
    /// Waits up to `wait` for the lock on `bare`, then holds it.
    ///
    /// # Errors
    /// Returns an error naming the clone when another holder keeps it past `wait`, or when the lock
    /// file cannot be opened.
    pub(crate) async fn acquire(bare: &Path, wait: Duration) -> Result<Self> {
        let path = lock_path(bare);
        // Never removed: removing a lock file while another process waits on it would let two
        // holders lock two different files.
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .with_context(|| format!("failed to open {}", path.display()))?;
        // An advisory lock the operating system drops when the holder exits, however it exits.
        // When the process is killed, such as by SIGKILL, no drop runs, so the git it started
        // keeps running in its own process group after the lock is free.
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => {
                    return Ok(Self {
                        _file: file,
                        path: bare.to_path_buf(),
                    })
                }
                Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < wait => {
                    tokio::time::sleep(RETRY).await;
                }
                Err(std::fs::TryLockError::WouldBlock) => anyhow::bail!(
                    "waited {}s for another git operation on {} to finish",
                    wait.as_secs(),
                    bare.display()
                ),
                Err(std::fs::TryLockError::Error(err)) => {
                    return Err(err).with_context(|| format!("failed to lock {}", path.display()));
                }
            }
        }
    }

    /// The clone's path.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Runs `git -C <clone> <args>` within `limit`.
    ///
    /// # Errors
    /// Returns an error when git cannot start or outlives `limit`.
    pub(crate) async fn git(&self, args: &[&str], limit: Duration) -> Result<Output> {
        self.git_in(&self.path.clone(), args, limit).await
    }

    /// Runs `git -C <dir> <args>` within `limit`, where `dir` is the clone or a worktree inside it.
    ///
    /// # Errors
    /// Returns an error when git cannot start or outlives `limit`.
    ///
    /// # Panics
    /// Panics when `dir` is outside the clone, which only a bug in hub can cause.
    pub(crate) async fn git_in(
        &self,
        dir: &Path,
        args: &[&str],
        limit: Duration,
    ) -> Result<Output> {
        // Compared as resolved paths too, since git reports worktrees through the resolved path
        // and a clone's path can run through a symbolic link, such as macOS's `/var`.
        let resolved = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        assert!(
            dir.starts_with(&self.path) || resolved(dir).starts_with(resolved(&self.path)),
            "git runs in {}, outside the clone {} whose lock is held",
            dir.display(),
            self.path.display()
        );
        let dir = dir.to_string_lossy();
        let mut full = vec!["-C", dir.as_ref()];
        full.extend_from_slice(args);
        git_run::git(&full, limit).await
    }

    /// Makes the clone from `url`: clones it bare into a directory beside its path, points its
    /// fetch refspec at `refs/remotes/origin/*`, fetches, and only then renames it into place, so
    /// the clone's path never holds a half-made clone. A failure, or a directory a killed process
    /// left, is removed.
    ///
    /// # Errors
    /// Returns an error naming the step that failed, with git's stderr.
    pub(crate) async fn clone_from(
        &self,
        url: &str,
        deadline: Deadline,
        clone_limit: Duration,
        fetch_limit: Duration,
    ) -> Result<()> {
        let making = making_path(&self.path);
        remove_if_there(&making)?;
        let result = self
            .make_at(&making, url, deadline, clone_limit, fetch_limit)
            .await;
        if result.is_err() {
            let _ = remove_if_there(&making);
        }
        result?;
        std::fs::rename(&making, &self.path).with_context(|| {
            format!(
                "failed to move the new clone into place at {}",
                self.path.display()
            )
        })
    }

    async fn make_at(
        &self,
        making: &Path,
        url: &str,
        deadline: Deadline,
        clone_limit: Duration,
        fetch_limit: Duration,
    ) -> Result<()> {
        let making_str = making.to_string_lossy();
        succeeded(
            git_run::git(
                &["clone", "--bare", url, &making_str],
                deadline.limit(clone_limit),
            )
            .await,
            "git clone",
        )?;
        // Fetches go into refs/remotes/origin/*, not refs/heads/*, so git never refuses to update
        // a branch the default-branch worktree has checked out.
        succeeded(
            git_run::git(
                &[
                    "-C",
                    &making_str,
                    "config",
                    "remote.origin.fetch",
                    "+refs/heads/*:refs/remotes/origin/*",
                ],
                deadline.limit(GIT_LOCAL_TIMEOUT),
            )
            .await,
            "git config refspec",
        )?;
        succeeded(
            git_run::git(
                &["-C", &making_str, "fetch", "origin"],
                deadline.limit(fetch_limit),
            )
            .await,
            "initial git fetch",
        )
    }
}

/// Where a clone of `bare` is made before it is renamed into place.
fn making_path(bare: &Path) -> PathBuf {
    let name = match bare.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => unreachable!("a bare clone's path always ends in its name"),
    };
    bare.with_file_name(format!("{name}.cloning"))
}

fn remove_if_there(dir: &Path) -> Result<()> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("failed to remove {}", dir.display())),
    }
}

/// `out` as a success, or an error naming `step` with git's stderr.
fn succeeded(out: Result<Output>, step: &str) -> Result<()> {
    let out = out.with_context(|| format!("{step} failed"))?;
    if !out.status.success() {
        anyhow::bail!(
            "{step} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// Holding a clone's lock from another process, for tests of the code that must wait for it.
#[cfg(test)]
pub(crate) mod test_support {
    use std::path::Path;
    use std::time::Duration;

    /// A child process that holds `bare`'s lock with `flock(2)` until it is killed.
    pub(crate) async fn hold_in_another_process(bare: &Path, dir: &Path) -> std::process::Child {
        let ready = dir.join("lock-held");
        let holder = std::process::Command::new("python3")
            .args([
                "-c",
                "import fcntl, sys, time, pathlib\n\
                 f = open(sys.argv[1], 'a')\n\
                 fcntl.flock(f, fcntl.LOCK_EX)\n\
                 pathlib.Path(sys.argv[2]).touch()\n\
                 time.sleep(30)",
            ])
            .arg(super::lock_path(bare))
            .arg(&ready)
            .spawn()
            .unwrap();
        for _ in 0..100 {
            if ready.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(ready.exists(), "the other process never took the lock");
        holder
    }
}

#[cfg(test)]
mod tests {
    use super::{lock_path, making_path, LockedClone};
    use crate::deadline::Deadline;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    fn clone_in(dir: &Path) -> std::path::PathBuf {
        let bare = dir.join("hub");
        std::fs::create_dir(&bare).unwrap();
        bare
    }

    /// The second holder gets the lock only once the first has dropped it.
    #[tokio::test]
    async fn a_second_holder_waits_for_the_first_to_let_go() {
        let tmp = tempfile::tempdir().unwrap();
        let bare = clone_in(tmp.path());
        let first = LockedClone::acquire(&bare, Duration::from_secs(5))
            .await
            .unwrap();
        let released = Arc::new(AtomicBool::new(false));
        let second = tokio::spawn({
            let bare = bare.clone();
            let released = Arc::clone(&released);
            async move {
                let held = LockedClone::acquire(&bare, Duration::from_secs(5))
                    .await
                    .unwrap();
                (released.load(Ordering::SeqCst), held)
            }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            !second.is_finished(),
            "the second holder got the lock while the first held it"
        );
        released.store(true, Ordering::SeqCst);
        drop(first);
        let (saw_release, _held) = second.await.unwrap();
        assert!(
            saw_release,
            "the second holder got the lock before the first let go"
        );
    }

    #[tokio::test]
    async fn a_lock_held_past_the_wait_is_refused_naming_the_clone() {
        let tmp = tempfile::tempdir().unwrap();
        let bare = clone_in(tmp.path());
        let _first = LockedClone::acquire(&bare, Duration::from_secs(5))
            .await
            .unwrap();
        let refused = LockedClone::acquire(&bare, Duration::from_millis(200)).await;
        let message = format!("{:#}", refused.unwrap_err());
        assert!(message.contains(&*bare.to_string_lossy()), "{message}");
        assert!(message.contains("waited"), "{message}");
    }

    /// Another hub process holding the lock, such as a second TUI, is waited for too. A child
    /// process holds it here with `flock(2)`, the call the standard library's file lock makes.
    #[tokio::test]
    async fn another_process_holding_the_lock_is_waited_for() {
        let tmp = tempfile::tempdir().unwrap();
        let bare = clone_in(tmp.path());
        let ready = tmp.path().join("ready");
        let mut holder = std::process::Command::new("python3")
            .args([
                "-c",
                "import fcntl, sys, time, pathlib\n\
                 f = open(sys.argv[1], 'a')\n\
                 fcntl.flock(f, fcntl.LOCK_EX)\n\
                 pathlib.Path(sys.argv[2]).touch()\n\
                 time.sleep(30)",
            ])
            .arg(lock_path(&bare))
            .arg(&ready)
            .spawn()
            .unwrap();
        for _ in 0..100 {
            if ready.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(ready.exists(), "the other process never took the lock");
        let refused = LockedClone::acquire(&bare, Duration::from_millis(300)).await;
        holder.kill().unwrap();
        let _ = holder.wait();
        assert!(
            refused.is_err(),
            "the lock was taken while another process held it"
        );
        assert!(
            LockedClone::acquire(&bare, Duration::from_secs(5))
                .await
                .is_ok(),
            "the lock stayed taken after the other process exited"
        );
    }

    #[test]
    fn a_clones_lock_file_sits_beside_it() {
        assert_eq!(
            lock_path(Path::new("/home/me/.hub/repos/hub")),
            Path::new("/home/me/.hub/repos/hub.lock")
        );
    }

    #[tokio::test]
    #[should_panic(expected = "outside the clone")]
    async fn git_outside_the_locked_clone_is_a_bug() {
        let tmp = tempfile::tempdir().unwrap();
        let bare = clone_in(tmp.path());
        let locked = LockedClone::acquire(&bare, Duration::from_secs(5))
            .await
            .unwrap();
        let _ = locked
            .git_in(tmp.path(), &["status"], Duration::from_secs(5))
            .await;
    }

    /// A first clone whose initial fetch fails, after the clone itself and its refspec succeeded,
    /// leaves nothing at the clone's path or beside it, so the next refresh clones again rather
    /// than using a half-made clone.
    #[tokio::test]
    async fn a_clone_that_fails_partway_leaves_nothing_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, _) = crate::git::test_helpers::setup_origin_and_bare(tmp.path()).await;
        let bare = tmp.path().join("hub");
        let locked = LockedClone::acquire(&bare, Duration::from_secs(5))
            .await
            .unwrap();
        let result = locked
            .clone_from(
                &format!("file://{}", origin.display()),
                Deadline::unbounded(),
                Duration::from_secs(30),
                Duration::ZERO,
            )
            .await;
        let message = format!("{:#}", result.unwrap_err());
        assert!(message.contains("initial git fetch"), "{message}");
        assert!(
            !bare.exists(),
            "a half-made clone sits at {}",
            bare.display()
        );
        assert!(
            !making_path(&bare).exists(),
            "the half-made clone was left beside it"
        );
    }

    /// A directory a killed process left while making the clone is cleared, and the clone made.
    #[tokio::test]
    async fn a_clone_a_killed_process_left_is_cleared_and_made_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, _) = crate::git::test_helpers::setup_origin_and_bare(tmp.path()).await;
        let bare = tmp.path().join("hub");
        std::fs::create_dir_all(making_path(&bare).join("objects")).unwrap();
        let locked = LockedClone::acquire(&bare, Duration::from_secs(5))
            .await
            .unwrap();
        locked
            .clone_from(
                &format!("file://{}", origin.display()),
                Deadline::unbounded(),
                Duration::from_secs(30),
                Duration::from_secs(30),
            )
            .await
            .unwrap();
        assert!(
            bare.join("HEAD").is_file(),
            "no clone at {}",
            bare.display()
        );
        assert!(!making_path(&bare).exists());
        let refspec = locked
            .git(&["config", "remote.origin.fetch"], Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&refspec.stdout).trim(),
            "+refs/heads/*:refs/remotes/origin/*"
        );
    }
}
