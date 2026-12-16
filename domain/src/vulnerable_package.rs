use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::dependabot_alert::{
    AlertSeverity, DependabotAlert, DependencyScope, VulnerablePackageName,
};
use crate::pr::RepoSlug;
use crate::urgency::Urgency;

/// One vulnerable package in one repository, with every open alert about it: the unit one
/// upgrade fixes, surfaced as a hub signal.
///
/// Built only by [`vulnerable_packages`], so a row always holds at least one alert and every
/// alert in it is about its package.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VulnerablePackage {
    repo: RepoSlug,
    package: VulnerablePackageName,
    alerts: Vec<DependabotAlert>,
    urgency: Urgency,
    #[serde(with = "crate::serde_helpers::duration_secs")]
    age: Duration,
    url: String,
}

impl VulnerablePackage {
    /// The repository the package is a dependency of.
    #[must_use]
    pub const fn repo(&self) -> &RepoSlug {
        &self.repo
    }

    /// The vulnerable package.
    #[must_use]
    pub const fn package(&self) -> &VulnerablePackageName {
        &self.package
    }

    /// Every open alert about the package, most urgent first.
    #[must_use]
    pub fn alerts(&self) -> &[DependabotAlert] {
        &self.alerts
    }

    /// The most urgent alert, which sets the row's rank, severity and link.
    #[must_use]
    pub fn most_urgent(&self) -> &DependabotAlert {
        self.alerts
            .first()
            .unwrap_or_else(|| unreachable!("a vulnerable package holds at least one alert"))
    }

    /// Where the row ranks: as its most urgent alert does.
    #[must_use]
    pub const fn urgency(&self) -> Urgency {
        self.urgency
    }

    /// How long the oldest alert has been open.
    #[must_use]
    pub const fn age(&self) -> Duration {
        self.age
    }

    /// The most urgent alert's page on GitHub.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The severity the row shows: the most urgent alert's, as GitHub states it.
    #[must_use]
    pub fn severity(&self) -> AlertSeverity {
        self.most_urgent().severity
    }

    /// The severity the row ranks by: its most urgent alert's, lowered one level when that alert is
    /// about a development-only dependency.
    #[must_use]
    pub fn ranking_severity(&self) -> AlertSeverity {
        self.most_urgent().ranking_severity()
    }

    /// Whether the most urgent alert is about a development-only dependency.
    #[must_use]
    pub fn is_development_only(&self) -> bool {
        self.most_urgent().scope == DependencyScope::Development
    }

    /// Each alert's first fixed version, without repeats, most urgent alert first. Version
    /// schemes differ between ecosystems, so hub does not pick the highest.
    #[must_use]
    pub fn fixed_in(&self) -> Vec<String> {
        self.alerts
            .iter()
            .filter_map(|alert| alert.fixed_in.clone())
            .fold(Vec::new(), |mut versions, version| {
                if !versions.contains(&version) {
                    versions.push(version);
                }
                versions
            })
    }
}

/// Groups one repository's open alerts into one row per package, ordered by package.
///
/// Each row ranks as its most urgent alert and ages as its oldest, measured from `now`.
///
/// # Panics
/// If grouping builds a row with no alerts, or a row holding an alert about another package.
/// Only a bug here can do either.
#[must_use]
pub fn vulnerable_packages(
    repo: &RepoSlug,
    alerts: Vec<DependabotAlert>,
    now: DateTime<Utc>,
) -> Vec<VulnerablePackage> {
    let mut by_package: BTreeMap<VulnerablePackageName, Vec<DependabotAlert>> = BTreeMap::new();
    for alert in alerts {
        by_package
            .entry(alert.package.clone())
            .or_default()
            .push(alert);
    }
    by_package
        .into_iter()
        .map(|(package, alerts)| package_row(repo, package, alerts, now))
        .collect()
}

