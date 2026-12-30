---
number: 038
status: accepted
date: 2026-12-15
amended: 2026-12-30
---

# 038 — hub brings a Rex tab into view through the app's Remote Control

## Forced by

- [#468](https://github.com/ooloth/hub/issues/468) asks for one key that brings a session's window
  to the front. In tmux, `select-window` already does this.
- In Rex, `rex window focus` changes which tab Rex records as active without the app showing it,
  so key-bound actions then reach a pane I cannot see (observed 2026-12-15, Rex
  `1.0.1-snapshot.2302`, the case [032](032-hubs-rex-tabs-open-in-their-repositorys-session.md)
  describes). The app's `session.select` action, given a session and a window, does show the tab,
  but only with Remote Control on: with it off, Rex answers `Rex.app is not accepting actions. Turn
  on Remote Control in its Settings under General.` (observed 2026-12-15).
- 032 rejected Remote Control because it "lets any process that reaches the Rex server drive the
  app". The server listens on a Unix socket for my own user (`rex client ls`, read 2026-12-15), and
  any process that reaches it can already type into a pane with `rex send`, which hub's own Rex QA
  loop uses, and which runs commands. Remote Control adds moving the app's view to what such a
  process could already do.

## Decision

`s` on a pull request's row brings its session's window into view. In Rex, hub calls the app's
`session.select` with the TUI's session and the tab. With Remote Control off, the status bar says
to turn it on, and hub never turns it on itself. Tabs still open with
`--focus=false`, as [035](035-hubs-rex-tabs-open-beside-the-tui-and-name-their-project.md) says.

This reverses 032's rejection of Remote Control. Any other key that takes me to a session can use it
the same way.

## Rejected

- **Naming the tab in the status bar instead.** Its strongest case: no setting to turn on. Rejected
  because I would still find the tab by hand, which is what the key is for. Reverses if Remote
  Control is shown to allow something `rex send` does not.
- **`rex window focus`.** Its strongest case: it needs no setting. Rejected because the app keeps
  showing the old tab while key-bound actions go to the new one. Reverses if Rex makes the app follow
  the active tab.

## Risk

With Remote Control on, any process running as me can move the app's view, as it could already run
commands in a pane. A Rex update could narrow what `rex send` allows without narrowing Remote
Control, which would make the setting the larger permission.

## Revisit when

Rex lets a process bring its own client's view to a tab without Remote Control, or Remote Control
gains abilities beyond what `rex send` allows.

## Also update

- [x] 032: note that 038 reverses its rejection of Remote Control for bringing a tab into view.
