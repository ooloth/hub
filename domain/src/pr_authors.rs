//! Whose pull requests a repository shows, from the author lists in `hub.toml`.
//!
//! `[prs]` holds lists for every repository, and each project's `github-prs` workflow its own.

use serde::{Deserialize, Serialize};

use crate::GitHubLogin;

/// An author named in `hub.toml`: a person, or an app's bot.
///
/// A bot is written with GitHub's `[bot]` suffix. GraphQL names a bot without the suffix, as
/// `dependabot`, while GitHub's search finds no bot by that bare name (`docs/constraints.md`), so
/// the two are kept apart here and compared by name alone.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum AuthorLogin {
    /// A person's account, such as `alice`.
    User(GitHubLogin),
    /// An app's bot, such as `dependabot[bot]`, held without its suffix.
    Bot(GitHubLogin),
}

impl AuthorLogin {
    /// What GitHub adds to the login of an app's bot.
    const BOT_SUFFIX: &'static str = "[bot]";

    /// The author `raw` names, or why it names none.
    ///
    /// # Errors
    /// Returns why `raw` is not a GitHub login, with or without a `[bot]` suffix.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let refused = |reason: String| {
            format!("{raw:?} is not a GitHub login or a bot's login ending in [bot]: {reason}")
        };
        match raw.strip_suffix(Self::BOT_SUFFIX) {
            Some(name) => GitHubLogin::parse(name).map(Self::Bot).map_err(refused),
            None => GitHubLogin::parse(raw).map(Self::User).map_err(refused),
        }
    }

    /// The login without any `[bot]` suffix, as GraphQL names the author.
    #[must_use]
    pub const fn name(&self) -> &GitHubLogin {
        match self {
            Self::User(name) | Self::Bot(name) => name,
        }
    }

    /// Whether `login`, as GraphQL names a pull request's author, is this author.
    ///
    /// GitHub ignores case in logins, and so does this.
    #[must_use]
    pub fn is(&self, login: &str) -> bool {
        self.name().as_str().eq_ignore_ascii_case(login)
    }

    /// Whether `self` and `other` name one account, whatever case or suffix they were written in.
    fn same_as(&self, other: &Self) -> bool {
        self.is(other.name().as_str())
    }

    /// What sorts `self` among other authors: its name, without case.
    fn sort_key(&self) -> String {
        self.name().as_str().to_ascii_lowercase()
    }
}

/// Whether `list` names `author`.
fn names(list: &[AuthorLogin], author: &AuthorLogin) -> bool {
    list.iter().any(|listed| listed.same_as(author))
}

/// `authors`, each account once whatever case or suffix it was written in, sorted by name.
pub fn each_account_once(authors: impl IntoIterator<Item = AuthorLogin>) -> Vec<AuthorLogin> {
    let mut sorted: Vec<AuthorLogin> = authors.into_iter().collect();
    sorted.sort_by_key(AuthorLogin::sort_key);
    sorted.dedup_by(|a, b| a.same_as(b));
    sorted
}

/// The first author both `a` and `b` name.
fn first_in_both(a: &[AuthorLogin], b: &[AuthorLogin]) -> Option<AuthorLogin> {
    a.iter().find(|author| names(b, author)).cloned()
}

impl From<AuthorLogin> for String {
    fn from(author: AuthorLogin) -> Self {
        author.to_string()
    }
}

impl TryFrom<String> for AuthorLogin {
    type Error = String;

    fn try_from(raw: String) -> Result<Self, String> {
        Self::parse(&raw)
    }
}

impl std::fmt::Display for AuthorLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::User(name) => write!(f, "{name}"),
            Self::Bot(name) => write!(f, "{name}{}", Self::BOT_SUFFIX),
        }
    }
}

/// The author lists in `[prs]`, which apply to every repository.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HubAuthorLists {
    /// The authors a `teammates_only` repository shows.
    pub teammates: Vec<AuthorLogin>,
    /// Authors hidden in every repository that does not include them.
    pub exclude_authors: Vec<AuthorLogin>,
}

impl HubAuthorLists {
    /// Whether the lists agree with each other.
    ///
    /// # Errors
    /// Returns why not: an author both a teammate and excluded.
    pub fn check(&self) -> Result<(), String> {
        match first_in_both(&self.teammates, &self.exclude_authors) {
            Some(author) => Err(format!(
                "{author} is in both teammates and exclude_authors in [prs]"
            )),
            None => Ok(()),
        }
    }
}

