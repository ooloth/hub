# An unconfigured source is never asked

## The invariant

A refresh asks a source only when `hub.toml` configures it, so a source with no configuration is
named neither among the sources that answered nor among those that failed.

## Why it must hold

The daemon's health record tells a pass where every source failed from one where some answered by
whether any source answered ([Decision 026](../decisions/026-daemon-health-is-one-row-in-its-own-table.md)).
A source asked without its configuration has nothing to fetch, so it answers with nothing, and that
empty answer counts. On a device without that source configured, an outage of every real source
would then be recorded as `partial`, and `no_source_answered` could never occur there.

## What it forbids

- A source that is always asked and returns an empty answer when its credential or environment is
  missing. This is the tempting form, because it reads as harmless: the empty list is accurate.
- Reporting an unconfigured source as failed. Nothing went wrong, and a reader would see a failure
  on every pass of a device that simply does not use the source.

## How it is enforced

- `sources_are_named_as_the_report_has_always_named_them` in `workflows/src/status.rs` checks that
  a refresh with no Linear token does not ask Linear, and
  `linear_is_asked_only_when_a_linear_token_is_configured` checks that one with a token does.
- Loki and GCP are asked once per configured environment, so an unconfigured one has nothing to ask.
- Jira is asked once per project `[jira]` lists (`each_jira_project_is_its_own_source_named_after_it`),
  and not at all without a `[jira]` table (`without_jira_configured_no_jira_source_is_asked`), both in
  `workflows/src/status.rs`. That a missing table reads as no Jira configuration, and that Jira
  credentials without one are refused, is checked by
  `without_a_jira_table_or_jira_credentials_there_is_nothing_to_read` and
  `jira_credentials_without_a_jira_table_are_refused` in `config/src/jira.rs`.
- Dependabot alerts are asked once per repo whose project lists `github-dependabot-alerts`
  (`dependabot_alerts_are_asked_once_for_each_repo_that_lists_them`), and not at all when none does
  (`dependabot_alerts_are_not_asked_when_no_repo_lists_them`), both in `workflows/src/status.rs`.
  Which repos those are is read from `hub.toml` by `Config::github_dependabot_alert_repos`, which
  `github_dependabot_alert_repos_returns_repos_with_the_workflow` and
  `github_dependabot_alert_repos_is_empty_when_no_project_lists_the_workflow` in
  `config/src/resolved.rs` check.
- GitHub is asked once about each GitHub issue `[goals] active` lists, and not at all for an empty
  list (`every_goal_shows_its_own_result_in_the_lists_order`) or for an entry that names no GitHub
  issue (`an_entry_github_cannot_answer_for_is_never_asked_about`), both in `workflows/src/goals.rs`.
- The `github pr authors` check is asked only when `[prs] teammates` or a project's
  `include_authors` names someone (`the_author_check_is_asked_only_when_the_author_lists_name_someone`
  in `workflows/src/status.rs`). How it counts once asked is
  [its own invariant](a-check-on-hub-toml-never-counts-as-a-source-that-answered.md).

What these do not cover: a new source added to `sources` in `workflows/src/status.rs` that is
asked whether or not it is configured. No check enumerates the sources against their
configuration, because whether a source is configured is a different test for each one.
