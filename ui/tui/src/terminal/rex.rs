//! Every Rex invocation hub makes.
//!
//! Rex calls a window a tab, and its CLI calls it a window. hub's tabs open in
//! the session that holds the TUI's pane (decision 035). hub asks Rex which
//! session holds the pane, lists that session's tabs, and a new tab names
//! the session by the id the listing printed, so the tab opens where hub looked.

use super::process::output_within;
use super::window::OpenWindow;
use anyhow::{bail, Context, Result};
use domain::{AgentStatus, RexPane, RexSessionId};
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

/// A Rex app client's id, such as `client:01a24c89-…`, as `rex client ls --json` prints it.
///
/// Opaque: hub relies on no format, so it is checked only by reading it from Rex's answer, which
/// refuses one starting with `-` that `rex` would read as an option.
#[derive(Clone, Debug, Eq, PartialEq)]
struct RexClientId(String);

/// Brings the tab `window_id` of `session` into view in the Rex app that shows that session.
///
/// The app changes the tab it shows through actions such as `session.select`, which hub uses,
/// and `client.tab.goto`, `client.tab.next` and `client.tab.previous`. It takes actions only with
/// Remote Control on (decision 038). With it off, the error carries the app's
/// own message saying to turn it on. `rex window focus` is not used: it changes the tab Rex
/// records as active without the app showing it, which sends key-bound actions to a pane nobody
/// can see.
pub(super) fn show_window(session: &RexSessionId, window_id: &str) -> Result<()> {
    let listing =
        run(&["client".into(), "ls".into(), "--json".into()]).context("rex client ls failed")?;
    let Some(client) = parse_app_client(&listing, session)? else {
        bail!("no Rex app is showing this session");
    };
    let _ = run(&show_window_args(&client, session, window_id))?;
    Ok(())
}

/// The connected Rex app that shows `session`, from `rex client ls --json`.
///
/// Returns an error when the output is not a listing of clients, or the app's id starts with `-`,
/// which `rex` would read as an option.
fn parse_app_client(listing: &str, session: &RexSessionId) -> Result<Option<RexClientId>> {
    let parsed: serde_json::Value =
        serde_json::from_str(listing).context("rex client ls printed something other than JSON")?;
    let Some(clients) = parsed.get("clients").and_then(serde_json::Value::as_array) else {
        bail!("rex client ls printed no clients array");
    };
    let shows_session = |client: &&serde_json::Value| {
        let field = |name: &str| client.get(name).and_then(serde_json::Value::as_str);
        let is_app = client
            .get("info")
            .and_then(|info| info.get("kind"))
            .and_then(serde_json::Value::as_str)
            == Some("app");
        let shows = match client
            .get("session_ids")
            .and_then(serde_json::Value::as_array)
        {
            Some(ids) => ids.iter().any(|id| id.as_str() == Some(session.as_str())),
            None => false,
        };
        is_app && field("connection_state") == Some("connected") && shows
    };
    match clients
        .iter()
        .find(shows_session)
        .and_then(|client| client.get("client_id").and_then(serde_json::Value::as_str))
    {
        Some(id) if id.starts_with('-') => {
            bail!("rex client ls printed a client id starting with '-': {id}")
        }
        Some(id) => Ok(Some(RexClientId(id.to_string()))),
        None => Ok(None),
    }
}

/// The arguments to `rex` that ask the app `client` to show tab `window_id` of `session`.
fn show_window_args(
    client: &RexClientId,
    session: &RexSessionId,
    window_id: &str,
) -> Vec<OsString> {
    vec![
        "-C".into(),
        client.0.clone().into(),
        "do".into(),
        "session.select".into(),
        format!("session_id={}", session.as_str()).into(),
        format!("window_id={window_id}").into(),
    ]
}

