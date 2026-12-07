//! The searches for other people's pull requests, one per set of repositories that share author
//! rules, each narrowed to the authors those rules can show, so most pull requests the rules hide
//! are never read.
//!
//! The narrowing rests on how GitHub's search reads author qualifiers, which `docs/constraints.md`
//! records: repeated `author:` are `ORed` and repeated `-author:` `ANDed`, a bot is searched as
//! `app/<name>`, and a negated login GitHub does not know is ignored only beside another
//! `-author:`, which the search's own `-author:@me` always is. The narrowing only saves reads.
//! Whether a pull request shows is still decided by [`domain::RepoAuthorRules::shows`] once it is
//! read, so a bot excluded without its `[bot]` suffix, which the search cannot narrow out, is still
//! hidden.

use domain::{AuthorLogin, GithubPrsRepo, Population, RepoAuthorRules};

/// One search: the repositories it covers, which all have the same rules, and the authors it is
/// narrowed to.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct SearchScope {
    pub(super) repos: Vec<GithubPrsRepo>,
    pub(super) authors: AuthorNarrowing,
}

/// Which authors one search asks GitHub for.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum AuthorNarrowing {
    /// Everyone except these.
    AllBut(Vec<AuthorLogin>),
    /// Only these.
    Only(Vec<AuthorLogin>),
}

impl SearchScope {
    /// `base_query` narrowed to these repositories and authors, as GitHub's search reads it.
    pub(super) fn query(&self, base_query: &str) -> String {
        let repos = self
            .repos
            .iter()
            .map(|repo| format!("repo:{}", repo.repo))
            .collect::<Vec<String>>()
            .join(" ");
        format!("{base_query} {repos}{}", self.authors.qualifiers())
    }
}

/// One search over `repos` that asks for every author, for the searches that need no narrowing.
pub(super) fn everyone_in(repos: &[GithubPrsRepo]) -> Vec<SearchScope> {
    vec![SearchScope {
        repos: repos.to_vec(),
        authors: AuthorNarrowing::AllBut(Vec::new()),
    }]
}

impl AuthorNarrowing {
    fn of(rules: &RepoAuthorRules) -> Self {
        match rules.population() {
            Population::Everyone => Self::AllBut(rules.excluded().to_vec()),
            Population::Only(shown) => Self::Only(shown.authors().to_vec()),
        }
    }

    /// The qualifiers that ask GitHub for these authors, each preceded by a space, or nothing
    /// when every author is asked for.
    fn qualifiers(&self) -> String {
        let (sign, authors) = match self {
            Self::AllBut(authors) => ("-", authors),
            Self::Only(authors) => ("", authors),
        };
        authors
            .iter()
            .map(|author| format!(" {sign}author:{}", searched_as(author)))
            .collect::<Vec<String>>()
            .concat()
    }

    /// Whether GitHub's answer to these qualifiers includes a pull request by `login`, as GraphQL
    /// names its author, for authors GitHub knows. An author it does not know is the
    /// `github pr authors` source's to report.
    #[cfg(test)]
    fn admits(&self, login: &str) -> bool {
        match self {
            Self::AllBut(authors) => !authors.iter().any(|author| author.is(login)),
            Self::Only(authors) => authors.iter().any(|author| author.is(login)),
        }
    }
}

/// How GitHub's search names `author`.
fn searched_as(author: &AuthorLogin) -> String {
    match author {
        AuthorLogin::User(name) => name.to_string(),
        AuthorLogin::Bot(name) => format!("app/{name}"),
    }
}

