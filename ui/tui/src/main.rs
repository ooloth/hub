//! Hub TUI — the human-facing terminal dashboard for signal triage and launching investigations.

// The TUI owns the terminal's alternate screen, so anything printed while it runs is drawn over the
// dashboard until those cells are redrawn: a failure reaches the status bar instead.
#![deny(clippy::print_stderr, clippy::print_stdout)]
use anyhow::{Context, Result};
use chrono::Utc;
use crossterm::{
    cursor::Show,
    event::{Event, EventStream},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use futures::StreamExt;
use ratatui::{backend::CrosstermBackend, Terminal};
use secrecy::ExposeSecret;
use std::{io, time::Duration};
use tokio::sync::mpsc;
use workflows::status::{Refresh, StatusReport, SCHEMA_VERSION};

use crate::display::{build_unified, flatten, Filter};
use crate::input::key_to_action;
use crate::render::render;
use crate::state::{
    handle_msg, App, DataState, DetailMode, Effect, Launch, Msg, PrOwnership, PrReviewTarget,
    RefreshState, Screen, UiState,
};
use std::collections::HashSet;

mod arguments;
mod auto_review;
mod display;
mod input;
mod investigations;
mod key_launch;
mod markdown;
mod render;
mod state;
mod terminal;
#[cfg(test)]
mod test_support;

#[cfg(feature = "private")]
// rustfmt opens this file whatever the features and fails without hub-private linked, so hub
// skips it and hub-private formats its own code.
#[rustfmt::skip]
mod private;

const REFRESH_INTERVAL_SECS: u64 = 30 * 60;

fn refresh_interval_chrono() -> chrono::Duration {
    chrono::Duration::seconds(i64::try_from(REFRESH_INTERVAL_SECS).unwrap_or(i64::MAX))
}

struct TerminalSession {
    terminal: Terminal<CrosstermBackend<io::Stdout>>,
}

impl TerminalSession {
    fn start() -> Result<Self> {
        enable_raw_mode()?;

        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(err.into());
        }

        let backend = CrosstermBackend::new(stdout);
        let terminal = match Terminal::new(backend) {
            Ok(terminal) => terminal,
            Err(err) => {
                let mut stdout = io::stdout();
                let _ = execute!(stdout, LeaveAlternateScreen);
                let _ = disable_raw_mode();
                return Err(err.into());
            }
        };

        install_panic_hook();
        Ok(Self { terminal })
    }

    const fn terminal_mut(&mut self) -> &mut Terminal<CrosstermBackend<io::Stdout>> {
        &mut self.terminal
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        // The panic hook has already restored the terminal. Leaving the alternate screen a second
        // time would wipe the panic message it printed.
        if std::thread::panicking() {
            return;
        }
        restore_terminal();
    }
}

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen, Show);
}

/// Restores the terminal before a panic on the session's thread prints its message, so the
/// message is left on screen. A panic on another thread, such as a fetch task, is left to the
/// default hook: the TUI keeps running, so its terminal must stay as it is. This relies on the
/// multi-thread runtime `#[tokio::main]` starts by default, where spawned tasks run on worker
/// threads; on a current-thread runtime they would share the session's thread.
fn install_panic_hook() {
    let session_thread = std::thread::current().id();
    let original = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().id() == session_thread {
            restore_terminal();
        }
        original(info);
    }));
}

