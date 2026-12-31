use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use domain::{InvestigationPrompt, UntrustedText};

use crate::terminal::{claim, claim_quietly, QuietClaim, WindowClaim, WindowPlace};

use super::command::compose;

/// Foreign text too large for a prompt, handed to the agent as a file.
///
/// The file is the second way hub puts text it did not write in front of an
/// agent, so it is fenced exactly as a prompt segment is. `source` travels with
/// the body because the file is written by `launch`, which has no idea what
/// kind of signal produced it.
pub(crate) struct SupportingData {
    /// Human-readable provenance, e.g. "loki log lines".
    pub(crate) source: String,
    /// The text itself.
    pub(crate) body: UntrustedText,
}

impl SupportingData {
    /// What gets written to the file.
    pub(crate) fn file_contents(&self) -> String {
        domain::fenced(&self.source, &self.body)
    }
}

/// Who started a session, which decides where its window opens and whether it must be recorded.
///
/// A session hub starts on its own can only be launched holding the claim that wrote its row, so
/// an unrecorded automatic session is not expressible (see
/// docs/invariants/an-agent-session-hub-starts-on-its-own-is-recorded-before-it-opens.md).
pub(crate) enum LaunchedBy {
    /// A key: tmux moves to the window, and to an open one it finds. Only a key can make its
    /// [`crate::input::KeyPress`]. It carries the claim when this press wrote the session's row,
    /// and opens either way.
    Keypress(
        crate::input::KeyPress,
        Option<store::agent_sessions::ClaimedSession>,
    ),
    /// hub, without a keypress: the window opens in the background, an open one is left as it is
    /// and reported already open, and the claim on its row is required.
    Unattended(store::agent_sessions::ClaimedSession),
}

pub(crate) struct LaunchConfig {
    pub(crate) system_prompt: String,
    pub(crate) prompt: InvestigationPrompt,
    /// Large supplemental data the agent should read. Written to a temp file
    /// before launch to avoid hitting OS argument-size limits that would occur
    /// if the data were inlined directly in `prompt`. The prompt refers to the
    /// file through a `SupportingDataPath` segment.
    pub(crate) supporting_data: Option<SupportingData>,
    pub(crate) model: String,
    pub(crate) allowed_tools: String,
    pub(crate) env: Vec<(String, String)>,
}

/// Describes the git worktree context an **investigation** agent runs in.
///
/// # This enum is for interactive sessions opened in a window only
///
/// `WorktreeSpec` is consumed by `launch()`. `open_pr_tool` opens the PR worktree
/// itself. See `docs/architecture/worktrees.md` for how
/// these worktrees are laid out and cleaned up.
///
/// # Choosing the right variant
///
/// **Never route an investigation to the default-branch worktree directly.**
/// That worktree (`~/.hub/repos/<repo name>/<branch>/`) is reset unconditionally
/// to `origin/<branch>` by every clone update and launch. Any agent working there longer than the
/// update interval will have its working tree silently wiped mid-session.
///
/// | Scenario                                                  | Variant to use   |
/// |-----------------------------------------------------------|------------------|
/// | Any session in a repository that is not about one pull request | `EphemeralFresh` |
/// | PR-specific code (review, fix, ask)                       | `PullRequest`    |
/// | No repository needed (media blocked)                      | `CurrentDir`     |
pub(crate) enum WorktreeSpec {
    /// Fetch latest refs, then create a fresh detached-HEAD worktree from trunk, which the
    /// background refresh never touches. Removed when the session exits unless something in it
    /// would be lost (`docs/invariants/a-worktree-is-kept-while-it-holds-work-or-a-session.md`).
    /// Files git ignores are not kept. Every session in a repository that is not about one pull
    /// request uses it, because an investigation can end in a fix and a goal's session reads the
    /// code its steps touch.
    EphemeralFresh { project: config::Project },
    /// Create or reuse a persistent PR worktree.
    PullRequest {
        project: config::Project,
        number: u64,
        head_branch: String,
    },
    /// Use the TUI's own working directory, for an investigation that needs no repository
    /// (`MediaBlocked`).
    #[cfg(feature = "private")]
    CurrentDir,
}