/// Every tab in every Rex session, with the session that holds it, and what its agent is doing
/// for each tab labelled in `wanted`.
///
/// Rex lists one session's windows per call, so the sessions are read first, then each one's
/// windows: a session hub started stays counted and tracked after the TUI's tab moves to another
/// session.
///
/// A tab's state comes from the `program_status` of the pane it has focused, which Claude Code
/// reports to Rex. Rex's schema lists five states, `idle`, `working`, `done`, `blocked` and
/// `error`; only `working` and `done` map to labels of their own, and the rest, or none, read as
/// waiting on me ([`AgentStatus::of_rex_state`]). A tab whose status call fails has no status,
/// rather than failing the whole listing, and a tab not in `wanted` is not asked.
pub(super) fn every_tab(wanted: &[String]) -> Result<Vec<SessionTab>> {
    let sessions = parse_sessions(&run(&["ls".into(), "--json".into()]).context("rex ls failed")?)?;
    let mut tabs = Vec::new();
    for (session, session_label) in sessions {
        let listing = run(&window_listing_args(&session)).context("rex window ls failed")?;
        for (label, block) in parse_tab_blocks(&listing)? {
            let status = match (wanted.contains(&label), block) {
                (true, Some(block)) => run(&program_status_args(&session, &block))
                    .and_then(|answer| parse_program_state(&answer))
                    .ok()
                    .map(|state| AgentStatus::of_rex_state(state.as_deref())),
                (false, _) | (true, None) => None,
            };
            tabs.push(SessionTab {
                session_label: session_label.clone(),
                label,
                status,
            });
        }
    }
    Ok(tabs)
}

/// One tab, as [`every_tab`] lists it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SessionTab {
    /// The label of the session that holds it.
    pub(super) session_label: String,
    /// The tab's label.
    pub(super) label: String,
    /// What its agent is doing, when it was asked and said.
    pub(super) status: Option<AgentStatus>,
}

/// Each session in a `rex ls --json` listing, with its label.
///
/// Returns an error when the output is not a listing of sessions.
fn parse_sessions(listing: &str) -> Result<Vec<(RexSessionId, String)>> {
    let parsed: serde_json::Value =
        serde_json::from_str(listing).context("rex ls printed something other than JSON")?;
    let Some(sessions) = parsed.get("sessions").and_then(serde_json::Value::as_array) else {
        bail!("rex ls printed no sessions array");
    };
    Ok(sessions
        .iter()
        .filter_map(|session| {
            let id = RexSessionId::parse(session.get("session_id")?.as_str()?)?;
            let label = session
                .get("label")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            Some((id, label))
        })
        .collect())
}

