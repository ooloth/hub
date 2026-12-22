use std::fmt;

use crate::publishing_call::{gh_invocations, is_operator};
use crate::shell_words::{ShellWords, Word};

mod gh_api;
mod skill_script;

use gh_api::GhApiCall;
use skill_script::skill_script;

/// A command a session runs that sends something to another system, or that hub cannot show sends
/// nothing, so an automatic session waits for my keypress before it runs (decision 036).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OutboundCall {
    /// A `gh` call.
    Gh {
        /// The call named as [`action_name`] names it, such as `pr ready` or `api`.
        action: String,
    },
    /// `git push`, whatever global options come before it.
    GitPush,
    /// `curl` or `wget` with a body or a method other than GET, named by the program.
    Http(String),
    /// An `acli` call that changes something.
    Acli,
    /// A skill's own script that hub does not know to send nothing, named, since it can call `gh`
    /// where no hook sees it.
    SkillScript(String),
}

impl fmt::Display for OutboundCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Gh { action } => write!(f, "`gh {action}`, which hub does not know to be a read"),
            Self::GitPush => write!(f, "`git push`"),
            Self::Http(program) => write!(f, "`{program}` with a body or a write method"),
            Self::Acli => write!(f, "an `acli` call that changes something"),
            Self::SkillScript(script) => write!(f, "`{script}`, a skill script that may write"),
        }
    }
}

impl OutboundCall {
    /// Every call in `words` that sends something, or that cannot be shown to send nothing, such as
    /// a GraphQL query read from a file.
    #[must_use]
    pub fn find_all(words: &ShellWords) -> Vec<Self> {
        words
            .words
            .split(is_operator)
            .flat_map(in_one_command)
            .collect()
    }
}

/// The sends in one command, between shell operators.
fn in_one_command(command: &[Word]) -> Vec<OutboundCall> {
    if !runs_its_arguments(command) {
        return Vec::new();
    }
    let gh = gh_invocations(command)
        .into_iter()
        .filter_map(|invocation| gh_send(&invocation));
    let other = command
        .iter()
        .enumerate()
        .find_map(|(at, word)| program(word).map(|name| (at, name)))
        .and_then(|(at, name)| {
            let args = command.get(at + 1..).unwrap_or_default();
            match name {
                "git" => pushes(args).then_some(OutboundCall::GitPush),
                "curl" | "wget" if http_sends(name, args) => {
                    Some(OutboundCall::Http(name.to_string()))
                }
                "acli" => acli_changes(args).then_some(OutboundCall::Acli),
                _ => None,
            }
        });
    gh.chain(other).chain(skill_script(command)).collect()
}

/// Whether `command`'s program may run its arguments as a program or read them as a script. The
/// program is its first word after any `VAR=value` assignments, by name or by path, and only
/// programs known to treat their arguments as text, such as `rg` or `echo`, run none.
fn runs_its_arguments(command: &[Word]) -> bool {
    const TEXT_ONLY: &[&str] = &[
        "rg", "grep", "egrep", "fgrep", "cat", "echo", "printf", "head", "tail", "wc", "cut", "tr",
        "uniq", "ls", "jq",
    ];
    let program = command
        .iter()
        .map(|word| word.text.as_str())
        .find(|text| !is_assignment(text));
    match program {
        Some(program) => !TEXT_ONLY.contains(&program.rsplit('/').next().unwrap_or_default()),
        None => true,
    }
}