/// Opens an investigation in its own tmux window or Rex tab, or finds the window
/// already investigating this signal, and returns where it is.
///
/// `window` names the window, and naming it is what makes it addressable
/// afterwards: several investigations run side by side, each in its own window
/// or tab, without subdividing the TUI's own pane.
///
/// The claim comes before `resolve_worktree`, and that ordering is load bearing.
/// `WorktreeSpec::EphemeralFresh` creates a worktree whose
/// cleanup is appended to the command the window runs, so one resolved for a launch
/// that then finds an open window instead would have nothing to remove it. A window
/// that fails to open never runs that command, so its worktree is removed here, along
/// with its supporting-data file.
///
/// The launcher is checked first, as the TUI checked it at startup, because it
/// can be removed while the TUI runs, and a tmux window whose command fails at
/// once closes with the error in it, since tmux's `remain-on-exit` is off by
/// default. Checked here, the status bar names it, and no window or worktree is
/// made for it. Checking before the claim also means that while the launcher is
/// broken, a signal whose window is already open gets the error, not that window.
///
/// `launched_by` says who started the session and carries the claim on its recorded row
/// (decision 037), so the session starts under the id that row holds, given to Claude Code as
/// `--session-id`. The claim is not a field of `LaunchConfig`, so a launch config built elsewhere,
/// such as hub-private's, needs no field for it.
pub(crate) async fn launch(
    config: LaunchConfig,
    launched_by: LaunchedBy,
    window: &domain::InvestigationWindow,
    spec: WorktreeSpec,
    hub_config: &config::Config,
) -> Result<WindowPlace> {
    let deadline = launch_deadline();
    let launcher = &hub_config.investigation_launcher;
    config::investigation::ensure_launcher_runs(launcher)?;

    // The terminal calls block, each within its own limit, so they run on a blocking thread
    // rather than on the async worker the launch runs on.
    let quiet = matches!(launched_by, LaunchedBy::Unattended(_));
    let checked = window.clone();
    let vacant = match tokio::task::spawn_blocking(move || -> Result<Claimed> {
        if quiet {
            Ok(match claim_quietly(&checked, "investigation")? {
                QuietClaim::Occupied => Claimed::Open(WindowPlace::AlreadyOpen(checked.clone())),
                QuietClaim::Vacant(vacant) => Claimed::Vacant(vacant),
            })
        } else {
            Ok(match claim(&checked, "investigation")? {
                WindowClaim::Reused(place) => Claimed::Open(place),
                WindowClaim::Vacant(vacant) => Claimed::Vacant(vacant),
            })
        }
    })
    .await
    .context("checking the window stopped")??
    {
        Claimed::Open(place) => return Ok(place),
        Claimed::Vacant(vacant) => vacant,
    };

    let (cwd, ephemeral) = resolve_worktree(spec, deadline).await?;

    let supporting_data_path = match config.supporting_data {
        Some(ref data) => match write_supporting_data(data) {
            Ok(path) => Some(path),
            Err(err) => {
                return Err(discard(
                    err,
                    ephemeral.as_ref(),
                    None,
                    deadline.at_least(TIME_TO_REPORT),
                )
                .await)
            }
        },
        None => None,
    };

    let hub_tui = match std::env::current_exe().context(
        "hub-tui could not find its own path, which the window's worktree cleanup and an \
             automatic session's hook run",
    ) {
        Ok(path) => path,
        Err(err) => {
            return Err(discard(
                err,
                ephemeral.as_ref(),
                supporting_data_path.as_deref(),
                deadline.at_least(TIME_TO_REPORT),
            )
            .await)
        }
    };
    let cleanup = ephemeral
        .as_ref()
        .map(|worktree| worktree.removal_command(&hub_tui));
    let command = compose(
        config,
        launched_by,
        &cwd,
        &hub_config.investigation_mcp_servers,
        launcher,
        cleanup.as_deref(),
        supporting_data_path.as_deref(),
        &hub_tui,
    );

    let opened = tokio::task::spawn_blocking(move || {
        vacant.open(Some(&command.cwd), &command.env, &command.shell)
    })
    .await
    .context("opening the window stopped")
    .and_then(|opened| opened);
    match opened {
        Ok(place) => Ok(place),
        Err(err) => Err(discard(
            err,
            ephemeral.as_ref(),
            supporting_data_path.as_deref(),
            deadline.at_least(TIME_TO_REPORT),
        )
        .await),
    }
}

