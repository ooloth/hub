//! Every tmux invocation hub makes.

use super::window::{Focus, OpenWindow};
use anyhow::{bail, Context, Result};
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// How long `tmux list-windows` may take. The TUI's poll asks every few seconds, and a tmux server
/// that stops answering would otherwise hold the poll, and every automatic start, forever. A
/// listing takes a few milliseconds.
const LIST_TIMEOUT: Duration = Duration::from_secs(2);

/// Windows open in the current tmux session.
///
/// Scoped to the current session, which is `list-windows`' default. A window in
/// another session could not be brought into view by `select-window` anyway, and
/// hub's TUI and its investigations share one session.
pub(super) fn open_windows() -> Result<Vec<OpenWindow>> {
    let out = output_within(
        Command::new("tmux").args(["list-windows", "-F", "#{window_id} #W"]),
        LIST_TIMEOUT,
    )
    .context("failed to run tmux list-windows")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("tmux list-windows failed: {stderr}");
    }

    Ok(parse_open_windows(&String::from_utf8_lossy(&out.stdout)))
}

/// Moves the session to the window with this id.
///
/// Selected by id rather than by name. Window names are
/// `<project>:<kind>:<discriminator>`, and `:` is also how tmux separates
/// session from window in a target, so `-t media:pr:92` asks for window
/// `pr:92` of session `media` instead of the window actually called
/// `media:pr:92`. A window id never contains one.
pub(super) fn select_window(id: &str) -> Result<()> {
    let status = Command::new("tmux")
        .args(["select-window", "-t", id])
        .status()
        .context("failed to run tmux select-window")?;
    if !status.success() {
        bail!("tmux select-window failed for {id} with {status}");
    }
    Ok(())
}

/// Runs `command` to the end, or kills it and fails once `limit` has passed.
///
/// Its output is read after it exits, which holds for a listing far smaller than a pipe's buffer.
/// Blocking, since the poll runs on a blocking thread; the async twin for `git fetch` is
/// `output_within` in `workflows/src/fetch.rs`.
fn output_within(command: &mut Command, limit: Duration) -> Result<Output> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let deadline = Instant::now() + limit;
    loop {
        if child.try_wait()?.is_some() {
            return Ok(child.wait_with_output()?);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("timed out after {}s", limit.as_secs_f32());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Opens a window named `name` running `command`, moving the session to it when `focus` is
/// `Take`, and leaving the window in view as it was when it is `Keep`.
pub(super) fn new_window(
    name: &str,
    cwd: Option<&Path>,
    env: &[(String, String)],
    command: &str,
    focus: Focus,
) -> Result<()> {
    let status = Command::new("tmux")
        .args(new_window_args(name, cwd, env, command, focus))
        .status()
        .context("failed to start tmux new-window")?;
    if !status.success() {
        bail!("tmux new-window failed for {name} with {status}");
    }
    Ok(())
}

/// The arguments to `tmux` that open a window named `name` running `command`. `-d` keeps the
/// window in view as it was, so a window hub opens on its own never takes the keys.
fn new_window_args(
    name: &str,
    cwd: Option<&Path>,
    env: &[(String, String)],
    command: &str,
    focus: Focus,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["new-window".into()];
    match focus {
        Focus::Take => {}
        Focus::Keep => args.push("-d".into()),
    }
    args.push("-n".into());
    args.push(name.into());
    if let Some(cwd) = cwd {
        args.push("-c".into());
        args.push(cwd.into());
    }
    for (key, value) in env {
        args.push("-e".into());
        args.push(format!("{key}={value}").into());
    }
    args.push(command.into());
    args
}

/// Reads `tmux list-windows -F '#{window_id} #W'` output.
///
/// Split on the first space only, because a window hub did not open can have
/// spaces in its name. A line without one is not a window and is skipped.
fn parse_open_windows(listing: &str) -> Vec<OpenWindow> {
    listing
        .lines()
        .filter_map(|line| {
            let (id, name) = line.split_once(' ')?;
            Some(OpenWindow {
                id: id.to_string(),
                name: name.to_string(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{new_window_args, output_within, parse_open_windows};
    use crate::terminal::window::Focus;
    use std::ffi::OsString;
    use std::path::Path;

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_window_hub_opens_on_its_own_opens_detached() {
        assert_eq!(
            new_window_args(
                "hub:pr:12",
                Some(Path::new("/tmp/wt")),
                &[("HUB_TASK_PROMPT".to_string(), "x".to_string())],
                "claude",
                Focus::Keep
            ),
            os(&[
                "new-window",
                "-d",
                "-n",
                "hub:pr:12",
                "-c",
                "/tmp/wt",
                "-e",
                "HUB_TASK_PROMPT=x",
                "claude"
            ])
        );
    }

    #[test]
    fn a_window_a_key_opens_comes_into_view() {
        assert_eq!(
            new_window_args("hub:pr:12", None, &[], "claude", Focus::Take),
            os(&["new-window", "-n", "hub:pr:12", "claude"])
        );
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

    #[test]
    fn a_listing_pairs_each_id_with_its_name() {
        let parsed = parse_open_windows("@0 nvim\n@7 hub:pr:330\n");
        let pairs: Vec<(String, String)> = parsed
            .into_iter()
            .map(|window| (window.id, window.name))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("@0".to_string(), "nvim".to_string()),
                ("@7".to_string(), "hub:pr:330".to_string()),
            ]
        );
    }

    /// tmux allows spaces in a window name, and only the id is delimited.
    #[test]
    fn a_window_name_containing_spaces_survives_parsing() {
        let parsed = parse_open_windows("@3 my long name\n");
        assert_eq!(parsed[0].name, "my long name");
    }

    #[test]
    fn a_line_without_a_delimiter_is_not_a_window() {
        assert!(parse_open_windows("garbage\n").is_empty());
    }

    #[test]
    fn an_empty_listing_parses_to_no_windows() {
        assert!(parse_open_windows("").is_empty());
    }
}