#[tokio::main]
async fn main() -> Result<()> {
    // Neither subcommand needs the configuration or credentials, and Claude Code runs the hook
    // before each Bash or MCP call an automatic session makes (decision 036), so both run before
    // either loads.
    match <arguments::Arguments as clap::Parser>::parse().command {
        Some(arguments::Command::AskBeforeSending) => {
            return investigations::unattended::run_hook();
        }
        // The window waits when the worktree was kept, so its message is read.
        Some(arguments::Command::RemoveWorktreeIfUnused { bare, worktree }) => {
            let removed = investigations::launch::remove_worktree_if_unused(&bare, &worktree).await;
            std::process::exit(i32::from(!removed));
        }
        None => {}
    }
    // Before Config::load, which resolves credentials through `op read` and
    // blocks while 1Password is locked. A mistyped HUB_PROFILE should refuse
    // immediately rather than after that wait.
    let profile = config::profile::from_env()?;
    let auto_review_switch = config::auto_review_switch::from_env(profile)?;

    let config = std::sync::Arc::new(config::Config::load().await?);
    let conn = store::status_cache::connect(profile)?;
    store::status_cache::ensure_table(&conn)?;
    let agent_sessions_table = store::agent_sessions::ensure_table(&conn)?;

    let snapshot = store::snapshot::read(&conn).context("failed to read the hub database")?;
    let (initial_items, initial_unknown_authors, initial_updated, start_refresh) =
        match snapshot.cached {
            Some(cached)
                if cached.schema_version == SCHEMA_VERSION
                    && (Utc::now() - cached.refreshed_at) < refresh_interval_chrono() =>
            {
                let report: StatusReport = serde_json::from_str(&cached.payload)
                    .context("failed to deserialize cached status")?;
                (
                    report.items,
                    report.unknown_authors,
                    Some(cached.refreshed_at),
                    false,
                )
            }
            _ => (vec![], vec![], None, true),
        };

    let initial_filter = Filter::default();
    // No agent session has been read yet, so no row shows a review state.
    let initial_display = build_unified(initial_items.clone(), &initial_filter, |_| None);

    let mut app = App {
        profile,
        auto_review_switch,
        data: DataState {
            raw_items: initial_items,
            refresh_state: if start_refresh {
                RefreshState::InProgress
            } else {
                RefreshState::Idle
            },
            last_updated: initial_updated,
            daemon: snapshot.daemon,
            database_error: None,
            unknown_authors: initial_unknown_authors,
            agent_sessions_table,
            ..DataState::default()
        },
        ui: UiState {
            screen: Screen::UnifiedList {
                flat_rows: flatten(&initial_display, &HashSet::new()),
                items: initial_display,
                selected: 0,
                filter: initial_filter,
                expanded_groups: HashSet::new(),
                detail_mode: DetailMode::Hidden,
            },
            ..UiState::default()
        },
    };

    let (tx, mut rx) = mpsc::channel::<Result<Refresh>>(1);
    if start_refresh {
        spawn_fetch(&config, tx.clone());
    }

    let mut terminal = TerminalSession::start()?;

    run_loop(
        terminal.terminal_mut(),
        &mut app,
        &conn,
        &config,
        &tx,
        &mut rx,
    )
    .await
}

fn spawn_fetch(config: &config::Config, tx: mpsc::Sender<Result<Refresh>>) {
    let params = workflows::status::StatusParams {
        github_token: config.github_token.clone(),
        github_username: config.github_username.as_str().to_string(),
        pr_repos: config.github_pr_repos(),
        pr_authors_to_check: config.pr_authors_to_check(),
        issue_repos: config.github_issue_repos(),
        ci_repos: config.github_ci_repos(),
        dependabot_alert_repos: config.github_dependabot_alert_repos(),
        linear_token: config.linear_token.clone(),
        jira: config.jira.clone(),
        private_workflow_names: config.private_monitor_workflow_names(),
        loki_envs: config.loki_envs(),
        gcp_envs: config.gcp_envs(),
        extra_credentials: config.extra_credentials.clone(),
    };

    drop(tokio::spawn(async move {
        let _ = tx.send(workflows::status::run(params).await).await;
    }));
}

/// Updates every project's repository clone and its worktrees off the loop, and reports what it
/// found, so a failure reaches the status bar.
fn spawn_clone_updates(config: &config::Config, clones: &mpsc::Sender<ClonesUpdated>) {
    let projects = clone_projects(config);
    let clones = clones.clone();
    drop(tokio::spawn(async move {
        let _ = clones.send(update_clones(&projects).await).await;
    }));
}

/// What an update of the repository clones reports back to the loop.
pub(crate) type ClonesUpdated = Result<Vec<workflows::fetch::CloneUpdateFailure>, String>;

/// Each project's name and repository, for the clone update.
fn clone_projects(config: &config::Config) -> Vec<(String, domain::RepoSlug)> {
    config
        .projects
        .as_slice()
        .iter()
        .map(|p| (p.name.clone(), p.repo.clone()))
        .collect()
}

async fn update_clones(projects: &[(String, domain::RepoSlug)]) -> ClonesUpdated {
    workflows::fetch::run(projects)
        .await
        .map_err(|err| format!("{err:#}"))
}

