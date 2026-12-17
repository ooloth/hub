//! Jira Cloud issues: the site and projects hub reads, and each issue that is not done as a signal.

use std::fmt;

use chrono::NaiveDate;
use secrecy::Secret;
use serde::{Deserialize, Serialize};

use crate::Urgency;

/// A Jira Cloud site's address, such as `example.atlassian.net`: one lowercase label of letters,
/// digits and hyphens, then `.atlassian.net`.
///
/// hub reads only sites with an `atlassian.net` address, the address every new Jira Cloud site
/// gets: a custom domain, a legacy `jira.com` site and a Government Cloud site are refused, and no
/// scheme, port or path can reach a URL hub builds from the site. Host names ignore case, so the
/// site is lowercased when it is read.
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
/// Jira shows every key in upper case, and a key in lower case is refused rather than converted,
/// so two keys hub holds are the same project exactly when they are equal. A key goes into a JQL
/// query only as one of these, so nothing but those characters can reach the query.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct JiraProjectKey(String);

impl JiraProjectKey {
    /// The longest project key hub accepts: the most a Jira Cloud site can be configured to allow
    /// (<https://support.atlassian.com/jira-cloud-administration/docs/configure-jira-application-options/>).
    pub const MAX_LEN: usize = 255;

    /// The project key `raw` names, or why it is not one.
    ///
    /// # Errors
    /// Returns why `raw` is not a Jira project key.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let mut bytes = raw.bytes();
        let well_formed = raw.len() <= Self::MAX_LEN
            && bytes.next().is_some_and(|b| b.is_ascii_uppercase())
            && bytes.all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
        if well_formed {
            Ok(Self(raw.to_string()))
        } else {
            Err(format!(
                "{raw:?} is not a Jira project key: an uppercase letter, then uppercase letters, digits or _, at most {} characters, written in upper case as Jira shows it",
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

/// The email address of the Atlassian account a Jira token belongs to.
///
/// Jira's basic authentication pairs it with the token
/// (<https://developer.atlassian.com/cloud/jira/platform/basic-auth-for-rest-apis/>).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AtlassianEmail(String);

impl AtlassianEmail {
    /// The address `raw` names, or why it cannot be one.
    ///
    /// # Errors
    /// Returns which rule `raw` breaks, without repeating `raw`: a value in the wrong place can
    /// be a token.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let has_both_parts = raw
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty());
        if !has_both_parts {
            return Err(
                "is not an email address: it needs text on both sides of an @. Write the \
                 Atlassian account's address as plain text"
                    .to_string(),
            );
        }
        if raw.chars().any(char::is_whitespace) {
            return Err("is not an email address: it holds a space".to_string());
        }
        Ok(Self(raw.to_string()))
    }

    /// The address as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The projects hub reads on a site: at least one, none twice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JiraProjects(Vec<JiraProjectKey>);

impl JiraProjects {
    /// `keys` as the projects hub reads, or why they cannot be.
    ///
    /// # Errors
    /// Returns why when `keys` is empty or names a project twice.
    pub fn new(keys: Vec<JiraProjectKey>) -> Result<Self, String> {
        if keys.is_empty() {
            return Err("names no project, so hub would read nothing from Jira".to_string());
        }
        let mut seen = std::collections::HashSet::new();
        for key in &keys {
            if !seen.insert(key) {
                return Err(format!("names {key} twice"));
            }
        }
        Ok(Self(keys))
    }

    /// The projects, in the order `hub.toml` lists them.
    pub fn iter(&self) -> impl Iterator<Item = &JiraProjectKey> {
        self.0.iter()
    }
}

/// Where hub reads Jira issues on this device, from `hub.toml`'s `[jira]` table, and the
/// credentials it reads them with, from its `jira_email` and `jira_token` credentials.
#[derive(Clone, Debug)]
pub struct JiraConfig {
    /// The site the projects belong to.
    pub site: JiraSite,
    /// The projects whose issues hub shows.
    pub projects: JiraProjects,
    /// The account the token belongs to.
    pub email: AtlassianEmail,
    /// The account's API token, which needs only the `read:jira-work` scope: it is the scope
    /// Jira's REST spec lists for `GET /rest/api/3/search/jql`.
    pub token: Secret<String>,
}

/// The category Jira sorts the status of an issue that is not done into.
///
/// Jira sorts every status into To Do, In Progress, Done or No Category, keyed `new`,
/// `indeterminate`, `done` and `undefined` (`GET /rest/api/3/statuscategory`, seen 2026-12-17).
/// hub reads the issues whose status category is not Done, which it calls not done. That is not
/// Jira's "unresolved", which means no resolution is set, and the two sets can differ
/// (<https://support.atlassian.com/jira/kb/best-practices-on-using-the-resolution-field-in-jira-cloud/>).
/// A status with no category is kept apart from To Do rather than read as one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum JiraStatusCategory {
    /// Not started, Jira's `new`.
    ToDo,
    /// Started and not done, Jira's `indeterminate`.
    InProgress,
    /// A status nobody put in a category, Jira's `undefined`.
    NoCategory,
}

/// What Jira's `statusCategory.key` says about an issue: it is done, or which category it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JiraCategoryKey {
    /// The issue is done, so hub does not show it.
    Done,
    /// The issue is not done, and its status is in this category.
    NotDone(JiraStatusCategory),
}

impl JiraCategoryKey {
    /// What `key` says, or why hub cannot read it.
    ///
    /// # Errors
    /// Returns why when `key` is not one Jira documents.
    pub fn parse(key: &str) -> Result<Self, String> {
        match key {
            "new" => Ok(Self::NotDone(JiraStatusCategory::ToDo)),
            "indeterminate" => Ok(Self::NotDone(JiraStatusCategory::InProgress)),
            "undefined" => Ok(Self::NotDone(JiraStatusCategory::NoCategory)),
            "done" => Ok(Self::Done),
            other => Err(format!("status category {other:?} is not one hub knows")),
        }
    }
}

/// An issue's status: the name its workflow gives it and the category Jira sorts it into.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraStatus {
    /// The name its workflow gives the status, such as `In Review`.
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

/// Where an issue sits in its project's order as the team set it: priority first, then the
/// board's rank.
///
/// The order and the issues are read by separate searches, so an issue can be missing from the
/// order: one that entered the project's list while they ran, such as one created or reopened, or
/// one a rerank moved across a page of the team-order search, as `clients::jira`'s page-token
/// note explains.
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

/// One Jira issue that is not done.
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

