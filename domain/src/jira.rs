//! Jira Cloud issues: the site and projects hub reads, and each unresolved issue as a signal.

use std::fmt;

use chrono::NaiveDate;
use secrecy::Secret;
use serde::{Deserialize, Serialize};

use crate::Urgency;

/// A Jira Cloud site's address, such as `example.atlassian.net`: one lowercase label of letters,
/// digits and hyphens, then `.atlassian.net`.
///
/// Every Jira Cloud site has an `atlassian.net` address, so a custom domain is refused rather
/// than trusted, and no scheme, port or path can reach a URL hub builds from the site. Host names
/// ignore case, so the site is lowercased when it is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JiraSite(String);

impl JiraSite {
    const SUFFIX: &'static str = ".atlassian.net";

    /// The site `raw` names, or why it is not a Jira Cloud site.
    ///
    /// # Errors
    /// Returns why `raw` is not a bare `<name>.atlassian.net` host.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let host = raw.to_ascii_lowercase();
        let name = host.strip_suffix(Self::SUFFIX).unwrap_or_default();
        let one_label = !name.is_empty()
            && !name.starts_with('-')
            && !name.ends_with('-')
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if one_label {
            Ok(Self(host))
        } else {
            Err(format!(
                "{raw:?} is not a Jira Cloud site: write it as <name>{}, with no scheme, port or path",
                Self::SUFFIX
            ))
        }
    }

    /// The site's host, such as `example.atlassian.net`.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.0
    }

    /// The page in Jira's web app that shows `key`.
    #[must_use]
    pub fn browse_url(&self, key: &JiraIssueKey) -> String {
        format!("https://{}/browse/{key}", self.0)
    }
}

impl fmt::Display for JiraSite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A Jira project's key, such as `PROJ`: an uppercase letter, then uppercase letters, digits or
/// underscores, at most [`Self::MAX_LEN`] characters.
///
/// Jira matches keys without regard to case, so a key is uppercased when it is read. A key goes
/// into a JQL query only as one of these, so nothing but those characters can reach the query.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct JiraProjectKey(String);

impl JiraProjectKey {
    /// The longest project key hub accepts: the most any Jira deployment can be configured to
    /// allow. Jira Cloud's own limit is lower.
    pub const MAX_LEN: usize = 255;

    /// The project key `raw` names, or why it is not one.
    ///
    /// # Errors
    /// Returns why `raw` is not a Jira project key.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let key = raw.to_ascii_uppercase();
        let mut bytes = key.bytes();
        let well_formed = key.len() <= Self::MAX_LEN
            && bytes.next().is_some_and(|b| b.is_ascii_uppercase())
            && bytes.all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
        if well_formed {
            Ok(Self(key))
        } else {
            Err(format!(
                "{raw:?} is not a Jira project key: a letter, then letters, digits or _, at most {} characters",
                Self::MAX_LEN
            ))
        }
    }

    /// The key as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for JiraProjectKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for JiraProjectKey {
    type Error = String;
    fn try_from(raw: String) -> Result<Self, String> {
        Self::parse(&raw)
    }
}

impl From<JiraProjectKey> for String {
    fn from(key: JiraProjectKey) -> Self {
        key.0
    }
}

/// A Jira issue's key, such as `PROJ-123`: its project's key and its number in that project.
///
/// Keys order by project, then by number, so `PROJ-9` comes before `PROJ-10`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct JiraIssueKey {
    project: JiraProjectKey,
    number: u64,
}

impl JiraIssueKey {
    /// The issue key `raw` names, or why it is not one.
    ///
    /// # Errors
    /// Returns why `raw` is not `<project key>-<number>`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let refused = || format!("{raw:?} is not a Jira issue key: <project key>-<number>");
        let (project, number) = raw.rsplit_once('-').ok_or_else(refused)?;
        let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
        if !digits {
            return Err(refused());
        }
        Ok(Self {
            project: JiraProjectKey::parse(project).map_err(|_| refused())?,
            number: number.parse().map_err(|_| refused())?,
        })
    }

    /// The project the issue belongs to.
    #[must_use]
    pub const fn project(&self) -> &JiraProjectKey {
        &self.project
    }
}

impl fmt::Display for JiraIssueKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.project, self.number)
    }
}

impl TryFrom<String> for JiraIssueKey {
    type Error = String;
    fn try_from(raw: String) -> Result<Self, String> {
        Self::parse(&raw)
    }
}

impl From<JiraIssueKey> for String {
    fn from(key: JiraIssueKey) -> Self {
        key.to_string()
    }
}