/// Whether `text` is a shell variable assignment, `NAME=value`.
fn is_assignment(text: &str) -> bool {
    text.split_once('=').is_some_and(|(name, _value)| {
        name.chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The send `gh <invocation>` makes, if it makes one. `api` sends by its method and body; any
/// other action sends unless hub knows it only reads.
fn gh_send(invocation: &[Word]) -> Option<OutboundCall> {
    let group = invocation.first()?;
    let sends = match group.text.as_str() {
        "api" => GhApiCall::parse(invocation.get(1..).unwrap_or_default()).sends(),
        _ => !only_reads(invocation),
    };
    sends.then(|| OutboundCall::Gh {
        action: action_name(invocation),
    })
}

/// Whether `gh <invocation>` is one of the reads sessions run. A word that expands is never
/// known, so it reads as a send.
fn only_reads(invocation: &[Word]) -> bool {
    let word = |at: usize| {
        invocation
            .get(at)
            .filter(|word| !word.expands)
            .map(|word| word.text.as_str())
    };
    matches!(
        (word(0), word(1)),
        (Some("--help" | "-h" | "--version" | "search" | "status"), _)
            | (
                Some("pr"),
                Some("view" | "diff" | "checks" | "list" | "status")
            )
            | (Some("issue"), Some("view" | "list" | "status"))
            | (Some("repo" | "run"), Some("view"))
            | (Some("run"), Some("list"))
    )
}

/// The group and action an invocation names, as written, for the prompt. `api`'s next word is
/// its endpoint, not an action.
fn action_name(invocation: &[Word]) -> String {
    let words = match invocation.first() {
        Some(group) if group.text == "api" => 1,
        _ => 2,
    };
    invocation
        .iter()
        .take(words)
        .map(|word| word.text.as_str())
        .take_while(|text| !text.starts_with('-'))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Which of the programs other than `gh` that can send `word` runs, by name or by path.
fn program(word: &Word) -> Option<&'static str> {
    let name = word.text.rsplit('/').next().unwrap_or_default();
    ["git", "curl", "wget", "acli"]
        .into_iter()
        .find(|program| *program == name)
}

/// Whether `git` with these arguments pushes: its first word that is not a global option is
/// `push`.
fn pushes(args: &[Word]) -> bool {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.text.as_str() {
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--exec-path" => {
                let _value = words.next();
            }
            text if text.starts_with('-') => {}
            text => return text == "push",
        }
    }
    false
}

/// Whether `curl` or `wget`, as `name` says, sends a body or uses a write method.
fn http_sends(name: &str, args: &[Word]) -> bool {
    match name {
        "curl" => curl_sends(args),
        _ => wget_sends(args),
    }
}

/// Whether `curl` with these arguments sends a body or uses a method other than GET or HEAD.
fn curl_sends(args: &[Word]) -> bool {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        let method = match text {
            "-X" | "--request" => words.next().map(|value| value.text.as_str()),
            _ if text.starts_with("--request=") => text.strip_prefix("--request="),
            _ if text.len() > 2 && text.starts_with("-X") => text.strip_prefix("-X"),
            _ => None,
        };
        if let Some(method) = method {
            if !is_read_method(method) {
                return true;
            }
            continue;
        }
        let body = matches!(
            text,
            "-d" | "-F" | "-T" | "--form" | "--form-string" | "--upload-file" | "--json"
        ) || text.starts_with("--data")
            || text.starts_with("--json=")
            || (text.len() > 2 && (text.starts_with("-d") || text.starts_with("-F")));
        if body {
            return true;
        }
    }
    false
}

/// Whether `wget` with these arguments sends a body or uses a method other than GET or HEAD.
fn wget_sends(args: &[Word]) -> bool {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if ["--post-data", "--post-file", "--body-data", "--body-file"]
            .iter()
            .any(|flag| text == *flag || text.starts_with(&format!("{flag}=")))
        {
            return true;
        }
        let method = match text {
            "--method" => words.next().map(|value| value.text.as_str()),
            _ => text.strip_prefix("--method="),
        };
        if method.is_some_and(|method| !is_read_method(method)) {
            return true;
        }
    }
    false
}

const fn is_read_method(method: &str) -> bool {
    method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD")
}

