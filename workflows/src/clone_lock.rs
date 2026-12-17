//! One git operation at a time on a bare clone, for the refresh and the launches of every hub
//! process.
//!
//! Two `git fetch` runs in one clone fail with `cannot lock ref … is at X but expected Y` once the
//! remote's refs have moved, and a launch whose fetch fails that way cannot make its PR worktree.
//! The TUI's refresh and every launch take this lock first, so they run one after another.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How often a waiting operation tries the lock again.
const RETRY: Duration = Duration::from_millis(100);

/// How long a git operation waits for another to finish with the same clone. Two fetches of
/// `GIT_FETCH_TIMEOUT` each, and a little more, fit inside it.
pub(crate) const LOCK_WAIT: Duration = Duration::from_mins(3);

/// The right to run git in one bare clone, held until dropped.
#[derive(Debug)]
pub(crate) struct CloneLock {
    _file: std::fs::File,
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

impl CloneLock {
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
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { _file: file }),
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
}

#[cfg(test)]
mod tests {
    use super::{lock_path, CloneLock};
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
        let first = CloneLock::acquire(&bare, Duration::from_secs(5))
            .await
            .unwrap();
        let released = Arc::new(AtomicBool::new(false));
        let second = tokio::spawn({
            let bare = bare.clone();
            let released = Arc::clone(&released);
            async move {
                let held = CloneLock::acquire(&bare, Duration::from_secs(5))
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
        let _first = CloneLock::acquire(&bare, Duration::from_secs(5))
            .await
            .unwrap();
        let refused = CloneLock::acquire(&bare, Duration::from_millis(200)).await;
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
        let refused = CloneLock::acquire(&bare, Duration::from_millis(300)).await;
        holder.kill().unwrap();
        let _ = holder.wait();
        assert!(
            refused.is_err(),
            "the lock was taken while another process held it"
        );
        assert!(
            CloneLock::acquire(&bare, Duration::from_secs(5))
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
}
