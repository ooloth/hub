use std::path::PathBuf;

use rstest::rstest;

use super::shipped_code::{code_lines_matching, relative, shipped_rust_files};

/// The one file allowed to remove a worktree in code that ships
/// (`docs/invariants/a-worktree-is-kept-while-it-holds-work-or-a-session.md`).
const CLEANUP: &str = "workflows/src/worktree_cleanup.rs";

/// Each line of `source`, outside its test-only items and comments, that removes a worktree.
fn worktree_removals(file: &str, source: &str) -> Vec<(usize, String)> {
    code_lines_matching(file, source, |text| {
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
            let name = relative(file);
            let source = std::fs::read_to_string(file)
                .unwrap_or_else(|error| panic!("failed to read {name}: {error}"));
            worktree_removals(&name, &source)
                .into_iter()
                .map(move |(line, text)| format!("  {name}:{line}: {text}"))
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
        worktree_removals("x.rs", source)
            .into_iter()
            .map(|(line, _)| line)
            .collect::<Vec<_>>(),
        vec![3, 4]
    );
}

/// Each line of `source`, outside its test-only items and comments, that forces a removal.
fn forced_removals(file: &str, source: &str) -> Vec<(usize, String)> {
    code_lines_matching(file, source, |text| {
        text.contains("--force") || text.contains(r#""-f""#) || text.contains(r#""-ff""#)
    })
}

/// Fails on a line of the cleanup, outside its tests and comments, that forces a removal, which
/// the invariant forbids.
#[test]
fn the_cleanup_never_forces_a_worktree_removal() {
    let source = std::fs::read_to_string(crate::repo_root::repo_root().join(CLEANUP))
        .unwrap_or_else(|error| panic!("failed to read {CLEANUP}: {error}"));
    let forced: Vec<String> = forced_removals(CLEANUP, &source)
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

#[rstest]
#[case::long(r#"git(&["worktree", "remove", "--force", &path]);"#)]
#[case::short(r#"git(&["worktree", "remove", "-f", &path]);"#)]
#[case::doubled(r#"git(&["worktree", "remove", "-ff", &path]);"#)]
fn a_forced_removal_is_found_however_the_flag_is_spelled(#[case] call: &str) {
    let source = format!("fn remove() {{\n    {call}\n}}\n");
    assert_eq!(
        forced_removals("x.rs", &source),
        vec![(2, call.to_string())]
    );
}