fn package_row(
    repo: &RepoSlug,
    package: VulnerablePackageName,
    mut alerts: Vec<DependabotAlert>,
    now: DateTime<Utc>,
) -> VulnerablePackage {
    assert!(
        !alerts.is_empty(),
        "a vulnerable package holds at least one alert"
    );
    assert!(
        alerts.iter().all(|alert| alert.package == package),
        "every alert in a row is about the row's package"
    );
    alerts.sort_by_key(|alert| (alert.urgency(), alert.ranking_severity(), alert.number));
    let (urgency, url) = match alerts.first() {
        Some(most_urgent) => (most_urgent.urgency(), most_urgent.number.link(repo)),
        None => unreachable!("a vulnerable package holds at least one alert"),
    };
    let oldest = alerts
        .iter()
        .map(|alert| alert.opened_at)
        .min()
        .unwrap_or_else(|| unreachable!("a vulnerable package holds at least one alert"));
    let age = (now - oldest).max(Duration::zero());
    VulnerablePackage {
        repo: repo.clone(),
        package,
        alerts,
        urgency,
        age,
        url,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dependabot_alert::AlertNumber;
    use proptest::prelude::*;

    const PACKAGES: [&str; 3] = ["glob", "minimatch", "cross-spawn"];

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-15T00:00:00Z")
            .unwrap()
            .to_utc()
    }

    fn repo() -> RepoSlug {
        RepoSlug::new("ooloth", "michaeluloth.com")
    }

    fn severity() -> impl Strategy<Value = AlertSeverity> {
        prop_oneof![
            Just(AlertSeverity::Critical),
            Just(AlertSeverity::High),
            Just(AlertSeverity::Medium),
            Just(AlertSeverity::Low),
        ]
    }

    fn scope() -> impl Strategy<Value = DependencyScope> {
        prop_oneof![
            Just(DependencyScope::Runtime),
            Just(DependencyScope::Development)
        ]
    }

    /// Alerts drawn from three package names, so most cases put several alerts in one row.
    fn alerts() -> impl Strategy<Value = Vec<DependabotAlert>> {
        prop::collection::vec((0..PACKAGES.len(), severity(), scope(), 0..400i64), 0..12).prop_map(
            |drawn| {
                drawn
                    .into_iter()
                    .enumerate()
                    .map(
                        |(index, (package, severity, scope, days_open))| DependabotAlert {
                            number: AlertNumber::new(u64::try_from(index).unwrap() + 1),
                            package: VulnerablePackageName::new("npm", PACKAGES[package]).unwrap(),
                            severity,
                            scope,
                            fixed_in: None,
                            opened_at: now() - Duration::days(days_open),
                        },
                    )
                    .collect()
            },
        )
    }

    proptest! {
        #[test]
        fn every_alert_lands_in_exactly_one_row(alerts in alerts()) {
            let mut numbers: Vec<AlertNumber> = alerts.iter().map(|a| a.number).collect();
            numbers.sort();
            let rows = vulnerable_packages(&repo(), alerts, now());
            let mut grouped: Vec<AlertNumber> = rows
                .iter()
                .flat_map(|row| row.alerts().iter().map(|a| a.number))
                .collect();
            grouped.sort();
            prop_assert_eq!(grouped, numbers);
        }

        #[test]
        fn there_is_one_row_per_package(alerts in alerts()) {
            let mut packages: Vec<String> =
                alerts.iter().map(|a| a.package.name().to_string()).collect();
            packages.sort();
            packages.dedup();
            let rows = vulnerable_packages(&repo(), alerts, now());
            let mut row_packages: Vec<String> =
                rows.iter().map(|row| row.package().name().to_string()).collect();
            row_packages.sort();
            prop_assert_eq!(row_packages, packages);
        }

        #[test]
        fn a_row_ranks_as_its_most_urgent_alert(alerts in alerts()) {
            for row in vulnerable_packages(&repo(), alerts, now()) {
                let most_urgent = row.alerts().iter().map(DependabotAlert::urgency).min();
                prop_assert_eq!(Some(row.urgency()), most_urgent);
            }
        }

        #[test]
        fn a_row_ages_as_its_oldest_alert(alerts in alerts()) {
            for row in vulnerable_packages(&repo(), alerts, now()) {
                let oldest = row.alerts().iter().map(|a| now() - a.opened_at).max();
                prop_assert_eq!(Some(row.age()), oldest);
            }
        }
    }

    #[test]
    fn no_alerts_make_no_rows() {
        assert_eq!(
            vulnerable_packages(&repo(), vec![], now()),
            Vec::<VulnerablePackage>::new()
        );
    }

    #[test]
    fn a_row_links_to_its_most_urgent_alert_and_lists_each_fix_once() {
        let opened_at = now() - Duration::days(3);
        let alert = |number: u64, severity, fixed_in: &str| DependabotAlert {
            number: AlertNumber::new(number),
            package: VulnerablePackageName::new("npm", "cross-spawn").unwrap(),
            severity,
            scope: DependencyScope::Runtime,
            fixed_in: Some(fixed_in.to_string()),
            opened_at,
        };
        let rows = vulnerable_packages(
            &repo(),
            vec![
                alert(196, AlertSeverity::Medium, "7.1.0"),
                alert(200, AlertSeverity::High, "7.1.1"),
                alert(201, AlertSeverity::Low, "7.1.0"),
            ],
            now(),
        );
        assert_eq!(
            rows[0].url(),
            "https://github.com/ooloth/michaeluloth.com/security/dependabot/200"
        );
        assert_eq!(rows[0].fixed_in(), vec!["7.1.1", "7.1.0"]);
    }
}