/// The author lists in one project's `github-prs` workflow.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RepoAuthorLists {
    /// Whether the repository shows only teammates, rather than everyone, before its own lists
    /// add and remove names.
    pub teammates_only: bool,
    /// Authors this repository shows, even when `[prs]` excludes them.
    pub include_authors: Vec<AuthorLogin>,
    /// Authors this repository hides, teammates included.
    pub exclude_authors: Vec<AuthorLogin>,
}

/// How a pull request involves me: I wrote it, it asks for my review, or neither.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Involvement {
    /// I wrote it.
    Wrote,
    /// It asks me for a review by name.
    AskedByName,
    /// It asks a team I belong to for a review, and not me by name.
    AskedThroughTeam,
    /// I did not write it, and it asks me for nothing.
    Uninvolved,
}

/// The authors a repository shows before its exclusions: everyone, or a named few.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Population {
    /// Every author.
    Everyone,
    /// Only these authors.
    Only(ShownAuthors),
}

/// The authors a `teammates_only` repository shows.
///
/// Never empty, since a search with no author in it would match every author instead of none.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShownAuthors(Vec<AuthorLogin>);

impl ShownAuthors {
    /// The authors, sorted by name.
    #[must_use]
    pub fn authors(&self) -> &[AuthorLogin] {
        &self.0
    }
}

/// Whose pull requests one repository shows.
///
/// Settled from `[prs]` and the repository's own lists.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepoAuthorRules {
    population: Population,
    excluded: Vec<AuthorLogin>,
}

impl Default for RepoAuthorRules {
    /// Every author, none excluded: what a repository with no author lists shows.
    fn default() -> Self {
        Self {
            population: Population::Everyone,
            excluded: Vec::new(),
        }
    }
}

impl RepoAuthorRules {
    /// The rules `hub` and `repo` add up to.
    ///
    /// The repository's lists beat `[prs]`: its `include_authors` shows an author `[prs]`
    /// excludes, and its `exclude_authors` hides a teammate.
    ///
    /// # Errors
    /// Returns why the lists contradict themselves: an author both a teammate and excluded in
    /// `[prs]`, an author both included and excluded by the repository, or a `teammates_only`
    /// repository left with nobody to show.
    pub fn new(hub: &HubAuthorLists, repo: &RepoAuthorLists) -> Result<Self, String> {
        hub.check()?;
        if let Some(author) = first_in_both(&repo.include_authors, &repo.exclude_authors) {
            return Err(format!(
                "{author} is in both include_authors and exclude_authors"
            ));
        }
        let excluded = each_account_once(
            repo.exclude_authors.iter().cloned().chain(
                hub.exclude_authors
                    .iter()
                    .filter(|author| !names(&repo.include_authors, author))
                    .cloned(),
            ),
        );
        let population = if repo.teammates_only {
            let shown = each_account_once(
                hub.teammates
                    .iter()
                    .chain(&repo.include_authors)
                    .filter(|author| !names(&excluded, author))
                    .cloned(),
            );
            if shown.is_empty() {
                return Err(
                    "teammates_only leaves nobody to show: add teammates in [prs] or include_authors here"
                        .to_string(),
                );
            }
            Population::Only(ShownAuthors(shown))
        } else {
            Population::Everyone
        };
        Ok(Self {
            population,
            excluded,
        })
    }

    /// Whom the repository shows before its exclusions.
    #[must_use]
    pub const fn population(&self) -> &Population {
        &self.population
    }

    /// The authors the repository hides, sorted by name.
    #[must_use]
    pub fn excluded(&self) -> &[AuthorLogin] {
        &self.excluded
    }