fn request_refresh(
    app: &mut App,
    config: &config::Config,
    tx: &mpsc::Sender<Result<Refresh>>,
    clones: &mpsc::Sender<ClonesUpdated>,
    include_git_fetch: bool,
    delay: Option<Duration>,
) {
    if let Some(d) = delay {
        let params = workflows::status::StatusParams {
            github_token: config.github_token.clone(),
            github_username: config.github_username.as_str().to_string(),
            pr_repos: config.github_pr_repos(),
            pr_authors_to_check: config.pr_authors_to_check(),
            issue_repos: config.github_issue_repos(),
            ci_repos: config.github_ci_repos(),
            dependabot_alert_repos: config.github_dependabot_alert_repos(),
            linear_token: config.linear_token.clone(),
            jira: config.jira.clone(),
            private_workflow_names: config.private_monitor_workflow_names(),
            loki_envs: config.loki_envs(),
            gcp_envs: config.gcp_envs(),
            extra_credentials: config.extra_credentials.clone(),
        };
        let git_params = include_git_fetch.then(|| clone_projects(config));
        let tx = tx.clone();
        let clones = clones.clone();
        drop(tokio::spawn(async move {
            tokio::time::sleep(d).await;
            let _ = tx.send(workflows::status::run(params).await).await;
            if let Some(projects) = git_params {
                let _ = clones.send(update_clones(&projects).await).await;
            }
        }));
    } else {
        if matches!(app.data.refresh_state, RefreshState::InProgress) {
            return;
        }
        app.data.refresh_state = RefreshState::InProgress;
        spawn_fetch(config, tx.clone());
        if include_git_fetch {
            spawn_clone_updates(config, clones);
        }
    }
}

#[allow(clippy::future_not_send)] // conn holds rusqlite internals that are not Sync
async fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    conn: &rusqlite::Connection,
    config: &std::sync::Arc<config::Config>,
    tx: &mpsc::Sender<Result<Refresh>>,
    rx: &mut mpsc::Receiver<Result<Refresh>>,
) -> Result<()> {
    // The repository clones are updated at startup, on each refresh tick and on `r`, and
    // each update reports back here, so a failure reaches the status bar.
    let (clones_tx, mut clones_rx) = mpsc::channel::<ClonesUpdated>(1);
    spawn_clone_updates(config, &clones_tx);
    let mut events = EventStream::new();
    let mut refresh_interval =
        tokio::time::interval(tokio::time::Duration::from_secs(REFRESH_INTERVAL_SECS));
    // Consume the first tick so the interval fires after a full period.
    let _ = refresh_interval.tick().await;
    // Wakes the loop every minute so the "updated Xm ago" timestamp
    // advances without requiring a keypress, and reads the database.
    let mut display_interval = tokio::time::interval(tokio::time::Duration::from_mins(1));
    let _ = display_interval.tick().await;
    // Asks the terminal which tabs are open in every session, often enough that a row follows its
    // session within seconds and the next automatic review starts as a tab closes. Each ask runs
    // off the loop, and one at a time.
    let mut poll_interval = tokio::time::interval(auto_review::POLL_INTERVAL);
    poll_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let (poll_tx, mut poll_rx) = mpsc::channel(1);
    let mut poll_running = false;
    // Automatic launches run off the loop and report back here, so their outcome is written on it.
    let (launch_tx, mut launch_rx) = mpsc::channel::<auto_review::LaunchReport>(8);
    // What a key starts runs off the loop too, and reports back here (#446).
    let (key_tx, mut key_rx) = mpsc::channel::<state::key_launch::KeyLaunchReport>(8);
    let (shown_tx, mut shown_rx) = mpsc::channel::<Option<String>>(8);
    let keys = key_launch::Keys {
        launched: key_tx.clone(),
        shown: shown_tx.clone(),
        clones: clones_tx.clone(),
        config: std::sync::Arc::clone(config),
    };
    'run: loop {
        let _ = terminal.draw(|f| render(f, app))?;

        let effects: Vec<Effect> = tokio::select! {
            Some(event) = events.next() => {
                if let Event::Key(key) = event.context("terminal event error")? {
                    if let Some((action, pressed)) = key_to_action(app, key) {
                        handle_msg(app, Msg::Action(action, pressed))?
                    } else {
                        app.ui.pending_g = false;
                        vec![]
                    }
                } else {
                    vec![]
                }
            }
            _ = refresh_interval.tick() => on_refresh_tick(app)?,
            // Also reads the database, so the daemon's record and signals are never more than a
            // minute behind it.
            _ = display_interval.tick() => {
                let mut effects = handle_msg(app, Msg::DatabaseRead(
                    store::snapshot::read(conn).map_err(|error| format!("{error:#}")),
                ))?;
                // After each read, so a request the daemon wrote reaches a session within a minute.
                effects.push(Effect::AutoReview);
                effects
            }
            Some(result) = rx.recv() => handle_msg(app, Msg::FetchResult(result))?,
            _ = poll_interval.tick(), if !poll_running => {
                poll_running = true;
                app.data.polls_started += 1;
                auto_review::spawn_poll(
                    app.data.polls_started,
                    auto_review::wanted_labels(app, config),
                    poll_tx.clone(),
                );
                vec![]
            }
            Some((poll, view)) = poll_rx.recv() => {
                poll_running = false;
                handle_msg(app, Msg::TerminalPolled { poll, view })?
            }
            Some(report) = launch_rx.recv() => handle_msg(app, Msg::LaunchFinished(report))?,
            Some(report) = key_rx.recv() => handle_msg(app, Msg::KeyLaunchFinished(report))?,
            Some(notice) = shown_rx.recv() => handle_msg(app, Msg::SessionShown(notice))?,
            Some(updated) = clones_rx.recv() => handle_msg(app, Msg::ClonesUpdated(updated))?,
        };

        for effect in effects {
            if handle_effect(effect, app, conn, config, tx, &launch_tx, &keys).await? {
                break 'run;
            }
        }
    }

    Ok(())
}

