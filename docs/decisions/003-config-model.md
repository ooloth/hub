# 003 — Config model: hub.toml for structure and credentials

> Amended 2026-12-17: `[jira]` joins `hub.toml`'s top-level tables, and `github_username` and
> `jira_email` are named as the credentials written as plain text (#349).
>
> Amended 2026-12-30: `[goals]` joins them, read at every refresh (#559).

## Context

Hub runs on multiple devices with different projects active on each (work
laptop vs. personal laptop). As workflows multiply, per-project configuration
is needed: which repo to watch, which issue tracker to query, which log
labels to filter on. Environment variables handle credentials well but are a
poor fit for structured lists of projects and their properties.

## Decision

One gitignored config file with a committed example:

**`hub.toml`** — structure and credentials. Its top-level concepts are
`[credentials]` for secrets, `[[project]]` for codebases, `[monitor]` for
non-project observations, `[investigation]` for what every investigation on a
device receives, `[prs]` for the pull request author lists every
`github-prs` workflow shares, and `[goals]` for the epics I'm working towards.
`[jira]` names the Jira Cloud site and the projects whose issues hub reads; it
sits outside `[[project]]` because one Jira project spans many repositories.
Credential values are either plain strings or 1Password references
(`op://Vault/Item/field`), resolved at startup via `op read`, except
`github_username` and `jira_email`, which are plain text. No separate `.env`
file or `op run` wrapper is needed.

### Projects

Each `[[project]]` has a `repo` (`owner/name`), optional `name` and
`short_name` labels, and workflows. Workflows are always objects — there is
no string shorthand. `repo` is the only required field.

Projects that have no deployment concept (config repos, static sites, tools)
list workflows directly under `[[project.workflow]]`:

```toml
[[project]]
name = "config-nvim"
repo = "ooloth/config-nvim"

[[project.workflow]]
name = "github-prs"
```

Projects that deploy to one or more environments use `[[project.environment]]`.
Each environment carries the platform context its workflows need (`gcp_project`,
`loki_endpoint`, etc.) and lists its own workflows under `[[project.environment.workflow]]`:

```toml
[[project]]
name = "my-app"
repo = "company/my-app"

[[project.workflow]]
name = "github-prs"

[[project.environment]]
env = "prod"
gcp_project = "company-prod"

[[project.environment.workflow]]
name = "gcp-logs"
title = "errors"
query = 'severity>=ERROR AND resource.labels.service_name="my-app"'

[[project.environment]]
env = "dev"
gcp_project = "company-dev"

[[project.environment.workflow]]
name = "gcp-logs"
title = "errors"
query = 'severity>=ERROR AND resource.labels.service_name="my-app"'
```

A project may have both `[[project.workflow]]` entries (codebase-level, e.g.
PR review) and `[[project.environment]]` entries (deployment-level, e.g. logs)
at the same time.

### Monitor

`[monitor]` holds non-project observations — home server health, calendar,
anything not tied to a codebase. Same workflow object model:

```toml
[[monitor.workflow]]
name = "home-server-health"
```

### Workflow config

Each workflow's fields are typed in its `WorkflowConfig` variant in
`config/src/workflow_config.rs`, read when `hub.toml` is read.
Per-workflow object shapes live as `workflow_<name>` definitions in
`config/schemas/hub.toml.schema.json` and document what each workflow accepts.

### Schema

`config/schemas/hub.toml.schema.json` is a JSON Schema that validates the
structure of `hub.toml`. Taplo (the standard TOML LSP) uses it to provide
completions, validation, and inline documentation in editors. `.taplo.toml`
at the repo root points taplo at the schema.

### Why always objects, never a string list

A string list (`workflows = ["github-prs"]`) can only carry a name. The
moment any workflow needs per-instance config, the project must be rewritten
to use objects. Allowing both forms means readers must know two syntaxes;
parsers must handle two shapes; the distinction between "simple" and
"configured" workflows blurs over time. Objects everywhere are consistent and
require no migration when config needs to be added.

Each device has its own `hub.toml` listing only the projects relevant to that
machine. When hub-private is in use, per-device configs live in
`hub-private/devices/<name>.toml` and are symlinked to the hub root.

## Consequences

- The `config` crate parses `hub.toml` and resolves credentials, delivering
  a single typed `Config` struct downstream. Secrets are wrapped in
  `Secret<String>` and exposed only at client call sites.
- `hub.example.toml` is committed to the repo and kept up to date as
  credentials and workflows are added.
- Missing required credentials (`github_token`, `github_username`) produce
  a clear startup error. A source with nothing configured is not asked;
  [the invariant](../invariants/an-unconfigured-source-is-never-asked.md) says
  how each one tells.
- Per-workflow config (e.g. polling cadence) fits as additional fields on the
  workflow object, added to its `WorkflowConfig` variant and its
  `workflow_<name>` schema definition.

## Addendum (2026-12-06) — Pull request authors

`[prs]` holds two author lists the `github-prs` workflows share. `teammates`
are the authors a project shows when its `github-prs` workflow sets
`teammates_only`; everywhere else every author shows. `exclude_authors` are
hidden in every project whose own `include_authors` does not name them, except
in a pull request that asks for my review by name. A project's own
`include_authors` adds names and its `exclude_authors` removes them, and for
that project they win over `[prs]`: its include shows an author `[prs]`
excludes, and its exclude hides a teammate.

```toml
[prs]
teammates = ["alice", "bob"]

[[project.workflow]]
name = "github-prs"
teammates_only = true
include_authors = ["dana"]
exclude_authors = ["bob"]
```

The author lists never hide my own pull requests or those that ask for my
review by name, and a pull request that asks a team I belong to shows unless
its author is excluded. `teammates` and the shared exclusions sit at the top
level because a teammate is the same person in every repository, so each is
written once. Only what differs between repositories sits on a project.

## Addendum (2026-12-30): Goals

`[goals]` holds one list, `active`, naming each epic I'm working towards by the reference its
tracker shows, such as `owner/repo#123`. The Goals screen shows them in that order. The list sits at
the top level because a goal isn't tied to a project: its tickets can span repositories, and a Jira
epic belongs to none.

```toml
[goals]
active = ["ooloth/hub#557"]
```

Entries are strings, unlike workflows, because a goal has nothing to configure. If one ever needs
settings, a table can sit beside the strings. That accepts the two forms rejected above for
workflows, so that nobody's list has to be rewritten.

Hub reads this list again at every refresh, where the rest of the file is read once at startup, so
that adding or pausing a goal needs no restart. A goal written wrongly is shown as such on the Goals
screen and doesn't stop hub, because one misspelled goal shouldn't hide every signal. A mistake that
leaves the file invalid TOML still stops hub at startup, as anywhere else in it.