/// Each labelled tab in a `rex window ls --json` listing, with the pane it has focused, when the
/// listing names one.
///
/// Returns an error when the output is not a listing of windows.
fn parse_tab_blocks(listing: &str) -> Result<Vec<(String, Option<String>)>> {
    let parsed: serde_json::Value =
        serde_json::from_str(listing).context("rex window ls printed something other than JSON")?;
    let Some(windows) = parsed.get("windows").and_then(serde_json::Value::as_array) else {
        bail!("rex window ls printed no windows array");
    };
    Ok(windows
        .iter()
        .filter_map(|window| {
            let label = window.get("label").and_then(serde_json::Value::as_str)?;
            let block = window
                .get("focused_block_id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            Some((label.to_string(), block))
        })
        .collect())
}

/// The arguments to `rex` that ask the pane `block` of `session` what its program reports.
fn program_status_args(session: &RexSessionId, block: &str) -> Vec<OsString> {
    vec![
        "block".into(),
        "call".into(),
        "-s".into(),
        session.as_str().into(),
        "-b".into(),
        block.into(),
        "program_status".into(),
    ]
}

/// The state in a `program_status` answer, or `None` when the pane reports none.
///
/// Returns an error when the output is not a `program_status` answer.
fn parse_program_state(status: &str) -> Result<Option<String>> {
    let parsed: serde_json::Value = serde_json::from_str(status)
        .context("rex block call program_status printed something other than JSON")?;
    let Some(records) = parsed.get("records").and_then(serde_json::Value::as_array) else {
        bail!("rex block call program_status printed no records array");
    };
    Ok(records
        .first()
        .and_then(|record| record.get("state"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string))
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
    let out = output_within(Command::new("rex").args(invocation(args)), RUN_TIMEOUT)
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

/// How long hub lets one `rex` run, whatever its own `--timeout` does, so a `rex` that never
/// returns cannot hold the poll, or a start, forever. Above `--timeout`, which covers the
/// connection and the request each, so a working call never meets it.
const RUN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);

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
        invocation, new_window_args, parse_app_client, parse_pane_session, parse_program_state,
        parse_sessions, parse_tab_blocks, parse_window_listing, show_window_args,
        window_listing_args, RexClientId, ENV, SHELL,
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

    /// `rex client ls --json` as Rex 1.0.1 printed it on 2026-12-15, with the app's machine label
    /// replaced: the app, a second connection from the same app process that carries no `info`,
    /// and the `rex` command that asked.
    const CLIENT_LISTING: &str = r#"{"clients":[{"client_id":"client:01a24c89-3ec4-7b8d-8cb3-9cfaff706c10","info":{"kind":"app","platform":"macos","name":"Rex","version":"1.0.1-snapshot.2302","label":"a-mac"},"principal":{"kind":"peer","transport":"unix","display":"uid 504","uid":504,"gid":20,"pid":50161},"connected_at":"2026-12-06T13:06:32.644757-05:00","connection_state":"connected","session_ids":["session:01a19cf8-b1b5-72ea-af30-ee9ccf43ec86","session:01a17aa1-051b-7b98-a328-ba981c77fd28"]},{"client_id":"client:01a24c89-41fd-7347-b219-5effacc1641e","principal":{"kind":"peer","transport":"unix","display":"uid 504","uid":504,"gid":20,"pid":50161},"connected_at":"2026-12-06T13:06:33.469216-05:00","connection_state":"connected"},{"client_id":"client:01a27c4f-e459-73ef-b51a-1f7b03343426","info":{"kind":"cli","platform":"macos","name":"rex","version":"1.0.1-preview.1"},"principal":{"kind":"peer","transport":"unix","display":"uid 504","uid":504,"gid":20,"pid":8171},"connected_at":"2026-12-15T19:45:40.313258-05:00","connection_state":"connected"}]}"#;

    #[test]
    fn the_app_showing_the_session_is_the_client_asked_to_show_a_tab() {
        let session = RexSessionId::parse(SESSION).unwrap();
        assert_eq!(
            parse_app_client(CLIENT_LISTING, &session).unwrap(),
            Some(RexClientId(
                "client:01a24c89-3ec4-7b8d-8cb3-9cfaff706c10".to_string()
            ))
        );
    }

    #[test]
    fn no_client_is_found_when_no_app_shows_the_session() {
        let elsewhere =
            RexSessionId::parse("session:01a22cfb-e0b1-737a-9f9f-f3bdf3b79cce").unwrap();
        assert_eq!(parse_app_client(CLIENT_LISTING, &elsewhere).unwrap(), None);
    }

    #[test]
    fn an_app_that_is_not_connected_is_not_asked() {
        let session = RexSessionId::parse(SESSION).unwrap();
        let listing = CLIENT_LISTING.replacen(
            r#""connection_state":"connected""#,
            r#""connection_state":"disconnected""#,
            1,
        );
        assert_eq!(parse_app_client(&listing, &session).unwrap(), None);
    }

    /// `rex` would read an id starting with `-` as an option, so the listing is refused rather
    /// than the id being passed on.
    #[test]
    fn a_client_id_starting_with_a_dash_is_refused() {
        let session = RexSessionId::parse(SESSION).unwrap();
        let listing = CLIENT_LISTING.replacen(
            "client:01a24c89-3ec4-7b8d-8cb3-9cfaff706c10",
            "--config=evil",
            1,
        );
        let message = format!("{:#}", parse_app_client(&listing, &session).unwrap_err());
        assert!(message.contains("starting with '-'"), "{message}");
    }

    #[test]
    fn a_tab_without_a_focused_pane_is_still_listed() {
        let listing = r#"{"session_id":"session:a","windows":[{"window_id":"window:1","label":"hub#12: review-code"}]}"#;
        assert_eq!(
            parse_tab_blocks(listing).unwrap(),
            vec![("hub#12: review-code".to_string(), None)]
        );
    }

    #[test]
    fn a_client_listing_that_is_not_json_is_an_error() {
        let session = RexSessionId::parse(SESSION).unwrap();
        assert!(parse_app_client("Error: no server", &session).is_err());
    }

    #[test]
    fn showing_a_tab_asks_the_app_for_its_session_and_window() {
        let session = RexSessionId::parse(SESSION).unwrap();
        let client = RexClientId("client:01a24c89-3ec4-7b8d-8cb3-9cfaff706c10".to_string());
        let expected: Vec<OsString> = [
            "-C",
            "client:01a24c89-3ec4-7b8d-8cb3-9cfaff706c10",
            "do",
            "session.select",
            &format!("session_id={SESSION}"),
            "window_id=window:01a27c4f-6087-7353-ad07-94c0010b91fa",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        assert_eq!(
            show_window_args(
                &client,
                &session,
                "window:01a27c4f-6087-7353-ad07-94c0010b91fa"
            ),
            expected
        );
    }

    /// `program_status` from a working Claude Code tab, as Rex 1.0.1 answered on 2026-12-15.
    const WORKING: &str = r#"{"records":[{"state":"working","app":"claude-code","effective_app":"claude-code","msg":"Checking window focus usage and program_status output shape","updated_at":"2026-12-15T16:54:05.466939-05:00","owner":{"pid":5969,"name":"claude"}}]}"#;

    #[test]
    fn a_tab_s_state_is_read_from_its_program_status() {
        assert_eq!(
            parse_program_state(WORKING).unwrap(),
            Some("working".to_string())
        );
    }

    #[test]
    fn a_tab_that_reports_nothing_has_no_state() {
        assert_eq!(parse_program_state(r#"{"records":[]}"#).unwrap(), None);
    }

    #[test]
    fn a_program_status_that_is_not_json_is_an_error() {
        assert!(parse_program_state("Error: no block").is_err());
    }

    #[test]
    fn each_labelled_tab_is_paired_with_the_pane_it_has_focused() {
        let listing = r#"{"session_id":"session:01a17aa1-051b-7b98-a328-ba981c77fd28","windows":[{"window_id":"window:1","label":"tui","focused_block_id":"block:a"},{"window_id":"window:2","focused_block_id":"block:b"},{"window_id":"window:3","label":"hub#12 (alice): review-code","focused_block_id":"block:c"}]}"#;
        assert_eq!(
            parse_tab_blocks(listing).unwrap(),
            vec![
                ("tui".to_string(), Some("block:a".to_string())),
                (
                    "hub#12 (alice): review-code".to_string(),
                    Some("block:c".to_string())
                ),
            ]
        );
    }

    /// `rex ls --json` as Rex printed it on 2026-12-16, with an escaped `&` in one label.
    const SESSIONS: &str = r#"{
  "sessions": [
    {"session_id": "session:01a22d22-b030-7ad5-8ff5-ff34fb1df464", "label": "PRs"},
    {"session_id": "session:01a25cba-a6e1-7d6d-a038-e5b2234f5377", "label": "Research \u0026 Design"}
  ]
}"#;

    #[test]
    fn every_session_rex_lists_is_read_with_its_label() {
        let sessions = parse_sessions(SESSIONS).unwrap();
        let read: Vec<(&str, &str)> = sessions
            .iter()
            .map(|(id, label)| (id.as_str(), label.as_str()))
            .collect();
        assert_eq!(
            read,
            vec![
                ("session:01a22d22-b030-7ad5-8ff5-ff34fb1df464", "PRs"),
                (
                    "session:01a25cba-a6e1-7d6d-a038-e5b2234f5377",
                    "Research & Design"
                ),
            ]
        );
    }

    #[test]
    fn a_session_listing_without_sessions_is_refused() {
        assert!(parse_sessions("{}").is_err());
    }
}
