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
    /// A key: tmux moves to the window, and to an open one it finds. It carries the claim when
    /// this press wrote the session's row, and opens either way.
    Keypress(Option<store::agent_sessions::ClaimedSession>),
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
/// `WorktreeSpec` is consumed by `launch()`. `open_in_lazygit` and `open_in_octo`
/// open the PR worktree themselves. See `docs/architecture/worktrees.md` for how
/// these worktrees are laid out and cleaned up.
///
/// # Choosing the right variant
///
/// **Never route an investigation to the default-branch worktree directly.**
/// That worktree (`~/.hub/repos/<repo name>/<branch>/`) is reset unconditionally
/// to `origin/<branch>` by every TUI refresh. Any agent working there longer than the refresh
/// interval will have its working tree silently wiped mid-session.
///
/// | Scenario                                                  | Variant to use   |
/// |-----------------------------------------------------------|------------------|
/// | Any investigation in a repository (CI, issue, security, Loki, GCP) | `EphemeralFresh` |
/// | PR-specific code (review, fix, ask)                       | `PullRequest`    |
/// | No repository needed (media blocked)                      | `CurrentDir`     |
pub(crate) enum WorktreeSpec {
    /// Fetch latest refs, then create a fresh detached-HEAD worktree from trunk, which the
    /// background refresh never touches. Removed when the session exits unless it holds
    /// uncommitted or unpushed work. Every investigation in a repository uses it, because any of
    /// them can end in a fix.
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
            Err(err) => return Err(discard(err, ephemeral.as_ref(), None, deadline).await),
        },
        None => None,
    };

    let cleanup = ephemeral.as_ref().map(EphemeralWorktree::removal_command);
    let hub_tui = match std::env::current_exe()
        .context("hub-tui could not find its own path, which an automatic session's hook runs")
    {
        Ok(path) => path,
        Err(err) => {
            return Err(discard(
                err,
                ephemeral.as_ref(),
                supporting_data_path.as_deref(),
                deadline,
            )
            .await)
        }
    };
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
            deadline,
        )
        .await),
    }
}

/// What checking a launch's window found: one already open, or a vacant one to open.
enum Claimed {
    Open(WindowPlace),
    Vacant(crate::terminal::VacantWindow),
}

