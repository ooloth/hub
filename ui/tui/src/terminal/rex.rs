//! Every Rex invocation hub makes.
//!
//! Rex calls a window a tab, and its CLI calls it a window. hub's tabs open in
//! the session that holds the TUI's pane (decision 035). hub asks Rex which
//! session holds the pane, lists that session's tabs, and a new tab names
//! the session by the id the listing printed, so the tab opens where hub looked.

use super::window::OpenWindow;
use anyhow::{bail, Context, Result};
use domain::{RexPane, RexSessionId};
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

/// Sets the variables and then runs the shell, so each value reaches the
/// process as its own argv word and no shell parses it on the way.
///
/// Rex has no option for a terminal's environment, which is what `tmux -e`
/// gives the tmux path. Absolute, so the program is the same whatever PATH the
/// login shell sets.
const ENV: &str = "/usr/bin/env";

/// Runs hub's command. A fixed POSIX shell rather than the user's, so one
/// command means the same on every machine; hub writes every command it runs.
const SHELL: &str = "/bin/sh";

/// The session that holds a pane, and the windows open in it.
#[derive(Debug)]
pub(super) struct SessionWindows {
    pub(super) session: RexSessionId,
    pub(super) windows: Vec<OpenWindow>,
}

/// The session that holds `pane`, and the windows open in it.
///
/// `rex window ls -s` takes a session, not a pane, so the session is looked up
/// from the pane first.
pub(super) fn open_windows(pane: &RexPane) -> Result<SessionWindows> {
    let session = pane_session(pane)?;
    let out = run(&window_listing_args(&session)).context("rex window ls failed")?;
    parse_window_listing(&out)
}

/// The arguments to `rex` that list the windows open in `session`.
fn window_listing_args(session: &RexSessionId) -> Vec<OsString> {
    vec![
        "window".into(),
        "ls".into(),
        "-s".into(),
        session.as_str().into(),
        "--json".into(),
    ]
}

/// The session that holds `pane` now.
fn pane_session(pane: &RexPane) -> Result<RexSessionId> {
    let out = run(&[
        "block".into(),
        "inspect".into(),
        pane.as_str().into(),
        "--json".into(),
    ])
    .context("rex block inspect failed")?;
    parse_pane_session(&out)
}

/// Opens a window labelled `name` running `command`, leaving the session's
/// active window as it was.
pub(super) fn new_window(
    session: &RexSessionId,
    name: &str,
    cwd: Option<&Path>,
    env: &[(String, String)],
    command: &str,
) -> Result<()> {
    let _ = run(&new_window_args(session, name, cwd, env, command))
        .with_context(|| format!("rex window new failed for {name}"))?;
    Ok(())
}