    /// Whether the issue is assigned to me.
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

    /// Each of these would send hub's cloud ID lookup, and the issue links it builds, to a host
    /// that is not a Jira Cloud site's `atlassian.net` address.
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
    #[case("PROJ")]
    #[case("A")]
    #[case("AB_2")]
    fn a_project_key_is_read_as_written(#[case] raw: &str) {
        assert_eq!(JiraProjectKey::parse(raw).unwrap().as_str(), raw);
    }

    #[rstest]
    #[case::lowercase("proj")]
    #[case::mixed("Proj")]
    fn a_project_key_in_lower_case_is_refused_asking_for_upper_case(#[case] raw: &str) {
        let reason = JiraProjectKey::parse(raw).unwrap_err();
        assert!(reason.contains("written in upper case"), "{reason}");
    }

    fn keys(raw: &[&str]) -> Vec<JiraProjectKey> {
        raw.iter()
            .map(|key| JiraProjectKey::parse(key).unwrap())
            .collect()
    }

    #[test]
    fn projects_keep_the_order_they_are_listed_in() {
        let projects = JiraProjects::new(keys(&["PROJ", "OTHER"])).unwrap();
        let listed: Vec<&str> = projects.iter().map(JiraProjectKey::as_str).collect();
        assert_eq!(listed, ["PROJ", "OTHER"]);
    }

    #[rstest]
    #[case::none(&[], "names no project, so hub would read nothing from Jira")]
    #[case::repeated(&["PROJ", "OTHER", "PROJ"], "names PROJ twice")]
    fn an_empty_or_repeated_project_list_is_refused(#[case] raw: &[&str], #[case] reason: &str) {
        assert_eq!(JiraProjects::new(keys(raw)).unwrap_err(), reason);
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

    proptest! {
        /// A refusal never repeats the value, which may be a token written in the wrong place.
        #[test]
        fn a_refused_email_is_never_repeated_in_the_reason(
            raw in "[A-Z0-9]{12,40}( [A-Z0-9]{1,8})?",
        ) {
            let reason = AtlassianEmail::parse(&raw).unwrap_err();
            prop_assert!(!reason.contains(&raw), "{reason}");
        }
    }

    #[rstest]
    #[case("new", JiraCategoryKey::NotDone(JiraStatusCategory::ToDo))]
    #[case(
        "indeterminate",
        JiraCategoryKey::NotDone(JiraStatusCategory::InProgress)
    )]
    #[case("undefined", JiraCategoryKey::NotDone(JiraStatusCategory::NoCategory))]
    #[case("done", JiraCategoryKey::Done)]
    fn jira_status_category_keys_are_read(#[case] key: &str, #[case] read: JiraCategoryKey) {
        assert_eq!(JiraCategoryKey::parse(key).unwrap(), read);
    }

    #[rstest]
    #[case::unknown("blocked")]
    #[case::empty("")]
    fn an_unknown_category_is_refused_by_name(#[case] key: &str) {
        let reason = JiraCategoryKey::parse(key).unwrap_err();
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