/// Starts a refresh of its own when the signals on screen are older than the refresh interval, and
/// otherwise updates only the repository clones, which the daemon doesn't (#403). Newer signals in
/// the cache reach the screen through the database read on the display tick.
fn on_refresh_tick(app: &mut App) -> Result<Vec<Effect>> {
    let fresh = app
        .data
        .last_updated
        .is_some_and(|updated| Utc::now() - updated < refresh_interval_chrono());
    if fresh {
        Ok(vec![Effect::UpdateClones])
    } else {
        handle_msg(app, Msg::Tick)
    }
}

/// Processes a single effect. Returns `true` if the loop should quit.
#[allow(clippy::future_not_send)] // conn holds rusqlite internals that are not Sync
async fn handle_effect(
    effect: Effect,
    app: &mut App,
    conn: &rusqlite::Connection,
    shared_config: &std::sync::Arc<config::Config>,
    tx: &mpsc::Sender<Result<Refresh>>,
    launch_tx: &mpsc::Sender<auto_review::LaunchReport>,
    keys: &key_launch::Keys,
) -> Result<bool> {
    let config: &config::Config = shared_config;
    let clones_tx = &keys.clones;
    match effect {
        Effect::Quit => return Ok(true),
        Effect::OpenUrl(url) => {
            let _ = open::that_detached(url);
        }
        Effect::OpenPrDiffInDelta {
            repo,
            number,
            author,
        } => open_pr_diff(app, keys, config, &repo, number, &author),
        Effect::OpenInOcto {
            repo,
            number,
            author,
            head_branch,
        } => {
            handle_open_pr_tool(
                app,
                keys,
                investigations::PrTool::Octo,
                &repo,
                number,
                &author,
                head_branch,
            );
        }
        Effect::OpenInLazygit {
            repo,
            number,
            author,
            head_branch,
        } => {
            handle_open_pr_tool(
                app,
                keys,
                investigations::PrTool::Lazygit,
                &repo,
                number,
                &author,
                head_branch,
            );
        }
        Effect::SetIssueLabels {
            repo,
            number,
            labels,
        } => {
            handle_set_issue_labels(app, config, tx, clones_tx, repo, number, labels).await;
        }
        Effect::MergePullRequest { repo, number } => {
            handle_merge_pull_request(app, config, tx, clones_tx, repo, number).await;
        }
        Effect::StartRefresh => request_refresh(app, config, tx, clones_tx, true, None),
        Effect::UpdateClones => spawn_clone_updates(config, clones_tx),
        Effect::WriteCache(fresh) => {
            let payload = fresh.payload();
            store::status_cache::upsert(conn, &payload.json, payload.schema_version)
                .context("failed to upsert status cache")?;
        }
        Effect::Launch(launch, key) => handle_launch(launch, key, app, keys),
        Effect::ShowSession(target) => handle_show_session(app, keys, &target),
        Effect::AutoReview => auto_review::run(app, conn, shared_config, launch_tx),
        Effect::RecordOutcome {
            key,
            session,
            outcome,
        } => match store::agent_sessions::record_outcome(conn, &key, session, &outcome) {
            Ok(store::agent_sessions::Recorded::Written) => {}
            Ok(store::agent_sessions::Recorded::Superseded) => {
                app.ui.flash = Some(auto_review::superseded_notice(conn, &key, session));
            }
            Err(err) => {
                app.ui.flash = Some(format!(
                    "couldn't record how the session on {} started: {err:#}",
                    key.signal
                ));
            }
        },
    }
    Ok(false)
}

