//! How a vulnerable package, and a repository's group of them, read in the list.

use std::cmp::Reverse;

use workflows::status::StatusItem;

use super::format::format_age_short;
use super::types::{LineParts, RowSeparator};

/// `cross-spawn · high · 2 alerts · fixed in 7.1.1, 7.1.0`, with ` dev` after the severity when
/// the most urgent alert is about a development-only dependency.
pub(super) fn security_line(package: &domain::VulnerablePackage) -> LineParts {
    let fixed_in = package.fixed_in();
    let fix = if fixed_in.is_empty() {
        "no fix yet".to_string()
    } else {
        format!("fixed in {}", fixed_in.join(", "))
    };
    LineParts {
        separator: RowSeparator::Bullet,
        primary: vec![
            package.package().name().to_string().into(),
            severity(package).into(),
            counted(package.alerts().len(), "alert").into(),
            fix.into(),
        ],
        secondary: vec![],
        source: Some(package.repo().repo_name().to_string()),
        search_only: vec![
            package.repo().to_string(),
            package.package().ecosystem().to_string(),
        ],
        category: "Security".to_string(),
        subcategory: None,
        age: format_age_short(package.age()),
    }
}

/// `repo · high · 3 packages`: the header of a repository's group, named after the repository
/// rather than copied from its first row, because the group stands for the repository.
/// `most_urgent` is the group's first row, which [`order_by_severity`] makes its most severe.
pub(super) fn repo_security_line(
    most_urgent: &domain::VulnerablePackage,
    packages: usize,
    expanded: bool,
) -> LineParts {
    let repo = most_urgent.repo();
    LineParts {
        separator: RowSeparator::Toggle(expanded),
        primary: vec![
            repo.repo_name().to_string().into(),
            severity(most_urgent).into(),
            counted(packages, "package").into(),
        ],
        secondary: vec![],
        source: Some(repo.repo_name().to_string()),
        search_only: vec![repo.to_string()],
        category: "Security".to_string(),
        subcategory: None,
        age: format_age_short(most_urgent.age()),
    }
}

fn severity(package: &domain::VulnerablePackage) -> String {
    let label = package.severity().label();
    if package.is_development_only() {
        format!("{label} dev")
    } else {
        label.to_string()
    }
}

fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// Orders a repository's group by each row's ranking severity, most severe first, then by the
/// severity GitHub states, then oldest first. Medium and low alerts share the `Low` tier, so the
/// list's own order, by tier and then age, would not put the most severe row first, and a critical
/// development-only row ranks with a high runtime one, so GitHub's severity decides which leads
/// and names the group's severity in its header.
pub(super) fn order_by_severity(group: &mut [StatusItem]) {
    group.sort_by_key(|item| match item {
        StatusItem::Security(package) => Some((
            package.ranking_severity(),
            package.severity(),
            Reverse(package.age()),
        )),
        _ => None,
    });
}
