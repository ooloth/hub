use std::path::{Path, PathBuf};

use super::domain_purity::rust_files_under;
use super::workspace::WorkspaceMember;
use crate::repo_root::repo_root;

/// The one file allowed to start git in code that ships (`docs/standards/processes.md`).
const RUNNER: &str = "workflows/src/clone_lock/git_run.rs";

/// Each line of `source`, before its tests, that starts git itself.
fn git_spawns(source: &str) -> Vec<(usize, String)> {
    source
        .lines()
        .enumerate()
        .take_while(|(_, text)| !text.contains("#[cfg(test)]"))
        .filter(|(_, text)| text.contains(r#"Command::new("git")"#))
        .map(|(index, text)| (index + 1, text.trim().to_string()))
        .collect()
}

/// A git started anywhere but the runner can outlive the launch or refresh that started it, as its
/// `ssh` child does when only git is killed. The `scripts` crate, which ships in no binary
/// (Decision 025), and tests are left out.
#[test]
fn only_git_run_starts_git() {
    let root = repo_root();
    let members = WorkspaceMember::of_this_repo().unwrap();
    let files: Vec<PathBuf> = members
        .iter()
        .filter(|member| member.name != "scripts")
        .flat_map(|member| rust_files_under(member.dir()).unwrap())
        .filter(|file| *file != root.join(RUNNER))
        .filter(|file| {
            let name = file
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            name != "tests.rs" && !name.ends_with("_tests.rs")
        })
        .filter(|file| !file.components().any(|part| part.as_os_str() == "tests"))
        .collect();
    assert!(
        files
            .iter()
            .any(|file| file.ends_with("workflows/src/fetch.rs")),
        "the scan did not reach workflows/src/fetch.rs, so it cannot be trusted"
    );

    let spawns: Vec<String> = files
        .iter()
        .flat_map(|file| {
            let source = std::fs::read_to_string(file)
                .unwrap_or_else(|error| panic!("failed to read {}: {error}", file.display()));
            git_spawns(&source)
                .into_iter()
                .map(move |(line, text)| format!("  {}:{line}: {text}", relative(file)))
        })
        .collect();

    assert_eq!(
        spawns,
        Vec::<String>::new(),
        "only {RUNNER} may start git, but these do:\n{}\n\nRun git through workflows::clone_lock::LockedClone.",
        spawns.join("\n")
    );
}

#[test]
fn a_git_spawn_in_a_test_module_is_not_counted() {
    let source = "fn real() {\n    let _ = Command::new(\"git\");\n}\n#[cfg(test)]\nmod tests {\n    Command::new(\"git\");\n}\n";
    assert_eq!(
        git_spawns(source),
        vec![(2, r#"let _ = Command::new("git");"#.to_string())]
    );
}

fn relative(file: &Path) -> String {
    file.strip_prefix(repo_root())
        .unwrap_or(file)
        .display()
        .to_string()
}
