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

/// Each line of `source` outside its test-only items and outside comments, numbered from 1, that
/// `matches`.
///
/// # Panics
/// Panics when a `#[cfg(test)]` item has no end, which `cargo fmt` would not leave.
pub(super) fn code_lines_matching(
    source: &str,
    matches: impl Fn(&str) -> bool,
) -> Vec<(usize, String)> {
    let lines: Vec<&str> = source.lines().collect();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(text) = lines.get(at) {
        let text = text.trim_start();
        if text.starts_with("#[cfg(test)]") {
            at = end_of_test_only_item(&lines, at) + 1;
            continue;
        }
        if !text.starts_with("//") && matches(text) {
            found.push((at + 1, text.trim_end().to_string()));
        }
        at += 1;
    }
    found
}

/// The index of the last line of the item the `#[cfg(test)]` at `attribute` gates, read from the
/// layout `cargo fmt` gives it: an item whose line ends in `;`, `,` or `}`, such as a field, is
/// that line, and any other
/// item ends at the next line holding only a closing brace at the attribute's indent.
fn end_of_test_only_item(lines: &[&str], attribute: usize) -> usize {
    let indent_of = |line: &str| line.len() - line.trim_start().len();
    let no_end = || -> usize {
        panic!(
            "the #[cfg(test)] at line {} gates an item with no closing brace at its indent",
            attribute + 1
        )
    };
    let mut rest = lines.iter().enumerate().skip(attribute);
    let Some((_, attribute_line)) = rest.next() else {
        return no_end();
    };
    let indent = indent_of(attribute_line);
    let Some((item, item_line)) = rest.find(|(_, line)| !line.trim_start().starts_with("#["))
    else {
        return no_end();
    };
    let item_line = item_line.trim_end();
    if item_line.ends_with(';') || item_line.ends_with(',') || item_line.ends_with('}') {
        return item;
    }
    match rest
        .find(|(_, line)| indent_of(line) == indent && matches!(line.trim(), "}" | "};" | "},"))
    {
        Some((end, _)) => end,
        None => no_end(),
    }
}

/// `file` as a path from the repository root.
pub(super) fn relative(file: &Path) -> String {
    file.strip_prefix(repo_root())
        .unwrap_or(file)
        .display()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines_naming(source: &str, word: &str) -> Vec<usize> {
        code_lines_matching(source, |text| text.contains(word))
            .into_iter()
            .map(|(line, _)| line)
            .collect()
    }

    #[test]
    fn code_after_an_early_test_only_function_is_read() {
        let source = "impl Key {\n    #[cfg(test)]\n    fn for_test() -> Self {\n        Self(HIT)\n    }\n}\n\nfn real() {\n    HIT\n}\n";
        assert_eq!(lines_naming(source, "HIT"), vec![9]);
    }

    #[test]
    fn code_after_a_test_only_module_declaration_is_read() {
        let source = "#[cfg(test)]\nmod test_support;\n\nfn real() {\n    HIT\n}\n";
        assert_eq!(lines_naming(source, "HIT"), vec![5]);
    }

    #[test]
    fn a_test_only_block_nested_in_an_impl_is_skipped_and_the_rest_of_the_impl_read() {
        let source = "impl A {\n    #[cfg(test)]\n    fn helper() {\n        HIT\n    }\n\n    fn real() {\n        HIT\n    }\n}\n";
        assert_eq!(lines_naming(source, "HIT"), vec![8]);
    }

    #[test]
    fn a_test_module_at_the_end_of_the_file_is_skipped() {
        let source = "fn real() {\n    HIT\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        HIT\n    }\n}\n";
        assert_eq!(lines_naming(source, "HIT"), vec![2]);
    }

    #[test]
    fn a_doc_comment_naming_the_attribute_does_not_stop_the_scan() {
        let source = "/// Not `#[cfg(test)]`.\nfn real() {\n    HIT\n}\n";
        assert_eq!(lines_naming(source, "HIT"), vec![3]);
    }

    #[test]
    fn a_test_only_field_is_skipped_and_the_code_after_it_read() {
        let source = "struct S {\n    #[cfg(test)]\n    probe: u8,\n    real: u8,\n}\n\nfn real() {\n    HIT\n}\n";
        assert_eq!(lines_naming(source, "HIT"), vec![8]);
    }

    #[test]
    #[should_panic(expected = "line 1")]
    fn a_test_only_block_with_no_closing_line_panics() {
        let _ = lines_naming("#[cfg(test)]\nmod tests {\n    HIT\n", "HIT");
    }

    /// Real files with an early test-only item are read past it.
    #[test]
    fn the_scan_reads_past_early_test_only_items_in_real_files() {
        let read = |path: &str, word: &str| {
            let source = std::fs::read_to_string(repo_root().join(path)).unwrap();
            lines_naming(&source, word)
        };
        assert_ne!(
            read("ui/tui/src/input.rs", "fn key_to_action"),
            Vec::<usize>::new()
        );
        assert_ne!(
            read("ui/tui/src/main.rs", "fn handle_merge_pull_request"),
            Vec::<usize>::new()
        );
    }
}