/// Opens the window a launch asks for and starts its agent session there.
fn handle_launch(launch: Launch, key: input::KeyPress, app: &mut App, keys: &key_launch::Keys) {
    match launch {
        Launch::Ci {
            repo,
            workflow,
            run_url,
        } => handle_launch_ci(app, keys, &repo, &workflow, &run_url, key),
        Launch::Goal { epic, author } => handle_launch_goal(app, keys, &epic, &author, key),
        Launch::Issue {
            repo,
            number,
            author,
        } => {
            handle_launch_issue(app, keys, &repo, number, &author, key);
        }
        Launch::Security { package } => {
            handle_launch_security(app, keys, &package, key);
        }
        Launch::Pr {
            repo,
            number,
            ownership,
            author,
            head_branch,
        } => {
            handle_launch_pr(
                app,
                keys,
                &repo,
                number,
                ownership,
                &author,
                head_branch,
                key,
            );
        }
        Launch::Review { target, review } => {
            auto_review::start_by_hand(app, keys, &target, review, key);
        }
        Launch::LogError { kind } => {
            handle_launch_log_error(app, keys, &kind, key);
        }
        #[cfg(feature = "private")]
        Launch::MediaBlocked { title, error } => {
            handle_launch_media(app, keys, &title, &error, key);
        }
    }
}

fn open_pr_diff(
    app: &mut App,
    keys: &key_launch::Keys,
    config: &config::Config,
    repo: &str,
    number: u64,
    author: &str,
) {
    let Some(authorship) = authorship(app, config, author, &format!("PR #{number}")) else {
        return;
    };
    let project = config.projects.window_project_for(&signal_repo(repo));
    let label = domain::InvestigationWindow::pr(
        &project,
        number,
        &authorship,
        domain::PrWindowActivity::Diff,
    )
    .label()
    .as_str()
    .to_string();
    key_launch::spawn(app, &keys.launched, label, async move {
        let shown =
            tokio::task::spawn_blocking(move || show_pr_diff(&project, number, &authorship))
                .await
                .unwrap_or_else(|err| Err(anyhow::anyhow!("opening the diff stopped: {err}")));
        terminal::launch_notice(shown)
    });
}

fn show_pr_diff(
    project: &domain::WindowProject,
    number: u64,
    authorship: &domain::Authorship,
) -> Result<terminal::WindowPlace> {
    let vacant = match terminal::claim(
        &domain::InvestigationWindow::pr(
            project,
            number,
            authorship,
            domain::PrWindowActivity::Diff,
        ),
        "opening the diff",
    )? {
        terminal::WindowClaim::Reused(place) => return Ok(place),
        terminal::WindowClaim::Vacant(vacant) => vacant,
    };

    let repo = project.repo();
    let cmd = format!("gh pr diff {number} -R {repo} | delta; read");
    vacant.open(None, &[], &cmd)
}

