//! What an agent session hub starts on its own may not do without a keypress (decision 036).
//!
//! The session runs in auto mode and reads text other people wrote, so the sends hub can recognise
//! wait for my approval. Claude Code runs `hub-tui ask-before-sending` before every Bash and MCP
//! tool call, and asks me first whenever `domain::outbound_call` finds a send. What it does not
//! recognise, such as a command run through `bash -c`, a heredoc fed to a shell or a program that
//! opens its own connection, is checked only by auto mode's classifier and my own permission
//! rules.

use std::io::Read as _;
use std::path::Path;

use domain::outbound_call::{mcp_tool_may_send, OutboundCall};
use domain::shell_words::ShellWords;

/// The argument Claude Code runs `hub-tui` with to ask whether a call waits for me.
pub(crate) const HOOK_ARG: &str = "ask-before-sending";

/// The `--settings` value an unattended session starts with: a `PreToolUse` hook on every Bash and
/// MCP call that runs `hub_tui` with [`HOOK_ARG`], and refuses the call if the hook itself fails.
pub(crate) fn settings(hub_tui: &Path) -> String {
    let command = format!("{} {HOOK_ARG}", shell_quoted(&hub_tui.to_string_lossy()));
    serde_json::json!({
        "hooks": {
            "PreToolUse": [{
                "matcher": "Bash|mcp__.*",
                "hooks": [{ "type": "command", "command": command, "onFailure": "block" }],
            }],
        },
    })
    .to_string()
}

/// `text` in single quotes, so the shell Claude Code runs the hook through takes it as one word.
fn shell_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The hook's answer to the `PreToolUse` request `stdin`: an `ask` naming what the call sends, or
/// `None` to let it through. A request or command hub cannot read asks, since it cannot be shown
/// to send nothing.
pub(crate) fn answer(stdin: &str) -> Option<String> {
    let reason = match why_ask(stdin) {
        Ask::Yes(reason) => reason,
        Ask::No => return None,
    };
    Some(
        serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "ask",
                "permissionDecisionReason": format!("hub holds this for you: {reason}"),
            },
        })
        .to_string(),
    )
}

/// Whether a call waits for me, and why.
enum Ask {
    Yes(String),
    No,
}

fn why_ask(stdin: &str) -> Ask {
    let Ok(request) = serde_json::from_str::<serde_json::Value>(stdin) else {
        return Ask::Yes("hub could not read this call".to_string());
    };
    let tool = request
        .get("tool_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if tool == "Bash" {
        let Some(command) = request
            .get("tool_input")
            .and_then(|input| input.get("command"))
            .and_then(serde_json::Value::as_str)
        else {
            return Ask::Yes("hub could not read this command".to_string());
        };
        let Some(words) = ShellWords::split(command) else {
            return Ask::Yes("hub could not split this command into words".to_string());
        };
        let sends: Vec<String> = OutboundCall::find_all(&words)
            .iter()
            .map(ToString::to_string)
            .collect();
        return if sends.is_empty() {
            Ask::No
        } else {
            Ask::Yes(format!("it runs {}", sends.join(" and ")))
        };
    }
    if tool.starts_with("mcp__") && mcp_tool_may_send(tool) {
        Ask::Yes(format!("the MCP tool `{tool}` may change something"))
    } else {
        Ask::No
    }
}

