//! Every tmux invocation hub makes.

use super::process::output_within;
use super::window::{Focus, ListedWindow, OpenWindow};
use anyhow::{bail, Context, Result};
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// How long `tmux list-windows` may take. The TUI's poll asks every few seconds, and a tmux server
/// that stops answering would otherwise hold the poll, and every automatic start, forever. A
/// listing takes a few milliseconds.
const LIST_TIMEOUT: Duration = Duration::from_secs(2);

/// Windows open in the current tmux session.
///
/// Scoped to the current session, which is `list-windows`' default. A window in
/// another session could not be brought into view by `select-window` anyway;
/// `every_window` lists every session where hub needs that.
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

/// The arguments to `tmux` that list every window on the server, in every session, each with
/// its session's name: `<session>\t<window name>`.
const fn every_window_args() -> [&'static str; 4] {
    ["list-windows", "-a", "-F", "#{session_name}\t#W"]
}

/// Every window on the tmux server, in whichever session holds it, so a session hub started
/// stays counted and tracked after the TUI moves to another session.
pub(super) fn every_window() -> Result<Vec<ListedWindow>> {
    let out = output_within(Command::new("tmux").args(every_window_args()), LIST_TIMEOUT)
        .context("failed to run tmux list-windows -a")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("tmux list-windows -a failed: {stderr}");
    }
    Ok(parse_every_window(&String::from_utf8_lossy(&out.stdout)))
}

/// Reads `tmux list-windows -a -F '#{session_name}\t#W'` output. A line without a tab is not a
/// window and is skipped.
fn parse_every_window(listing: &str) -> Vec<ListedWindow> {
    listing
        .lines()
        .filter_map(|line| {
            let (session, name) = line.split_once('\t')?;
            Some(ListedWindow {
                session: session.to_string(),
                name: name.to_string(),
            })
        })
        .collect()
}

/// Moves the session to the window with this id.
///
/// Selected by id rather than by name. Window names are
/// `<project>:<kind>:<discriminator>`, and `:` is also how tmux separates
/// session from window in a target, so `-t media:pr:92` asks for window
/// `pr:92` of session `media` instead of the window actually called
/// `media:pr:92`. A window id never contains one.
pub(super) fn select_window(id: &str) -> Result<()> {
    let out = output_within(
        Command::new("tmux").args(["select-window", "-t", id]),
        ACTION_TIMEOUT,
    )
    .context("failed to run tmux select-window")?;
    if !out.status.success() {
        bail!("tmux select-window failed for {id} with {}", out.status);
    }
    Ok(())
}

/// How long tmux may take to open or select a window, which it does at once when it answers at
/// all; a tmux that does not answer fails the step rather than holding it.
const ACTION_TIMEOUT: Duration = Duration::from_secs(5);

/// Opens a window named `name` running `command`, moving the session to it when `focus` is
/// `Take`, and leaving the window in view as it was when it is `Keep`.
pub(super) fn new_window(
    name: &str,
    cwd: Option<&Path>,
    env: &[(String, String)],
    command: &str,
    focus: Focus,
) -> Result<()> {
    let out = output_within(
        Command::new("tmux").args(new_window_args(name, cwd, env, command, focus)),
        ACTION_TIMEOUT,
    )
    .context("failed to start tmux new-window")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!(
            "tmux new-window failed for {name} with {}: {}",
            out.status,
            stderr.trim()
        );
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
    use super::{every_window_args, new_window_args, parse_every_window, parse_open_windows};
    use crate::terminal::window::Focus;
    use crate::terminal::window::ListedWindow;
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

    /// The every-session listing names each window's session, so a window open where the TUI is
    /// not is still counted, and a name with spaces in either part survives.
    #[test]
    fn an_every_session_listing_names_each_windows_session() {
        assert_eq!(
            parse_every_window("work\thub:review:12\nhub qa\tmy long name\ngarbage\n"),
            vec![
                ListedWindow {
                    session: "work".to_string(),
                    name: "hub:review:12".to_string()
                },
                ListedWindow {
                    session: "hub qa".to_string(),
                    name: "my long name".to_string()
                },
            ]
        );
    }

    #[test]
    fn every_session_is_listed() {
        assert!(every_window_args().contains(&"-a"));
    }

    #[test]
    fn an_empty_listing_parses_to_no_windows() {
        assert!(parse_open_windows("").is_empty());
    }
}
