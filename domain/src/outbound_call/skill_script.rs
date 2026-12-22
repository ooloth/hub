use crate::shell_words::Word;

use super::OutboundCall;

/// The skill scripts known to send nothing to another system. Any other script in a skill's
/// `scripts/` folder may send, since it can call `gh` where no hook sees it.
const KNOWN_READ_SCRIPTS: &[&str] = &[
    "base_moved.py",
    "overlapping_prs.py",
    "compare_heads.py",
    "review_dependency_bump.py",
    "fetch_pr_comments.py",
    "resolve_pr_checkout.py",
    "check_decision_record.py",
    "check_pr_body.py",
    "check_branch.py",
    "check_unread.py",
];

/// The skill script in `command` that may write, if there is one.
///
/// `post_review.py` writes when given `--post`, `merge.py` unless given `--check-only`, and
/// `reply_to_comment.py` always, wherever each is. Any other script under a
/// `skills/<name>/scripts/` folder writes unless [`KNOWN_READ_SCRIPTS`] names it.
pub(super) fn skill_script(command: &[Word]) -> Option<OutboundCall> {
    let has = |flag: &str| command.iter().any(|word| word.text == flag);
    command.iter().find_map(|word| {
        let name = word.text.rsplit('/').next().unwrap_or_default();
        let writes = match name {
            "post_review.py" => has("--post"),
            "merge.py" => !has("--check-only"),
            "reply_to_comment.py" => true,
            _ => in_a_skills_scripts_folder(&word.text) && !KNOWN_READ_SCRIPTS.contains(&name),
        };
        writes.then(|| OutboundCall::SkillScript(name.to_string()))
    })
}

/// Whether `path` names a file in a skill's `scripts/` folder, at any depth below it.
fn in_a_skills_scripts_folder(path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').collect();
    let Some((file, folders)) = segments.split_last() else {
        return false;
    };
    !file.is_empty()
        && folders.windows(3).any(|window| {
            matches!(window, [skills, name, scripts] if *skills == "skills" && !name.is_empty() && *scripts == "scripts")
        })
}
