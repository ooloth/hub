use std::process::Output;
use std::time::Duration;

use anyhow::{Context, Result};

/// How long a git command that only works on the local disk, such as `config`, `rev-parse` or
/// `worktree add`, may take.
pub(crate) const GIT_LOCAL_TIMEOUT: Duration = Duration::from_secs(30);

/// Runs `git` with `args` to the end, or fails once `limit` has passed.
///
/// git gets a null stdin and a process group of its own, and the whole group is killed when the
/// limit passes or the future running it is dropped, so nothing git started, such as `ssh`, runs
/// on after its caller has stopped waiting (`docs/standards/processes.md`).
///
/// # Errors
/// Returns an error when git cannot start or outlives `limit`.
pub(super) async fn git(args: &[&str], limit: Duration) -> Result<Output> {
    let child = tokio::process::Command::new("git")
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("failed to run git {}", subcommand(args)))?;
    let mut group = GroupKill(child.id());
    match tokio::time::timeout(limit, child.wait_with_output()).await {
        Ok(out) => {
            group.0 = None;
            out.with_context(|| format!("failed to run git {}", subcommand(args)))
        }
        Err(_) => anyhow::bail!(
            "git {} timed out after {}s",
            subcommand(args),
            limit.as_secs_f32()
        ),
    }
}

/// The git subcommand `args` run, past the `-C` and `-c` options before it.
fn subcommand(args: &[&str]) -> String {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match *word {
            "-C" | "-c" => {
                let _value = words.next();
            }
            option if option.starts_with('-') => {}
            name => return name.to_string(),
        }
    }
    "(no subcommand)".to_string()
}

/// Kills git's whole process group when dropped, unless git has already exited. Dropped when the
/// limit passes and when the caller stops waiting.
struct GroupKill(Option<u32>);

impl Drop for GroupKill {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            // A group that has already exited leaves nothing to kill, so the result is not read.
            let _ = std::process::Command::new("kill")
                .args(["-KILL", "--", &format!("-{group}")])
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::git;

    /// Whether a process whose command line holds `marker` is still running.
    fn running(marker: &str) -> bool {
        std::process::Command::new("pgrep")
            .args(["-f", marker])
            .output()
            .unwrap()
            .status
            .success()
    }

    /// A git that starts a `sleep` of its own, named by `seconds` so each test finds only its own.
    fn napping(seconds: &str) -> String {
        format!("alias.nap=!sleep {seconds}")
    }

    #[tokio::test]
    async fn a_git_that_finishes_in_time_returns_its_output() {
        let out = git(&["--version"], Duration::from_secs(10)).await.unwrap();
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).starts_with("git version"));
    }

    #[tokio::test]
    async fn a_git_past_its_limit_is_killed_with_what_it_started() {
        let alias = napping("41.1111");
        let err = git(&["-c", &alias, "nap"], Duration::from_millis(500))
            .await
            .unwrap_err();
        assert_eq!(format!("{err:#}"), "git nap timed out after 0.5s");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!running("sleep 41.1111"), "git's child outlived the limit");
    }

    #[tokio::test]
    async fn a_git_whose_caller_stops_waiting_is_killed_with_what_it_started() {
        let alias = napping("42.2222");
        let args = ["-c", alias.as_str(), "nap"];
        let call = git(&args, Duration::from_secs(60));
        let gave_up = tokio::time::timeout(Duration::from_millis(500), call).await;
        assert!(gave_up.is_err(), "the caller stopped waiting");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!running("sleep 42.2222"), "git's child outlived its caller");
    }
}