/// Opens `window` for a session a key started and hub records nothing about, off the loop. tmux
/// brings it into view; Rex opens it beside the TUI (decision 035).
fn launch_in_view(
    app: &mut App,
    keys: &key_launch::Keys,
    launch_config: investigations::LaunchConfig,
    window: domain::InvestigationWindow,
    spec: investigations::WorktreeSpec,
    key: input::KeyPress,
) {
    let label = window.label().as_str().to_string();
    let config = std::sync::Arc::clone(&keys.config);
    key_launch::spawn(app, &keys.launched, label, async move {
        terminal::launch_notice(
            investigations::launch(
                launch_config,
                investigations::LaunchedBy::Keypress(key, None),
                &window,
                spec,
                &config,
            )
            .await,
        )
    });
}

/// The slug of a repo a signal carried as text.
///
/// # Panics
/// Panics if `repo` is not a slug. Every such string was written by a
/// `RepoSlug`'s `Display`, from GitHub or from `hub.toml`, so only a bug in
/// hub can produce one that does not parse.
fn signal_repo(repo: &str) -> domain::RepoSlug {
    repo.parse()
        .unwrap_or_else(|err| unreachable!("signal carried a repo that is not a slug: {err}"))
}

/// Whether `subject`'s signal is mine, from the login it carried, such as `PR #12`'s, or `None`
/// with why that login is not a GitHub login shown to the user.
///
/// A tab's label names someone else's login, so one that could change what the label says stops
/// the launch rather than the signal (decisions 033 and 035). The message says "window" in tmux
/// and Rex alike, because it is written before hub knows the terminal, and Rex calls a tab a
/// window too.
fn authorship(
    app: &mut App,
    config: &config::Config,
    raw: &str,
    subject: &str,
) -> Option<domain::Authorship> {
    match domain::GitHubLogin::parse(raw) {
        Ok(author) => Some(domain::Authorship::of(author, &config.github_username)),
        Err(reason) => {
            app.ui.flash = Some(format!("couldn't open a window for {subject}: {reason}"));
            None
        }
    }
}

/// The project tracking `repo`, or `None` with the reason it has none shown to the user.
///
/// Every launch that works in a clone goes through this, so a repository no
/// `[[project]]` tracks is refused instead of reaching another's clone.
fn tracked_project(
    app: &mut App,
    config: &config::Config,
    repo: &domain::RepoSlug,
) -> Option<config::Project> {
    match config.projects.tracked(repo) {
        Ok(project) => Some(project.clone()),
        Err(err) => {
            app.ui.flash = Some(format!("{err:#}"));
            None
        }
    }
}

fn handle_launch_ci(
    app: &mut App,
    keys: &key_launch::Keys,
    repo: &str,
    workflow: &str,
    run_url: &str,
    key: input::KeyPress,
) {
    let config: &config::Config = &keys.config;
    let Some(project) = tracked_project(app, config, &signal_repo(repo)) else {
        return;
    };
    let window = domain::InvestigationWindow::ci(&project.window_project(), workflow);
    launch_in_view(
        app,
        keys,
        investigations::ci::config(repo, run_url),
        window,
        investigations::WorktreeSpec::EphemeralFresh { project },
        key,
    );
}

fn handle_launch_issue(
    app: &mut App,
    keys: &key_launch::Keys,
    repo: &str,
    number: u64,
    author: &str,
    key: input::KeyPress,
) {
    let config: &config::Config = &keys.config;
    let Some(authorship) = authorship(app, config, author, &format!("issue #{number}")) else {
        return;
    };
    let Some(project) = tracked_project(app, config, &signal_repo(repo)) else {
        return;
    };
    let window = domain::InvestigationWindow::issue(&project.window_project(), number, &authorship);
    launch_in_view(
        app,
        keys,
        investigations::issue::config(repo, number),
        window,
        investigations::WorktreeSpec::EphemeralFresh { project },
        key,
    );
}

fn handle_launch_goal(
    app: &mut App,
    keys: &key_launch::Keys,
    epic: &domain::goals::IssueRef,
    author: &str,
    key: input::KeyPress,
) {
    let config: &config::Config = &keys.config;
    let domain::goals::IssueRef::GitHub { repo, number } = epic;
    let Some(authorship) = authorship(app, config, author, &format!("issue #{number}")) else {
        return;
    };
    let Some(project) = tracked_project(app, config, repo) else {
        return;
    };
    let window = domain::InvestigationWindow::goal(&project.window_project(), *number, &authorship);
    launch_in_view(
        app,
        keys,
        investigations::goal::config(epic),
        window,
        investigations::WorktreeSpec::EphemeralFresh { project },
        key,
    );
}

