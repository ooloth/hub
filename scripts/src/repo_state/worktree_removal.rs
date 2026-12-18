use std::path::PathBuf;

use super::shipped_code::{code_lines_matching, relative, shipped_rust_files};

/// The one file allowed to remove a worktree in code that ships
/// (`docs/invariants/a-worktree-is-kept-while-it-holds-work-or-a-session.md`).
const CLEANUP: &str = "workflows/src/worktree_cleanup.rs";

/// Each line of `source`, outside its test-only items and comments, that removes a worktree.
fn worktree_removals(source: &str) -> Vec<(usize, String)> {
    code_lines_matching(source, |text| {
        text.contains(r#""worktree", "remove""#) || text.contains("worktree remove")
    })
}

/// A worktree removed anywhere but the cleanup skips the checks that keep work and running
/// sessions. The `scripts` crate, which ships in no binary (Decision 025), and tests are left out.
#[test]
fn only_worktree_cleanup_removes_worktrees() {
    let files: Vec<PathBuf> = shipped_rust_files(CLEANUP);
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

/// The cleanup, the one place that removes a worktree, never forces a removal: `--force` removes a
/// worktree whatever it holds, which the invariant forbids.
#[test]
fn the_cleanup_never_forces_a_worktree_removal() {
    let source = std::fs::read_to_string(crate::repo_root::repo_root().join(CLEANUP))
        .unwrap_or_else(|error| panic!("failed to read {CLEANUP}: {error}"));
    let forced: Vec<String> = code_lines_matching(&source, |text| text.contains("--force"))
        .into_iter()
        .map(|(line, text)| format!("  {CLEANUP}:{line}: {text}"))
        .collect();
    assert_eq!(
        forced,
        Vec::<String>::new(),
        "a worktree removal is forced:\n{}",
        forced.join("\n")
    );
}
