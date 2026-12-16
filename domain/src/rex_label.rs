//! The label a Rex tab hub opens carries, such as `hub#205: investigate` (decision 035).

use crate::window_segment::{segment, short_hash};
use crate::{AlertNumber, Authorship, ProjectShortName};

/// Longest label hub gives a tab.
const MAX_LABEL: usize = 120;

/// Longest piece of a signal's own text, such as an alert's excerpt, a CI workflow's name or a
/// media item's title, that a label carries.
const MAX_TEXT: usize = 40;

/// Longest environment name a label carries.
const MAX_ENV: usize = 20;

/// Length of the hash that keeps apart two texts whose excerpts would otherwise read the same.
const HASH_LEN: usize = 6;

/// Most alert numbers a vulnerability tab lists before it counts the rest.
const ALERTS_SHOWN: usize = 3;

/// Stands in for text that cleans to nothing.
const EMPTY_TEXT: &str = "unnamed";

/// The label of a Rex tab hub opens, by which hub finds the tab again (decisions 033 and 035).
///
/// Built only from a project short name or a fixed subject word, followed by cleaned text, so it
/// is never empty, has no control characters or line breaks, is at most [`MAX_LABEL`] characters
/// and never starts with `-`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RexLabel(String);

impl RexLabel {
    /// `<project>#<number>: <activity>`, with ` (<author>)` after the number when someone else
    /// opened the pull request or issue (decision 035).
    ///
    /// Pull requests and issues share the form, because GitHub numbers them from one sequence per
    /// repository.
    pub(crate) fn numbered(
        project: &ProjectShortName,
        number: u64,
        authorship: &Authorship,
        activity: &str,
    ) -> Self {
        let author = match authorship {
            Authorship::Mine => String::new(),
            Authorship::Theirs(login) => format!(" ({login})"),
        };
        Self::new(format!("{project}#{number}{author}: {activity}"))
    }

    /// `<project> CI <workflow>: investigate`.
    pub(crate) fn ci(project: &ProjectShortName, workflow: &str) -> Self {
        Self::new(format!(
            "{project} CI {}: investigate",
            excerpt(workflow, workflow)
        ))
    }

    /// `<project> security#<n>,<n>: discuss`, naming every alert in the row most severe first,
    /// as an issue or pull request tab names its number. Past three alerts it names the first
    /// three and counts the rest, as `atlas security#384,397,401 +4: discuss`.
    ///
    /// # Panics
    /// If `alerts` is empty. A vulnerable package always has at least one alert.
    pub(crate) fn vulnerability(project: &ProjectShortName, alerts: &[AlertNumber]) -> Self {
        assert!(
            !alerts.is_empty(),
            "a vulnerability tab names at least one alert"
        );
        let shown: Vec<String> = alerts
            .iter()
            .take(ALERTS_SHOWN)
            .map(|alert| alert.get().to_string())
            .collect();
        let rest = match alerts.len().saturating_sub(ALERTS_SHOWN) {
            0 => String::new(),
            hidden => format!(" +{hidden}"),
        };
        Self::new(format!(
            "{project} security#{}{rest}: discuss",
            shown.join(",")
        ))
    }

    /// `<project> <source> <env> <excerpt>: investigate`.
    ///
    /// The excerpt carries a hash of the environment and the message whenever either is not shown
    /// whole, so two alerts never share a label, and so never share a tab.
    pub(crate) fn alert(
        project: &ProjectShortName,
        source: &str,
        env: &str,
        message: &str,
    ) -> Self {
        let mut shown_env = segment(env);
        shown_env.truncate(MAX_ENV);
        let shown_env = shown_env.trim_end_matches('-').to_string();
        let identity = format!("{env}\u{1}{message}");
        let message = if shown_env == env {
            excerpt(message, &identity)
        } else {
            hashed_excerpt(message, &identity)
        };
        Self::new(format!(
            "{project} {source} {shown_env} {message}: investigate"
        ))
    }

    /// `Media <title>: investigate`.
    pub(crate) fn media(title: &str) -> Self {
        Self::new(format!("Media {}: investigate", excerpt(title, title)))
    }

