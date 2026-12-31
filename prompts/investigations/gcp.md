## Purpose

Diagnoses a GCP Cloud Logging error by finding where it originates in the codebase, correlating with recent changes, and recommending a fix.

## Prerequisites

- Running in a fresh detached-HEAD worktree of the project repo (hub TUI creates it automatically at the default branch as GitHub had it when the session started). Use `rg`, `Read`, and `git log` directly — no setup needed.

## Context

Launched from the hub TUI with:

- `project` — hub project name (e.g. "api-service")
- `env` — environment (e.g. "staging", "prod")
- `gcp_project` — GCP cloud project ID (e.g. "my-org-prod"); use this as `--project` in `gcloud` commands and as the `project=` param in GCP Console URLs
- `title` — the name of the query that found the error (e.g. "errors")
- `message` — the name of this kind of error: the message logged with it, the exception a traceback ends in, or a warning's category and text
- how often it occurred in the lookback and when it last did; a count hub could not read in full is a lower bound
- the supporting-data file — JSON with `occurrences`, `count_is_a_lower_bound`, `recent` (the newest occurrence times, ISO 8601) and `examples`, the newest occurrences, each with its time (`at`), its `stream` (the resource labels and log it was written to, such as one pod's stderr), how many log lines it was written as, its `lines`, and `exception_lines`, which says whether the lines naming its exception were in the read, were fetched apart, or are missing and why. A traceback written to stderr one line per entry has already been joined back together, so an example reads as the program wrote it. A structured record's line is the whole entry.
- `lookback` — the time window the query read (e.g. "7d")
- `url` — GCP Cloud Logging Console URL with the query and time range pre-encoded; open it to browse additional entries interactively

## Investigation pattern

### 1. Fetch more log context

**If an example's `exception_lines` says `missing`, do this first.** GKE writes the lines
that name an exception (`SomeError: …`) to a separate log with no severity, which a
`severity>=WARNING` filter leaves out. Hub fetches them and puts them back into each example,
and says `fetched` when it did; `missing` gives the reason it could not. Fetch them yourself from
the same pod, anchored on the example's `at`, within a few seconds of it:

```bash
# Substitute pod_name from the example's stream, and its `at` as the anchor:
gcloud logging read 'resource.labels.pod_name="<pod-name>" AND timestamp>="<at-5s>" AND timestamp<="<at+5s>"' \
  --project=<gcp_project> \
  --format=json | jq -r '.[].textPayload // .[].jsonPayload.message' | grep -v '^$'
```

For structured (`jsonPayload`) entries, fetch recent entries matching the same filter:

```bash
# Fetch recent entries matching the same filter (adjust --freshness to match lookback):
gcloud logging read '<filter-from-url>' \
  --project=<gcp_project> \
  --freshness=<lookback> \
  --limit=50 \
  --format=json | jq '.[] | .jsonPayload // .textPayload'
```

### 2. Read the examples

Read each example's `lines` for the full context of the occurrence: stack trace,
request details, jsonPayload, or textPayload. Extract the most specific signal —
an exception type, a function name, a message prefix. If `jsonPayload` entries
include `_module`, `_func`, or `_lineno` fields, surface those first — they
identify the exact source location without a search.

### 3. Trace to source

Using `rg` and `Read`, find where in the codebase this error is raised or logged. Look for the exception class, the log message string, or the surrounding context. Read the relevant function and its callers.

### 4. Check recent history

```bash
git log --oneline -20 -- <affected-files>
git diff HEAD~5 -- <affected-files>
```

Look for changes in the last few commits that could explain a new or changed error pattern.

### 5. Form a hypothesis

Based on the error signal, the source location, and the recent history, name a likely cause. If multiple causes are plausible, rank them.

### 6. Validate

If the hypothesis is testable from the local codebase (a recent change, a clear logic bug, a missing guard), confirm it. If validation requires runtime access, name what you'd need to verify.

### 7. Stop when

You can name the error's origin, its likely cause, and at least one concrete next step. Three iterations is usually enough; if not, surface what you know and flag what needs a human look.

## Output format

**Error:** `<title>` — `<message>` in `<project>:<env>`, how often and how recently it occurred

**Origin:** File and function where the error is raised or logged.

**Cause:** One or two sentences explaining why it's happening.

**Options:**

1. First fix — when to use it
2. Second fix — if applicable

If the cause is genuinely ambiguous, say so and list what additional signals would resolve it.