fn handle_launch_security(
    app: &mut App,
    keys: &key_launch::Keys,
    package: &domain::VulnerablePackage,
    key: input::KeyPress,
) {
    let config: &config::Config = &keys.config;
    let Some(project) = tracked_project(app, config, package.repo()) else {
        return;
    };
    let window =
        domain::InvestigationWindow::security(&project.window_project(), package.package());
    launch_in_view(
        app,
        keys,
        investigations::security::config(package),
        window,
        investigations::WorktreeSpec::EphemeralFresh { project },
        key,
    );
}

#[allow(
    clippy::too_many_arguments,
    reason = "each argument is one part of the launch it opens, and the key press that asked for it"
)]
fn handle_launch_pr(
    app: &mut App,
    keys: &key_launch::Keys,
    repo: &str,
    number: u64,
    ownership: PrOwnership,
    author: &str,
    head_branch: String,
    key: input::KeyPress,
) {
    let config: &config::Config = &keys.config;
    let Some(authorship) = authorship(app, config, author, &format!("PR #{number}")) else {
        return;
    };
    let Some(project) = tracked_project(app, config, &signal_repo(repo)) else {
        return;
    };
    let window = domain::InvestigationWindow::pr(
        &project.window_project(),
        number,
        &authorship,
        domain::PrWindowActivity::Investigate,
    );
    launch_in_view(
        app,
        keys,
        investigations::pr::ask_config(number, repo, ownership, author),
        window,
        investigations::WorktreeSpec::PullRequest {
            project,
            number,
            head_branch,
        },
        key,
    );
}

/// Brings a pull request's open agent session into view: its review, whichever skill runs it,
/// or failing that its investigation (decision 038).
///
/// The reviews come first, `review-code` before the others, because `review-code` is the session
/// hub starts on its own (decision 036). In tmux the reviews share one window and an investigation
/// has another, so the order picks the review in both terminals; only Rex also tells the review
/// skills apart.
fn handle_show_session(app: &mut App, keys: &key_launch::Keys, target: &PrReviewTarget) {
    let config: &config::Config = &keys.config;
    let Some(authorship) = authorship(
        app,
        config,
        &target.author,
        &format!("PR #{}", target.number),
    ) else {
        return;
    };
    let Some(project) = tracked_project(app, config, &signal_repo(&target.repo)) else {
        return;
    };
    let window_project = project.window_project();
    let windows: Vec<domain::InvestigationWindow> = domain::PrWindowActivity::SESSIONS_TO_SHOW
        .into_iter()
        .map(|activity| {
            domain::InvestigationWindow::pr(&window_project, target.number, &authorship, activity)
        })
        .collect();
    let subject = format!("{}#{}", window_project.short_name(), target.number);
    let shown = keys.shown.clone();
    // The terminal calls block, each within its limit, so they run off the loop and report back.
    drop(tokio::task::spawn_blocking(move || {
        let result = terminal::show(&windows, &format!("show the session for {subject}"));
        let _ = shown.blocking_send(terminal::show_notice(result, &subject));
    }));
}

fn handle_launch_log_error(
    app: &mut App,
    keys: &key_launch::Keys,
    kind: &domain::monitoring::error_kind::LogErrorKind,
    key: input::KeyPress,
) {
    let config: &config::Config = &keys.config;
    let Some(tracked) = tracked_project(app, config, &kind.repo) else {
        return;
    };
    let source = match kind.origin {
        domain::monitoring::error_kind::LogOrigin::Gcp { .. } => domain::AlertSource::Gcp,
        domain::monitoring::error_kind::LogOrigin::Loki => domain::AlertSource::Loki,
    };
    launch_in_view(
        app,
        keys,
        investigations::log_error::config(kind),
        domain::InvestigationWindow::alert(
            &tracked.window_project(),
            source,
            &kind.env,
            // expose: cleaned, cut and hashed into a Rex tab label and a tmux window name, never
            // prompt text. The signature names the window, so one kind keeps one window however
            // its values change.
            kind.tally.signature.as_untrusted().expose(),
        ),
        investigations::WorktreeSpec::EphemeralFresh { project: tracked },
        key,
    );
}