    fn new(label: String) -> Self {
        assert!(!label.is_empty(), "a tab label must not be empty");
        assert!(
            !label.contains(char::is_control),
            "tab label {label:?} has a control character"
        );
        assert!(
            label.chars().count() <= MAX_LABEL,
            "tab label {label:?} exceeds {MAX_LABEL} characters"
        );
        assert!(
            !label.starts_with('-'),
            "tab label {label:?} would be read as a flag"
        );
        Self(label)
    }

    /// The label as Rex shows and matches it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for RexLabel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// `raw` with every run of whitespace and control characters made one space, and trimmed.
fn clean(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_whitespace() || ch.is_control() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim_end();
    if trimmed.is_empty() {
        EMPTY_TEXT.to_string()
    } else {
        trimmed.to_string()
    }
}

/// `raw` as it is when it is clean and fits in [`MAX_TEXT`] characters, and otherwise its
/// [`hashed_excerpt`].
fn excerpt(raw: &str, identity: &str) -> String {
    if clean(raw) == raw && raw.chars().count() <= MAX_TEXT {
        raw.to_string()
    } else {
        hashed_excerpt(raw, identity)
    }
}

/// `raw` cleaned and cut, ending in `…` and a hash of `identity`, all within [`MAX_TEXT`]
/// characters.
///
/// The hash keeps apart two texts that clean or cut to the same excerpt, and two alerts whose
/// environments were not shown whole.
fn hashed_excerpt(raw: &str, identity: &str) -> String {
    let keep: String = clean(raw).chars().take(MAX_TEXT - HASH_LEN - 2).collect();
    format!("{}… {}", keep.trim_end(), short_hash(identity, HASH_LEN))
}

#[cfg(test)]
mod tests {
    use super::{RexLabel, MAX_LABEL};
    use crate::{Authorship, GitHubLogin, ProjectShortName};
    use proptest::prelude::*;
    use rstest::rstest;

    fn alice() -> Authorship {
        Authorship::Theirs(GitHubLogin::parse("alice").unwrap())
    }

    fn hub() -> ProjectShortName {
        ProjectShortName::parse("hub").unwrap()
    }

    fn assert_well_formed(label: &RexLabel) {
        let text = label.as_str();
        assert!(
            !text.contains(char::is_control),
            "{text:?} has a control character"
        );
        assert!(text.chars().count() <= MAX_LABEL, "{text:?} is too long");
    }

