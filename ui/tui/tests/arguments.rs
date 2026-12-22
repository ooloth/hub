//! `hub-tui`'s arguments, run as the real binary: each is parsed before anything loads, and an
//! argument it does not know stops it rather than starting the TUI.
//!
//! Each run is in an empty folder, so a TUI that started anyway would stop at the missing
//! `hub.toml` instead of resolving credentials.
#![allow(
    clippy::unwrap_used,
    reason = "an integration test crate is test code throughout, helpers included"
)]

use std::io::Write as _;
use std::process::{Command, Output, Stdio};

fn hub_tui(args: &[&str], stdin: &str) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_hub-tui"))
        .args(args)
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn help_prints_usage_without_starting_the_tui() {
    let out = hub_tui(&["--help"], "");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(stdout.contains("Usage"), "{stdout}");
}

#[test]
fn an_unknown_argument_is_refused_without_starting_the_tui() {
    let out = hub_tui(&["remove-worktree-if-unusd", "a", "b"], "");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{out:?}");
    assert!(!stderr.contains("hub.toml"), "it started the TUI: {stderr}");
    assert!(stderr.contains("remove-worktree-if-unusd"), "{stderr}");
}

/// The hook answers a read with nothing and a send with an ask, as Claude Code runs it.
#[test]
fn the_hook_answers_through_the_binary() {
    let request =
        |command: &str| format!(r#"{{"tool_name":"Bash","tool_input":{{"command":"{command}"}}}}"#);

    let read = hub_tui(&["ask-before-sending"], &request("gh pr view 5"));
    assert!(read.status.success(), "{read:?}");
    assert_eq!(String::from_utf8_lossy(&read.stdout), "");

    let send = hub_tui(&["ask-before-sending"], &request("gh pr comment 5 -b hi"));
    assert!(send.status.success(), "{send:?}");
    assert!(
        String::from_utf8_lossy(&send.stdout).contains(r#""permissionDecision":"ask""#),
        "{send:?}"
    );
}
