//! Running a terminal's command line within a time limit.

use anyhow::{bail, Result};
use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Runs `command` to the end, or kills it and fails once `limit` has passed.
///
/// Both pipes are read on threads of their own while it runs, so a command whose output is larger
/// than a pipe holds, such as `rex block inspect`, never blocks on a full pipe until its time is
/// up. Blocking: the poll and the automatic starts call it on blocking threads, and a keypress
/// such as `s` calls it on the event loop, which waits on it as on every keypress action. The
/// async twin for git is `git` in `workflows/src/clone_lock/git_run.rs`.
pub(super) fn output_within(command: &mut Command, limit: Duration) -> Result<Output> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("timed out after {}s", limit.as_secs_f32());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    Ok(Output {
        status,
        stdout: collected(stdout),
        stderr: collected(stderr),
    })
}

/// Reads `pipe` to its end on a thread of its own.
fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        bytes
    })
}

/// What a drain read, once the command has exited and closed its end of the pipe.
fn collected(reader: std::thread::JoinHandle<Vec<u8>>) -> Vec<u8> {
    reader.join().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::output_within;

    /// Output larger than a pipe holds is read while the command runs, so the command never
    /// blocks on a full pipe until its time is up (`rex block inspect` prints about 100 KB, seen
    /// 2026-12-16).
    #[test]
    fn output_larger_than_a_pipe_holds_is_read_in_full() {
        let out = output_within(
            std::process::Command::new("head").args(["-c", "300000", "/dev/zero"]),
            std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(out.stdout.len(), 300_000);
        assert!(out.status.success());
    }

    #[test]
    fn a_command_that_outlives_its_time_is_stopped_with_an_error() {
        let started = std::time::Instant::now();
        let result = output_within(
            std::process::Command::new("sleep").arg("10"),
            std::time::Duration::from_millis(100),
        );
        let message = format!("{:#}", result.unwrap_err());
        assert!(message.contains("timed out"), "{message}");
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
}
