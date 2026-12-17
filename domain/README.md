# domain

Types and pure business logic. The shared vocabulary of the system.

**Rules:**
- No I/O, no network calls, no file reads
- No imports from other hub crates
- Everything else imports from here; nothing here imports upward

**Lives here:** the shared types and the pure logic over them, one concept per file:
- pull requests and issues: `PullRequest`, `Issue`, `LinearIssue` and their states (`pr.rs`,
  `issue.rs`)
- Jira issues and the site and projects they are read from: `JiraIssue`, `JiraConfig` and their
  keys (`jira.rs`)
- CI signals: `CiFailure` (`ci.rs`)
- what hub watches in production, under `monitoring/`: the log queries `hub.toml` configures,
  and how the entries they return become the counted kinds of error the list shows
  (`monitoring/mod.rs` lists each step's file)
- `Urgency`, the ranking of a signal (`urgency.rs`)
- `Profile`, which set of hub's state a process uses (`profile.rs`)
- whose pull requests a repository shows: `AuthorLogin`, `RepoAuthorRules` and `Involvement`
  (`pr_authors.rs`)
- `RepoSlug`, `UntrustedText` and the investigation types `InvestigationPrompt` and
  `InvestigationWindow`
- `ProjectShortName`, what a project is called in tmux window names and Rex tab labels
  (`project_short_name.rs`)
- the window and tab types: `GitHubLogin`, `Authorship`, `RexLabel`, `RexPane`,
  `RexSessionId`, `WindowProject`, `PrWindowActivity` and `ReviewSkill`, one file each, and
  `window_segment.rs`, which turns external text into the segments of a window name

`lib.rs` names every module with a line on what it holds, including those this list leaves out,
such as the daemon's health records, credential failures and whose turn a pull request is.

`hub.toml`'s structs and their parsing are in `config/`, not here. The resolved configuration a
workflow is handed, such as `JiraConfig` and `LokiEnv`, is here, because `workflows` takes it and
does not depend on `config/`.