    /// Whether a pull request by `author` shows here, given how it involves me.
    ///
    /// `author` is the login as GraphQL names it. My own pull request and one that asks me for a
    /// review by name show whatever the lists say.
    #[must_use]
    pub fn shows(&self, author: &str, involvement: Involvement) -> bool {
        let excluded = self.excluded.iter().any(|hidden| hidden.is(author));
        match involvement {
            Involvement::Wrote | Involvement::AskedByName => true,
            Involvement::AskedThroughTeam => !excluded,
            Involvement::Uninvolved => match &self.population {
                Population::Everyone => !excluded,
                Population::Only(shown) => {
                    !excluded && shown.authors().iter().any(|listed| listed.is(author))
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use rstest::rstest;

    fn author(raw: &str) -> AuthorLogin {
        AuthorLogin::parse(raw).unwrap()
    }

    fn authors(raws: &[&str]) -> Vec<AuthorLogin> {
        raws.iter().map(|raw| author(raw)).collect()
    }

    fn hub(teammates: &[&str], exclude: &[&str]) -> HubAuthorLists {
        HubAuthorLists {
            teammates: authors(teammates),
            exclude_authors: authors(exclude),
        }
    }

    fn repo(teammates_only: bool, include: &[&str], exclude: &[&str]) -> RepoAuthorLists {
        RepoAuthorLists {
            teammates_only,
            include_authors: authors(include),
            exclude_authors: authors(exclude),
        }
    }

    // ── AuthorLogin ──────────────────────────────────────────────────────────────

    #[rstest]
    #[case("alice", AuthorLogin::User(GitHubLogin::parse("alice").unwrap()))]
    #[case(
        "dependabot[bot]",
        AuthorLogin::Bot(GitHubLogin::parse("dependabot").unwrap())
    )]
    fn a_login_parses_as_a_person_or_a_bot(#[case] raw: &str, #[case] expected: AuthorLogin) {
        assert_eq!(AuthorLogin::parse(raw), Ok(expected));
    }

    #[rstest]
    #[case::empty("")]
    #[case::only_suffix("[bot]")]
    #[case::space("al ice")]
    #[case::suffix_twice("a[bot][bot]")]
    #[case::other_suffix("a[app]")]
    fn anything_but_a_login_is_refused(#[case] raw: &str) {
        let reason = AuthorLogin::parse(raw).unwrap_err();
        assert!(reason.contains(&format!("{raw:?}")), "{reason}");
    }

    #[test]
    fn a_bot_is_written_back_with_its_suffix() {
        assert_eq!(author("renovate[bot]").to_string(), "renovate[bot]");
    }

    #[rstest]
    #[case::same("alice", "alice", true)]
    #[case::case_ignored("Alice", "aLICE", true)]
    #[case::bot_by_graphql_name("dependabot[bot]", "dependabot", true)]
    #[case::bot_written_without_suffix("dependabot", "dependabot", true)]
    #[case::someone_else("alice", "alicia", false)]
    fn an_author_is_recognised_by_the_login_graphql_gives(
        #[case] written: &str,
        #[case] graphql: &str,
        #[case] expected: bool,
    ) {
        assert_eq!(author(written).is(graphql), expected);
    }

    proptest! {
        /// A person's login, with or without the suffix, comes back as it was written.
        #[test]
        fn a_login_survives_being_parsed_and_written(
            name in "[a-zA-Z0-9][a-zA-Z0-9-]{0,38}",
            bot in any::<bool>(),
        ) {
            let raw = if bot { format!("{name}[bot]") } else { name };
            prop_assert_eq!(author(&raw).to_string(), raw);
        }
    }

    // ── RepoAuthorRules::new ─────────────────────────────────────────────────────

    #[test]
    fn a_repo_with_no_lists_shows_everyone() {
        let rules = RepoAuthorRules::new(&hub(&["alice"], &[]), &repo(false, &[], &[])).unwrap();
        assert_eq!(rules, RepoAuthorRules::default());
    }

    #[test]
    fn a_teammates_only_repo_shows_teammates_and_its_includes_minus_its_excludes() {
        let rules = RepoAuthorRules::new(
            &hub(&["alice", "bob", "carol"], &[]),
            &repo(true, &["dana"], &["carol"]),
        )
        .unwrap();
        assert_eq!(
            rules.population(),
            &Population::Only(ShownAuthors(authors(&["alice", "bob", "dana"])))
        );
        assert_eq!(rules.excluded(), authors(&["carol"]));
    }

    #[test]
    fn a_hub_exclusion_applies_to_every_repo_that_does_not_include_the_author() {
        let lists = hub(&[], &["renovate[bot]"]);
        let plain = RepoAuthorRules::new(&lists, &repo(false, &[], &[])).unwrap();
        let including =
            RepoAuthorRules::new(&lists, &repo(false, &["renovate[bot]"], &[])).unwrap();
        assert_eq!(plain.excluded(), authors(&["renovate[bot]"]));
        assert_eq!(including.excluded(), Vec::<AuthorLogin>::new());
    }

    #[test]
    fn a_repos_include_shows_a_hub_excluded_author_in_a_teammates_only_repo() {
        let rules =
            RepoAuthorRules::new(&hub(&["alice"], &["bob"]), &repo(true, &["bob"], &[])).unwrap();
        assert_eq!(
            rules.population(),
            &Population::Only(ShownAuthors(authors(&["alice", "bob"])))
        );
    }

    #[test]
    fn lists_are_compared_without_case() {
        let rules =
            RepoAuthorRules::new(&hub(&["Alice", "bob"], &[]), &repo(true, &[], &["ALICE"]))
                .unwrap();
        assert_eq!(
            rules.population(),
            &Population::Only(ShownAuthors(authors(&["bob"])))
        );
    }

    #[rstest]
    #[case::teammate_excluded_in_prs(hub(&["alice"], &["alice"]), repo(false, &[], &[]), "alice")]
    #[case::repo_includes_and_excludes(hub(&[], &[]), repo(false, &["bob"], &["bob"]), "bob")]
    #[case::case_ignored(hub(&[], &[]), repo(false, &["Bob"], &["bob"]), "Bob")]
    #[case::nobody_left(hub(&["alice"], &[]), repo(true, &[], &["alice"]), "nobody")]
    #[case::no_teammates(hub(&[], &[]), repo(true, &[], &[]), "nobody")]
    fn contradictory_lists_are_refused(
        #[case] hub: HubAuthorLists,
        #[case] repo: RepoAuthorLists,
        #[case] named: &str,
    ) {
        let reason = RepoAuthorRules::new(&hub, &repo).unwrap_err();
        assert!(reason.contains(named), "{reason}");
    }

    // ── RepoAuthorRules::shows ───────────────────────────────────────────────────

    /// The precedence rule, one row per branch: my own pull request and a request by name always
    /// show; an excluded author is hidden otherwise; a team's request shows; then the repository's
    /// population decides.
    #[rstest]
    #[case::my_own_beats_exclusion(false, "carol", Involvement::Wrote, true)]
    #[case::my_own_beats_population(true, "zed", Involvement::Wrote, true)]
    #[case::named_request_beats_exclusion(false, "carol", Involvement::AskedByName, true)]
    #[case::named_request_beats_population(true, "zed", Involvement::AskedByName, true)]
    #[case::exclusion_beats_team_request(false, "carol", Involvement::AskedThroughTeam, false)]
    #[case::team_request_beats_population(true, "zed", Involvement::AskedThroughTeam, true)]
    #[case::exclusion_hides(false, "carol", Involvement::Uninvolved, false)]
    #[case::everyone_shows_a_stranger(false, "zed", Involvement::Uninvolved, true)]
    #[case::teammates_only_hides_a_stranger(true, "zed", Involvement::Uninvolved, false)]
    #[case::teammates_only_shows_a_teammate(true, "alice", Involvement::Uninvolved, true)]
    #[case::teammates_only_shows_an_include(true, "dana", Involvement::Uninvolved, true)]
    #[case::bot_named_by_graphql(false, "renovate", Involvement::Uninvolved, false)]
    fn a_pull_request_shows_by_the_precedence_rule(
        #[case] teammates_only: bool,
        #[case] by: &str,
        #[case] request: Involvement,
        #[case] expected: bool,
    ) {
        let rules = RepoAuthorRules::new(
            &hub(&["alice", "carol"], &["renovate[bot]"]),
            &repo(teammates_only, &["dana"], &["carol"]),
        )
        .unwrap();
        assert_eq!(rules.shows(by, request), expected);
    }

    /// Any author list, with or without `teammates_only`, and any author.
    fn any_rules_and_author() -> impl Strategy<Value = (RepoAuthorRules, String)> {
        let names = || {
            prop::collection::vec(
                prop::sample::select(vec!["alice", "bob", "carol", "renovate[bot]"]),
                0..3,
            )
        };
        (
            any::<bool>(),
            names(),
            names(),
            names(),
            names(),
            prop::sample::select(vec!["alice", "bob", "carol", "renovate", "zed"]),
        )
            .prop_filter_map(
                "lists that contradict themselves are refused",
                |(only, teammates, hidden, include, exclude, by)| {
                    let rules = RepoAuthorRules::new(
                        &hub(&teammates, &hidden),
                        &repo(only, &include, &exclude),
                    )
                    .ok()?;
                    Some((rules, by.to_string()))
                },
            )
    }

    proptest! {
        #[test]
        fn my_own_pull_request_and_a_request_by_name_always_show(
            (rules, by) in any_rules_and_author(),
        ) {
            prop_assert!(rules.shows(&by, Involvement::Wrote));
            prop_assert!(rules.shows(&by, Involvement::AskedByName));
        }
    }
}