/// Runs `rex` with `args`, returning what it printed.
///
/// Output is captured rather than inherited, because the TUI owns the screen
/// and anything `rex` printed would land on top of it. A failure carries
/// `rex`'s stderr and never `args`, which hold the prompts and MCP config.
fn run(args: &[OsString]) -> Result<String> {
    let out = Command::new("rex")
        .args(invocation(args))
        .output()
        .context("failed to run rex")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("{}: {}", out.status, stderr.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The options every `rex` call takes, ahead of its subcommand.
///
/// The TUI waits on each call, so `--timeout` bounds how long a Rex server that
/// stops answering can freeze it. Rex applies it to the connection and to the
/// request, so a launch, which makes up to three calls, waits at most about
/// 12 s. Left to itself, Rex waits 10 s for each. A call took 0.02 to 0.06 s on
/// 2026-11-30 (Rex `0.1.0-preview.16`). `--autostart=false` stops a call from
/// starting a server, because hub only ever talks to the Rex that encloses it.
const OPTIONS: [&str; 3] = ["--timeout", "2s", "--autostart=false"];

/// `args` behind the options every `rex` call takes.
fn invocation(args: &[OsString]) -> Vec<OsString> {
    OPTIONS
        .iter()
        .map(OsString::from)
        .chain(args.iter().cloned())
        .collect()
}

/// The arguments to `rex` that open one window in an existing session.
///
/// `--focus=false` keeps the session's active window, because a new active
/// window that the app is not showing would receive keys bound to actions.
///
/// # Panics
/// Panics if `name` starts with `-`, which `rex` would read as an option, or if
/// the command or its environment is refused by [`command_args`].
fn new_window_args(
    session: &RexSessionId,
    name: &str,
    cwd: Option<&Path>,
    env: &[(String, String)],
    command: &str,
) -> Vec<OsString> {
    assert!(
        !name.starts_with('-'),
        "window name must not start with '-', got {name}"
    );
    let mut args: Vec<OsString> = vec![
        "window".into(),
        "new".into(),
        "-s".into(),
        session.as_str().into(),
        name.into(),
        "--focus=false".into(),
    ];
    args.extend(command_args(cwd, env, command));
    args
}

/// The directory option and the command a new window runs.
///
/// # Panics
/// Panics if `command` is empty, or if an environment key is empty, contains
/// `=`, or starts with `-`, any of which `env` would misread.
fn command_args(cwd: Option<&Path>, env: &[(String, String)], command: &str) -> Vec<OsString> {
    assert!(!command.is_empty(), "window command must not be empty");
    for (key, _) in env {
        assert!(!key.is_empty(), "environment key must not be empty");
        assert!(
            !key.contains('='),
            "environment key must not contain '=', got {key}"
        );
        assert!(
            !key.starts_with('-'),
            "environment key must not start with '-', got {key}"
        );
    }

    let mut args: Vec<OsString> = Vec::new();
    if let Some(cwd) = cwd {
        args.push("-c".into());
        args.push(cwd.into());
    }
    args.push("--".into());
    args.push(ENV.into());
    args.extend(
        env.iter()
            .map(|(key, value)| OsString::from(format!("{key}={value}"))),
    );
    args.push(SHELL.into());
    args.push("-c".into());
    args.push(command.into());
    args
}

/// Reads `rex block inspect --json` output into the session that holds the pane.
///
/// # Errors
/// Returns an error when the output is not JSON or names no session.
fn parse_pane_session(inspection: &str) -> Result<RexSessionId> {
    let parsed: serde_json::Value = serde_json::from_str(inspection)
        .context("rex block inspect printed something other than JSON")?;
    let Some(session) = session_id(&parsed) else {
        bail!("rex block inspect printed no session_id");
    };
    Ok(session)
}

/// The top-level `session_id` that `rex block inspect` and `rex window ls` print.
fn session_id(output: &serde_json::Value) -> Option<RexSessionId> {
    output
        .get("session_id")
        .and_then(serde_json::Value::as_str)
        .and_then(RexSessionId::parse)
}

/// Reads `rex window ls --json` output.
///
/// A window without a label cannot be one hub opened, so it is skipped rather
/// than rejected.
///
/// # Errors
/// Returns an error when the output is not a listing of a session's windows,
/// each with an id.
fn parse_window_listing(listing: &str) -> Result<SessionWindows> {
    let parsed: serde_json::Value =
        serde_json::from_str(listing).context("rex window ls printed something other than JSON")?;
    let Some(session) = session_id(&parsed) else {
        bail!("rex window ls printed no session_id");
    };
    let Some(windows) = parsed.get("windows").and_then(serde_json::Value::as_array) else {
        bail!("rex window ls printed no windows array");
    };

    let mut open = Vec::with_capacity(windows.len());
    for window in windows {
        let Some(id) = window.get("window_id").and_then(serde_json::Value::as_str) else {
            bail!("rex window ls printed a window without a window_id");
        };
        let Some(name) = window.get("label").and_then(serde_json::Value::as_str) else {
            continue;
        };
        open.push(OpenWindow {
            id: id.to_string(),
            name: name.to_string(),
        });
    }
    Ok(SessionWindows {
        session,
        windows: open,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        invocation, new_window_args, parse_pane_session, parse_window_listing, window_listing_args,
        ENV, SHELL,
    };
    use domain::RexSessionId;
    use proptest::prelude::*;
    use rstest::rstest;
    use std::ffi::OsString;
    use std::path::Path;
    use std::process::Command;

    const SESSION: &str = "session:01a17aa1-051b-7b98-a328-ba981c77fd28";

    fn session() -> RexSessionId {
        RexSessionId::parse(SESSION).unwrap()
    }

    /// Recorded from `rex window ls -s SESSION --json`, trimmed to the fields
    /// hub reads plus enough of the rest to show they are ignored.
    const LISTING: &str = r#"{
      "revision": 5,
      "session_id": "session:01a17aa1-051b-7b98-a328-ba981c77fd28",
      "label": "hub-spike",
      "active_window_id": "window:01a17aa1-0529-78e9-8ef0-86ad5a0faf16",
      "windows": [
        {
          "window_id": "window:01a17aa1-0529-78e9-8ef0-86ad5a0faf16",
          "label": "Window 5a0faf16",
          "focused_block_id": "block:01a17aa1-0529-78e9-8ef0-86ad5a0faf17",
          "layers": []
        },
        {
          "window_id": "window:01a17aa1-6c67-79c0-8759-16b8d8c0997d",
          "label": "hub#92: investigate",
          "layers": []
        }
      ]
    }"#;

    /// Recorded from `rex block inspect <pane> --json` on Rex 0.1.0-preview.16,
    /// without the `api` schema it also prints, which hub does not read.
    const INSPECTION: &str = r#"{
      "session_id": "session:01a22cfb-e0b1-737a-9f9f-f3bdf3b79cce",
      "block": {
        "block_id": "block:01a22ef9-501a-7315-8cf4-cdda67543735",
        "label": "shell",
        "creator_name": "com.superlogical.terminal",
        "flavor": "com.superlogical.terminal.shell",
        "host_id": "adda184f-7e47-4c77-a099-3ba29e11d3de",
        "placement": "placed",
        "window_id": "window:01a22cfb-e0e0-718e-96e3-17f434e4debd",
        "owner": "client:01a20a79-adaa-7753-a4c5-3967c7e28c72"
      }
    }"#;

    #[test]
    fn an_inspection_names_the_session_that_holds_the_pane() {
        assert_eq!(
            parse_pane_session(INSPECTION).unwrap().as_str(),
            "session:01a22cfb-e0b1-737a-9f9f-f3bdf3b79cce"
        );
    }

    #[rstest]
    #[case::no_session_id(r#"{"block":{}}"#)]
    #[case::empty_session_id(r#"{"session_id":""}"#)]
    #[case::session_id_not_text(r#"{"session_id":5}"#)]
    fn an_inspection_that_names_no_session_is_an_error(#[case] inspection: &str) {
        let message = format!("{:#}", parse_pane_session(inspection).unwrap_err());
        assert!(message.contains("session_id"), "{message}");
    }

    #[test]
    fn an_inspection_that_is_not_json_is_an_error() {
        let message = format!(
            "{:#}",
            parse_pane_session("Usage: rex block inspect [BLOCK] [flags]").unwrap_err()
        );
        assert!(message.contains("JSON"), "{message}");
    }

    #[test]
    fn every_call_passes_a_two_second_timeout_and_turns_off_autostart() {
        let args: Vec<OsString> = vec!["window".into(), "ls".into()];
        assert_eq!(
            invocation(&args),
            ["--timeout", "2s", "--autostart=false", "window", "ls"]
                .map(OsString::from)
                .to_vec()
        );
    }

    #[test]
    fn a_listing_names_the_session_with_s() {
        assert_eq!(
            window_listing_args(&session()),
            ["window", "ls", "-s", session().as_str(), "--json"]
                .map(OsString::from)
                .to_vec()
        );
    }

    fn pairs(listing: &str) -> Vec<(String, String)> {
        parse_window_listing(listing)
            .unwrap()
            .windows
            .into_iter()
            .map(|window| (window.id, window.name))
            .collect()
    }

    #[test]
    fn a_listing_pairs_each_window_id_with_its_label() {
        assert_eq!(
            pairs(LISTING),
            vec![
                (
                    "window:01a17aa1-0529-78e9-8ef0-86ad5a0faf16".to_string(),
                    "Window 5a0faf16".to_string()
                ),
                (
                    "window:01a17aa1-6c67-79c0-8759-16b8d8c0997d".to_string(),
                    "hub#92: investigate".to_string()
                ),
            ]
        );
    }

    #[test]
    fn a_label_containing_spaces_and_colons_survives_parsing() {
        let listing = r#"{"session_id":"session:a","windows":[{"window_id":"window:a","label":"my long: name"}]}"#;
        assert_eq!(
            pairs(listing),
            vec![("window:a".to_string(), "my long: name".to_string())]
        );
    }

    #[test]
    fn a_window_without_a_label_is_skipped() {
        let listing = r#"{"session_id":"session:a","windows":[{"window_id":"window:a"},{"window_id":"window:b","label":"hub#1: investigate"}]}"#;
        assert_eq!(
            pairs(listing),
            vec![("window:b".to_string(), "hub#1: investigate".to_string())]
        );
    }

    /// A new tab opens in the session the listing named, so the listing has to name one.
    #[test]
    fn a_listing_names_the_session_that_holds_the_pane() {
        assert_eq!(
            parse_window_listing(LISTING).unwrap().session.as_str(),
            "session:01a17aa1-051b-7b98-a328-ba981c77fd28"
        );
    }

    #[rstest]
    #[case::no_session_id(r#"{"windows":[]}"#)]
    #[case::empty_session_id(r#"{"session_id":"","windows":[]}"#)]
    #[case::session_id_not_text(r#"{"session_id":5,"windows":[]}"#)]
    fn a_listing_that_names_no_session_is_an_error(#[case] listing: &str) {
        let message = format!("{:#}", parse_window_listing(listing).unwrap_err());
        assert!(message.contains("session_id"), "{message}");
    }

    #[test]
    fn a_session_with_no_windows_parses_to_no_windows() {
        assert_eq!(
            pairs(r#"{"session_id":"session:a","windows":[]}"#),
            Vec::<(String, String)>::new()
        );
    }

    #[test]
    fn output_that_is_not_json_is_an_error() {
        assert!(parse_window_listing("Error: session not found").is_err());
    }

    #[test]
    fn a_listing_without_windows_is_an_error() {
        assert!(parse_window_listing(r#"{"revision":5}"#).is_err());
    }

    #[test]
    fn a_window_without_an_id_is_an_error() {
        assert!(parse_window_listing(
            r#"{"session_id":"session:a","windows":[{"label":"hub#1: investigate"}]}"#
        )
        .is_err());
    }

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_arguments_open_a_labelled_background_window_in_the_session_running_the_command() {
        let args = new_window_args(
            &session(),
            "hub#92: investigate",
            Some(Path::new("/tmp/worktree")),
            &[("HUB_SYSTEM_PROMPT".to_string(), "be careful".to_string())],
            "claude \"$HUB_SYSTEM_PROMPT\"",
        );
        assert_eq!(
            args,
            os(&[
                "window",
                "new",
                "-s",
                SESSION,
                "hub#92: investigate",
                "--focus=false",
                "-c",
                "/tmp/worktree",
                "--",
                ENV,
                "HUB_SYSTEM_PROMPT=be careful",
                SHELL,
                "-c",
                "claude \"$HUB_SYSTEM_PROMPT\"",
            ])
        );
    }

    #[test]
    fn without_a_directory_the_window_starts_where_rex_chooses() {
        let args = new_window_args(&session(), "hub#1: diff", None, &[], "gh pr diff 1");
        assert_eq!(
            args,
            os(&[
                "window",
                "new",
                "-s",
                SESSION,
                "hub#1: diff",
                "--focus=false",
                "--",
                ENV,
                SHELL,
                "-c",
                "gh pr diff 1",
            ])
        );
    }

    #[test]
    #[should_panic(expected = "must not contain '='")]
    fn an_environment_key_containing_equals_is_refused() {
        let _ = new_window_args(
            &session(),
            "hub#1: investigate",
            None,
            &[("A=B".to_string(), "C".to_string())],
            "true",
        );
    }

    /// A `RexLabel` never starts with `-`, so only a bug reaches this, and
    /// `rex` would read the name as an option.
    #[test]
    #[should_panic(expected = "must not start with '-'")]
    fn a_window_name_starting_with_a_dash_is_refused() {
        let _ = new_window_args(&session(), "-hub#1: investigate", None, &[], "true");
    }

    #[test]
    #[should_panic(expected = "must not be empty")]
    fn an_empty_command_is_refused() {
        let _ = new_window_args(&session(), "hub#1: investigate", None, &[], "");
    }

    /// The values a new window's command sees, in order.
    fn values_seen_by_the_command(env: &[(String, String)]) -> Vec<String> {
        values_seen_by(env, |env, command| {
            new_window_args(&session(), "hub#1: investigate", None, env, command)
        })
    }

    /// Runs the part of `args` Rex hands to the new terminal, here, and returns
    /// the value each variable held, in order.
    fn values_seen_by(
        env: &[(String, String)],
        args: impl Fn(&[(String, String)], &str) -> Vec<OsString>,
    ) -> Vec<String> {
        let print = env
            .iter()
            .map(|(key, _)| format!("\"${key}\""))
            .collect::<Vec<_>>()
            .join(" ");
        let command = format!("printf '%s\\0' {print}");
        let args = args(env, &command);
        let tail = &args[args.iter().position(|arg| arg == "--").unwrap() + 1..];
        let out = Command::new(&tail[0]).args(&tail[1..]).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout)
            .unwrap()
            .split_terminator('\0')
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn text_a_shell_would_interpret_reaches_the_command_unchanged() {
        let tricky = "line1\n'single' \"double\" $HOME `whoami` $(echo hi) \\ ; && | > * ~ !\r\n\tdone ✓ 日本 🙂 a=b=c";
        let env = vec![("HUB_TASK_PROMPT".to_string(), tricky.to_string())];
        assert_eq!(values_seen_by_the_command(&env), vec![tricky.to_string()]);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        /// Whatever a prompt holds, the command sees exactly that text. NUL is
        /// excluded because no process environment can hold it.
        #[test]
        fn every_value_reaches_the_command_byte_for_byte(
            values in prop::collection::vec("[^\\x00]{0,300}", 1..4),
        ) {
            let env: Vec<(String, String)> = values
                .iter()
                .enumerate()
                .map(|(i, value)| (format!("HUB_VALUE_{i}"), value.clone()))
                .collect();
            prop_assert_eq!(values_seen_by_the_command(&env), values);
        }
    }
}
