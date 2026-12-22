use std::path::PathBuf;

use super::shipped_code::{code_lines_matching, relative, shipped_rust_files};

/// Where hub's own environment variables are read: `config` parses each into a typed value at
/// startup, so the rest of hub takes the value, not the variable.
const CONFIG: &str = "config/src";

/// Each line of `source`, outside its test-only items and comments, that reads a `HUB_` environment
/// variable.
fn hub_env_reads(file: &str, source: &str) -> Vec<(usize, String)> {
    code_lines_matching(file, source, |text| {
        (text.contains("env::var(") || text.contains("env::var_os(")) && text.contains("HUB_")
    })
}

/// A `HUB_` variable read anywhere but `config` skips the parse that turns it into a typed value
/// and refuses a bad one at startup. The `scripts` crate, which ships in no binary (Decision 025),
/// and tests are left out.
#[test]
fn only_config_reads_hubs_environment_variables() {
    let files: Vec<PathBuf> = shipped_rust_files(CONFIG);
    assert!(
        files
            .iter()
            .any(|file| file.ends_with("ui/tui/src/main.rs")),
        "the scan did not reach ui/tui/src/main.rs, so it cannot be trusted"
    );

    let reads: Vec<String> = files
        .iter()
        .flat_map(|file| {
            let name = relative(file);
            let source = std::fs::read_to_string(file)
                .unwrap_or_else(|error| panic!("failed to read {name}: {error}"));
            hub_env_reads(&name, &source)
                .into_iter()
                .map(move |(line, text)| format!("  {name}:{line}: {text}"))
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
        hub_env_reads("x.rs", source)
            .into_iter()
            .map(|(line, _)| line)
            .collect::<Vec<_>>(),
        vec![3, 4]
    );
}
