use std::path::{Path, PathBuf};

use super::domain_purity::rust_files_under;
use super::workspace::WorkspaceMember;
use crate::repo_root::repo_root;

/// Every Rust file in code that ships, except those under `exempt` (paths from the repository
/// root). The `scripts` crate ships in no binary (Decision 025), and tests are left out: files
/// named `tests.rs` or `*_tests.rs`, and anything under a `tests` folder.
pub(super) fn shipped_rust_files(exempt: &str) -> Vec<PathBuf> {
    let root = repo_root();
    WorkspaceMember::of_this_repo()
        .unwrap()
        .iter()
        .filter(|member| member.name != "scripts")
        .flat_map(|member| rust_files_under(member.dir()).unwrap())
        .filter(|file| !file.starts_with(root.join(exempt)))
        .filter(|file| {
            let name = file
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            name != "tests.rs" && !name.ends_with("_tests.rs")
        })
        .filter(|file| !file.components().any(|part| part.as_os_str() == "tests"))
        .collect()
}

/// Each line of `source` before its tests and outside comments, numbered from 1, that `matches`.
pub(super) fn code_lines_matching(
    source: &str,
    matches: impl Fn(&str) -> bool,
) -> Vec<(usize, String)> {
    source
        .lines()
        .enumerate()
        .take_while(|(_, text)| !text.contains("#[cfg(test)]"))
        .filter(|(_, text)| !text.trim_start().starts_with("//"))
        .filter(|(_, text)| matches(text))
        .map(|(index, text)| (index + 1, text.trim().to_string()))
        .collect()
}

/// `file` as a path from the repository root.
pub(super) fn relative(file: &Path) -> String {
    file.strip_prefix(repo_root())
        .unwrap_or(file)
        .display()
        .to_string()
}