/// The email address of the Atlassian account a Jira token belongs to, which Jira's basic
/// authentication pairs with the token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AtlassianEmail(String);

impl AtlassianEmail {
    /// The address `raw` names, or why it cannot be one.
    ///
    /// # Errors
    /// Returns why `raw` cannot be an email address.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let well_formed = raw
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty())
            && !raw.chars().any(char::is_whitespace);
        if well_formed {
            Ok(Self(raw.to_string()))
        } else {
            Err(format!(
                "{raw:?} is not an email address: write the Atlassian account's address as plain text"
            ))
        }
    }

    /// The address as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Where hub reads Jira issues on this device, and the credentials it reads them with, from
/// `hub.toml`'s `[jira]` table.
#[derive(Clone, Debug)]
pub struct JiraConfig {
    /// The site the projects belong to.
    pub site: JiraSite,
    /// The projects whose unresolved issues hub shows, each read as its own source. Reading
    /// `hub.toml` refuses an empty list or a repeated project.
    pub projects: Vec<JiraProjectKey>,
    /// The account the token belongs to.
    pub email: AtlassianEmail,
    /// An API token scoped to `read:jira-work`.
    pub token: Secret<String>,
}

/// The category Jira sorts an unresolved issue's status into.
///
/// Jira sorts every status into To Do, In Progress, Done or No Category. hub reads only
/// unresolved issues, so a done issue in an answer is an error, and so is a key hub does not know.
/// A status with no category is kept as one, rather than read as To Do, so ranking never treats a
/// status nobody categorised as one that was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum JiraStatusCategory {
    /// Not started, Jira's `new`.
    ToDo,
    /// Started and not done, Jira's `indeterminate`.
    InProgress,
    /// A status nobody put in a category, Jira's `undefined`.
    NoCategory,
}

impl JiraStatusCategory {
    /// The category Jira's `statusCategory.key` names.
    ///
    /// # Errors
    /// Returns why `key` is not an unresolved category: `done`, or a key hub does not know.
    pub fn from_jira_key(key: &str) -> Result<Self, String> {
        match key {
            "new" => Ok(Self::ToDo),
            "indeterminate" => Ok(Self::InProgress),
            "undefined" => Ok(Self::NoCategory),
            "done" => Err(format!(
                "status category {key:?} is resolved, and hub reads only unresolved issues"
            )),
            other => Err(format!("status category {other:?} is not one hub knows")),
        }
    }
}

/// An issue's status: the name its workflow gives it and the category Jira sorts it into.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraStatus {
    /// The status as the board shows it, such as `In Review`.
    pub name: String,
    /// The category Jira sorts the status into.
    pub category: JiraStatusCategory,
}

/// Who an issue is assigned to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum JiraAssignee {
    /// The account whose token hub reads Jira with.
    Me,
    /// Someone else, by the name Jira shows.
    Someone(String),
    /// Nobody.
    Nobody,
}

/// Where an issue sits in its project's order, priority first and then the board's rank.
///
/// The order and the issues are read by separate searches, so an issue created while they run
/// can be missing from the order. It then has no place in it, and sorts after every issue that
/// does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum JiraTeamOrder {
    /// The issue's position in the order, counted from 0.
    Ranked(u32),
    /// The issue was missing from the order.
    Unranked,
}

/// The epic or parent issue an issue belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraParent {
    /// The parent's key.
    pub key: JiraIssueKey,
    /// The parent's summary.
    pub summary: String,
}

/// One unresolved Jira issue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraIssue {
    /// The issue's key, which names its project.
    pub key: JiraIssueKey,
    /// The issue's summary.
    pub summary: String,
    /// The issue's page in Jira's web app.
    pub url: String,
    /// The issue's status.
    pub status: JiraStatus,
    /// The issue's type, such as `Task` or `Bug`.
    pub issue_type: String,
    /// The issue's priority by name, when it has one.
    pub priority: Option<String>,
    /// The issue's labels.
    pub labels: Vec<String>,
    /// The epic or parent the issue belongs to, when it has one.
    pub parent: Option<JiraParent>,
    /// The issue's due date, when it has one.
    pub due: Option<NaiveDate>,
    /// How long ago the issue was created.
    #[serde(with = "crate::serde_helpers::duration_secs")]
    pub age: chrono::Duration,
    /// Who the issue is assigned to.
    pub assignee: JiraAssignee,
    /// Where the issue sits in its project's order.
    pub team_order: JiraTeamOrder,
}

