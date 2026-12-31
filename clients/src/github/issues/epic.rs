//! One epic `hub.toml` lists as a goal, with every sub-issue directly under it, open and closed.
//!
//! The open-issues read can't serve goals: it stops returning an epic once it closes, and says
//! nothing about closed sub-issues.

use anyhow::{bail, ensure, Context, Result};
use domain::goals::{Epic, EpicLookup, IssueRef, Ticket, TicketStatus};
use serde::Deserialize;

use super::super::graphql::{post, GraphQlAnswer};
use super::fetch::{
    author_login, repo_slug, WireDependencies, WireIssueState, WireLogin, WireRepositoryName,
    GITHUB_API,
};

const QUERY: &str = include_str!("epic.graphql");

#[derive(Deserialize)]
struct WireData {
    repository: Option<WireRepository>,
}

#[derive(Deserialize)]
struct WireRepository {
    issue: Option<WireEpic>,
}

#[derive(Deserialize)]
struct WireEpic {
    title: String,
    url: String,
    state: WireIssueState,
    author: Option<WireLogin>,
    #[serde(rename = "subIssues")]
    sub_issues: WireSubIssues,
}

#[derive(Deserialize)]
struct WireSubIssues {
    #[serde(rename = "totalCount")]
    total_count: usize,
    /// `None` for a sub-issue GitHub could not resolve, beside an error saying why.
    nodes: Vec<Option<WireTicket>>,
}

#[derive(Deserialize)]
struct WireTicket {
    number: u64,
    title: String,
    url: String,
    state: WireIssueState,
    /// Why it was closed. A string, so a reason hub doesn't know fails the read by name.
    #[serde(rename = "stateReason")]
    state_reason: Option<String>,
    author: Option<WireLogin>,
    repository: WireRepositoryName,
    #[serde(rename = "issueDependenciesSummary")]
    dependencies: WireDependencies,
}

/// What GitHub answered about one epic.
#[derive(Debug, PartialEq, Eq)]
pub struct EpicRead {
    /// The epic, or that GitHub finds none.
    pub lookup: EpicLookup,
    /// GitHub's messages for errors it sent beside an epic it still gave whole.
    pub errors_beside: Vec<String>,
}

/// The epic `issue` names, or that GitHub finds no such issue.
///
/// # Errors
/// Returns an error if GitHub can't be reached or refuses the request, if it gives no issue
/// without saying there is none, or if hub can't tell every ticket and what became of it from the
/// answer. A goal then never shows too few tickets, or calls one landed, on a guess.
pub async fn epic(token: &str, issue: &IssueRef) -> Result<EpicRead> {
    epic_from(GITHUB_API, token, issue).await
}

async fn epic_from(base: &str, token: &str, issue: &IssueRef) -> Result<EpicRead> {
    let IssueRef::GitHub { repo, number } = issue;
    let slug = repo.to_string();
    let Some((owner, name)) = slug.split_once('/') else {
        unreachable!("{slug} is a slug, so it has an owner and a name");
    };
    let answer: GraphQlAnswer<WireData> = post(
        &reqwest::Client::new(),
        base,
        token,
        &serde_json::json!({
            "query": QUERY,
            "variables": { "owner": owner, "name": name, "number": number },
        }),
    )
    .await
    .with_context(|| format!("failed to read {issue}"))?;
    to_epic_read(issue, answer)
}

fn to_epic_read(issue: &IssueRef, answer: GraphQlAnswer<WireData>) -> Result<EpicRead> {
    let only_not_found = answer.says_only_not_found();
    let messages: Vec<String> = answer.errors.iter().map(|e| e.message.clone()).collect();
    let found = answer
        .data
        .and_then(|data| data.repository)
        .and_then(|repository| repository.issue);
    let Some(wire) = found else {
        if only_not_found {
            return Ok(EpicRead {
                lookup: EpicLookup::NoSuchIssue,
                errors_beside: vec![],
            });
        }
        bail!(
            "GitHub gave no issue for {issue} without saying there is none: {}",
            messages.join("; ")
        );
    };
    let WireSubIssues { total_count, nodes } = wire.sub_issues;
    let tickets: Vec<Ticket> = nodes
        .into_iter()
        .flatten()
        .map(to_ticket)
        .collect::<Result<_>>()?;
    ensure!(
        tickets.len() == total_count,
        "GitHub gave {} of the {total_count} tickets under {issue}: {}",
        tickets.len(),
        messages.join("; ")
    );
    Ok(EpicRead {
        lookup: EpicLookup::Found(Epic {
            issue: issue.clone(),
            title: wire.title,
            url: wire.url,
            author: author_login(wire.author),
            state: wire.state.into(),
            tickets,
        }),
        errors_beside: messages,
    })
}