/// The argument the window's cleanup runs `hub-tui` with to remove its worktree when it is unused.
pub(crate) const REMOVE_WORKTREE_ARG: &str = "remove-worktree-if-unused";

/// Removes the worktree `path` from the clone `bare` when nothing in it would be lost and returns
/// `true`, or prints why it was kept and returns `false`, as the window's cleanup command runs it
/// once its agent exits. A worktree that could not be checked or removed is kept and reported.
#[allow(clippy::print_stdout)] // the window shows this line before it closes, and no TUI runs here
pub(crate) async fn remove_worktree_if_unused(bare: &Path, path: &Path) -> bool {
    let why = match workflows::worktree_cleanup::remove_worktree_if_unused(
        bare,
        path,
        workflows::deadline::Deadline::unbounded(),
    )
    .await
    {
        Ok(domain::KeepOrRemove::Remove) => return true,
        Ok(domain::KeepOrRemove::Keep(why)) => why.to_string(),
        Err(err) => format!("hub could not remove it: {err:#}"),
    };
    println!("hub kept {}: {why}.", path.display());
    false
}

/// What checking a launch's window found: one already open, or a vacant one to open.
enum Claimed {
    Open(WindowPlace),
    Vacant(crate::terminal::VacantWindow),
}

/// How long a launch keeps back from `domain::LAUNCH_GIVE_UP` to tidy up and report.
const TIME_TO_REPORT: std::time::Duration = std::time::Duration::from_secs(10);

/// The deadline every wait inside a launch keeps: a little under `domain::LAUNCH_GIVE_UP`, so a
/// wait that runs out fails with its own cause and the launch still has time to tidy up and report
/// before the launch as a whole is given up.
fn launch_deadline() -> workflows::deadline::Deadline {
    workflows::deadline::Deadline::after(domain::LAUNCH_GIVE_UP.saturating_sub(TIME_TO_REPORT))
}

/// Writes `data` where the investigation's agent will read it, returning the path.
fn write_supporting_data(data: &SupportingData) -> Result<PathBuf> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = PathBuf::from(format!("/tmp/hub-supporting-data-{nanos}.json"));
    std::fs::write(&path, data.file_contents())
        .with_context(|| format!("failed to write supporting data to {}", path.display()))?;
    Ok(path)
}

/// Removes what a launch made for a window that failed to open, and returns the launch's error.
///
/// The worktree's only other cleanup is the command its window runs once the agent exits, and a
/// window that timed out may open later and run it. So the worktree goes the same way as every
/// other worktree: removed only when nothing in it would be lost, with every wait stopping by
/// `deadline`. What is kept or could not be removed is added to the error, so the status bar names
/// what was left behind.
async fn discard(
    err: anyhow::Error,
    ephemeral: Option<&EphemeralWorktree>,
    supporting_data: Option<&Path>,
    deadline: workflows::deadline::Deadline,
) -> anyhow::Error {
    let mut left = Vec::new();
    if let Some(worktree) = ephemeral {
        match workflows::worktree_cleanup::remove_worktree_if_unused(
            &worktree.bare,
            &worktree.path,
            deadline,
        )
        .await
        {
            Ok(domain::KeepOrRemove::Remove) => {}
            Ok(domain::KeepOrRemove::Keep(why)) => {
                left.push(format!("kept {}: {why}", worktree.path.display()));
            }
            Err(removal) => left.push(format!("{removal:#}")),
        }
    }
    if let Some(path) = supporting_data {
        if let Err(removal) = std::fs::remove_file(path) {
            left.push(format!("couldn't remove {}: {removal}", path.display()));
        }
    }
    match left.as_slice() {
        [] => err,
        _ => err.context(format!(
            "left behind after the failed launch: {}",
            left.join("; ")
        )),
    }
}