/// One search per distinct set of rules among `repos`, in the order each set first appears.
pub(super) fn external_searches(repos: &[GithubPrsRepo]) -> Vec<SearchScope> {
    let mut searches: Vec<(RepoAuthorRules, Vec<GithubPrsRepo>)> = Vec::new();
    for repo in repos {
        match searches.iter_mut().find(|(rules, _)| rules == &repo.rules) {
            Some((_, grouped)) => grouped.push(repo.clone()),
            None => searches.push((repo.rules.clone(), vec![repo.clone()])),
        }
    }
    let searches: Vec<SearchScope> = searches
        .into_iter()
        .map(|(rules, repos)| SearchScope {
            authors: AuthorNarrowing::of(&rules),
            repos,
        })
        .collect();
    let covered: usize = searches.iter().map(|search| search.repos.len()).sum();
    assert_eq!(covered, repos.len(), "every repo is in exactly one search");
    searches
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::{HubAuthorLists, Involvement, RepoAuthorLists};
    use proptest::prelude::*;

    fn author(raw: &str) -> AuthorLogin {
        AuthorLogin::parse(raw).unwrap()
    }

    fn authors(raws: &[&str]) -> Vec<AuthorLogin> {
        raws.iter().map(|raw| author(raw)).collect()
    }

    fn repo(name: &str, teammates_only: bool, include: &[&str], exclude: &[&str]) -> GithubPrsRepo {
        let hub = HubAuthorLists {
            teammates: authors(&["alice", "bob"]),
            exclude_authors: authors(&["renovate[bot]"]),
        };
        let lists = RepoAuthorLists {
            teammates_only,
            include_authors: authors(include),
            exclude_authors: authors(exclude),
        };
        GithubPrsRepo {
            repo: name.into(),
            rules: RepoAuthorRules::new(&hub, &lists).unwrap(),
        }
    }

    #[test]
    fn repos_with_the_same_rules_share_one_search() {
        let searches = external_searches(&[
            repo("org/a", false, &[], &[]),
            repo("org/platform", true, &[], &[]),
            repo("org/b", false, &[], &[]),
        ]);
        let grouped: Vec<Vec<&str>> = searches
            .iter()
            .map(|search| search.repos.iter().map(|r| r.repo.as_str()).collect())
            .collect();
        assert_eq!(grouped, vec![vec!["org/a", "org/b"], vec!["org/platform"]]);
    }

    #[test]
    fn a_repo_that_shows_everyone_asks_for_all_but_its_exclusions() {
        let searches = external_searches(&[repo("org/a", false, &[], &["carol"])]);
        assert_eq!(
            searches[0].authors.qualifiers(),
            " -author:carol -author:app/renovate"
        );
    }

    #[test]
    fn a_teammates_only_repo_asks_for_only_the_authors_it_shows() {
        let searches = external_searches(&[repo("org/a", true, &["dana"], &["bob"])]);
        assert_eq!(
            searches[0].authors.qualifiers(),
            " author:alice author:dana"
        );
    }

    #[test]
    fn a_repo_with_no_exclusions_asks_for_everyone() {
        let lists = RepoAuthorLists::default();
        let rules = RepoAuthorRules::new(&HubAuthorLists::default(), &lists).unwrap();
        let searches = external_searches(&[GithubPrsRepo {
            repo: "org/a".into(),
            rules,
        }]);
        assert_eq!(searches[0].authors.qualifiers(), "");
    }

    const NAMES: [&str; 6] = ["alice", "bob", "carol", "dana", "renovate[bot]", "zed"];

    fn some_names() -> impl Strategy<Value = Vec<AuthorLogin>> {
        proptest::sample::subsequence(NAMES.to_vec(), 0..=NAMES.len())
            .prop_map(|names| authors(&names))
    }

    fn some_repo() -> impl Strategy<Value = Option<GithubPrsRepo>> {
        (
            some_names(),
            some_names(),
            any::<bool>(),
            some_names(),
            some_names(),
            0..4_u8,
        )
            .prop_map(
                |(teammates, hub_exclude, teammates_only, include, exclude, n)| {
                    let hub = HubAuthorLists {
                        teammates,
                        exclude_authors: hub_exclude,
                    };
                    let lists = RepoAuthorLists {
                        teammates_only,
                        include_authors: include,
                        exclude_authors: exclude,
                    };
                    // Lists that contradict themselves are refused when hub.toml is read, so no
                    // search is ever built from them.
                    RepoAuthorRules::new(&hub, &lists)
                        .ok()
                        .map(|rules| GithubPrsRepo {
                            repo: format!("org/r{n}"),
                            rules,
                        })
                },
            )
    }

    proptest! {
        /// A search that asked GitHub for fewer authors than its repos show would hide their pull
        /// requests without a word, so every author the rules show is one the search asks for.
        #[test]
        fn a_search_asks_for_every_author_its_repos_show(
            repos in proptest::collection::vec(some_repo(), 1..6),
            login in proptest::sample::select(vec!["alice", "bob", "carol", "dana", "renovate", "zed"]),
        ) {
            let repos: Vec<GithubPrsRepo> = repos.into_iter().flatten().collect();
            for search in external_searches(&repos) {
                for repo in &search.repos {
                    if repo.rules.shows(login, Involvement::Uninvolved) {
                        prop_assert!(search.authors.admits(login), "{login} in {}", repo.repo);
                    }
                }
            }
        }

        #[test]
        fn every_repo_is_in_exactly_one_search(
            repos in proptest::collection::vec(some_repo(), 1..6),
        ) {
            let repos: Vec<GithubPrsRepo> = repos.into_iter().flatten().collect();
            let searched: Vec<GithubPrsRepo> = external_searches(&repos)
                .into_iter()
                .flat_map(|search| search.repos)
                .collect();
            prop_assert_eq!(searched.len(), repos.len());
            for repo in &repos {
                prop_assert!(searched.contains(repo));
            }
        }
    }
}
