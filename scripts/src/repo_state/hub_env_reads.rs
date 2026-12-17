use std::path::{Path, PathBuf};

use super::domain_purity::rust_files_under;
use super::workspace::WorkspaceMember;
use crate::repo_root::repo_root;

/// Where hub's own environment variables are read: `config` parses each into a typed value at
/// startup, so the rest of hub takes the value, not the variable.
const CONFIG: &str = "config/src";

/// Each line of `source`, before its tests and outside comments, that reads a `HUB_` environment
/// variable.
fn hub_env_reads(source: &str) -> Vec<(usize, String)> {
    source
        .lines()
        .enumerate()
        .take_while(|(_, text)| !text.contains("#[cfg(test)]"))
        .filter(|(_, text)| !text.trim_start().starts_with("//"))
        .filter(|(_, text)| {
            (text.contains("env::var(") || text.contains("env::var_os(")) && text.contains("HUB_")
        })
        .map(|(index, text)| (index + 1, text.trim().to_string()))
        .collect()
}

/// A `HUB_` variable read anywhere but `config` skips the parse that turns it into a typed value
/// and refuses a bad one at startup. The `scripts` crate, which ships in no binary (Decision 025),
/// and tests are left out.
#[test]
fn only_config_reads_hubs_environment_variables() {
    let root = repo_root();
    let members = WorkspaceMember::of_this_repo().unwrap();
    let files: Vec<PathBuf> = members
        .iter()
        .filter(|member| member.name != "scripts")
        .flat_map(|member| rust_files_under(member.dir()).unwrap())
        .filter(|file| !file.starts_with(root.join(CONFIG)))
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
            .any(|file| file.ends_with("ui/tui/src/main.rs")),
        "the scan did not reach ui/tui/src/main.rs, so it cannot be trusted"
    );

    let reads: Vec<String> = files
        .iter()
        .flat_map(|file| {
            let source = std::fs::read_to_string(file)
                .unwrap_or_else(|error| panic!("failed to read {}: {error}", file.display()));
            hub_env_reads(&source)
                .into_iter()
                .map(move |(line, text)| format!("  {}:{line}: {text}", relative(file)))
        })
        .collect();

    assert_eq!(
        reads,
        Vec::<String>::new(),
        "only {CONFIG} may read a HUB_ environment variable, but these do:\n{}\n\nRead it in config and pass the typed value.",
        reads.join("\n")
    );
}

#[test]
fn a_read_in_a_comment_or_test_module_is_not_counted() {
    let source = "/// reads `std::env::var(\"HUB_PROFILE\")`\nfn real() {\n    let _ = std::env::var(\"HUB_X\");\n    let _ = std::env::var_os(HUB_AUTO_REVIEW);\n    let _ = std::env::var(\"HOME\");\n}\n#[cfg(test)]\nmod tests {\n    let _ = std::env::var(\"HUB_Y\");\n}\n";
    assert_eq!(
        hub_env_reads(source)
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