/// A worktree made for one investigation, removed when its window's command ends unless something
/// in it would be lost.
struct EphemeralWorktree {
    bare: PathBuf,
    path: PathBuf,
}

impl EphemeralWorktree {
    /// The command the window runs once its agent exits: `hub_tui` removes the worktree when
    /// nothing in it would be lost (`docs/invariants/a-worktree-is-kept-while-it-holds-work-or-a-session.md`),
    /// and otherwise says why it kept it and waits, so the message is read before the window
    /// closes.
    fn removal_command(&self, hub_tui: &Path) -> String {
        let bare = self.bare.display();
        let path = self.path.display();
        let hub_tui = hub_tui.display();
        format!(
            "cd ~ && if [ ! -d '{path}' ]; then :; \
             elif '{hub_tui}' {REMOVE_WORKTREE_ARG} '{bare}' '{path}'; then :; \
             else printf '%s\\n' 'Press Enter to close.'; read -r hub_enter; fi"
        )
    }
}

/// A tool the PR submenu opens in the PR's worktree.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PrTool {
    Lazygit,
    Octo,
}

impl PrTool {
    /// What the tool's window does, which names the window.
    pub(crate) const fn activity(self) -> domain::PrWindowActivity {
        match self {
            Self::Lazygit => domain::PrWindowActivity::Lazygit,
            Self::Octo => domain::PrWindowActivity::Octo,
        }
    }

    /// What the TUI was doing, which an error names when the terminal it needs is missing.
    const fn what(self) -> &'static str {
        match self {
            Self::Lazygit => "opening lazygit",
            Self::Octo => "opening in neovim",
        }
    }

    /// The command the tool's window runs for PR `number`.
    fn shell(self, number: u64) -> String {
        match self {
            Self::Lazygit => "lazygit".to_string(),
            Self::Octo => format!("NVIM_APPNAME=nvim-ide nvim +'Octo pr edit {number}'"),
        }
    }
}

/// Opens `tool` in a window on PR `number`, in the PR's worktree, or returns where it is when it
/// is already open, as `terminal::claim` decides.
pub(crate) async fn open_pr_tool(
    project: &config::Project,
    number: u64,
    authorship: &domain::Authorship,
    head_branch: &str,
    tool: PrTool,
) -> Result<WindowPlace> {
    let activity = tool.activity();
    let what = tool.what();
    let shell = tool.shell(number);
    let window =
        domain::InvestigationWindow::pr(&project.window_project(), number, authorship, activity);
    let vacant = match tokio::task::spawn_blocking(move || claim(&window, what))
        .await
        .context("checking the window stopped")??
    {
        WindowClaim::Reused(place) => return Ok(place),
        WindowClaim::Vacant(vacant) => vacant,
    };

    let bare = synced_clone(project)?;
    let cwd = workflows::fetch::ensure_pr_worktree(&bare, number, head_branch, launch_deadline())
        .await
        .context("Failed to create PR worktree")?;

    tokio::task::spawn_blocking(move || vacant.open(Some(&cwd), &[], &shell))
        .await
        .context("opening the window stopped")?
}

async fn resolve_worktree(
    spec: WorktreeSpec,
    deadline: workflows::deadline::Deadline,
) -> Result<(PathBuf, Option<EphemeralWorktree>)> {
    match spec {
        WorktreeSpec::EphemeralFresh { project } => {
            let bare = synced_clone(&project)?;
            let path = workflows::fetch::fetch_and_create_investigation_worktree(&bare, deadline)
                .await
                .context("Failed to create investigation worktree")?;
            Ok((path.clone(), Some(EphemeralWorktree { bare, path })))
        }
        WorktreeSpec::PullRequest {
            project,
            number,
            head_branch,
        } => {
            let bare = synced_clone(&project)?;
            let cwd = workflows::fetch::ensure_pr_worktree(&bare, number, &head_branch, deadline)
                .await
                .context("Failed to create PR worktree")?;
            Ok((cwd, None))
        }
        #[cfg(feature = "private")]
        WorktreeSpec::CurrentDir => {
            let cwd = std::env::current_dir().context("Cannot determine working directory")?;
            Ok((cwd, None))
        }
    }
}

