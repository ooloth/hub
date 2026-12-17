//! `hub-tui remove-worktree-if-unused`, as an investigation's window runs it once its agent exits,
//! run as the real binary against real worktrees
//! (`docs/invariants/a-worktree-is-kept-while-it-holds-work-or-a-session.md`).
#![allow(
    clippy::unwrap_used,
    reason = "an integration test crate is test code throughout, helpers included"
)]

use std::path::{Path, PathBuf};
use std::process::Output;

/// A bare clone with one detached worktree at what its remote holds, in a folder of its own.
struct Scratch {
    _dir: tempfile::TempDir,
    bare: PathBuf,
    worktree: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let source = root.join("source");
        let bare = root.join("bare.git");
        let worktree = bare.join("investigation-1");
        git(root, &["init", "-q", &source.to_string_lossy()]);
        git(&source, &["commit", "-q", "--allow-empty", "-m", "first"]);
        git(
            root,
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
        git(
            &bare,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                &worktree.to_string_lossy(),
                "HEAD",
            ],
        );
        Self {
            _dir: dir,
            bare,
            worktree,
        }
    }

    fn clean_up(&self) -> Output {
        std::process::Command::new(env!("CARGO_BIN_EXE_hub-tui"))
            .arg("remove-worktree-if-unused")
            .arg(&self.bare)
            .arg(&self.worktree)
            .current_dir(std::env::temp_dir())
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    }
}

fn git(dir: &Path, args: &[&str]) {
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
}

fn printed(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A worktree holding nothing but what a remote already has is removed, silently.
#[test]
fn a_clean_pushed_worktree_is_removed() {
    let scratch = Scratch::new();
    let out = scratch.clean_up();
    assert!(out.status.success(), "{}", printed(&out));
    assert_eq!(printed(&out), "");
    assert!(!scratch.worktree.exists());
}

/// Work left uncommitted, an untracked file included, keeps the worktree, and says why.
#[test]
fn a_worktree_with_uncommitted_work_is_kept_and_says_why() {
    let scratch = Scratch::new();
    std::fs::write(scratch.worktree.join("fix.txt"), "a fix").unwrap();
    let out = scratch.clean_up();
    assert!(!out.status.success());
    assert!(scratch.worktree.join("fix.txt").exists());
    assert_eq!(
        printed(&out),
        format!(
            "hub kept {}: it holds changes that are not committed.\n",
            scratch.worktree.display()
        )
    );
}

/// A commit no remote holds keeps the worktree too.
#[test]
fn a_worktree_with_an_unpushed_commit_is_kept() {
    let scratch = Scratch::new();
    git(
        &scratch.worktree,
        &["commit", "-q", "--allow-empty", "-m", "a fix"],
    );
    let out = scratch.clean_up();
    assert!(!out.status.success());
    assert!(scratch.worktree.exists());
    assert!(
        printed(&out).ends_with("it holds commits that are not pushed.\n"),
        "{}",
        printed(&out)
    );
}

/// When the checks cannot run, nothing shows the worktree is safe to remove, so it is kept.
#[test]
fn a_worktree_git_cannot_read_is_kept() {
    let scratch = Scratch::new();
    std::fs::write(scratch.worktree.join(".git"), "not a gitdir").unwrap();
    let out = scratch.clean_up();
    assert!(!out.status.success());
    assert!(scratch.worktree.exists());
    assert!(
        printed(&out).contains("could not tell"),
        "{}",
        printed(&out)
    );
}

/// A worktree a process is still working in is kept.
#[test]
fn a_worktree_a_process_works_in_is_kept() {
    let scratch = Scratch::new();
    let mut inside = std::process::Command::new("sleep")
        .arg("30")
        .current_dir(&scratch.worktree)
        .spawn()
        .unwrap();
    let out = scratch.clean_up();
    inside.kill().unwrap();
    let _ = inside.wait();
    assert!(!out.status.success());
    assert!(scratch.worktree.exists());
    assert!(
        printed(&out).ends_with("a process is still working in it.\n"),
        "{}",
        printed(&out)
    );
}
