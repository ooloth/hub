# 007 — TUI over web app

_Status: accepted. Not all built: showing what a session is asking, and carrying an answer back to
it, are not yet implemented. hub reads a tab's state through `AgentStatus` and sends a tab nothing._

## Context

Hub needs a persistent UI beyond the one-shot CLI. The natural candidates are:

- **TUI** — a Ratatui terminal dashboard, auto-refreshing, keyboard-navigable
- **Web app** — a browser UI served by a local HTTP server (Next.js, Tauri, etc.)
- **Desktop app** — a native GUI via Tauri or similar

The web app option is the easiest to reach for: it offers arbitrary layout,
rich components, and an obvious home for an embedded chat or agent interface.
It also conflicts with hub's foundational constraints (local-only, no server,
no shared state) and risks pulling development time into UI infrastructure
instead of signal quality.

## Decision

TUI (Ratatui). Not a web app.

The core loop hub is built around — observe ranked signals, select one, launch
an investigation — maps directly onto a TUI. Nothing about this loop requires a
browser.

The agent interaction layer is Claude Code, not hub. Hub's job is to surface
signals and hand off to the right investigation skill with context pre-loaded.
A keybinding that opens `claude /github-ci-investigate` in a new tmux pane,
with the repo and run URL pre-loaded from the selected item, is the pattern —
already implemented for CI failures. The same pattern extends to any signal
type (logs, alerts, disk usage). Hub is the launcher; Claude Code is the
investigator. A long conversation with an agent happens in Claude Code, so hub
doesn't rebuild its chat. Showing what a session is asking, and carrying an
answer back to it, is hub's job.

The TUI constraints are features, not limitations:

- No server means no deployment, no auth surface, no sync complexity
- No build step means the binary stays self-contained
- Staying in the terminal means zero context-switch for a developer already
  working there
- Keyboard-first navigation is faster than pointer interaction for triage

## Consequences

- Ratatui is the UI library. No browser dependencies, no HTTP server, no
  JavaScript build toolchain.
- The keybinding that launches a Claude Code skill from a selected item is
  load-bearing. It must pre-load context from the selected item and hub.toml
  so the investigation starts immediately with zero manual setup. Design each
  new handoff explicitly — it is the seam between hub and the agent layer.
  See `ui/tui/src/investigations/` for the existing CI pattern.
- Revisit when being away from the terminal is what keeps work waiting, or when
  reviewing several agents' work doesn't fit a terminal. Hub's logic and data
  sit apart from its screens, so another way in can be added beside the TUI.