/// The bare clone of a tracked project, which must already have been fetched.
///
/// Taking the project rather than a repo is what keeps a launch for a
/// repository hub does not track out of a tracked one's clone of the same name.
fn synced_clone(project: &config::Project) -> Result<PathBuf> {
    let repo = &project.repo;
    let bare = workflows::fetch::bare_clone(repo);
    if !bare.exists() {
        bail!(
            "no clone of {repo} at {}: hub clones each [[project]] in hub.toml when it refreshes",
            bare.display()
        );
    }
    Ok(bare)
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::RepoSlug;

    /// A project hub tracks but has never cloned, so a launch that gets past the launcher check
    /// fails at the claim (outside tmux and Rex) or at the worktree, naming either one instead of
    /// the launcher.
    fn unfetched_project() -> config::Project {
        let repo: RepoSlug = "hub-tests/no-such-clone".parse().unwrap();
        config::Project {
            name: "no-such-clone".to_string(),
            short_name: domain::ProjectShortName::from_repo(&repo),
            repo,
            workflow: vec![],
            environment: vec![],
        }
    }

    fn hub_config_with(launcher: domain::InvestigationLauncher) -> config::Config {
        config::Config {
            github_token: secrecy::Secret::new("tok".to_string()),
            github_username: domain::GitHubLogin::parse("user").unwrap(),
            linear_token: None,
            loki_token: None,
            extra_credentials: std::collections::HashMap::new(),
            projects: config::Projects::default(),
            monitor: None,
            investigation_mcp_servers: domain::InvestigationMcpServers::default(),
            investigation_launcher: launcher,
            pr_authors: config::PrAuthors::default(),
            auto_review: domain::AutoReviewRules::default(),
            jira: None,
        }
    }

    /// A launcher removed after the TUI started is refused when `i` is pressed, so the status
    /// bar names it, instead of a window opening and closing on the launcher's error.
    #[tokio::test]
    async fn a_launch_whose_launcher_no_longer_runs_is_refused_naming_the_setting_and_path() {
        let launcher =
            domain::InvestigationLauncher::executable("/nonexistent/hub-tests/cc.bash").unwrap();
        let config = LaunchConfig {
            system_prompt: "system".to_string(),
            prompt: InvestigationPrompt::new().instruction("Investigate"),
            supporting_data: None,
            model: "sonnet".to_string(),
            allowed_tools: "Read".to_string(),
            env: vec![],
        };

        let err = launch(
            config,
            LaunchedBy::Keypress(crate::input::KeyPress::for_test(), None),
            &domain::InvestigationWindow::media("hub launcher test"),
            WorktreeSpec::EphemeralFresh {
                project: unfetched_project(),
            },
            &hub_config_with(launcher),
        )
        .await
        .unwrap_err();

        let message = format!("{err:#}");
        assert!(message.contains("[investigation] launcher"), "{message}");
        assert!(
            message.contains("\"/nonexistent/hub-tests/cc.bash\""),
            "{message}"
        );
    }

    /// A launch whose window failed to open removes the supporting-data file it wrote, and the
    /// status bar still says why the window didn't open.
    #[tokio::test]
    async fn a_launch_that_could_not_open_removes_its_supporting_data() {
        let dir = std::env::temp_dir().join(format!("hub-discard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("supporting-data.json");
        std::fs::write(&path, "{}").unwrap();

        let err = discard(
            anyhow::anyhow!("rex window new failed"),
            None,
            Some(&path),
            launch_deadline(),
        )
        .await;

        assert!(!path.exists(), "{} is still there", path.display());
        assert_eq!(format!("{err:#}"), "rex window new failed");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Every wait inside a launch stops in time to leave the launch time to tidy up and report
    /// before it is given up.
    #[test]
    fn a_launch_keeps_back_time_to_report_before_it_is_given_up() {
        let left = launch_deadline().limit(std::time::Duration::MAX);
        let expected = domain::LAUNCH_GIVE_UP.checked_sub(TIME_TO_REPORT).unwrap();
        assert!(
            left <= expected
                && left
                    > expected
                        .checked_sub(std::time::Duration::from_secs(1))
                        .unwrap(),
            "{left:?}"
        );
    }

    /// A bare clone with a fresh detached worktree, as a launch makes one.
    fn fresh_investigation_worktree(dir: &Path) -> EphemeralWorktree {
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        let origin = dir.join("origin");
        let bare = dir.join("bare");
        let worktree = bare.join("investigation-1");
        git(&[
            "-c",
            "init.defaultBranch=main",
            "init",
            "-q",
            &origin.to_string_lossy(),
        ]);
        git(&[
            "-C",
            &origin.to_string_lossy(),
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=T",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ]);
        git(&[
            "clone",
            "-q",
            "--bare",
            &origin.to_string_lossy(),
            &bare.to_string_lossy(),
        ]);
        git(&[
            "-C",
            &bare.to_string_lossy(),
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ]);
        git(&["-C", &bare.to_string_lossy(), "fetch", "-q", "origin"]);
        git(&[
            "-C",
            &bare.to_string_lossy(),
            "worktree",
            "add",
            "-q",
            "--detach",
            &worktree.to_string_lossy(),
            "origin/main",
        ]);
        EphemeralWorktree {
            bare,
            path: worktree,
        }
    }

    #[tokio::test]
    async fn a_failed_launch_removes_its_fresh_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = fresh_investigation_worktree(dir.path());

        let err = discard(
            anyhow::anyhow!("tmux new-window timed out"),
            Some(&worktree),
            None,
            launch_deadline(),
        )
        .await;

        assert!(!worktree.path.exists(), "the fresh worktree is still there");
        assert_eq!(format!("{err:#}"), "tmux new-window timed out");
    }

    /// A window that timed out can still open and write to its worktree, so a failed launch keeps
    /// a worktree that holds anything, and says why.
    #[tokio::test]
    async fn a_failed_launch_keeps_a_worktree_that_holds_work() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = fresh_investigation_worktree(dir.path());
        std::fs::write(worktree.path.join("notes.md"), "written by a session").unwrap();

        let err = discard(
            anyhow::anyhow!("tmux new-window timed out"),
            Some(&worktree),
            None,
            launch_deadline(),
        )
        .await;

        assert!(
            worktree.path.join("notes.md").is_file(),
            "the worktree holding work was removed"
        );
        let shown = format!("{err:#}");
        assert!(shown.contains("not committed"), "{shown}");
    }

    /// A failed launch waits for the clone's lock only until its deadline, then names the wait,
    /// rather than holding the launch open for a lock another process keeps.
    #[tokio::test]
    async fn a_failed_launch_stops_waiting_for_the_clone_at_its_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = fresh_investigation_worktree(dir.path());
        // The lock file workflows keeps beside the clone, held here as another process would.
        let lock = std::fs::File::create(dir.path().join("bare.lock")).unwrap();
        lock.lock().unwrap();

        let started = std::time::Instant::now();
        let err = discard(
            anyhow::anyhow!("tmux new-window timed out"),
            Some(&worktree),
            None,
            workflows::deadline::Deadline::after(std::time::Duration::from_millis(300)),
        )
        .await;

        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        let shown = format!("{err:#}");
        assert!(shown.contains("waited"), "{shown}");
        assert!(worktree.path.is_dir(), "the worktree was removed");
    }

    /// When the removal fails too, the error names what was left behind.
    #[tokio::test]
    async fn what_a_failed_launch_could_not_remove_is_named() {
        let path = std::env::temp_dir().join(format!(
            "hub-discard-never-written-{}.json",
            std::process::id()
        ));

        let err = discard(
            anyhow::anyhow!("rex window new failed"),
            None,
            Some(&path),
            launch_deadline(),
        )
        .await;

        let shown = format!("{err:#}");
        assert!(
            shown.starts_with("left behind after the failed launch: couldn't remove ")
                && shown.contains("hub-discard-never-written-")
                && shown.ends_with(": rex window new failed"),
            "{shown}"
        );
    }

    /// A tracked repo that has not been fetched yet has no clone, so the error
    /// has to say which repo and where it looked rather than only that it failed.
    #[test]
    fn a_tracked_repo_with_no_clone_is_an_error_naming_the_repo_and_the_path() {
        let repo: RepoSlug = "hub-tests/no-such-clone".parse().unwrap();
        let project = config::Project {
            name: "no-such-clone".to_string(),
            short_name: domain::ProjectShortName::from_repo(&repo),
            repo: repo.clone(),
            workflow: vec![],
            environment: vec![],
        };

        let error = synced_clone(&project).unwrap_err().to_string();

        assert!(error.contains("hub-tests/no-such-clone"), "{error}");
        assert!(
            error.contains(&workflows::fetch::bare_clone(&repo).display().to_string()),
            "{error}"
        );
    }

    /// A scratch folder holding a worktree path and a stand-in for `hub-tui` that records how it
    /// was called and exits with `code`, so `removal_command` can be run without git.
    struct StubRemoval {
        dir: tempfile::TempDir,
        worktree: EphemeralWorktree,
        hub_tui: PathBuf,
    }

    impl StubRemoval {
        fn new(code: i32) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().unwrap();
            let hub_tui = dir.path().join("hub-tui");
            std::fs::write(
                &hub_tui,
                format!(
                    "#!/bin/sh\nprintf '%s\\n' \"$*\" > '{}'\nexit {code}\n",
                    dir.path().join("called").display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&hub_tui, std::fs::Permissions::from_mode(0o755)).unwrap();
            let path = dir.path().join("investigation-1");
            std::fs::create_dir(&path).unwrap();
            let worktree = EphemeralWorktree {
                bare: dir.path().join("bare.git"),
                path,
            };
            Self {
                dir,
                worktree,
                hub_tui,
            }
        }

        /// Runs the window's cleanup with no terminal to answer it, returning what it printed.
        fn run(&self) -> String {
            let out = std::process::Command::new("sh")
                .args(["-c", &self.worktree.removal_command(&self.hub_tui)])
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        }

        /// The arguments the stand-in was called with, if it was called.
        fn called_with(&self) -> Option<String> {
            std::fs::read_to_string(self.dir.path().join("called")).ok()
        }
    }

    /// When `hub-tui` removes the worktree, the window closes without a word.
    #[test]
    fn a_removed_worktree_closes_the_window_silently() {
        let stub = StubRemoval::new(0);

        let printed = stub.run();

        assert_eq!(printed, "");
        assert_eq!(
            stub.called_with().unwrap(),
            format!(
                "{REMOVE_WORKTREE_ARG} {} {}\n",
                stub.worktree.bare.display(),
                stub.worktree.path.display()
            )
        );
    }

    /// When `hub-tui` keeps the worktree, the window waits, so its message is read before the
    /// window closes.
    #[test]
    fn a_kept_worktree_holds_the_window_open() {
        let stub = StubRemoval::new(1);

        let printed = stub.run();

        assert_eq!(printed, "Press Enter to close.\n");
    }

    /// A worktree already gone, such as one a refresh removed, needs no check.
    #[test]
    fn a_worktree_already_gone_is_not_checked() {
        let stub = StubRemoval::new(1);
        std::fs::remove_dir(&stub.worktree.path).unwrap();

        let printed = stub.run();

        assert_eq!(printed, "");
        assert_eq!(stub.called_with(), None);
    }
}