/// The deadline every wait inside a launch keeps: a little under `domain::LAUNCH_GIVE_UP`, so a
/// wait that runs out fails with its own cause and the launch still has time to tidy up and report
/// before the launch as a whole is given up.
fn launch_deadline() -> workflows::deadline::Deadline {
    const TIME_TO_REPORT: std::time::Duration = std::time::Duration::from_secs(10);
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

/// Removes what a launch made for a window that never opened, and returns the launch's error.
///
/// The worktree's only other cleanup is the command its window runs once the agent exits, and
/// a window that failed to open never runs it. A removal that fails too is added to the
/// error, so the status bar names what was left behind.
async fn discard(
    err: anyhow::Error,
    ephemeral: Option<&EphemeralWorktree>,
    supporting_data: Option<&Path>,
    deadline: workflows::deadline::Deadline,
) -> anyhow::Error {
    let mut left = Vec::new();
    if let Some(worktree) = ephemeral {
        if let Err(removal) = workflows::fetch::remove_investigation_worktree(
            &worktree.bare,
            &worktree.path,
            deadline,
        )
        .await
        {
            left.push(format!("{removal:#}"));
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

/// A worktree made for one investigation, removed when its window's command ends unless it holds
/// uncommitted or unpushed work.
struct EphemeralWorktree {
    bare: PathBuf,
    path: PathBuf,
}

impl EphemeralWorktree {
    /// The shell command the window runs after the agent exits.
    ///
    /// It removes the worktree only when `git` shows nothing uncommitted and no commit that no
    /// remote holds, and both checks succeed, because any investigation can end in a fix.
    /// Otherwise it keeps the worktree, says where it is, and waits for Enter, since the window
    /// closes as soon as this command ends. A launch whose window never opened removes the
    /// worktree with `remove_investigation_worktree` instead, because nothing could have been
    /// written to it.
    fn removal_command(&self) -> String {
        let bare = self.bare.display();
        let path = self.path.display();
        format!(
            "cd ~ && if [ ! -d '{path}' ]; then :; \
             elif changes=$(GIT_OPTIONAL_LOCKS=0 git -C '{path}' status --porcelain) \
             && unpushed=$(git -C '{path}' rev-list HEAD --not --remotes) \
             && [ -z \"$changes\" ] && [ -z \"$unpushed\" ]; \
             then git -C '{bare}' worktree remove '{path}' 2>/dev/null || true; \
             else printf '%s\\n' 'hub kept {path}: it holds work that is not pushed, or git could not tell.' \
             'Press Enter to close.'; read -r hub_enter; fi"
        )
    }
}

pub(crate) async fn open_in_lazygit(
    project: &config::Project,
    number: u64,
    authorship: &domain::Authorship,
    head_branch: &str,
) -> Result<WindowPlace> {
    let vacant = match claim(
        &domain::InvestigationWindow::pr(
            &project.window_project(),
            number,
            authorship,
            domain::PrWindowActivity::Lazygit,
        ),
        "opening lazygit",
    )? {
        WindowClaim::Reused(place) => return Ok(place),
        WindowClaim::Vacant(vacant) => vacant,
    };

    let bare = synced_clone(project)?;
    let cwd = workflows::fetch::ensure_pr_worktree(&bare, number, head_branch, launch_deadline())
        .await
        .context("Failed to create PR worktree")?;

    vacant.open(Some(&cwd), &[], "lazygit")
}

pub(crate) async fn open_in_octo(
    project: &config::Project,
    number: u64,
    authorship: &domain::Authorship,
    head_branch: &str,
) -> Result<WindowPlace> {
    let vacant = match claim(
        &domain::InvestigationWindow::pr(
            &project.window_project(),
            number,
            authorship,
            domain::PrWindowActivity::Octo,
        ),
        "opening in neovim",
    )? {
        WindowClaim::Reused(place) => return Ok(place),
        WindowClaim::Vacant(vacant) => vacant,
    };

    let bare = synced_clone(project)?;
    let cwd = workflows::fetch::ensure_pr_worktree(&bare, number, head_branch, launch_deadline())
        .await
        .context("Failed to create PR worktree")?;

    vacant.open(
        Some(&cwd),
        &[],
        &format!("NVIM_APPNAME=nvim-ide nvim +'Octo pr edit {number}'"),
    )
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
            LaunchedBy::Keypress(None),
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

    /// A launch whose window never opened removes the supporting-data file it wrote, and the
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
            workflows::deadline::Deadline::unbounded(),
        )
        .await;

        assert!(!path.exists(), "{} is still there", path.display());
        assert_eq!(format!("{err:#}"), "rex window new failed");
        std::fs::remove_dir_all(&dir).unwrap();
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
            workflows::deadline::Deadline::unbounded(),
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

    /// A bare clone of a one-commit repository, as hub keeps one, with a detached worktree at
    /// that commit, all under a fresh directory named for `test`.
    struct ScratchWorktree {
        root: PathBuf,
        worktree: EphemeralWorktree,
    }

    impl ScratchWorktree {
        fn new(test: &str) -> Self {
            let root = std::env::temp_dir().join(format!("hub-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            let source = root.join("source");
            let bare = root.join("bare.git");
            let path = root.join("investigation-1");
            git(&root, &["init", "-q", &source.to_string_lossy()]);
            git(&source, &["commit", "-q", "--allow-empty", "-m", "first"]);
            git(
                &root,
                &[
                    "clone",
                    "-q",
                    "--bare",
                    &source.to_string_lossy(),
                    &bare.to_string_lossy(),
                ],
            );
            git(
                &bare,
                &[
                    "config",
                    "remote.origin.fetch",
                    "+refs/heads/*:refs/remotes/origin/*",
                ],
            );
            git(&bare, &["fetch", "-q", "origin"]);
            let head = git_stdout(&source, &["rev-parse", "HEAD"]);
            git(
                &bare,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "--detach",
                    &path.to_string_lossy(),
                    head.trim(),
                ],
            );
            Self {
                root,
                worktree: EphemeralWorktree { bare, path },
            }
        }

        /// Runs the window's cleanup with no terminal to answer it, returning what it printed.
        fn clean_up(&self) -> String {
            let out = std::process::Command::new("sh")
                .args(["-c", &self.worktree.removal_command()])
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        }
    }

    impl Drop for ScratchWorktree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn git(dir: &Path, args: &[&str]) {
        drop(git_stdout(dir, args));
    }

    fn git_stdout(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=hub test",
                "-c",
                "user.email=hub@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    /// A worktree holding nothing but what a remote already has is removed when the agent exits,
    /// and the window closes without a word.
    #[test]
    fn a_clean_pushed_worktree_is_removed_when_the_agent_exits() {
        let scratch = ScratchWorktree::new("cleanup-clean");

        let printed = scratch.clean_up();

        assert_eq!(printed, "");
        assert!(!scratch.worktree.path.exists());
    }

    /// Any investigation can end in a fix, so work the agent left uncommitted, an untracked file
    /// included, keeps the worktree, and the window says where it is.
    #[test]
    fn a_worktree_with_uncommitted_work_is_kept_and_named() {
        let scratch = ScratchWorktree::new("cleanup-uncommitted");
        std::fs::write(scratch.worktree.path.join("fix.txt"), "a fix").unwrap();

        let printed = scratch.clean_up();

        assert!(scratch.worktree.path.join("fix.txt").exists());
        assert_eq!(
            printed,
            format!(
                "hub kept {}: it holds work that is not pushed, or git could not tell.\nPress Enter to close.\n",
                scratch.worktree.path.display()
            )
        );
    }

    /// A commit no remote holds is kept as well, since removing the worktree would leave the
    /// commit on a detached HEAD nothing points to.
    #[test]
    fn a_worktree_with_an_unpushed_commit_is_kept_and_named() {
        let scratch = ScratchWorktree::new("cleanup-unpushed");
        git(
            &scratch.worktree.path,
            &["commit", "-q", "--allow-empty", "-m", "a fix"],
        );

        let printed = scratch.clean_up();

        assert!(scratch.worktree.path.exists());
        assert!(printed.starts_with("hub kept "), "{printed}");
    }

    /// When the checks themselves fail, nothing shows the worktree is safe to remove, so it is
    /// kept.
    #[test]
    fn a_worktree_git_cannot_read_is_kept() {
        let scratch = ScratchWorktree::new("cleanup-unreadable");
        std::fs::write(scratch.worktree.path.join(".git"), "not a gitdir").unwrap();

        let printed = scratch.clean_up();

        assert!(scratch.worktree.path.exists());
        assert!(printed.starts_with("hub kept "), "{printed}");
    }
}