/// Whether `acli` with these arguments may change something: its subcommand words, before the
/// first flag, name a change, or name nothing hub knows to be a read.
fn acli_changes(args: &[Word]) -> bool {
    const CHANGES: &[&str] = &[
        "create",
        "edit",
        "update",
        "delete",
        "transition",
        "assign",
        "add",
        "archive",
        "unarchive",
        "move",
        "link",
        "remove",
        "set",
        "clone",
    ];
    const READS: &[&str] = &["view", "search", "list", "get", "show"];
    let subcommand: Vec<&str> = args
        .iter()
        .map(|word| word.text.as_str())
        .take_while(|text| !text.starts_with('-'))
        .collect();
    if subcommand.iter().any(|word| CHANGES.contains(word)) {
        return true;
    }
    !subcommand.iter().any(|word| READS.contains(word))
}

/// Whether the MCP tool `tool`, as Claude Code names it (`mcp__<server>__<name>`), may change
/// something.
///
/// A tool counts as a read only when its name is `get`, `search`, `lookup` or `fetch`, alone or
/// followed by an uppercase letter or `_`. Every read tool of the MCP server this rule was checked
/// against follows it but one, which is treated as a send. Any other name, including a verb nobody
/// has seen, may change something.
#[must_use]
pub fn mcp_tool_may_send(tool: &str) -> bool {
    let Some(name) = tool
        .strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
        .map(|(_server, name)| name)
    else {
        return true;
    };
    let is_read = ["get", "search", "lookup", "fetch"].iter().any(|verb| {
        name.strip_prefix(verb).is_some_and(|rest| {
            rest.chars()
                .next()
                .is_none_or(|next| next.is_ascii_uppercase() || next == '_')
        })
    });
    !is_read
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use rstest::rstest;

    use super::*;

    fn gh(action: &str) -> OutboundCall {
        OutboundCall::Gh {
            action: action.to_string(),
        }
    }

    fn calls(command: &str) -> Vec<OutboundCall> {
        OutboundCall::find_all(&ShellWords::split(command).unwrap())
    }

    #[rstest]
    #[case::gh_api_joined_method("gh api -XPOST repos/o/r/issues", gh("api"))]
    #[case::gh_api_method_with_equals("gh api --method=POST repos/o/r/issues", gh("api"))]
    #[case::gh_repo_before_the_action("gh pr -R o/r comment 5 -b body", gh("pr comment"))]
    #[case::gh_api_input_with_no_method(
        "gh api repos/o/r/pulls/1/reviews --input review.json",
        gh("api")
    )]
    #[case::gh_api_fields_with_no_method(
        "gh api repos/o/r/issues/1/comments -f body=hi",
        gh("api")
    )]
    #[case::gh_graphql_mutation(
        "gh api graphql -f query='mutation { addComment(input: {}) { clientMutationId } }'",
        gh("api")
    )]
    #[case::gh_graphql_query_from_a_file("gh api graphql -F query=@m.graphql", gh("api"))]
    #[case::gh_graphql_from_an_input_body("gh api graphql --input body.json", gh("api"))]
    #[case::gh_gist("gh gist create notes.md", gh("gist create"))]
    #[case::gh_reopen("gh pr reopen 5", gh("pr reopen"))]
    #[case::git_push("git push origin HEAD:main", OutboundCall::GitPush)]
    #[case::git_push_after_a_config_option("git -c k=v push origin HEAD", OutboundCall::GitPush)]
    #[case::git_push_in_another_directory("git -C /tmp/x push", OutboundCall::GitPush)]
    #[case::git_push_with_a_git_dir("git --git-dir=/tmp/x/.git push", OutboundCall::GitPush)]
    #[case::git_push_by_path("/usr/bin/git push", OutboundCall::GitPush)]
    #[case::curl_data("curl -d x=1 https://example.com", OutboundCall::Http("curl".to_string()))]
    #[case::curl_joined_method("curl -XPOST https://example.com", OutboundCall::Http("curl".to_string()))]
    #[case::curl_long_data("curl --data-binary @f https://example.com", OutboundCall::Http("curl".to_string()))]
    #[case::curl_json("curl --json '{}' https://example.com", OutboundCall::Http("curl".to_string()))]
    #[case::curl_form("curl -F f=@x https://example.com", OutboundCall::Http("curl".to_string()))]
    #[case::wget_post("wget --post-data=a https://example.com", OutboundCall::Http("wget".to_string()))]
    #[case::wget_method("wget --method=PUT https://example.com", OutboundCall::Http("wget".to_string()))]
    #[case::acli_create_with_a_read_word_later(
        "acli jira workitem create --summary list",
        OutboundCall::Acli
    )]
    #[case::acli_comment("acli jira workitem comment create --body x", OutboundCall::Acli)]
    #[case::acli_transition(
        "acli jira workitem transition --key K-1 --status Done",
        OutboundCall::Acli
    )]
    #[case::after_an_operator("cd x && git push", OutboundCall::GitPush)]
    #[case::review_post("uv run /skills/review-code/scripts/post_review.py 5 r.json --repo o/r --post", OutboundCall::SkillScript("post_review.py".to_string()))]
    #[case::review_post_flag_first("uv run /s/post_review.py --post 5 r.json", OutboundCall::SkillScript("post_review.py".to_string()))]
    #[case::comment_reply("uv run /s/reply_to_comment.py 5 123 reply.md", OutboundCall::SkillScript("reply_to_comment.py".to_string()))]
    #[case::gh_pr_ready("gh pr ready 5", gh("pr ready"))]
    #[case::gh_pr_update_branch("gh pr update-branch 5", gh("pr update-branch"))]
    #[case::gh_workflow_run("gh workflow run deploy.yml", gh("workflow run"))]
    #[case::gh_secret_set("gh secret set TOKEN -b x", gh("secret set"))]
    #[case::gh_issue_delete("gh issue delete 5 --yes", gh("issue delete"))]
    #[case::gh_alias("gh c 5 -b hi", gh("c 5"))]
    #[case::gh_expanding_group("gh $CMD view 5", gh("$CMD view"))]
    #[case::gh_api_method_delete("gh api --method DELETE repos/o/r/issues/comments/7", gh("api"))]
    #[case::merge_script("uv run /skills/merge-and-verify/scripts/merge.py 5 --repo o/r --head abc", OutboundCall::SkillScript("merge.py".to_string()))]
    #[case::review_post_by_relative_path("uv run post_review.py 5 r.json --post", OutboundCall::SkillScript("post_review.py".to_string()))]
    #[case::merge_script_by_relative_path("python3 merge.py 5 --repo o/r", OutboundCall::SkillScript("merge.py".to_string()))]
    #[case::unknown_skill_script(
        "uv run /x/.claude/skills/foo/scripts/new_thing.py 5",
        OutboundCall::SkillScript("new_thing.py".to_string())
    )]
    #[case::gh_through_xargs("xargs gh pr merge 5", gh("pr merge"))]
    #[case::gh_through_env("env gh pr ready 5", gh("pr ready"))]
    #[case::gh_after_an_assignment("FOO=1 gh pr ready 5", gh("pr ready"))]
    #[case::gh_in_a_command_substitution("echo $(gh pr merge 5)", gh("pr merge"))]
    #[case::gh_auth_status("gh auth status", gh("auth status"))]
    #[case::gh_auth_status_printing_the_token("gh auth status -t", gh("auth status"))]
    #[case::gh_auth_status_showing_the_token("gh auth status --show-token", gh("auth status"))]
    #[case::gh_api_post_with_a_preview_named_graphql(
        "gh api repos/o/r/issues/1/comments -f body=x -f query={a} -p graphql",
        gh("api")
    )]
    #[case::gh_api_post_with_a_jq_named_graphql(
        "gh api repos/o/r/issues/1/comments -f body=x -f query={a} --jq graphql",
        gh("api")
    )]
    #[case::gh_api_method_in_a_short_flag_cluster(
        "gh api -iX PUT repos/o/r/pulls/5/merge",
        gh("api")
    )]
    #[case::gh_api_unquoted_expansion("gh api repos/o/r/pulls/1 $ARGS", gh("api"))]
    #[case::gh_api_unknown_flag("gh api --some-unknown-flag repos/o/r", gh("api"))]
    fn a_command_that_sends_is_found(#[case] command: &str, #[case] expected: OutboundCall) {
        assert_eq!(calls(command), vec![expected]);
    }

    #[rstest]
    #[case::gh_view("gh pr view 5 --json title")]
    #[case::gh_api_read("gh api repos/o/r/pulls/5")]
    #[case::gh_api_explicit_get("gh api -X GET search/code -f q=alpha")]
    #[case::gh_graphql_query("gh api graphql -f query='{ viewer { login } }'")]
    #[case::gh_graphql_named_query(
        "gh api graphql -f query='query($n: Int!) { viewer { login } }' -F n=1"
    )]
    #[case::git_fetch("git fetch origin")]
    #[case::git_log_in_another_directory("git -C x log --oneline")]
    #[case::git_commit_message_naming_push("git commit -m 'push it'")]
    #[case::curl_get("curl -sS https://example.com")]
    #[case::curl_explicit_get("curl -X GET https://example.com")]
    #[case::wget_get("wget https://example.com")]
    #[case::acli_view("acli jira workitem view K-1")]
    #[case::acli_search("acli jira workitem search --jql 'project = K'")]
    #[case::python("python3 -c 'print(1)'")]
    #[case::review_dry_run("uv run /s/post_review.py 5 r.json --repo o/r")]
    #[case::gh_pr_diff("gh pr diff 5")]
    #[case::gh_pr_checks("gh pr checks 5")]
    #[case::gh_pr_list("gh pr list --state open")]
    #[case::gh_pr_status("gh pr status")]
    #[case::gh_issue_view("gh issue view 5 --json title,body,comments")]
    #[case::gh_issue_list("gh issue list -R o/r --limit 300")]
    #[case::gh_issue_status("gh issue status")]
    #[case::gh_repo_view("gh repo view o/r --json viewerPermission")]
    #[case::gh_run_view("gh run view 123 --log-failed")]
    #[case::gh_run_list("gh run list --branch main")]
    #[case::gh_search("gh search prs --author @me")]
    #[case::gh_status("gh status")]
    #[case::gh_version("gh --version")]
    #[case::merge_check_only("uv run /s/merge.py 5 --repo o/r --head abc --check-only")]
    #[case::review_read_script("uv run /skills/review-code/scripts/base_moved.py 5 --repo o/r")]
    #[case::review_dry_run_in_a_skill(
        "uv run /x/.claude/skills/review-code/scripts/post_review.py 5 r.json"
    )]
    #[case::merge_check_only_in_a_skill(
        "uv run /x/.claude/skills/merge-and-verify/scripts/merge.py 5 --check-only"
    )]
    #[case::rg_naming_gh("rg -n gh src")]
    #[case::grep_naming_gh("grep -rn gh docs")]
    #[case::echo_naming_git_push("echo git push")]
    #[case::cat_of_a_skill_script("cat merge.py")]
    #[case::gh_graphql_query_without_spaces("gh api graphql -f query='{viewer{login}}'")]
    #[case::gh_api_read_of_a_pull_request("gh api repos/o/r/pulls/1")]
    #[case::gh_api_read_with_a_header_and_jq(
        "gh api repos/o/r/pulls/1 -H 'Accept: application/vnd.github.html+json' -q .body_html"
    )]
    #[case::gh_api_read_with_jq("gh api user -q .login")]
    #[case::gh_api_quoted_expanding_endpoint("gh api \"repos/$REPO/pulls\"")]
    fn a_read_sends_nothing(#[case] command: &str) {
        assert_eq!(calls(command), Vec::<OutboundCall>::new());
    }

    #[rstest]
    fn a_known_read_script_in_a_skill_sends_nothing(
        #[values(
            "base_moved.py",
            "overlapping_prs.py",
            "compare_heads.py",
            "review_dependency_bump.py",
            "fetch_pr_comments.py",
            "resolve_pr_checkout.py",
            "check_decision_record.py",
            "check_pr_body.py",
            "check_branch.py",
            "check_unread.py"
        )]
        script: &str,
    ) {
        assert_eq!(
            calls(&format!("uv run /x/.claude/skills/s/scripts/{script} 5")),
            Vec::<OutboundCall>::new()
        );
    }

    #[test]
    fn two_sends_in_one_command_are_both_found() {
        assert_eq!(
            calls("git push && gh pr comment 5 -b done"),
            vec![OutboundCall::GitPush, gh("pr comment")]
        );
    }

    /// Every tool the `atlassian-rovo` server listed when read on 2026-12-17, and whether it may
    /// change something. A tool added since is not checked here.
    #[rstest]
    #[case("getJiraIssue", false)]
    #[case("getJiraIssueRemoteIssueLinks", false)]
    #[case("getJiraIssueTypeMetaWithFields", false)]
    #[case("getJiraProjectIssueTypesMetadata", false)]
    #[case("getTransitionsForJiraIssue", false)]
    #[case("getVisibleJiraProjects", false)]
    #[case("getIssueLinkTypes", false)]
    #[case("getConfluencePage", false)]
    #[case("getConfluencePageDescendants", false)]
    #[case("getConfluencePageFooterComments", false)]
    #[case("getConfluencePageInlineComments", false)]
    #[case("getConfluenceCommentChildren", false)]
    #[case("getConfluenceSpaces", false)]
    #[case("getPagesInConfluenceSpace", false)]
    #[case("getAccessibleAtlassianResources", false)]
    #[case("getContentFormatGuide", false)]
    #[case("searchJiraIssuesUsingJql", false)]
    #[case("searchConfluenceUsingCql", false)]
    #[case("search", false)]
    #[case("fetch", false)]
    #[case("lookupJiraAccountId", false)]
    #[case("atlassianUserInfo", true)]
    #[case("addCommentToJiraIssue", true)]
    #[case("addWorklogToJiraIssue", true)]
    #[case("createJiraIssue", true)]
    #[case("createIssueLink", true)]
    #[case("createConfluencePage", true)]
    #[case("createConfluenceFooterComment", true)]
    #[case("createConfluenceInlineComment", true)]
    #[case("editJiraIssue", true)]
    #[case("transitionJiraIssue", true)]
    #[case("updateConfluencePage", true)]
    fn each_atlassian_tool_may_send_or_not(#[case] name: &str, #[case] may_send: bool) {
        assert_eq!(
            mcp_tool_may_send(&format!("mcp__atlassian-rovo__{name}")),
            may_send
        );
    }

    #[rstest]
    #[case::snake_case_read("mcp__other__get_issue", false)]
    #[case::a_verb_that_only_starts_like_a_read("mcp__other__getaway", true)]
    #[case::an_unknown_verb("mcp__other__deleteIssue", true)]
    #[case::not_an_mcp_name("getJiraIssue", true)]
    fn an_mcp_tool_counts_as_a_read_only_by_its_verb(#[case] tool: &str, #[case] may_send: bool) {
        assert_eq!(mcp_tool_may_send(tool), may_send);
    }

    proptest! {
        /// Whatever a session writes, finding its sends never panics, since a panic in the hook
        /// would hold every call.
        #[test]
        fn any_command_is_classified_without_panicking(command in ".{0,200}") {
            if let Some(words) = ShellWords::split(&command) {
                let _ = OutboundCall::find_all(&words);
            }
        }
    }
}
