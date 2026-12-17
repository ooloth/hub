use std::path::{Path, PathBuf};

use super::domain_purity::rust_files_under;
use super::workspace::WorkspaceMember;
use crate::repo_root::repo_root;

/// The one file allowed to remove a worktree in code that ships
/// (`docs/invariants/a-worktree-is-kept-while-it-holds-work-or-a-session.md`).
const CLEANUP: &str = "workflows/src/worktree_cleanup.rs";

/// Each line of `source`, before its tests and outside comments, that removes a worktree.
fn worktree_removals(source: &str) -> Vec<(usize, String)> {
    source
        .lines()
        .enumerate()
        .take_while(|(_, text)| !text.contains("#[cfg(test)]"))
        .filter(|(_, text)| !text.trim_start().starts_with("//"))
        .filter(|(_, text)| {
            text.contains(r#""worktree", "remove""#) || text.contains("worktree remove")
        })
        .map(|(index, text)| (index + 1, text.trim().to_string()))
        .collect()
}

/// A worktree removed anywhere but the cleanup skips the checks that keep work and running
/// sessions. The `scripts` crate, which ships in no binary (Decision 025), and tests are left out.
#[test]
fn only_worktree_cleanup_removes_worktrees() {
    let root = repo_root();
    let members = WorkspaceMember::of_this_repo().unwrap();
    let files: Vec<PathBuf> = members
        .iter()
        .filter(|member| member.name != "scripts")
        .flat_map(|member| rust_files_under(member.dir()).unwrap())
        .filter(|file| *file != root.join(CLEANUP))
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
            .any(|file| file.ends_with("ui/tui/src/investigations/launch.rs")),
        "the scan did not reach ui/tui/src/investigations/launch.rs, so it cannot be trusted"
    );

    let removals: Vec<String> = files
        .iter()
        .flat_map(|file| {
            let source = std::fs::read_to_string(file)
                .unwrap_or_else(|error| panic!("failed to read {}: {error}", file.display()));
            worktree_removals(&source)
                .into_iter()
                .map(move |(line, text)| format!("  {}:{line}: {text}", relative(file)))
        })
        .collect();

    assert_eq!(
        removals,
        Vec::<String>::new(),
        "only {CLEANUP} may remove a worktree, but these do:\n{}\n\nRemove it through workflows::worktree_cleanup.",
        removals.join("\n")
    );
}

#[test]
fn a_removal_in_a_comment_or_test_module_is_not_counted() {
    let source = "/// runs `git worktree remove`\nfn real() {\n    git(&[\"worktree\", \"remove\", path]);\n    sh(\"git worktree remove --force x\");\n}\n#[cfg(test)]\nmod tests {\n    git(&[\"worktree\", \"remove\"]);\n}\n";
    assert_eq!(
        worktree_removals(source)
            .into_iter()
            .map(|(line, _)| line)
            .collect::<Vec<_>>(),
        vec![3, 4]
    );
}

fn relative(file: &Path) -> String {
    file.strip_prefix(repo_root())
        .unwrap_or(file)
        .display()
        .to_string()
}