fn handle_open_pr_tool(
    app: &mut App,
    keys: &key_launch::Keys,
    tool: investigations::PrTool,
    repo: &str,
    number: u64,
    author: &str,
    head_branch: String,
) {
    let config: &config::Config = &keys.config;
    let Some(authorship) = authorship(app, config, author, &format!("PR #{number}")) else {
        return;
    };
    let Some(project) = tracked_project(app, config, &signal_repo(repo)) else {
        return;
    };
    let label = domain::InvestigationWindow::pr(
        &project.window_project(),
        number,
        &authorship,
        tool.activity(),
    )
    .label()
    .as_str()
    .to_string();
    key_launch::spawn(app, &keys.launched, label, async move {
        let result =
            investigations::open_pr_tool(&project, number, &authorship, &head_branch, tool).await;
        terminal::launch_notice(result)
    });
}

#[cfg(feature = "private")]
fn handle_launch_media(
    app: &mut App,
    keys: &key_launch::Keys,
    title: &domain::UntrustedText,
    error: &domain::UntrustedText,
    key: input::KeyPress,
) {
    let config: &config::Config = &keys.config;
    match investigations::media::config(title, error, &config.extra_credentials) {
        Ok(cfg) => launch_in_view(
            app,
            keys,
            cfg,
            // expose: cleaned, cut and hashed into a Rex tab label and a tmux window name,
            // never prompt text.
            domain::InvestigationWindow::media(title.expose()),
            investigations::WorktreeSpec::CurrentDir,
            key,
        ),
        Err(e) => {
            if let Some(notice) = terminal::launch_notice(Err(e)) {
                app.ui.flash = Some(notice);
            }
        }
    }
}

async fn handle_set_issue_labels(
    app: &mut App,
    config: &config::Config,
    tx: &mpsc::Sender<Result<Refresh>>,
    clones_tx: &mpsc::Sender<ClonesUpdated>,
    repo: String,
    number: u64,
    labels: Vec<String>,
) {
    match clients::github::set_issue_labels(
        config.github_token.expose_secret(),
        &repo,
        number,
        &labels,
    )
    .await
    {
        Ok(()) => {
            app.ui.flash = Some(format!("Marked #{number} ready for agent"));
            request_refresh(app, config, tx, clones_tx, false, None);
        }
        Err(e) => {
            app.ui.flash = Some(format!("Could not mark #{number} ready for agent: {e}"));
        }
    }
}

async fn handle_merge_pull_request(
    app: &mut App,
    config: &config::Config,
    tx: &mpsc::Sender<Result<Refresh>>,
    clones_tx: &mpsc::Sender<ClonesUpdated>,
    repo: String,
    number: u64,
) {
    match clients::github::merge_pull_request(config.github_token.expose_secret(), &repo, number)
        .await
    {
        Ok(()) => {
            app.ui.flash = Some(format!("Merged #{number}"));
            request_refresh(
                app,
                config,
                tx,
                clones_tx,
                true,
                Some(Duration::from_secs(5)),
            );
        }
        Err(e) => {
            app.ui.flash = Some(format!("Could not merge #{number}: {e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{on_refresh_tick, refresh_interval_chrono};
    use crate::state::{App, Effect};
    use chrono::Utc;

    fn showing_signals_aged(age: chrono::Duration) -> App {
        let mut app = App::default();
        app.data.last_updated = Some(Utc::now() - age);
        app
    }

    /// The daemon keeps the signals fresh but not the clones, so the clones have to be updated
    /// even when nothing else needs refreshing.
    #[test]
    fn the_clones_are_updated_on_the_tick_while_the_signals_are_fresh() {
        let effects = on_refresh_tick(&mut showing_signals_aged(chrono::Duration::zero())).unwrap();
        assert!(matches!(effects.as_slice(), [Effect::UpdateClones]));
    }

    #[test]
    fn stale_signals_are_refreshed_on_the_tick() {
        let effects =
            on_refresh_tick(&mut showing_signals_aged(refresh_interval_chrono())).unwrap();
        assert!(matches!(effects.as_slice(), [Effect::StartRefresh]));
    }
}
