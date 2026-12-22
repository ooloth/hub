use std::path::PathBuf;

use super::shipped_code::{code_lines_matching, relative, shipped_rust_files};

/// The one file allowed to start git in code that ships (`docs/standards/processes.md`).
const RUNNER: &str = "workflows/src/clone_lock/git_run.rs";

/// Each line of `source`, outside its test-only items, that starts git itself.
fn git_spawns(file: &str, source: &str) -> Vec<(usize, String)> {
    code_lines_matching(file, source, |text| text.contains(r#"Command::new("git")"#))
}

/// A git started anywhere but the runner can outlive the launch or refresh that started it, as its
/// `ssh` child does when only git is killed. The `scripts` crate, which ships in no binary
/// (Decision 025), and tests are left out.
#[test]
fn only_git_run_starts_git() {
    let files: Vec<PathBuf> = shipped_rust_files(RUNNER);
    assert!(
        files
            .iter()
            .any(|file| file.ends_with("workflows/src/fetch.rs")),
        "the scan did not reach workflows/src/fetch.rs, so it cannot be trusted"
    );

    let spawns: Vec<String> = files
        .iter()
        .flat_map(|file| {
            let name = relative(file);
            let source = std::fs::read_to_string(file)
                .unwrap_or_else(|error| panic!("failed to read {name}: {error}"));
            git_spawns(&name, &source)
                .into_iter()
                .map(move |(line, text)| format!("  {name}:{line}: {text}"))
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
        git_spawns("x.rs", source),
        vec![(2, r#"let _ = Command::new("git");"#.to_string())]
    );
}
