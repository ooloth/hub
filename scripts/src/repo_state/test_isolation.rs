use rstest::rstest;

use crate::repo_root::repo_root;

/// What a test recipe runs first, so that nothing a git hook exports reaches the tests.
///
/// A hook runs with git's own variables set, such as `GIT_DIR` when the push comes from a
/// worktree. Tests that build throwaway repositories run `git` there, and with `GIT_DIR`
/// inherited those commands write to the real repository instead: on 2026-10-28 a pre-push run
/// set `core.bare`, `core.hooksPath` and a test user in hub's shared config.
const CLEAR_GIT_ENV: &str = "unset $(git rev-parse --local-env-vars)";

/// The body of the recipe called `name` in `justfile`: its indented lines.
fn recipe_body(justfile: &str, name: &str) -> Option<String> {
    let mut lines = justfile.lines().skip_while(|line| {
        line.split(':')
            .next()
            .and_then(|head| head.split_whitespace().next())
            != Some(name)
    });
    let _recipe_line = lines.next()?;
    Some(
        lines
            .take_while(|line| line.starts_with(' ') || line.starts_with('\t'))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

// No case here can be named `test`: rstest 0.29.1 takes `#[case::test(…)]` for a test attribute
// such as `#[tokio::test]`, adds no `#[test]` of its own, and none of the cases run.
#[rstest]
#[case::test_recipe("test")]
#[case::test_update_recipe("test-update")]
fn every_test_recipe_clears_the_git_environment_before_running_the_tests(#[case] recipe: &str) {
    let justfile = std::fs::read_to_string(repo_root().join("justfile")).unwrap();

    let body = recipe_body(&justfile, recipe)
        .unwrap_or_else(|| panic!("the justfile has no `{recipe}` recipe"));
    assert!(
        body.trim_start().starts_with(CLEAR_GIT_ENV),
        "`just {recipe}` does not start with `{CLEAR_GIT_ENV}`, so a git hook's GIT_DIR \
         reaches the tests and their throwaway repositories write to this one:\n{body}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const JUSTFILE: &str =
        "build:\n    cargo build\n\ntest: _require-nextest\n    a\n    b\n\nother:\n    c\n";

    #[test]
    fn a_recipes_body_is_its_indented_lines() {
        assert_eq!(
            recipe_body(JUSTFILE, "test"),
            Some("    a\n    b".to_string())
        );
    }

    #[test]
    fn a_recipe_the_justfile_lacks_has_no_body() {
        assert_eq!(recipe_body(JUSTFILE, "missing"), None);
    }
}