fn to_ticket(wire: WireTicket) -> Result<Ticket> {
    let issue = IssueRef::GitHub {
        repo: repo_slug(&wire.repository.name_with_owner)?,
        number: wire.number,
    };
    let status = match (wire.state, wire.state_reason.as_deref()) {
        (WireIssueState::Open, _) => TicketStatus::Open {
            open_blockers: wire.dependencies.blocked_by,
        },
        (WireIssueState::Closed, Some("COMPLETED")) => TicketStatus::Landed,
        (WireIssueState::Closed, Some("NOT_PLANNED" | "DUPLICATE")) => {
            TicketStatus::ClosedWithoutLanding
        }
        (WireIssueState::Closed, reason) => {
            bail!("GitHub closed {issue} for a reason hub doesn't know: {reason:?}")
        }
    };
    Ok(Ticket {
        issue,
        title: wire.title,
        url: wire.url,
        author: author_login(wire.author),
        status,
    })
}

#[cfg(test)]
mod tests {
    use domain::goals::{IssueState, TicketProgress};
    use rstest::rstest;
    use serde_json::{json, Value};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    /// `ooloth/dotfiles#409` as GitHub answered `epic.graphql` on 2026-12-31.
    const DOTFILES_409: &str = include_str!("fixtures/dotfiles_epic_409.json");

    fn listed() -> IssueRef {
        "ooloth/dotfiles#409".parse().unwrap()
    }