impl JiraIssue {
    /// How urgently the issue needs me: Medium when it is assigned to me, Low otherwise.
    #[must_use]
    pub const fn urgency(&self) -> Urgency {
        if self.is_mine() {
            Urgency::Medium
        } else {
            Urgency::Low
        }
    }

    /// Whether the issue is assigned to me, which decides both its urgency and whether the list
    /// shows it on its own or folds it into its status's group.
    #[must_use]
    pub const fn is_mine(&self) -> bool {
        matches!(self.assignee, JiraAssignee::Me)
    }

    /// The project the issue belongs to.
    #[must_use]
    pub const fn project(&self) -> &JiraProjectKey {
        self.key.project()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use rstest::rstest;

    #[rstest]
    #[case("example.atlassian.net", "example.atlassian.net")]
    #[case("Example.Atlassian.NET", "example.atlassian.net")]
    #[case("my-team2.atlassian.net", "my-team2.atlassian.net")]
    fn a_jira_cloud_site_is_read_as_its_lowercase_host(#[case] raw: &str, #[case] host: &str) {
        assert_eq!(JiraSite::parse(raw).unwrap().host(), host);
    }

    /// Each of these would put something other than an Atlassian host into a URL the token is
    /// sent to.
    #[rstest]
    #[case::empty("")]
    #[case::scheme("https://example.atlassian.net")]
    #[case::path("example.atlassian.net/jira")]
    #[case::port("example.atlassian.net:8443")]
    #[case::custom_domain("jira.example.com")]
    #[case::suffix_only(".atlassian.net")]
    #[case::bare_suffix("atlassian.net")]
    #[case::lookalike("example.atlassian.net.evil.com")]
    #[case::nested("a.b.atlassian.net")]
    #[case::leading_hyphen("-example.atlassian.net")]
    #[case::userinfo("me@example.atlassian.net")]
    #[case::space("exa mple.atlassian.net")]
    fn anything_but_a_bare_atlassian_host_is_refused(#[case] raw: &str) {
        let reason = JiraSite::parse(raw).unwrap_err();
        assert!(reason.contains("is not a Jira Cloud site"), "{reason}");
    }

    #[test]
    fn an_issue_page_is_on_the_site() {
        let site = JiraSite::parse("example.atlassian.net").unwrap();
        let key = JiraIssueKey::parse("PROJ-12").unwrap();
        assert_eq!(
            site.browse_url(&key),
            "https://example.atlassian.net/browse/PROJ-12"
        );
    }

    #[rstest]
    #[case("PROJ", "PROJ")]
    #[case("proj", "PROJ")]
    #[case("A", "A")]
    #[case("AB_2", "AB_2")]
    fn a_project_key_is_read_uppercased(#[case] raw: &str, #[case] key: &str) {
        assert_eq!(JiraProjectKey::parse(raw).unwrap().as_str(), key);
    }

    /// Each of these could change a JQL query the key is placed in, or is not a key Jira makes.
    #[rstest]
    #[case::empty("")]
    #[case::leading_digit("2PROJ")]
    #[case::leading_underscore("_PROJ")]
    #[case::hyphen("PRO-J")]
    #[case::space("PRO J")]
    #[case::quote("PROJ\"")]
    #[case::jql("PROJ OR project = OTHER")]
    fn anything_but_a_project_key_is_refused(#[case] raw: &str) {
        let reason = JiraProjectKey::parse(raw).unwrap_err();
        assert!(reason.contains("is not a Jira project key"), "{reason}");
    }

    #[test]
    fn a_project_key_longer_than_jira_allows_is_refused() {
        let reason = JiraProjectKey::parse(&"A".repeat(JiraProjectKey::MAX_LEN + 1)).unwrap_err();
        assert!(reason.contains("is not a Jira project key"), "{reason}");
    }

    proptest! {
        /// No character but a letter, digit or underscore can reach a query through a key.
        #[test]
        fn a_project_key_holds_only_key_characters(raw in "\\PC{0,12}") {
            if let Ok(key) = JiraProjectKey::parse(&raw) {
                prop_assert!(key
                    .as_str()
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'));
            }
        }

        /// A valid key with one character from outside the allowed set is refused.
        #[test]
        fn a_key_with_one_foreign_character_is_refused(
            prefix in "[A-Z][A-Z0-9_]{0,5}",
            bad in "[^A-Za-z0-9_]",
            suffix in "[A-Z0-9_]{0,5}",
        ) {
            let raw = format!("{prefix}{bad}{suffix}");
            prop_assert!(JiraProjectKey::parse(&raw).is_err(), "accepted {:?}", raw);
        }
    }

    #[test]
    fn an_issue_key_names_its_project_and_reads_back_as_written() {
        let key = JiraIssueKey::parse("PROJ-123").unwrap();
        assert_eq!(key.project().as_str(), "PROJ");
        assert_eq!(key.to_string(), "PROJ-123");
    }

    #[rstest]
    #[case::empty("")]
    #[case::no_number("PROJ")]
    #[case::no_number_after_hyphen("PROJ-")]
    #[case::no_project("-12")]
    #[case::negative("PROJ--12")]
    #[case::letters("PROJ-12a")]
    #[case::lowercase_project_with_space("pr oj-12")]
    fn anything_but_an_issue_key_is_refused(#[case] raw: &str) {
        let reason = JiraIssueKey::parse(raw).unwrap_err();
        assert!(reason.contains("is not a Jira issue key"), "{reason}");
    }

    #[test]
    fn issue_keys_order_by_number_not_by_text() {
        let nine = JiraIssueKey::parse("PROJ-9").unwrap();
        let ten = JiraIssueKey::parse("PROJ-10").unwrap();
        assert!(nine < ten);
    }

    #[test]
    fn an_issue_key_survives_a_round_trip_through_the_cache() {
        let key = JiraIssueKey::parse("PROJ-7").unwrap();
        let json = serde_json::to_string(&key).unwrap();
        assert_eq!(json, "\"PROJ-7\"");
        assert_eq!(serde_json::from_str::<JiraIssueKey>(&json).unwrap(), key);
    }

    #[rstest]
    #[case("me@example.com")]
    #[case("first.last+jira@example.co.uk")]
    fn an_email_address_is_accepted(#[case] raw: &str) {
        assert_eq!(AtlassianEmail::parse(raw).unwrap().as_str(), raw);
    }

    #[rstest]
    #[case::empty("")]
    #[case::no_at("me.example.com")]
    #[case::op_reference("op://Vault/Item/username")]
    #[case::space("me @example.com")]
    #[case::nothing_before("@example.com")]
    #[case::nothing_after("me@")]
    fn anything_that_cannot_be_an_email_address_is_refused(#[case] raw: &str) {
        let reason = AtlassianEmail::parse(raw).unwrap_err();
        assert!(reason.contains("is not an email address"), "{reason}");
    }

    #[rstest]
    #[case("new", JiraStatusCategory::ToDo)]
    #[case("indeterminate", JiraStatusCategory::InProgress)]
    #[case("undefined", JiraStatusCategory::NoCategory)]
    fn jira_status_category_keys_are_read(#[case] key: &str, #[case] category: JiraStatusCategory) {
        assert_eq!(JiraStatusCategory::from_jira_key(key).unwrap(), category);
    }

    #[rstest]
    #[case::done("done")]
    #[case::unknown("blocked")]
    #[case::empty("")]
    fn a_done_or_unknown_category_is_refused_by_name(#[case] key: &str) {
        let reason = JiraStatusCategory::from_jira_key(key).unwrap_err();
        assert!(reason.contains(&format!("{key:?}")), "{reason}");
    }

    #[test]
    fn a_ranked_issue_sorts_before_an_unranked_one_and_ranks_sort_by_position() {
        assert!(JiraTeamOrder::Ranked(0) < JiraTeamOrder::Ranked(1));
        assert!(JiraTeamOrder::Ranked(u32::MAX) < JiraTeamOrder::Unranked);
    }

    fn issue(assignee: JiraAssignee) -> JiraIssue {
        JiraIssue {
            key: JiraIssueKey::parse("PROJ-1").unwrap(),
            summary: "Fix the thing".into(),
            url: "https://example.atlassian.net/browse/PROJ-1".into(),
            status: JiraStatus {
                name: "Ready".into(),
                category: JiraStatusCategory::ToDo,
            },
            issue_type: "Task".into(),
            priority: Some("Medium".into()),
            labels: vec![],
            parent: None,
            due: None,
            age: chrono::Duration::days(3),
            assignee,
            team_order: JiraTeamOrder::Ranked(0),
        }
    }

    #[rstest]
    #[case::mine(JiraAssignee::Me, Urgency::Medium)]
    #[case::someone_elses(JiraAssignee::Someone("Alice".into()), Urgency::Low)]
    #[case::nobodys(JiraAssignee::Nobody, Urgency::Low)]
    fn an_issue_needs_me_only_when_it_is_assigned_to_me(
        #[case] assignee: JiraAssignee,
        #[case] urgency: Urgency,
    ) {
        assert_eq!(issue(assignee).urgency(), urgency);
    }
}