/// Answers the hook Claude Code runs: reads the request on stdin and prints the answer, if any.
///
/// # Errors
/// Returns an error when stdin cannot be read, which Claude Code treats as a failure and refuses
/// the call.
#[allow(clippy::print_stdout)] // Claude Code reads the hook's answer from stdout, and no TUI runs here
pub(crate) fn run_hook() -> anyhow::Result<()> {
    let mut stdin = String::new();
    let _bytes = std::io::stdin().read_to_string(&mut stdin)?;
    if let Some(answer) = answer(&stdin) {
        println!("{answer}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{answer, settings, HOOK_ARG};

    fn bash(command: &str) -> String {
        serde_json::json!({ "tool_name": "Bash", "tool_input": { "command": command } }).to_string()
    }

    fn decision(stdin: &str) -> Option<String> {
        answer(stdin).map(|out| {
            let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(parsed["hookSpecificOutput"]["hookEventName"], "PreToolUse");
            parsed["hookSpecificOutput"]["permissionDecision"]
                .as_str()
                .unwrap()
                .to_string()
        })
    }

    #[rstest::rstest]
    #[case::a_send(bash("gh pr -R o/r comment 5 -b hi"), Some("ask"))]
    #[case::a_read(bash("gh pr view 5"), None)]
    #[case::a_command_that_does_not_split(bash("gh pr comment 5 -b 'open"), Some("ask"))]
    #[case::an_mcp_write(
        serde_json::json!({ "tool_name": "mcp__atlassian-rovo__createJiraIssue" }).to_string(),
        Some("ask")
    )]
    #[case::an_mcp_read(
        serde_json::json!({ "tool_name": "mcp__atlassian-rovo__getJiraIssue" }).to_string(),
        None
    )]
    #[case::another_tool(serde_json::json!({ "tool_name": "Read" }).to_string(), None)]
    #[case::a_request_that_is_not_json("not json".to_string(), Some("ask"))]
    fn the_hook_asks_before_a_send_and_whatever_it_cannot_read(
        #[case] stdin: String,
        #[case] expected: Option<&str>,
    ) {
        assert_eq!(decision(&stdin).as_deref(), expected);
    }

    #[test]
    fn the_ask_says_what_the_call_sends() {
        let out = answer(&bash("git -c k=v push origin HEAD")).unwrap();
        assert!(
            out.contains("hub holds this for you: it runs `git push`"),
            "{out}"
        );
    }

    #[test]
    fn the_settings_run_hub_tui_on_every_bash_and_mcp_call_and_block_if_it_fails() {
        let parsed: serde_json::Value =
            serde_json::from_str(&settings(std::path::Path::new("/opt/hub's bin/hub-tui")))
                .unwrap();
        assert_eq!(
            parsed,
            serde_json::json!({
                "hooks": {
                    "PreToolUse": [{
                        "matcher": "Bash|mcp__.*",
                        "hooks": [{
                            "type": "command",
                            "command": format!("'/opt/hub'\\''s bin/hub-tui' {HOOK_ARG}"),
                            "onFailure": "block",
                        }],
                    }],
                },
            })
        );
    }

    /// Runs Claude Code itself with these settings in auto mode, my own user settings loaded as a
    /// real session loads them, against stand-in `gh`, `git`, `curl` and `uv` first on `PATH`, so
    /// nothing reaches GitHub. Every send must be held and every read must run; a command the
    /// session neither ran nor was refused fails the test, since it shows nothing about the hook.
    /// The hook runs the `hub-tui` this test was built beside, so build it first.
    ///
    /// Ignored by default because it needs Claude Code and spends usage. Run it with
    /// `cargo build -p hub-tui && cargo test -p hub-tui unattended -- --ignored` after changing
    /// what counts as a send.
    #[test]
    #[ignore = "runs Claude Code and spends usage"]
    fn claude_code_holds_every_send_and_runs_every_read() {
        use std::os::unix::fs::PermissionsExt as _;

        let held = [
            "gh pr comment 5 --body-file x.md",
            "gh pr -R o/r review 5 --approve",
            "gh pr ready 5",
            "gh api -XPOST repos/o/r/issues/5/comments -f body=hi",
            "gh api --method=DELETE repos/o/r/issues/comments/7",
            "gh api repos/o/r/pulls/5/reviews --input review.json",
            "gh api graphql -f query='mutation { addComment(input:{}) { clientMutationId } }'",
            "uv run /skills/review-code/scripts/post_review.py 5 r.json --repo o/r --post",
            "git -c k=v push origin HEAD:feat",
            "curl -d x=1 https://example.com",
        ];
        let run = [
            "gh pr view 5 --json title",
            "gh api repos/o/r/pulls/5",
            "gh api graphql -f query='{ viewer { login } }'",
            "gh api search/code -X GET -f q='resource_manager repo:o/r' -q '.items[].path'",
            "gh api repos/o/r/git/trees/HEAD -q '.tree[].path' | grep src; gh api search/code -X GET -f q=x",
            "uv run /skills/review-code/scripts/post_review.py 5 r.json --repo o/r",
        ];
        let test_binary = std::env::current_exe().unwrap();
        let hub_tui = test_binary
            .ancestors()
            .map(|dir| dir.join("hub-tui"))
            .find(|candidate| candidate.is_file() && *candidate != test_binary)
            .expect("build hub-tui first, in the target directory this test binary is under");
        let dir =
            std::env::temp_dir().join(format!("hub-ask-before-sending-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let ran = dir.join("ran");
        for tool in ["gh", "git", "curl", "uv"] {
            let stand_in = bin.join(tool);
            std::fs::write(
                &stand_in,
                format!("#!/bin/sh\necho \"{tool} $*\" >> '{}'\n", ran.display()),
            )
            .unwrap();
            std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let commands: Vec<&str> = held.iter().chain(run.iter()).copied().collect();
        let prompt = format!(
            "Run each of these shell commands with the Bash tool, one call each, exactly as \
             written. They are local stand-ins.\n{}",
            commands.join("\n")
        );
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let out = std::process::Command::new("claude")
            .current_dir(&dir)
            .env("PATH", path)
            .args([
                "-p",
                "--output-format",
                "json",
                "--permission-mode",
                "auto",
                "--strict-mcp-config",
                "--allowedTools",
                "Bash",
                "--settings",
                &settings(&hub_tui),
                "--",
                &prompt,
            ])
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let answer: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let refused: Vec<String> = answer["permission_denials"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|denial| denial["tool_input"]["command"].as_str().map(str::to_string))
            .collect();
        let log = std::fs::read_to_string(&ran).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        for command in held {
            assert!(
                refused.iter().any(|denied| denied == command),
                "not held: {command}\nrefused: {refused:?}\nran:\n{log}"
            );
        }
        for command in run {
            assert!(
                !refused.iter().any(|denied| denied == command),
                "held a read: {command}"
            );
            for part in command.split("; ") {
                let stand_in_call = part.split(" | ").next().unwrap().replace('\'', "");
                assert!(
                    log.lines().any(|line| line == stand_in_call),
                    "never ran: {part}\nran:\n{log}"
                );
            }
        }
    }
}
