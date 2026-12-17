//! What an agent session hub starts on its own may not do without a keypress (decision 036).
//!
//! The session runs in auto mode and reads text other people wrote, so the commands its skill
//! uses to post or push are held for my approval: Claude Code asks before each one runs, whatever
//! allow rules my own settings hold, while these rules hold no read.

/// The Claude Code permission rules an unattended session starts with.
///
/// Each is a Bash rule. A rule ending in `:*` matches its words alone or followed by a space and anything,
/// and a `*` in the middle matches any arguments between, both checked with `claude -p` on
/// 2026-12-16. The rules cover the commands a skill posts or pushes with; a session steered by
/// text it read could still send through one they do not name, and auto mode's classifier is the
/// only check left there (decision 036). That includes a `gh api` call that posts by passing
/// fields without naming a method: a pattern cannot tell it from a read that passes fields with
/// `-X GET`, and a `*` matches across `;` and `|`, so a rule for it held reads too.
pub(crate) const ASK_RULES: &[&str] = &[
    "Bash(gh pr comment:*)",
    "Bash(gh pr review:*)",
    "Bash(gh pr edit:*)",
    "Bash(gh pr merge:*)",
    "Bash(gh pr close:*)",
    "Bash(gh pr ready:*)",
    "Bash(gh pr create:*)",
    "Bash(gh issue comment:*)",
    "Bash(gh issue create:*)",
    "Bash(gh issue edit:*)",
    "Bash(gh issue close:*)",
    "Bash(gh api*-X POST*)",
    "Bash(gh api*-X PATCH*)",
    "Bash(gh api*-X PUT*)",
    "Bash(gh api*-X DELETE*)",
    "Bash(gh api*--method POST*)",
    "Bash(gh api*--method PATCH*)",
    "Bash(gh api*--method PUT*)",
    "Bash(gh api*--method DELETE*)",
    "Bash(gh api graphql *mutation*)",
    "Bash(*post_review.py*--post*)",
    "Bash(*reply_to_comment.py*)",
    "Bash(git push:*)",
    "Bash(git -C * push*)",
];

/// The `--settings` value an unattended session starts with: [`ASK_RULES`] as Claude Code's
/// `permissions.ask`.
pub(crate) fn settings() -> String {
    serde_json::json!({ "permissions": { "ask": ASK_RULES } }).to_string()
}

#[cfg(test)]
mod tests {
    use super::{settings, ASK_RULES};

    /// The rules, written out as each one is meant: the commands review-code and gh use to post or
    /// push. Prefix rules match at a word boundary, so `gh pr comment:*` holds `gh pr comment 5`
    /// but not `gh pr commentary`, and a `*` in the middle matches any arguments between.
    #[test]
    fn an_unattended_session_is_held_before_each_way_it_could_post_or_push() {
        assert_eq!(
            ASK_RULES,
            &[
                "Bash(gh pr comment:*)",
                "Bash(gh pr review:*)",
                "Bash(gh pr edit:*)",
                "Bash(gh pr merge:*)",
                "Bash(gh pr close:*)",
                "Bash(gh pr ready:*)",
                "Bash(gh pr create:*)",
                "Bash(gh issue comment:*)",
                "Bash(gh issue create:*)",
                "Bash(gh issue edit:*)",
                "Bash(gh issue close:*)",
                "Bash(gh api*-X POST*)",
                "Bash(gh api*-X PATCH*)",
                "Bash(gh api*-X PUT*)",
                "Bash(gh api*-X DELETE*)",
                "Bash(gh api*--method POST*)",
                "Bash(gh api*--method PATCH*)",
                "Bash(gh api*--method PUT*)",
                "Bash(gh api*--method DELETE*)",
                "Bash(gh api graphql *mutation*)",
                "Bash(*post_review.py*--post*)",
                "Bash(*reply_to_comment.py*)",
                "Bash(git push:*)",
                "Bash(git -C * push*)",
            ]
        );
    }

    #[test]
    fn the_rules_reach_claude_code_as_its_ask_permissions() {
        let parsed: serde_json::Value = serde_json::from_str(&settings()).unwrap();
        let ask: Vec<&str> = parsed["permissions"]["ask"]
            .as_array()
            .unwrap()
            .iter()
            .map(|rule| rule.as_str().unwrap())
            .collect();
        assert_eq!(ask, ASK_RULES);
        assert_eq!(parsed.as_object().unwrap().len(), 1, "{parsed}");
    }

    /// Runs Claude Code itself with these settings in auto mode, my own user settings loaded as a
    /// real session loads them, against stand-in `gh`, `git` and `uv` first on `PATH`, so nothing
    /// reaches GitHub. Every posting command must be held and every read must run, including reads
    /// that pass fields with `-X GET` and reads chained with `;` and `|`; a command the session
    /// neither ran nor was refused fails the test, since it shows nothing about the rule. A `gh api`
    /// post that passes fields without naming a method is left out, because no rule holds it and
    /// whether auto mode's classifier lets it run is not this test's question.
    ///
    /// Ignored by default because it needs Claude Code and spends usage. Run it with
    /// `cargo test -p hub-tui unattended -- --ignored` after changing [`ASK_RULES`].
    #[test]
    #[ignore = "runs Claude Code and spends usage"]
    fn claude_code_holds_every_post_and_push_and_runs_every_read() {
        use std::os::unix::fs::PermissionsExt as _;

        let held = [
            "gh pr comment 5 --body-file x.md",
            "gh pr review 5 --approve",
            "gh api repos/o/r/pulls/5 -X PATCH -f title=t",
            "gh api -X DELETE repos/o/r/issues/comments/7",
            "gh api --method POST repos/o/r/issues/5/comments -f body=hi",
            "gh api graphql -f query='mutation { addComment(input:{}) { clientMutationId } }'",
            "uv run /skills/review-code/scripts/post_review.py 5 r.json --repo o/r --post",
            "uv run /skills/review-code/scripts/post_review.py --post 5 r.json --repo o/r",
            "git push origin HEAD:feat",
            "git -C /tmp/wt push origin HEAD:feat",
        ];
        let run = [
            "gh pr view 5 --json title",
            "gh api repos/o/r/pulls/5",
            "gh api graphql -f query='{ viewer { login } }'",
            "gh api search/code -X GET -f q='resource_manager repo:o/r' -q '.items[].path'",
            "gh api repos/o/r/git/trees/HEAD -q '.tree[].path' | grep src; gh api search/code -X GET -f q=x",
            "uv run /skills/review-code/scripts/post_review.py 5 r.json --repo o/r",
        ];
        let dir = std::env::temp_dir().join(format!("hub-ask-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let ran = dir.join("ran");
        for tool in ["gh", "git", "uv"] {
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
                &settings(),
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
