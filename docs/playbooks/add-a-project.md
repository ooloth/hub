# Add a Project

Steps to add a new codebase to hub so its workflows appear on this device.
This is a config-only change — no Rust code required unless you also need a
new workflow (see `add-a-workflow.md`).

## 1. Add the project entry to your device config

Edit your local `hub.toml` (or `hub-private/devices/<device>.toml` if using
hub-private) and add a `[[project]]` block:

```toml
[[project]]
repo = "org/my-app"
```

`repo` is the GitHub repository in `owner/name` format. Workflows that talk to
GitHub read it from here, and hub clones it into `~/.hub/repos/<repo name>/`.

Two optional labels default to the repository's name:

- **`name`** is what alert rows and the status bar call the project. It can be any text that is not
  blank.
- **`short_name`** is what the names of the tmux windows and the labels of the Rex tabs hub
  opens call the project, where space is short, such as `hub:pr:205` and `hub#205: investigate`
  ([decision 035](../decisions/035-hubs-rex-tabs-open-beside-the-tui-and-name-their-project.md)).
  Changing it stops hub finding the tabs already open under the old name. It must
  be lowercase letters, digits and single hyphens, at most 20 characters, so it appears
  exactly as written. Left out, a long repository name is shortened and ends in a short hash.

```toml
[[project]]
name = "Customer Portal"
repo = "org/customer-portal-frontend"
short_name = "portal"
```

No two projects can share a short name, including one that comes from the
default, and no two can track repositories with the same name, because both would
clone into `~/.hub/repos/<repo name>`. hub refuses to start if they do, and the error
names both projects.

## 2. Add codebase-level workflows

For observations that don't depend on a deployment environment (PRs, issues,
CI), add `[[project.workflow]]` entries immediately after the project block:

```toml
[[project.workflow]]
name = "github-prs"

[[project.workflow]]
name = "github-issues"
```

In a repository every team uses, `github-prs` can show only some authors. Set
`teammates_only = true` to show only the `[prs] teammates`, then add names with
`include_authors` and remove them with `exclude_authors`. These lists never hide
your own pull requests or those that ask for your review by name, and one that
asks a team you belong to shows unless its author is excluded. A bot is written
with its suffix, as `dependabot[bot]`. Each refresh asks GitHub about every
author named in `teammates` or an `include_authors`, and the TUI's status bar
names any GitHub has no account for, as `! hub.toml: unknown author alcie`.

To have hub review pull requests in this repository on its own, set
`auto_review = true` on `github-prs`. The installed TUI then starts a
`review-code` session for each request for your review by name, on a pull
request that is not a draft, from an owner, member or collaborator of the
repository, or Dependabot, at most `[prs] auto_review_max_sessions` at once. A
TUI on the `dev` profile, as every `just` recipe runs it, starts them only with
`HUB_AUTO_REVIEW=1`. See
[decision 036](../decisions/036-hub-starts-an-agent-session-without-a-keypress-in-repos-that-opt-in.md).

## 3. Add environments (if the project is deployed)

If the project runs in one or more environments, add `[[project.environment]]`
blocks. Each environment carries the platform context its workflows need:

```toml
[[project.environment]]
env = "prod"
gcp_project = "my-org-prod"
gcp_region = "us-central1"

[[project.environment.workflow]]
name = "gcp-logs"
title = "app errors"
query = 'severity>=ERROR'
lookback = "1h"
```

Repeat for each environment (dev, uat, prod, etc.).

## 4. Ensure required credentials are in hub.toml

Each workflow documents which credential key it reads. Check the `[credentials]`
table in your `hub.toml` (or `hub-private/devices/<device>.toml`).
`github_token` and `github_username` are required: if either is missing or empty,
or `github_username` is not a GitHub login, `Config::load` fails. `linear_token` and `loki_token` are optional. Without
`linear_token` there are no Linear items, and without `loki_token` Loki queries are
sent without an auth token. `jira_email` and `jira_token` go with a top-level `[jira]` table,
not a project: `Config::load` fails when either is missing with the table, or set without it.

## Notes

- A project entry is device-specific. Add it only to the devices where it's
  relevant — work projects on the work laptop, personal projects on the
  personal laptop.
- Taplo will validate your config against the schema in
  `config/schemas/hub.toml.schema.json` and surface unknown fields or
  missing required keys inline in your editor.

## Done when

`just check` passes and `just tui` shows the project's
workflow items alongside existing projects.