    #[rstest]
    #[case(RexLabel::numbered(&hub(), 205, &Authorship::Mine, "investigate"), "hub#205: investigate")]
    #[case(RexLabel::numbered(&hub(), 205, &Authorship::Mine, "review-code"), "hub#205: review-code")]
    #[case(RexLabel::numbered(&hub(), 12, &alice(), "investigate"), "hub#12 (alice): investigate")]
    #[case(RexLabel::numbered(&hub(), 412, &alice(), "lazygit"), "hub#412 (alice): lazygit")]
    #[case(RexLabel::ci(&hub(), "test-suite"), "hub CI test-suite: investigate")]
    #[case(RexLabel::ci(&hub(), "CI / build (push)"), "hub CI CI / build (push): investigate")]
    #[case(
        RexLabel::alert(&hub(), "Loki", "prod", "connection refused"),
        "hub Loki prod connection refused: investigate"
    )]
    #[case(RexLabel::media("Item A"), "Media Item A: investigate")]
    fn text_shown_whole_is_left_as_it_is(#[case] label: RexLabel, #[case] expected: &str) {
        assert_eq!(label.as_str(), expected);
    }

    /// A long or multi-line message is not shown whole, so its excerpt says so with a hash.
    #[rstest]
    #[case("connection refused by the upstream database after 30 seconds")]
    #[case("connection\nrefused")]
    #[case("  padded")]
    #[case("")]
    fn text_not_shown_whole_ends_in_a_hash(#[case] message: &str) {
        let label = RexLabel::alert(&hub(), "Loki", "prod", message);
        let text = label.as_str();
        let excerpt = text
            .strip_prefix("hub Loki prod ")
            .and_then(|rest| rest.strip_suffix(": investigate"))
            .unwrap_or_else(|| panic!("{text:?} is not an alert label"));
        let (shown, hash) = excerpt
            .rsplit_once("… ")
            .unwrap_or_else(|| panic!("{text:?} has no hash"));
        assert_eq!(hash.len(), 6, "{text:?}");
        assert!(shown.chars().count() <= 32, "{text:?}");
    }

    #[test]
    fn a_long_excerpt_keeps_the_start_of_the_message() {
        let label = RexLabel::alert(
            &hub(),
            "Loki",
            "prod",
            "connection refused by the upstream database after 30 seconds",
        );
        assert!(
            label
                .as_str()
                .starts_with("hub Loki prod connection refused by the upstre… "),
            "{label}"
        );
    }

    /// Cleaning makes these two messages read the same, so only the hash keeps their tabs apart.
    #[test]
    fn two_messages_that_differ_only_in_whitespace_get_different_labels() {
        assert_ne!(
            RexLabel::alert(&hub(), "Loki", "prod", "connection\nrefused"),
            RexLabel::alert(&hub(), "Loki", "prod", "connection refused"),
        );
    }

    #[test]
    fn an_environment_not_shown_whole_marks_the_excerpt() {
        let label = RexLabel::alert(&hub(), "Loki", "Prod EU", "boom");
        assert!(
            label.as_str().starts_with("hub Loki prod-eu boom… "),
            "{label}"
        );
    }

    /// An environment longer than a label has room for is cut, so the label stays within bounds.
    #[test]
    fn a_long_environment_is_cut_to_twenty_characters() {
        let env = "e".repeat(100);
        let label = RexLabel::alert(&hub(), "Loki", &env, "boom");
        assert!(
            label
                .as_str()
                .starts_with(&format!("hub Loki {} boom… ", "e".repeat(20))),
            "{label}"
        );
        assert_well_formed(&label);
    }

    /// Each pair shows the same environment once cut or cleaned, so only the hash keeps their
    /// tabs apart.
    #[rstest]
    #[case::cut_to_the_same_twenty("production-us-east-1a", "production-us-east-1b")]
    #[case::differ_only_in_case("Prod", "prod")]
    fn two_environments_shown_alike_get_different_labels(#[case] a: &str, #[case] b: &str) {
        assert_ne!(
            RexLabel::alert(&hub(), "Loki", a, "connection refused"),
            RexLabel::alert(&hub(), "Loki", b, "connection refused"),
        );
    }

    proptest! {
        /// Untrusted text of any shape gives a well-formed label. Each case also runs the
        /// assertions in `RexLabel::new`. The lengths reach past every limit, which `.*` alone
        /// never does, because proptest stops it at 32 characters. The environment leans to
        /// ASCII letters and digits, the only characters its segment keeps.
        #[test]
        fn any_alert_gives_a_well_formed_label(
            env in "([a-zA-Z0-9]|.|\n){0,300}",
            message in "(.|\n){0,300}",
        ) {
            let label = RexLabel::alert(&hub(), "Loki", &env, &message);
            assert_well_formed(&label);
            prop_assert!(label.as_str().starts_with("hub Loki "), "{}", label);
        }

        /// Two alerts with one message are told apart by their environment alone, even when
        /// the environments cut or clean to the same text.
        #[test]
        fn two_alerts_sharing_a_message_never_share_a_label(
            env_a in "(production-us-east-1|Prod|prod| prod)[a-zA-Z -]{0,3}",
            env_b in "(production-us-east-1|Prod|prod| prod)[a-zA-Z -]{0,3}",
            message in "(.|\n){0,60}",
        ) {
            prop_assume!(env_a != env_b);
            prop_assert_ne!(
                RexLabel::alert(&hub(), "Loki", &env_a, &message),
                RexLabel::alert(&hub(), "Loki", &env_b, &message),
            );
        }

        /// Half the texts are long and plain, with no whitespace or control character, since
        /// only those are hashed for their length rather than for being cleaned.
        #[test]
        fn any_workflow_or_title_gives_a_well_formed_label(
            text in "([a-zA-Z0-9/()_-]{41,300}|(.|\n){0,300})",
        ) {
            assert_well_formed(&RexLabel::ci(&hub(), &text));
            assert_well_formed(&RexLabel::media(&text));
        }

        /// Two alerts must never share a tab. This holds up to a collision of the six-character
        /// hash. The generators lean towards whitespace and shared prefixes, where cleaning and
        /// cutting would otherwise make two messages read the same.
        #[test]
        fn two_different_alerts_never_share_a_label(
            env_a in "(prod|Prod| prod|prod-eu|[a-z ]{0,25})",
            env_b in "(prod|Prod| prod|prod-eu|[a-z ]{0,25})",
            message_a in "(connection refused by the upstream database )?[a-z \\n\\t]{0,20}",
            message_b in "(connection refused by the upstream database )?[a-z \\n\\t]{0,20}",
        ) {
            prop_assume!((&env_a, &message_a) != (&env_b, &message_b));
            prop_assert_ne!(
                RexLabel::alert(&hub(), "Loki", &env_a, &message_a),
                RexLabel::alert(&hub(), "Loki", &env_b, &message_b),
            );
        }

        /// Two projects' tabs never share a label, whatever their numbers and authors, because
        /// one session holds every project's tabs (decision 035).
        #[test]
        fn two_projects_never_share_a_numbered_label(
            a in "[a-z0-9]{1,8}(-[a-z0-9]{1,4}){0,2}",
            b in "[a-z0-9]{1,8}(-[a-z0-9]{1,4}){0,2}",
            number_a in 1u64..=u64::MAX,
            number_b in 1u64..=u64::MAX,
            author in proptest::option::of("[a-z][a-z0-9-]{0,10}"),
        ) {
            let (Ok(a), Ok(b)) = (ProjectShortName::parse(&a), ProjectShortName::parse(&b)) else {
                return Ok(());
            };
            prop_assume!(a != b);
            let authorship = match author {
                None => Authorship::Mine,
                Some(login) => Authorship::Theirs(GitHubLogin::parse(&login).unwrap()),
            };
            prop_assert_ne!(
                RexLabel::numbered(&a, number_a, &authorship, "investigate"),
                RexLabel::numbered(&b, number_b, &authorship, "investigate"),
            );
        }

        /// Two projects with a workflow of the same name each get their own tab.
        #[test]
        fn two_projects_never_share_a_ci_label(
            a in "[a-z0-9]{1,8}(-[a-z0-9]{1,4}){0,2}",
            b in "[a-z0-9]{1,8}(-[a-z0-9]{1,4}){0,2}",
            workflow in "(.|\n){0,60}",
        ) {
            let (Ok(a), Ok(b)) = (ProjectShortName::parse(&a), ProjectShortName::parse(&b)) else {
                return Ok(());
            };
            prop_assume!(a != b);
            prop_assert_ne!(RexLabel::ci(&a, &workflow), RexLabel::ci(&b, &workflow));
            prop_assert_ne!(
                RexLabel::alert(&a, "Loki", "prod", &workflow),
                RexLabel::alert(&b, "Loki", "prod", &workflow),
            );
        }

        /// Any project, number and author gives a well-formed label.
        #[test]
        fn any_numbered_label_is_well_formed(
            project in "[a-z0-9]{1,20}",
            number in 1u64..=u64::MAX,
            author in proptest::option::of("[a-zA-Z0-9][a-zA-Z0-9_-]{0,38}"),
            text in "([a-zA-Z0-9/()_-]{41,300}|(.|\n){0,300})",
        ) {
            let project = ProjectShortName::parse(&project).unwrap();
            let authorship = match author {
                None => Authorship::Mine,
                Some(login) => Authorship::Theirs(GitHubLogin::parse(&login).unwrap()),
            };
            assert_well_formed(&RexLabel::numbered(&project, number, &authorship, "review-pr-comments-converge"));
            assert_well_formed(&RexLabel::ci(&project, &text));
            assert_well_formed(&RexLabel::alert(&project, "Loki", &text, &text));
        }

        #[test]
        fn two_different_workflows_never_share_a_label(
            a in "(build and test everything on every platform )?[a-z \\n]{0,20}",
            b in "(build and test everything on every platform )?[a-z \\n]{0,20}",
        ) {
            prop_assume!(a != b);
            prop_assert_ne!(RexLabel::ci(&hub(), &a), RexLabel::ci(&hub(), &b));
        }
    }
}
