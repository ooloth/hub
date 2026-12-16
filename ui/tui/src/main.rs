//! Hub TUI — the human-facing terminal dashboard for signal triage and launching investigations.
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
    handle_msg, App, DataState, DetailMode, Effect, Launch, Msg, PrOwnership, PrReview,
    PrReviewTarget, RefreshState, Screen, UiState,
};
use std::collections::{HashMap, HashSet};

mod auto_review;
mod display;
mod input;
mod investigations;
mod markdown;
mod render;
mod state;
mod terminal;
#[cfg(test)]
mod test_support;

#[cfg(feature = "private")]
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
    // Before Config::load, which resolves credentials through `op read` and
    // blocks while 1Password is locked. A mistyped HUB_PROFILE should refuse
    // immediately rather than after that wait.
    let profile = config::profile::from_env()?;

    let config = config::Config::load().await?;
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
    let initial_display = build_unified(initial_items.clone(), &initial_filter);

    let mut app = App {
        profile,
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
            agent_statuses: HashMap::new(),
            agent_statuses_known: false,
            agent_sessions_table,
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
    spawn_git_fetch(&config);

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
        linear_token: config.linear_token.clone(),
        private_workflow_names: config.private_monitor_workflow_names(),
        loki_envs: config.loki_envs(),
        gcp_envs: config.gcp_envs(),
        extra_credentials: config.extra_credentials.clone(),
    };

    drop(tokio::spawn(async move {
        let _ = tx.send(workflows::status::run(params).await).await;
    }));
}

fn spawn_git_fetch(config: &config::Config) {
    let projects: Vec<(String, domain::RepoSlug)> = config
        .projects
        .as_slice()
        .iter()
        .map(|p| (p.name.clone(), p.repo.clone()))
        .collect();
    drop(tokio::spawn(async move {
        if let Err(e) = workflows::fetch::run(&projects).await {
            eprintln!("hub fetch: {e}");
        }
    }));
}

fn request_refresh(
    app: &mut App,
    config: &config::Config,
    tx: &mpsc::Sender<Result<Refresh>>,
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
            linear_token: config.linear_token.clone(),
            private_workflow_names: config.private_monitor_workflow_names(),
            loki_envs: config.loki_envs(),
            gcp_envs: config.gcp_envs(),
            extra_credentials: config.extra_credentials.clone(),
        };
        let git_params = include_git_fetch.then(|| {
            config
                .projects
                .as_slice()
                .iter()
                .map(|p| (p.name.clone(), p.repo.clone()))
                .collect::<Vec<(String, domain::RepoSlug)>>()
        });
        let tx = tx.clone();
        drop(tokio::spawn(async move {
            tokio::time::sleep(d).await;
            let _ = tx.send(workflows::status::run(params).await).await;
            if let Some(projects) = git_params {
                if let Err(e) = workflows::fetch::run(&projects).await {
                    eprintln!("hub fetch: {e}");
                }
            }
        }));
    } else {
        if matches!(app.data.refresh_state, RefreshState::InProgress) {
            return;
        }
        app.data.refresh_state = RefreshState::InProgress;
        spawn_fetch(config, tx.clone());
        if include_git_fetch {
            spawn_git_fetch(config);
        }
    }
}

