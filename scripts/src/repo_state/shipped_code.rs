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
/// `matches`. `file` names the source in a panic.
///
/// # Panics
/// Panics when a `#[cfg(test)]` item has no end, which `cargo fmt` would not leave.
pub(super) fn code_lines_matching(
    file: &str,
    source: &str,
    matches: impl Fn(&str) -> bool,
) -> Vec<(usize, String)> {
    blank_test_items(file, source)
        .lines()
        .enumerate()
        .map(|(at, line)| (at + 1, line.trim()))
        .filter(|(_, text)| !text.starts_with("//") && matches(text))
        .map(|(line, text)| (line, text.to_string()))
        .collect()
}

/// `source` with every line of each test-only item replaced by an empty line, so the lines left
/// keep their numbers. `file` names the source in a panic.
///
/// # Panics
/// Panics when a `#[cfg(test)]` item has no end, which `cargo fmt` would not leave.
pub(super) fn blank_test_items(file: &str, source: &str) -> String {
    let lines: Vec<&str> = source.lines().collect();
    let mut kept: Vec<&str> = Vec::with_capacity(lines.len());
    let mut at = 0;
    while let Some(line) = lines.get(at) {
        if line.trim_start().starts_with("#[cfg(test)]") {
            let end = end_of_test_only_item(file, &lines, at);
            kept.extend(std::iter::repeat_n("", end + 1 - at));
            at = end + 1;
        } else {
            kept.push(line);
            at += 1;
        }
    }
    kept.join("\n")
}

/// The index of the last line of the item the `#[cfg(test)]` at `attribute` gates. Relies on the
/// layout `cargo fmt` gives an item: past any further attributes and comments, an item whose first
/// line ends in `;`, `,` or `}` is that one line, and any other item ends at the next line at the
/// attribute's indent that holds only closing brackets, with an optional `;` or `,` after them.
fn end_of_test_only_item(file: &str, lines: &[&str], attribute: usize) -> usize {
    let indent = indent_of(lines[attribute]);
    let at_indent_ending = |from: usize, ends: fn(&str) -> bool| {
        (from..lines.len())
            .find(|&at| indent_of(lines[at]) == indent && ends(lines[at].trim()))
            .unwrap_or_else(|| no_end(file, attribute))
    };
    let mut item = attribute + 1;
    loop {
        let text = match lines.get(item) {
            Some(line) => line.trim(),
            None => no_end(file, attribute),
        };
        if text.starts_with("#[") {
            if !text.ends_with(']') {
                item = at_indent_ending(item + 1, |text| text.ends_with(']'));
            }
        } else if !text.starts_with("//") {
            break;
        }
        item += 1;
    }
    let item_text = lines[item].trim();
    if item_text.ends_with(';') || item_text.ends_with(',') || item_text.ends_with('}') {
        return item;
    }
    at_indent_ending(item + 1, closes_an_item)
}

/// Whether `text` is one or more closing brackets, with an optional `;` or `,` after them.
fn closes_an_item(text: &str) -> bool {
    let brackets = text.strip_suffix([';', ',']).unwrap_or(text);
    !brackets.is_empty() && brackets.chars().all(|c| matches!(c, '}' | ']' | ')'))
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn no_end(file: &str, attribute: usize) -> ! {
    panic!(
        "{file}: the #[cfg(test)] at line {} gates an item with no closing line at its indent",
        attribute + 1
    )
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
    use rstest::rstest;

    use super::*;

    fn lines_naming(source: &str, word: &str) -> Vec<usize> {
        code_lines_matching("src/x.rs", source, |text| text.contains(word))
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

    #[rstest]
    #[case::an_array_closing_with_a_bracket(
        "#[cfg(test)]\nconst X: &[u8] = &[\n    1,\n];\n\nfn real() {\n    HIT\n}\n",
        7
    )]
    #[case::a_call_closing_with_a_brace_and_a_paren(
        "#[cfg(test)]\nstatic Y: Lazy<u8> = Lazy::new(|| {\n    1\n});\n\nfn real() {\n    HIT\n}\n",
        7
    )]
    #[case::a_tuple_struct_closing_with_a_paren(
        "#[cfg(test)]\nstruct Probe(\n    u8,\n    u8,\n);\n\nfn real() {\n    HIT\n}\n",
        8
    )]
    #[case::a_tuple_variant_closing_with_a_paren(
        "enum E {\n    #[cfg(test)]\n    Probe(\n        u8,\n    ),\n    Real,\n}\n\nfn real() {\n    HIT\n}\n",
        10
    )]
    fn code_after_a_test_only_item_closing_with_any_bracket_is_read(
        #[case] source: &str,
        #[case] hit: usize,
    ) {
        assert_eq!(lines_naming(source, "HIT"), vec![hit]);
    }

    #[test]
    fn a_test_module_under_a_multi_line_attribute_is_skipped() {
        let source = "#[cfg(test)]\n#[allow(\n    clippy::unwrap_used,\n    reason = \"tests\"\n)]\nmod tests {\n    HIT\n}\n\nfn real() {\n    HIT\n}\n";
        assert_eq!(lines_naming(source, "HIT"), vec![11]);
    }

    #[test]
    #[should_panic(
        expected = "src/x.rs: the #[cfg(test)] at line 1 gates an item with no closing line at its indent"
    )]
    fn a_test_only_block_with_no_closing_line_panics_naming_its_file() {
        let _ = lines_naming("#[cfg(test)]\nmod tests {\n    HIT\n", "HIT");
    }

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