    async fn read(answer: ResponseTemplate) -> (Result<EpicRead>, Value) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(answer)
            .mount(&server)
            .await;
        let read = epic_from(&server.uri(), "t", &listed()).await;
        let requests = server.received_requests().await.unwrap();
        (read, serde_json::from_slice(&requests[0].body).unwrap())
    }

    async fn read_body(body: Value) -> Result<EpicRead> {
        read(ResponseTemplate::new(200).set_body_json(body)).await.0
    }

    fn real_answer() -> Value {
        serde_json::from_str(DOTFILES_409).unwrap()
    }

    fn found(read: Result<EpicRead>) -> Epic {
        match read.unwrap().lookup {
            EpicLookup::Found(epic) => epic,
            EpicLookup::NoSuchIssue => panic!("GitHub gave the issue"),
        }
    }

    /// The real answer with its first ticket changed by `change`.
    fn with_first_ticket(change: impl FnOnce(&mut Value)) -> Value {
        let mut answer = real_answer();
        change(&mut answer["data"]["repository"]["issue"]["subIssues"]["nodes"][0]);
        answer
    }

    #[tokio::test]
    async fn an_epic_github_sent_keeps_every_ticket_in_its_order_with_what_became_of_it() {
        let epic = found(read_body(real_answer()).await);

        assert_eq!(epic.issue, listed());
        assert_eq!(epic.url, "https://github.com/ooloth/dotfiles/issues/409");
        assert_eq!(epic.author, "ooloth");
        assert_eq!(epic.state, IssueState::Open);
        assert_eq!(epic.tickets.len(), 24);
        let first: Vec<String> = epic.tickets[..3]
            .iter()
            .map(|ticket| ticket.issue.to_string())
            .collect();
        assert_eq!(
            first,
            [
                "ooloth/dotfiles#402",
                "ooloth/dotfiles#389",
                "ooloth/dotfiles#405"
            ]
        );
        let count = |progress| {
            epic.progress()
                .iter()
                .filter(|(_, each)| *each == progress)
                .count()
        };
        assert_eq!(count(TicketProgress::Landed), 9);
        assert_eq!(count(TicketProgress::ClosedWithoutLanding), 1);
        assert_eq!(epic.tickets_left(), 14);
    }

    #[tokio::test]
    async fn the_request_names_the_issue_the_list_does() {
        let (_, body) = read(ResponseTemplate::new(200).set_body_json(real_answer())).await;
        assert_eq!(
            body["variables"],
            json!({ "owner": "ooloth", "name": "dotfiles", "number": 409 })
        );
    }

    #[rstest]
    #[case::completed("COMPLETED", TicketStatus::Landed)]
    #[case::not_planned("NOT_PLANNED", TicketStatus::ClosedWithoutLanding)]
    #[case::duplicate("DUPLICATE", TicketStatus::ClosedWithoutLanding)]
    #[tokio::test]
    async fn only_a_ticket_closed_as_completed_has_landed(
        #[case] reason: &str,
        #[case] status: TicketStatus,
    ) {
        let answer = with_first_ticket(|ticket| {
            ticket["state"] = json!("CLOSED");
            ticket["stateReason"] = json!(reason);
        });
        assert_eq!(found(read_body(answer).await).tickets[0].status, status);
    }

    #[tokio::test]
    async fn an_open_ticket_keeps_its_open_blockers() {
        let answer = with_first_ticket(|ticket| {
            ticket["state"] = json!("OPEN");
            ticket["stateReason"] = json!("REOPENED");
            ticket["issueDependenciesSummary"] = json!({ "blockedBy": 2 });
        });
        assert_eq!(
            found(read_body(answer).await).tickets[0].status,
            TicketStatus::Open { open_blockers: 2 }
        );
    }

    #[tokio::test]
    async fn a_ticket_with_no_author_was_opened_by_ghost() {
        let answer = with_first_ticket(|ticket| ticket["author"] = Value::Null);
        assert_eq!(found(read_body(answer).await).tickets[0].author, "ghost");
    }

    #[rstest]
    #[case::no_issue(json!({
        "data": { "repository": { "issue": null } },
        "errors": [{ "type": "NOT_FOUND", "path": ["repository", "issue"], "message": "Could not resolve to an Issue with the number of 409." }]
    }))]
    #[case::no_repository(json!({
        "data": { "repository": null },
        "errors": [{ "type": "NOT_FOUND", "path": ["repository"], "message": "Could not resolve to a Repository." }]
    }))]
    #[tokio::test]
    async fn an_issue_github_says_it_cannot_find_does_not_exist(#[case] answer: Value) {
        assert_eq!(
            read_body(answer).await.unwrap(),
            EpicRead {
                lookup: EpicLookup::NoSuchIssue,
                errors_beside: vec![],
            }
        );
    }

    #[rstest]
    #[case::nothing_without_an_error(json!({ "data": { "repository": { "issue": null } } }), "without saying there is none")]
    #[case::a_refusal(json!({
        "data": { "repository": null },
        "errors": [{ "type": "FORBIDDEN", "message": "Resource not accessible" }]
    }), "Resource not accessible")]
    #[case::a_refusal_beside_not_found(json!({
        "data": { "repository": null },
        "errors": [{ "type": "NOT_FOUND", "message": "no" }, { "type": "FORBIDDEN", "message": "SSO" }]
    }), "SSO")]
    #[case::a_withheld_ticket(with_first_ticket(|ticket| *ticket = Value::Null), "gave 23 of the 24 tickets")]
    #[case::an_unknown_close_reason(with_first_ticket(|ticket| {
        ticket["state"] = json!("CLOSED");
        ticket["stateReason"] = json!("ABANDONED");
    }), "ABANDONED")]
    #[case::no_close_reason(with_first_ticket(|ticket| {
        ticket["state"] = json!("CLOSED");
        ticket["stateReason"] = Value::Null;
    }), "a reason hub doesn't know")]
    #[tokio::test]
    async fn an_answer_hub_cannot_read_whole_fails_saying_why(
        #[case] answer: Value,
        #[case] why: &str,
    ) {
        let error = format!("{:#}", read_body(answer).await.unwrap_err());
        assert!(error.contains(why), "{error}");
    }

    #[tokio::test]
    async fn fewer_tickets_than_github_counts_fails_the_read() {
        let mut answer = real_answer();
        answer["data"]["repository"]["issue"]["subIssues"]["totalCount"] = json!(25);
        let error = format!("{:#}", read_body(answer).await.unwrap_err());
        assert!(error.contains("gave 24 of the 25 tickets"), "{error}");
    }

    #[tokio::test]
    async fn a_server_error_fails_the_read_naming_the_goal() {
        let (read, _) = read(ResponseTemplate::new(502)).await;
        let error = format!("{:#}", read.unwrap_err());
        assert!(error.contains("ooloth/dotfiles#409"), "{error}");
        assert!(error.contains("502"), "{error}");
    }

    #[tokio::test]
    async fn an_error_beside_a_whole_epic_is_kept_with_it() {
        let mut answer = real_answer();
        answer["errors"] = json!([{ "type": "INTERNAL", "message": "something else broke" }]);
        let read = read_body(answer).await.unwrap();
        assert_eq!(read.errors_beside, ["something else broke"]);
        assert_eq!(found(Ok(read)).tickets.len(), 24);
    }
}