#[allow(clippy::future_not_send)] // conn holds rusqlite internals that are not Sync
async fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    conn: &rusqlite::Connection,
    config: &config::Config,
    tx: &mpsc::Sender<Result<Refresh>>,
    rx: &mut mpsc::Receiver<Result<Refresh>>,
) -> Result<()> {
    let mut events = EventStream::new();
    let mut refresh_interval =
        tokio::time::interval(tokio::time::Duration::from_secs(REFRESH_INTERVAL_SECS));
    // Consume the first tick so the interval fires after a full period.
    let _ = refresh_interval.tick().await;
    // Wakes the loop every minute so the "updated Xm ago" timestamp
    // advances without requiring a keypress, and reads the database.
    let mut display_interval = tokio::time::interval(tokio::time::Duration::from_mins(1));
    let _ = display_interval.tick().await;
    // Asks the terminal what each pull request's agent session is doing, often enough that a row
    // follows its session within seconds. Each ask runs off the loop, and one at a time.
    let mut agent_interval = tokio::time::interval(AGENT_STATUS_INTERVAL);
    agent_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let (agent_tx, mut agent_rx) = mpsc::channel(1);
    let mut agent_ask_running = false;
    'run: loop {
        let _ = terminal.draw(|f| render(f, app))?;

        let effects: Vec<Effect> = tokio::select! {
            Some(event) = events.next() => {
                if let Event::Key(key) = event.context("terminal event error")? {
                    if let Some(action) = key_to_action(app, key) {
                        handle_msg(app, Msg::Action(action))?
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
            _ = agent_interval.tick(), if !agent_ask_running => {
                agent_ask_running = true;
                ask_agent_statuses(review_windows(app, config), agent_tx.clone());
                vec![]
            }
            Some(statuses) = agent_rx.recv() => {
                agent_ask_running = false;
                handle_msg(app, Msg::AgentStatuses(statuses))?
            }
        };

        for effect in effects {
            if handle_effect(effect, app, conn, config, tx).await? {
                break 'run;
            }
        }
    }

    Ok(())
}

/// How often the TUI asks the terminal what each agent session is doing. One ask in Rex is a lookup
/// of the TUI's session, a tab listing and one status call per open review tab, about 30 ms each
/// (Rex 1.0.1, 2026-12-15).
const AGENT_STATUS_INTERVAL: std::time::Duration = std::time::Duration::from_secs(3);

/// The window each pull request on screen would have its review session in, for pull requests in
/// a tracked project whose author is a GitHub login. Others are left out, since hub opens no
/// window for them.
fn review_windows(
    app: &App,
    config: &config::Config,
) -> Vec<(domain::pr_id::PrId, domain::InvestigationWindow)> {
    app.data
        .raw_items
        .iter()
        .filter_map(|item| match item {
            workflows::status::StatusItem::Pr(pr) => Some(pr),
            _ => None,
        })
        .filter_map(|pr| {
            let author = domain::GitHubLogin::parse(&pr.author).ok()?;
            let project = config.projects.tracked(&pr.repo).ok()?;
            let window = domain::InvestigationWindow::pr(
                &project.window_project(),
                pr.number,
                &domain::Authorship::of(author, &config.github_username),
                domain::PrWindowActivity::Review(domain::ReviewSkill::ReviewCode),
            );
            Some((domain::pr_id::PrId::of(pr), window))
        })
        .collect()
}

/// Asks the terminal, on a blocking thread, what the sessions in `wanted` are doing, and sends
/// the answer to the loop.
///
/// Not awaited: the answer, or `None` when the terminal could not be asked, arrives on `answer`,
/// and the loop asks again only once it has. `None` clears every row's status, so a terminal that
/// stops answering never leaves a row claiming an agent is still working.
fn ask_agent_statuses(
    wanted: Vec<(domain::pr_id::PrId, domain::InvestigationWindow)>,
    answer: mpsc::Sender<Option<HashMap<domain::pr_id::PrId, domain::AgentStatus>>>,
) {
    drop(tokio::task::spawn_blocking(move || {
        let statuses = terminal::agent_statuses(&wanted).ok();
        let _ = answer.blocking_send(statuses);
    }));
}

/// Starts a refresh of its own when the signals on screen are older than the refresh interval.
/// Newer signals in the cache reach the screen through the database read on the display tick.
fn on_refresh_tick(app: &mut App) -> Result<Vec<Effect>> {
    let fresh = app
        .data
        .last_updated
        .is_some_and(|updated| Utc::now() - updated < refresh_interval_chrono());
    if fresh {
        Ok(vec![])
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
    config: &config::Config,
    tx: &mpsc::Sender<Result<Refresh>>,
) -> Result<bool> {
    match effect {
        Effect::Quit => return Ok(true),
        Effect::OpenUrl(url) => {
            let _ = open::that_detached(url);
        }
        Effect::OpenPrDiffInDelta {
            repo,
            number,
            author,
        } => open_pr_diff(app, config, &repo, number, &author),
        Effect::OpenInOcto {
            repo,
            number,
            author,
            head_branch,
        } => {
            handle_open_pr_tool(
                app,
                config,
                PrTool::Octo,
                repo,
                number,
                &author,
                head_branch,
            )
            .await;
        }
        Effect::OpenInLazygit {
            repo,
            number,
            author,
            head_branch,
        } => {
            handle_open_pr_tool(
                app,
                config,
                PrTool::Lazygit,
                repo,
                number,
                &author,
                head_branch,
            )
            .await;
        }
        Effect::SetIssueLabels {
            repo,
            number,
            labels,
        } => {
            handle_set_issue_labels(app, config, tx, repo, number, labels).await;
        }
        Effect::MergePullRequest { repo, number } => {
            handle_merge_pull_request(app, config, tx, repo, number).await;
        }
        Effect::StartRefresh => request_refresh(app, config, tx, true, None),
        Effect::WriteCache(fresh) => {
            let payload = fresh.payload();
            store::status_cache::upsert(conn, &payload.json, payload.schema_version)
                .context("failed to upsert status cache")?;
        }
        Effect::Launch(launch) => handle_launch(launch, app, conn, config).await,
        Effect::ShowSession(target) => handle_show_session(app, config, &target),
        Effect::AutoReview => handle_auto_review(app, conn, config).await,
    }
    Ok(false)
}

/// Opens the window a launch asks for and starts its agent session there.
#[allow(clippy::future_not_send)] // conn holds rusqlite internals that are not Sync
async fn handle_launch(
    launch: Launch,
    app: &mut App,
    conn: &rusqlite::Connection,
    config: &config::Config,
) {
    match launch {
        Launch::Ci {
            repo,
            workflow,
            run_url,
        } => handle_launch_ci(app, config, repo, workflow, run_url).await,
        Launch::Issue {
            repo,
            number,
            author,
        } => {
            handle_launch_issue(app, config, repo, number, &author).await;
        }
        Launch::Pr {
            repo,
            number,
            ownership,
            author,
            head_branch,
        } => {
            handle_launch_pr(app, config, repo, number, ownership, &author, head_branch).await;
        }
        Launch::Review { target, review } => {
            handle_review_pr(app, conn, config, &target, review).await;
        }
        Launch::Gcp {
            project,
            repo,
            env,
            title,
            message,
            line,
            url,
            lookback,
            gcp_project,
        } => {
            handle_launch_gcp(
                app,
                config,
                project,
                repo,
                env,
                title,
                message,
                line,
                url,
                lookback,
                gcp_project,
            )
            .await;
        }
        Launch::Loki {
            project,
            repo,
            env,
            title,
            message,
            line,
            url,
            lookback,
        } => {
            handle_launch_loki(
                app, config, project, repo, env, title, message, line, url, lookback,
            )
            .await;
        }
        #[cfg(feature = "private")]
        Launch::MediaBlocked { title, error } => {
            handle_launch_media(app, config, title, error).await;
        }
    }
}

fn open_pr_diff(app: &mut App, config: &config::Config, repo: &str, number: u64, author: &str) {
    let Some(authorship) = authorship(app, config, author, &format!("PR #{number}")) else {
        return;
    };
    let project = config.projects.window_project_for(&signal_repo(repo));
    report_launch(app, show_pr_diff(&project, number, &authorship));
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

/// Puts what became of a launch in the status bar: the error, or which tab
/// opened or was already open when the user cannot see it (decision 035).
fn report_launch(app: &mut App, result: Result<terminal::WindowPlace>) {
    if let Some(notice) = terminal::launch_notice(result) {
        app.ui.flash = Some(notice);
    }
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

async fn handle_launch_ci(
    app: &mut App,
    config: &config::Config,
    repo: String,
    workflow: String,
    run_url: String,
) {
    let Some(project) = tracked_project(app, config, &signal_repo(&repo)) else {
        return;
    };
    let window = domain::InvestigationWindow::ci(&project.window_project(), &workflow);
    let result = investigations::launch(
        investigations::ci::config(&repo, &run_url),
        &window,
        investigations::WorktreeSpec::EphemeralFresh { project },
        config,
    )
    .await;
    report_launch(app, result);
}

async fn handle_launch_issue(
    app: &mut App,
    config: &config::Config,
    repo: String,
    number: u64,
    author: &str,
) {
    let Some(authorship) = authorship(app, config, author, &format!("issue #{number}")) else {
        return;
    };
    let Some(project) = tracked_project(app, config, &signal_repo(&repo)) else {
        return;
    };
    let window = domain::InvestigationWindow::issue(&project.window_project(), number, &authorship);
    let result = investigations::launch(
        investigations::issue::config(&repo, number),
        &window,
        investigations::WorktreeSpec::EphemeralFresh { project },
        config,
    )
    .await;
    report_launch(app, result);
}

async fn handle_launch_pr(
    app: &mut App,
    config: &config::Config,
    repo: String,
    number: u64,
    ownership: PrOwnership,
    author: &str,
    head_branch: String,
) {
    let Some(authorship) = authorship(app, config, author, &format!("PR #{number}")) else {
        return;
    };
    let Some(project) = tracked_project(app, config, &signal_repo(&repo)) else {
        return;
    };
    let window = domain::InvestigationWindow::pr(
        &project.window_project(),
        number,
        &authorship,
        domain::PrWindowActivity::Investigate,
    );
    let result = investigations::launch(
        investigations::pr::ask_config(number, &repo, ownership, author),
        &window,
        investigations::WorktreeSpec::PullRequest {
            project,
            number,
            head_branch,
        },
        config,
    )
    .await;
    report_launch(app, result);
}

/// Brings a pull request's open agent session into view: its review, whichever skill runs it,
/// or failing that its investigation (decision 038).
///
/// The reviews come first, `review-code` before the others, because `review-code` is the session
/// hub starts on its own (decision 036). In tmux every one of these shares the PR's window, so
/// the order matters only in Rex.
fn handle_show_session(app: &mut App, config: &config::Config, target: &PrReviewTarget) {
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
    let windows: Vec<domain::InvestigationWindow> = [
        domain::PrWindowActivity::Review(domain::ReviewSkill::ReviewCode),
        domain::PrWindowActivity::Review(domain::ReviewSkill::ReviewPrCommentsConverge),
        domain::PrWindowActivity::Review(domain::ReviewSkill::ReviewConverge),
        domain::PrWindowActivity::Investigate,
    ]
    .into_iter()
    .map(|activity| {
        domain::InvestigationWindow::pr(&window_project, target.number, &authorship, activity)
    })
    .collect();
    let subject = format!("{}#{}", window_project.short_name(), target.number);
    let result = terminal::show(&windows, &format!("show the session for {subject}"));
    if let Some(notice) = terminal::show_notice(result, &subject) {
        app.ui.flash = Some(notice);
    }
}

#[allow(clippy::future_not_send)] // conn holds rusqlite internals that are not Sync
async fn handle_review_pr(
    app: &mut App,
    conn: &rusqlite::Connection,
    config: &config::Config,
    target: &PrReviewTarget,
    review: PrReview,
) {
    match start_review(app, conn, config, target, review, domain::StartedBy::Manual).await {
        ReviewStart::Launched { place, unrecorded } => {
            let notice = terminal::launch_notice(place);
            match (notice, unrecorded) {
                (Some(notice), Some(unrecorded)) => {
                    app.ui.flash = Some(format!("{notice} · {unrecorded}"));
                }
                (Some(notice), None) | (None, Some(notice)) => app.ui.flash = Some(notice),
                (None, None) => {}
            }
        }
        ReviewStart::NotStarted(notice) => app.ui.flash = Some(notice),
        ReviewStart::AlreadyClaimed | ReviewStart::Refused => {}
    }
}

/// How a review session may open, given its claim.
///
/// An automatic launch holds the claim that added its row, so one cannot be written without the
/// claim (see docs/invariants/an-agent-session-hub-starts-on-its-own-is-recorded-before-it-opens.md).
/// A keypress opens its window whatever the claim found, and passes a session id only when it
/// added the row.
enum ReviewLaunch {
    /// Started with a keypress, with the claim when this start added the row.
    Manual(Option<store::agent_sessions::ClaimedSession>),
    /// Started by hub, with the claim that added its row.
    Automatic(store::agent_sessions::ClaimedSession),
}

impl ReviewLaunch {
    /// The claim the session starts under, if any.
    const fn claimed(&self) -> Option<store::agent_sessions::ClaimedSession> {
        match self {
            Self::Manual(claimed) => *claimed,
            Self::Automatic(claimed) => Some(*claimed),
        }
    }
}

/// What became of starting a review session.
enum ReviewStart {
    /// The launch ran: where its window is, or why it failed, and why the session is not
    /// recorded, when it is not.
    Launched {
        place: Result<terminal::WindowPlace>,
        unrecorded: Option<String>,
    },
    /// An automatic start whose request a recorded session already stands for. Nothing opened.
    AlreadyClaimed,
    /// An automatic start that could not be recorded, and so did not open, with why.
    NotStarted(String),
    /// The pull request cannot be reviewed here, and the status bar already says why.
    Refused,
}

/// Starts a review session on `target`, recorded as started `by` a keypress or by hub.
///
/// The session is recorded before it opens, so it stands for its request and hub starts no second
/// session on it (decision 037). The session id goes to Claude Code only when this start added
/// the row, so every id a session starts under is one the record holds. A keypress always opens
/// the window, recorded or not, and says when it is not. An automatic start opens only when it
/// added the row, so a request already recorded, or a row that cannot be written, opens nothing
/// and is never tried in a loop.
#[allow(clippy::future_not_send)] // conn holds rusqlite internals that are not Sync
async fn start_review(
    app: &mut App,
    conn: &rusqlite::Connection,
    config: &config::Config,
    target: &PrReviewTarget,
    review: PrReview,
    by: domain::StartedBy,
) -> ReviewStart {
    let Some(authorship) = authorship(
        app,
        config,
        &target.author,
        &format!("PR #{}", target.number),
    ) else {
        return ReviewStart::Refused;
    };
    let Some(project) = tracked_project(app, config, &signal_repo(&target.repo)) else {
        return ReviewStart::Refused;
    };
    let window = domain::InvestigationWindow::pr(
        &project.window_project(),
        target.number,
        &authorship,
        domain::PrWindowActivity::Review(review.skill()),
    );
    let session = domain::AgentSessionId::from_uuid(uuid::Uuid::new_v4());
    let record =
        investigations::pr::review_record(target, review, by, session, window.label().as_str());
    let (claimed, unrecorded) = match (&record, app.data.agent_sessions_table) {
        (None, _) => (None, None),
        (Some(_), store::agent_sessions::TableShape::Other) => (
            None,
            Some(
                "this session is not recorded: agent_sessions has another shape than this hub writes"
                    .to_string(),
            ),
        ),
        (Some(record), store::agent_sessions::TableShape::Ready) => {
            match store::agent_sessions::claim(conn, record, Utc::now()) {
                Ok(store::agent_sessions::Claim::Claimed(claimed)) => (claimed, None),
                Ok(store::agent_sessions::Claim::AlreadyClaimed) => (None, None),
                Err(err) => (None, Some(format!("this session is not recorded: {err:#}"))),
            }
        }
    };
    let launch = match (by, claimed, &unrecorded) {
        (domain::StartedBy::Manual, claimed, _) => ReviewLaunch::Manual(claimed),
        (domain::StartedBy::Auto, Some(claimed), _) => ReviewLaunch::Automatic(claimed),
        (domain::StartedBy::Auto, None, None) => return ReviewStart::AlreadyClaimed,
        (domain::StartedBy::Auto, None, Some(reason)) => {
            return ReviewStart::NotStarted(format!("didn't start review-code: {reason}"));
        }
    };
    let config_for_launch = investigations::LaunchConfig {
        session_id: launch.claimed(),
        ..investigations::pr::review_config(target, review)
    };
    let result = investigations::launch(
        config_for_launch,
        &window,
        investigations::WorktreeSpec::PullRequest {
            project,
            number: target.number,
            head_branch: target.head_branch.clone(),
        },
        config,
    )
    .await;
    ReviewStart::Launched {
        place: result,
        unrecorded,
    }
}

/// Starts a review session for each new request for my review by name, in repositories that opt
/// in, within the session limit (decision 036). Runs after each read of the database.
///
/// The first time automatic reviews run here, every request already waiting is skipped and
/// recorded so, and the status bar says how many. A request already recorded starts nothing.
#[allow(clippy::future_not_send)] // conn holds rusqlite internals that are not Sync
async fn handle_auto_review(app: &mut App, conn: &rusqlite::Connection, config: &config::Config) {
    let hub_auto_review = std::env::var("HUB_AUTO_REVIEW").ok();
    if !auto_review::allowed(app.profile, hub_auto_review.as_deref())
        || !config.auto_review.is_on_anywhere()
        || !app.data.agent_statuses_known
    {
        return;
    }
    if app.data.agent_sessions_table == store::agent_sessions::TableShape::Other {
        app.ui.flash = Some(
            "automatic reviews are off: agent_sessions has another shape than this hub writes"
                .to_string(),
        );
        return;
    }
    let prs: Vec<domain::PullRequest> = app
        .data
        .raw_items
        .iter()
        .filter_map(|item| match item {
            workflows::status::StatusItem::Pr(pr) => Some(pr.clone()),
            _ => None,
        })
        .collect();
    let pending = domain::pending_reviews(&prs, &config.auto_review);
    let recorded = match store::agent_sessions::recorded(conn) {
        Ok(recorded) => recorded,
        Err(err) => {
            app.ui.flash = Some(format!("couldn't read the agent session record: {err:#}"));
            return;
        }
    };
    let open: HashSet<domain::pr_id::PrId> = app.data.agent_statuses.keys().cloned().collect();
    let open_auto = domain::open_auto_sessions(&recorded, &open);
    let pending = domain::without_open_tabs(pending, &open);
    let max = config.auto_review.max_sessions();
    match domain::plan(&pending, &recorded, open_auto, max) {
        domain::AutoReviewPlan::FirstRun { skip } => skip_waiting_requests(app, conn, &skip),
        domain::AutoReviewPlan::Start { start, held_back } => {
            start_reviews(app, conn, config, &prs, &start, held_back, max.get()).await;
        }
    }
}

/// Records each request in `skip` as skipped, the first time automatic reviews run, and says in
/// the status bar how many it skipped.
fn skip_waiting_requests(
    app: &mut App,
    conn: &rusqlite::Connection,
    skip: &[domain::PendingReview],
) {
    let mut written = 0;
    for request in skip {
        let baseline = domain::AgentSessionRecord {
            key: request.key(),
            origin: domain::SessionOrigin::Baseline,
        };
        // Only a row this run added counts: a request already started by hand is not skipped,
        // and leaves nothing that marks the first run as done.
        match store::agent_sessions::claim(conn, &baseline, Utc::now()) {
            Ok(store::agent_sessions::Claim::Claimed(_)) => written += 1,
            Ok(store::agent_sessions::Claim::AlreadyClaimed) => {}
            Err(err) => {
                app.ui.flash = Some(format!("couldn't skip {}: {err:#}", request.pr));
                return;
            }
        }
    }
    if let Some(notice) = auto_review::skipped_notice(written) {
        app.ui.flash = Some(notice);
    }
}

/// Starts a review session for each request in `start`, and says in the status bar which started,
/// how many `held_back` wait on the limit `max`, and any that failed.
#[allow(clippy::future_not_send)] // conn holds rusqlite internals that are not Sync
async fn start_reviews(
    app: &mut App,
    conn: &rusqlite::Connection,
    config: &config::Config,
    prs: &[domain::PullRequest],
    start: &[domain::PendingReview],
    held_back: usize,
    max: usize,
) {
    let mut started = Vec::new();
    let mut problems = Vec::new();
    for request in start {
        let Some(pr) = prs
            .iter()
            .find(|pr| domain::pr_id::PrId::of(pr) == request.pr)
        else {
            unreachable!("a pending request names a pull request it was read from");
        };
        let target = PrReviewTarget::from_pr(pr);
        let subject = format!(
            "{}#{}",
            config.projects.window_project_for(&pr.repo).short_name(),
            pr.number
        );
        match start_review(
            app,
            conn,
            config,
            &target,
            PrReview::ReviewPeer,
            domain::StartedBy::Auto,
        )
        .await
        {
            ReviewStart::Launched {
                place: Ok(terminal::WindowPlace::InView | terminal::WindowPlace::Opened(_)),
                ..
            } => started.push(subject),
            // An earlier session's window is still open for this pull request, so it was left as
            // it is and no new session opened.
            ReviewStart::Launched {
                place: Ok(terminal::WindowPlace::AlreadyOpen(_)),
                ..
            }
            | ReviewStart::AlreadyClaimed
            | ReviewStart::Refused => {}
            ReviewStart::Launched {
                place: Err(err), ..
            } => problems.push(format!("{subject}: {err:#}")),
            ReviewStart::NotStarted(reason) => problems.push(format!("{subject}: {reason}")),
        }
    }
    let notice = auto_review::started_notice(&started, held_back, max);
    let notices: Vec<String> = notice.into_iter().chain(problems).collect();
    if !notices.is_empty() {
        app.ui.flash = Some(notices.join(" · "));
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_launch_gcp(
    app: &mut App,
    config: &config::Config,
    project: String,
    repo: domain::RepoSlug,
    env: String,
    title: String,
    message: domain::UntrustedText,
    line: domain::UntrustedText,
    url: String,
    lookback: String,
    gcp_project: String,
) {
    let Some(tracked) = tracked_project(app, config, &repo) else {
        return;
    };
    let result = investigations::launch(
        investigations::gcp::config(
            &project,
            &env,
            &title,
            &message,
            &line,
            &url,
            &lookback,
            &gcp_project,
        ),
        &domain::InvestigationWindow::alert(
            &tracked.window_project(),
            domain::AlertSource::Gcp,
            &env,
            // expose: cleaned, cut and hashed into a Rex tab label and a tmux window name, never
            // prompt text.
            message.expose(),
        ),
        investigations::WorktreeSpec::Ephemeral { project: tracked },
        config,
    )
    .await;
    report_launch(app, result);
}

#[allow(clippy::too_many_arguments)]
async fn handle_launch_loki(
    app: &mut App,
    config: &config::Config,
    project: String,
    repo: domain::RepoSlug,
    env: String,
    title: String,
    message: domain::UntrustedText,
    line: domain::UntrustedText,
    url: String,
    lookback: String,
) {
    let Some(tracked) = tracked_project(app, config, &repo) else {
        return;
    };
    let result = investigations::launch(
        investigations::loki::config(&project, &env, &title, &message, &line, &url, &lookback),
        &domain::InvestigationWindow::alert(
            &tracked.window_project(),
            domain::AlertSource::Loki,
            &env,
            // expose: cleaned, cut and hashed into a Rex tab label and a tmux window name, never
            // prompt text.
            message.expose(),
        ),
        investigations::WorktreeSpec::Ephemeral { project: tracked },
        config,
    )
    .await;
    report_launch(app, result);
}

/// A tool the PR submenu opens in the PR's worktree.
#[derive(Clone, Copy)]
enum PrTool {
    Octo,
    Lazygit,
}

async fn handle_open_pr_tool(
    app: &mut App,
    config: &config::Config,
    tool: PrTool,
    repo: String,
    number: u64,
    author: &str,
    head_branch: String,
) {
    let Some(authorship) = authorship(app, config, author, &format!("PR #{number}")) else {
        return;
    };
    let Some(project) = tracked_project(app, config, &signal_repo(&repo)) else {
        return;
    };
    let result = match tool {
        PrTool::Octo => {
            investigations::open_in_octo(&project, number, &authorship, &head_branch).await
        }
        PrTool::Lazygit => {
            investigations::open_in_lazygit(&project, number, &authorship, &head_branch).await
        }
    };
    report_launch(app, result);
}

#[cfg(feature = "private")]
async fn handle_launch_media(
    app: &mut App,
    config: &config::Config,
    title: domain::UntrustedText,
    error: domain::UntrustedText,
) {
    let result = match investigations::media::config(&title, &error, &config.extra_credentials) {
        Ok(cfg) => {
            investigations::launch(
                cfg,
                // expose: cleaned, cut and hashed into a Rex tab label and a tmux window name,
                // never prompt text.
                &domain::InvestigationWindow::media(title.expose()),
                investigations::WorktreeSpec::CurrentDir,
                config,
            )
            .await
        }
        Err(e) => Err(e),
    };
    report_launch(app, result);
}

async fn handle_set_issue_labels(
    app: &mut App,
    config: &config::Config,
    tx: &mpsc::Sender<Result<Refresh>>,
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
            request_refresh(app, config, tx, false, None);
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
    repo: String,
    number: u64,
) {
    match clients::github::merge_pull_request(config.github_token.expose_secret(), &repo, number)
        .await
    {
        Ok(()) => {
            app.ui.flash = Some(format!("Merged #{number}"));
            request_refresh(app, config, tx, true, Some(Duration::from_secs(5)));
        }
        Err(e) => {
            app.ui.flash = Some(format!("Could not merge #{number}: {e}"));
        }
    }
}
