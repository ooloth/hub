## Purpose

Diagnoses a Loki application error by finding where it originates in the codebase, correlating with recent changes, and recommending a fix.

## Prerequisites

- Running in a fresh detached-HEAD worktree of the project repo (hub TUI creates it automatically at the default branch as GitHub had it when the session started). Use `rg`, `Read`, and `git log` directly — no setup needed.

## Context

Launched from the hub TUI with:
- `project` — project name (e.g. "web-app")
- `env` — environment (e.g. "prod", "internal")
- `title` — the name of the query that found the error (e.g. "backend errors")
- `message` — the name of this kind of error: the message logged with it, the exception a traceback ends in, or a warning's category and text
- how often it occurred in the lookback and when it last did; a count hub could not read in full is a lower bound
- the supporting-data file — JSON with `occurrences`, `count_is_a_lower_bound`, `recent` (the newest occurrence times, ISO 8601) and `examples`, the newest occurrences, each with its time (`at`), its `stream` (the labels of the Loki stream it was written to), how many log lines it was written as, and its `lines`. A traceback written one line per entry has already been joined back together, so an example reads as the program wrote it.
- `lookback` — the time window the query read (e.g. "7d")
- `url` — Grafana Loki explore URL with the query and time range pre-configured; open it to browse additional entries interactively

## Investigation pattern

### 1. Fetch more log context

Open the Grafana URL to browse additional entries. If `logcli` is available in the project, you can also query Loki directly:

```bash
# Query recent entries (adjust time range to match lookback):
logcli query '{project="<project>",env="<env>"} |= "<message>"' \
  --since=<lookback> \
  --limit=50 \
  --output=jsonl
```

If the project uses a different Loki setup, check `docker-compose.yml` or deployment manifests for the Loki endpoint and auth approach.

### 2. Read the examples

Read each example's `lines` for the full context of the occurrence: stack trace, request details, or custom fields. Extract the most specific signal — an exception type, a function name, a message prefix.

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

**Error:** `<title>` — `<message>` in `<project>:<env>`

**Origin:** File and function where the error is raised or logged.

**Cause:** One or two sentences explaining why it's happening.

**Options:**
1. First fix — when to use it
2. Second fix — if applicable

If the cause is genuinely ambiguous, say so and list what additional signals would resolve it.
