use std::fmt;

use crate::publishing_call::{is_operator, PublishKind, PublishingCall};
use crate::shell_words::{ShellWords, Word};

/// A command a session runs that sends something to another system, so an automatic session waits
/// for my keypress before it runs (decision 036).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OutboundCall {
    /// A `gh` call that publishes, of this kind. A GraphQL query that changes nothing is a read.
    Gh(PublishKind),
    /// `git push`, whatever global options come before it.
    GitPush,
    /// `curl` or `wget` with a body or a method other than GET, named by the program.
    Http(String),
    /// An `acli` call that changes something.
    Acli,
    /// A review skill's own posting script, named, which calls `gh` where no hook sees it.
    ReviewScript(String),
}

impl fmt::Display for OutboundCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Gh(kind) => write!(f, "a `gh` call that publishes ({kind:?})"),
            Self::GitPush => write!(f, "`git push`"),
            Self::Http(program) => write!(f, "`{program}` with a body or a write method"),
            Self::Acli => write!(f, "an `acli` call that changes something"),
            Self::ReviewScript(script) => write!(f, "`{script}`, which posts to GitHub"),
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
            .flat_map(|command| in_one_command(command, words.has_heredoc))
            .collect()
    }
}

/// The sends in one command, between shell operators.
fn in_one_command(command: &[Word], has_heredoc: bool) -> Vec<OutboundCall> {
    let gh = PublishingCall::find_all(&ShellWords {
        words: command.to_vec(),
        has_heredoc,
    })
    .into_iter()
    .filter(|call| !is_graphql_read(call))
    .map(|call| OutboundCall::Gh(call.kind));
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
    gh.chain(other).chain(review_script(command)).collect()
}

/// A review skill's posting script in `command`: `post_review.py` when given `--post`, which it
/// needs to post rather than print, or `reply_to_comment.py`, which only posts.
fn review_script(command: &[Word]) -> Option<OutboundCall> {
    let script = |name: &str| {
        command
            .iter()
            .any(|word| word.text.rsplit('/').next() == Some(name))
    };
    if script("post_review.py") && command.iter().any(|word| word.text == "--post") {
        return Some(OutboundCall::ReviewScript("post_review.py".to_string()));
    }
    script("reply_to_comment.py")
        .then(|| OutboundCall::ReviewScript("reply_to_comment.py".to_string()))
}

/// Which of the programs other than `gh` that can send `word` runs, by name or by path.
fn program(word: &Word) -> Option<&'static str> {
    let name = word.text.rsplit('/').next().unwrap_or_default();
    ["git", "curl", "wget", "acli"]
        .into_iter()
        .find(|program| *program == name)
}

/// Whether a `gh api` call is a GraphQL query that changes nothing: its `query` field is written
/// out, holds no `mutation`, and nothing comes from a file, stdin or the shell.
fn is_graphql_read(call: &PublishingCall) -> bool {
    if call.kind != PublishKind::Api || !call.args.iter().any(|word| word.text == "graphql") {
        return false;
    }
    let mut query = None;
    let mut args = call.args.iter();
    while let Some(word) = args.next() {
        let text = word.text.as_str();
        if text == "--input" || text.starts_with("--input=") {
            return false;
        }
        let field = match text {
            "-f" | "-F" | "--field" | "--raw-field" => args.next(),
            _ if ["--field=", "--raw-field="]
                .iter()
                .any(|p| text.starts_with(p)) =>
            {
                Some(word)
            }
            _ if text.len() > 2 && (text.starts_with("-f") || text.starts_with("-F")) => Some(word),
            _ => None,
        };
        let Some(field) = field else { continue };
        let value = field
            .text
            .trim_start_matches("--raw-field=")
            .trim_start_matches("--field=");
        let value = if value.len() > 2 && (value.starts_with("-f") || value.starts_with("-F")) {
            &value[2..]
        } else {
            value
        };
        if let Some(text) = value.strip_prefix("query=") {
            if field.expands || text.starts_with('@') {
                return false;
            }
            query = Some(text.to_string());
        }
    }
    match query {
        Some(text) => !text
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|token| token == "mutation"),
        None => false,
    }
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

    fn calls(command: &str) -> Vec<OutboundCall> {
        OutboundCall::find_all(&ShellWords::split(command).unwrap())
    }

    #[rstest]
    #[case::gh_api_joined_method(
        "gh api -XPOST repos/o/r/issues",
        OutboundCall::Gh(PublishKind::Api)
    )]
    #[case::gh_api_method_with_equals(
        "gh api --method=POST repos/o/r/issues",
        OutboundCall::Gh(PublishKind::Api)
    )]
    #[case::gh_repo_before_the_action(
        "gh pr -R o/r comment 5 -b body",
        OutboundCall::Gh(PublishKind::IssueOrPr)
    )]
    #[case::gh_api_input_with_no_method(
        "gh api repos/o/r/pulls/1/reviews --input review.json",
        OutboundCall::Gh(PublishKind::Api)
    )]
    #[case::gh_api_fields_with_no_method(
        "gh api repos/o/r/issues/1/comments -f body=hi",
        OutboundCall::Gh(PublishKind::Api)
    )]
    #[case::gh_graphql_mutation(
        "gh api graphql -f query='mutation { addComment(input: {}) { clientMutationId } }'",
        OutboundCall::Gh(PublishKind::Api)
    )]
    #[case::gh_graphql_query_from_a_file(
        "gh api graphql -F query=@m.graphql",
        OutboundCall::Gh(PublishKind::Api)
    )]
    #[case::gh_graphql_from_an_input_body(
        "gh api graphql --input body.json",
        OutboundCall::Gh(PublishKind::Api)
    )]
    #[case::gh_gist("gh gist create notes.md", OutboundCall::Gh(PublishKind::Gist))]
    #[case::gh_reopen("gh pr reopen 5", OutboundCall::Gh(PublishKind::IssueOrPr))]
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
    #[case::review_post("uv run /skills/review-code/scripts/post_review.py 5 r.json --repo o/r --post", OutboundCall::ReviewScript("post_review.py".to_string()))]
    #[case::review_post_flag_first("uv run /s/post_review.py --post 5 r.json", OutboundCall::ReviewScript("post_review.py".to_string()))]
    #[case::comment_reply("uv run /s/reply_to_comment.py 5 123 reply.md", OutboundCall::ReviewScript("reply_to_comment.py".to_string()))]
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
    fn a_read_sends_nothing(#[case] command: &str) {
        assert_eq!(calls(command), Vec::<OutboundCall>::new());
    }

    #[test]
    fn two_sends_in_one_command_are_both_found() {
        assert_eq!(
            calls("git push && gh pr comment 5 -b done"),
            vec![
                OutboundCall::GitPush,
                OutboundCall::Gh(PublishKind::IssueOrPr)
            ]
        );
    }

    /// Every tool the `atlassian-rovo` server lists (read 2026-12-17), and whether it may change
    /// something. A tool the server adds or renames shows up here as a case to decide.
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
