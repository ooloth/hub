//! Who is asked to review a pull request, the newest request for my review by name, who spoke
//! last in its open threads, what each reviewer concluded, and who left comment reviews, read from
//! the response that reads a pull request's fields into [`PrActivity`].
use chrono::{DateTime, Utc};
use domain::pr_activity::{
    LatestVerdict, OpenThread, Opinion, Participant, PrActivity, Requested, ReviewBody,
};
use domain::{ReviewRequest, ReviewRequestId};
use serde::Deserialize;

/// The fields every read of a pull request's fields asks for so that whose move it is, and who
/// reviewed it, can be read. `latestReviews` gives each reviewer's newest review that is not
/// pending (GitHub's schema description, read 2026-12-15), which names everyone who left only
/// comment reviews however many reviews the pull request has; no turn rule reads it.
///
/// `reviewRequestEvents` gives the newest requests for a review, oldest first, each with its own
/// id and the time GitHub recorded it, so a request made again is told apart from the one before
/// it (decision 037) and waiting requests are taken oldest first.
///
/// GitHub prices a query by its `first` and `last` arguments before it runs, so the data a pull
/// request holds does not change the price. A read of 10 pull requests' fields (`fields_query` in
/// `fetch.rs`, these fields and the author's `authorAssociation` included) costs 6 points of the
/// hourly rate limit and asks for 11,520 of the 500,000 nodes a query may ask for, read with
/// `rateLimit(dryRun: true)` on 2026-12-16 for 10 ooloth/hub pull requests. The request's
/// `createdAt` and the author's `authorAssociation` and `__typename` are scalars and left both
/// figures as they were. Without `reviewRequestEvents` the same read cost 6 points and 11,320
/// nodes (read 2026-12-15). Reading each thread's first comment as well, to see who opened it,
/// raised the same read without `latestReviews` from 6 to 11 points (read 2026-11-30), so it is
/// not read.
pub(super) const ACTIVITY_FIELDS: &str = "
            latestOpinionatedReviews(first: 100) { nodes { state author { __typename login } submittedAt } }
            reviewRequests(first: 20) { totalCount nodes { requestedReviewer { __typename
                ... on User { login } ... on Bot { login } ... on Mannequin { login } } } }
            reviewThreads(last: 50) { nodes { isResolved path line diffSide
                comments(last: 10) { nodes { author { __typename login } createdAt body } }
            } }
            recentReviews: reviews(last: 100) { nodes { state author { __typename login } submittedAt body } }
            latestReviews(first: 100) { nodes { state author { __typename login } submittedAt } }
            recentComments: comments(last: 100) { nodes { author { login } createdAt } }
            reviewRequestEvents: timelineItems(last: 20, itemTypes: [REVIEW_REQUESTED_EVENT]) { nodes {
                ... on ReviewRequestedEvent { id createdAt requestedReviewer { __typename ... on User { login } } } } }";

/// The activity fields of one pull request in a read of its fields. Every read asks for all of
/// them, so a response without one fails to parse rather than reading as no activity.
#[derive(Deserialize)]
pub(super) struct ActivityNodes {
    #[serde(rename = "latestOpinionatedReviews")]
    latest_opinionated_reviews: Connection<VerdictNode>,
    #[serde(rename = "reviewRequests")]
    review_requests: RequestConnection,
    #[serde(rename = "reviewThreads")]
    pub(super) review_threads: Connection<ThreadNode>,
    #[serde(rename = "recentReviews")]
    recent_reviews: Connection<ReviewNode>,
    #[serde(rename = "latestReviews")]
    latest_reviews: Connection<LatestReviewNode>,
    #[serde(rename = "recentComments")]
    recent_comments: Connection<TopLevelCommentNode>,
    #[serde(rename = "reviewRequestEvents")]
    review_request_events: Connection<RequestEventNode>,
}

/// One request for a review, as the pull request's timeline records it, oldest first.
#[derive(Deserialize)]
struct RequestEventNode {
    id: String,
    /// When GitHub recorded the request. Required, so an answer without it fails to parse rather
    /// than reading as a request with no time.
    #[serde(rename = "createdAt")]
    created_at: String,
    /// `None` when the requested reviewer cannot be seen with this token.
    #[serde(rename = "requestedReviewer")]
    requested_reviewer: Option<RequestedReviewer>,
}

impl ActivityNodes {
    /// Whether GitHub holds more review requests than were read, so a request to me by name may
    /// be among the ones left out.
    pub(super) const fn requests_cut_short(&self) -> bool {
        self.review_requests.total_count > self.review_requests.nodes.len()
    }
}

/// The review requests read, and how many GitHub holds, which can be more than were read.
#[derive(Deserialize)]
struct RequestConnection {
    #[serde(rename = "totalCount")]
    total_count: usize,
    nodes: Vec<RequestNode>,
}

#[derive(Deserialize)]
pub(super) struct Connection<T> {
    pub(super) nodes: Vec<T>,
}

impl<T> Default for Connection<T> {
    fn default() -> Self {
        Self { nodes: Vec::new() }
    }
}

/// Who did something. Where GitHub returns `null` instead, for a deleted account, the field is an
/// `Option<Actor>`.
#[derive(Deserialize)]
pub(super) struct Actor {
    #[serde(rename = "__typename")]
    typename: String,
    pub(super) login: String,
}

#[derive(Deserialize)]
struct VerdictNode {
    state: String,
    author: Option<Actor>,
    #[serde(rename = "submittedAt")]
    submitted_at: Option<String>,
}

#[derive(Deserialize)]
struct RequestNode {
    /// `None` when the requested reviewer cannot be seen with this token.
    #[serde(rename = "requestedReviewer")]
    requested_reviewer: Option<RequestedReviewer>,
}

/// A team is read by its kind alone: its name needs the `read:org` scope, and hub's token has only
/// `repo`, so asking for it makes GitHub refuse the whole query (seen 2026-10-28).
#[derive(Deserialize)]
struct RequestedReviewer {
    #[serde(rename = "__typename")]
    typename: String,
    login: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct ThreadNode {
    #[serde(rename = "isResolved")]
    pub(super) is_resolved: bool,
    pub(super) path: String,
    pub(super) line: Option<u32>,
    #[serde(rename = "diffSide")]
    pub(super) diff_side: String,
    pub(super) comments: Connection<ThreadCommentNode>,
}

#[derive(Deserialize)]
pub(super) struct ThreadCommentNode {
    pub(super) author: Option<Actor>,
    #[serde(rename = "createdAt")]
    pub(super) created_at: String,
    pub(super) body: String,
}

#[derive(Deserialize)]
struct ReviewNode {
    state: String,
    author: Option<Actor>,
    /// `None` for a `PENDING` review, which has not been submitted.
    #[serde(rename = "submittedAt")]
    submitted_at: Option<String>,
    body: String,
}

/// A reviewer's newest review, whatever its state.
#[derive(Deserialize)]
struct LatestReviewNode {
    state: String,
    author: Option<Actor>,
    /// `None` for a `PENDING` review, which has not been submitted.
    #[serde(rename = "submittedAt")]
    submitted_at: Option<String>,
}

#[derive(Deserialize)]
struct TopLevelCommentNode {
    author: Option<CommentAuthor>,
    #[serde(rename = "createdAt")]
    created_at: String,
}

#[derive(Deserialize)]
struct CommentAuthor {
    login: String,
}

/// What `nodes` say about who reviewed a pull request `author` opened, and whose move it is, as
/// `me` sees it.
///
/// Anything GitHub sends that names nobody, such as a comment from a deleted account, a review
/// that was never submitted or a time that does not parse, says nothing about whose move it is,
/// so it is left out.
pub(super) fn activity(nodes: &ActivityNodes, me: &str, author: &str) -> PrActivity {
    let my_reviews = nodes
        .recent_reviews
        .nodes
        .iter()
        .filter(|review| review.author.as_ref().is_some_and(|a| is_me(&a.login, me)))
        .filter_map(|review| time(review.submitted_at.as_deref()?));
    let my_comments = nodes
        .recent_comments
        .nodes
        .iter()
        .filter(|comment| comment.author.as_ref().is_some_and(|a| is_me(&a.login, me)))
        .filter_map(|comment| time(&comment.created_at));
    PrActivity {
        my_request: latest_request_naming(&nodes.review_request_events.nodes, me),
        requests: nodes
            .review_requests
            .nodes
            .iter()
            .map(|request| requested(request.requested_reviewer.as_ref(), me))
            .collect(),
        open_threads: nodes
            .review_threads
            .nodes
            .iter()
            .filter(|thread| !thread.is_resolved)
            .filter_map(|thread| open_thread(thread, me))
            .collect(),
        verdicts: newest_per_reviewer(
            nodes
                .latest_opinionated_reviews
                .nodes
                .iter()
                .filter_map(|verdict| latest_verdict(verdict, me)),
        ),
        commenters: commenters(&nodes.latest_reviews.nodes, me, author),
        bodies: nodes
            .recent_reviews
            .nodes
            .iter()
            .filter_map(|review| review_body(review, me))
            .collect(),
        my_latest: my_reviews.chain(my_comments).max(),
    }
}

/// Everyone but `author` whose newest review in `latest` is a submitted comment review, oldest
/// first. Someone whose newest review is a verdict is read from their verdict instead.
///
/// GitHub records each single comment, a reply in a thread included, as a comment review, so the
/// author's replies in their own threads would otherwise make them a reviewer of their own pull
/// request. `latest` holds one review per reviewer, so the check for a repeat only matters if
/// GitHub ever lists someone twice.
fn commenters(latest: &[LatestReviewNode], me: &str, author: &str) -> Vec<Participant> {
    let mut submitted: Vec<(DateTime<Utc>, Participant)> = latest
        .iter()
        .filter(|review| review.state == "COMMENTED")
        .filter_map(|review| {
            let actor = review.author.as_ref()?;
            let at = time(review.submitted_at.as_deref()?)?;
            (!actor.login.eq_ignore_ascii_case(author)).then(|| (at, participant(actor, me)))
        })
        .collect();
    submitted.sort_by_key(|(at, _)| *at);
    let mut commenters: Vec<Participant> = Vec::new();
    for (_, commenter) in submitted {
        if !commenters.contains(&commenter) {
            commenters.push(commenter);
        }
    }
    commenters
}

/// Whether `login` is `me`. GitHub logins ignore case, so `Ooloth` in `hub.toml` is the account
/// GitHub spells `ooloth`.
const fn is_me(login: &str, me: &str) -> bool {
    login.eq_ignore_ascii_case(me)
}

fn participant(actor: &Actor, me: &str) -> Participant {
    if is_me(&actor.login, me) {
        Participant::Me
    } else if actor.typename == "Bot" {
        Participant::Bot(actor.login.clone())
    } else {
        Participant::Person(actor.login.clone())
    }
}

/// The newest request in `events` that asked for `me` by name, with when GitHub recorded it.
///
/// A request through a team names no person, so it never counts. An id GitHub returned empty, or
/// a time that does not parse, is no request.
fn latest_request_naming(events: &[RequestEventNode], me: &str) -> Option<ReviewRequest> {
    let event = events.iter().rev().find(|event| {
        matches!(
            requested(event.requested_reviewer.as_ref(), me),
            Requested::Me
        )
    })?;
    Some(ReviewRequest {
        id: ReviewRequestId::parse(&event.id)?,
        requested_at: time(&event.created_at)?,
    })
}

/// Who a review is requested from. A reviewer this token cannot see, which GitHub returns as
/// `null` for a team on a public repository, is still someone else being asked, so it counts.
fn requested(reviewer: Option<&RequestedReviewer>, me: &str) -> Requested {
    let Some(reviewer) = reviewer else {
        return Requested::Team("an unseen reviewer".to_string());
    };
    match (reviewer.typename.as_str(), &reviewer.login) {
        ("User", Some(login)) if is_me(login, me) => Requested::Me,
        ("User" | "Mannequin", Some(login)) => Requested::Person(login.clone()),
        ("Bot", Some(login)) => Requested::Bot(login.clone()),
        (typename, _) => Requested::Team(typename.to_string()),
    }
}

fn open_thread(thread: &ThreadNode, me: &str) -> Option<OpenThread> {
    let comments: Vec<(Participant, DateTime<Utc>)> = thread
        .comments
        .nodes
        .iter()
        .filter_map(|comment| {
            Some((
                participant(comment.author.as_ref()?, me),
                time(&comment.created_at)?,
            ))
        })
        .collect();
    OpenThread::from_comments(&comments)
}

/// One verdict per reviewer, their newest. `latestOpinionatedReviews` already gives one each, so
/// this only matters if GitHub ever repeats a reviewer.
fn newest_per_reviewer(verdicts: impl Iterator<Item = LatestVerdict>) -> Vec<LatestVerdict> {
    let mut newest: Vec<LatestVerdict> = Vec::new();
    for verdict in verdicts {
        match newest.iter_mut().find(|kept| kept.by == verdict.by) {
            Some(kept) if verdict.at > kept.at => *kept = verdict,
            Some(_) => {}
            None => newest.push(verdict),
        }
    }
    newest
}

fn latest_verdict(node: &VerdictNode, me: &str) -> Option<LatestVerdict> {
    let opinion = match node.state.as_str() {
        "APPROVED" => Opinion::Approved,
        "CHANGES_REQUESTED" => Opinion::ChangesRequested,
        _ => return None,
    };
    Some(LatestVerdict {
        by: participant(node.author.as_ref()?, me),
        opinion,
        at: time(node.submitted_at.as_deref()?)?,
    })
}

/// A person's submitted review with something in its body, whatever its verdict. A bot's body is
/// left out: a reviewer bot writes an overview on every review, and its points arrive as threads.
fn review_body(node: &ReviewNode, me: &str) -> Option<ReviewBody> {
    let author = node.author.as_ref()?;
    let counts = matches!(
        node.state.as_str(),
        "APPROVED" | "CHANGES_REQUESTED" | "COMMENTED"
    ) && !node.body.trim().is_empty();
    match participant(author, me) {
        Participant::Person(login) if counts => Some(ReviewBody {
            by: login,
            at: time(node.submitted_at.as_deref()?)?,
        }),
        Participant::Person(_) | Participant::Me | Participant::Bot(_) => None,
    }
}

fn time(rfc3339: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(rfc3339)
        .ok()
        .map(|t| t.to_utc())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(rfc3339: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(rfc3339).unwrap().to_utc()
    }

    /// `json`, with every activity field it leaves out read as empty.
    fn nodes(json: serde_json::Value) -> ActivityNodes {
        let mut full = serde_json::json!({
            "latestOpinionatedReviews": { "nodes": [] },
            "reviewRequests": { "totalCount": 0, "nodes": [] },
            "reviewThreads": { "nodes": [] },
            "recentReviews": { "nodes": [] },
            "latestReviews": { "nodes": [] },
            "recentComments": { "nodes": [] },
            "reviewRequestEvents": { "nodes": [] }
        });
        let serde_json::Value::Object(fields) = json else {
            panic!("activity JSON must be an object: {json}");
        };
        for (field, value) in fields {
            full[field.as_str()] = value;
        }
        serde_json::from_value(full).unwrap()
    }

    /// The activity in `json` on a pull request I opened, so my own comment reviews are not
    /// commenters.
    fn read(json: serde_json::Value) -> PrActivity {
        activity(&nodes(json), "ooloth", "ooloth")
    }

    /// The review fields GitHub sent for cli/cli#15159, opened by `babakks`, read on 2026-12-11
    /// and `latestReviews` on 2026-12-15. `BagToad` approved, then left a single inline comment,
    /// which GitHub records as a comment review. Copilot left a comment review, and `babakks`
    /// replied twice in `BagToad`'s thread. `latestReviews` gives each reviewer's newest review and
    /// leaves `babakks` out.
    fn cli_15159() -> serde_json::Value {
        serde_json::json!({
            "latestOpinionatedReviews": { "nodes": [
                { "state": "APPROVED", "author": { "__typename": "User", "login": "BagToad" }, "submittedAt": "2026-11-25T16:29:03Z" }
            ] },
            "recentReviews": { "nodes": [
                { "state": "APPROVED", "author": { "__typename": "User", "login": "BagToad" }, "submittedAt": "2026-11-25T16:29:03Z", "body": "" },
                { "state": "COMMENTED", "author": { "__typename": "Bot", "login": "copilot-pull-request-reviewer" }, "submittedAt": "2026-11-25T16:42:02Z",
                  "body": "Copilot was unable to review this pull request due to rate limiting. Please try again later. See [Usage limits for GitHub Copilot](https://docs.github.com/en/copilot/concepts/rate-limits) for details." },
                { "state": "COMMENTED", "author": { "__typename": "User", "login": "BagToad" }, "submittedAt": "2026-11-25T17:28:19Z", "body": "" },
                { "state": "COMMENTED", "author": { "__typename": "User", "login": "babakks" }, "submittedAt": "2026-11-25T17:33:05Z", "body": "" },
                { "state": "COMMENTED", "author": { "__typename": "User", "login": "babakks" }, "submittedAt": "2026-11-25T17:35:25Z", "body": "" }
            ] },
            "latestReviews": { "nodes": [
                { "author": { "__typename": "User", "login": "BagToad" }, "state": "COMMENTED", "submittedAt": "2026-11-25T17:28:19Z" },
                { "author": { "__typename": "Bot", "login": "copilot-pull-request-reviewer" }, "state": "COMMENTED", "submittedAt": "2026-11-25T16:42:02Z" }
            ] }
        })
    }

    #[test]
    fn everyone_but_the_author_whose_newest_review_is_a_comment_review_is_a_commenter() {
        let activity = activity(&nodes(cli_15159()), "ooloth", "babakks");

        assert_eq!(
            activity.commenters,
            vec![copilot(), Participant::Person("BagToad".to_string())]
        );
    }

    #[rstest::rstest]
    #[case::pending(serde_json::json!(
        { "state": "PENDING", "author": { "__typename": "User", "login": "ada" }, "submittedAt": null, "body": "" }))]
    #[case::dismissed(serde_json::json!(
        { "state": "DISMISSED", "author": { "__typename": "User", "login": "ada" }, "submittedAt": "2026-05-16T01:00:00Z", "body": "" }))]
    #[case::approved(serde_json::json!(
        { "state": "APPROVED", "author": { "__typename": "User", "login": "ada" }, "submittedAt": "2026-05-16T01:00:00Z", "body": "" }))]
    #[case::from_a_deleted_account(serde_json::json!(
        { "state": "COMMENTED", "author": null, "submittedAt": "2026-05-16T01:00:00Z", "body": "" }))]
    fn only_a_submitted_comment_review_makes_someone_a_commenter(
        #[case] review: serde_json::Value,
    ) {
        let activity = read(serde_json::json!({ "latestReviews": { "nodes": [review] } }));

        assert_eq!(activity.commenters, Vec::<Participant>::new());
    }

    /// Every reply in a thread is a review, so on a long pull request someone's only comment
    /// review can be older than the newest 100. Each reviewer's newest review still names them.
    #[test]
    fn a_commenter_older_than_the_newest_reviews_is_still_read() {
        let activity = read(serde_json::json!({
            "recentReviews": { "nodes": [] },
            "latestReviews": { "nodes": [
                { "state": "COMMENTED", "author": { "__typename": "User", "login": "ada" }, "submittedAt": "2026-05-16T01:00:00Z" }
            ] }
        }));

        assert_eq!(
            activity.commenters,
            vec![Participant::Person("ada".to_string())]
        );
    }

    /// GitHub has not been seen to list the author in `latestReviews`, and does not document
    /// that it never will, so the author is left out here too.
    #[test]
    fn the_author_is_never_a_commenter_on_their_own_pull_request() {
        let activity = activity(
            &nodes(serde_json::json!({ "latestReviews": { "nodes": [
                { "state": "COMMENTED", "author": { "__typename": "User", "login": "Alice" }, "submittedAt": "2026-05-16T01:00:00Z" }
            ] } })),
            "ooloth",
            "alice",
        );

        assert_eq!(activity.commenters, Vec::<Participant>::new());
    }

    #[test]
    fn my_comment_review_on_someone_elses_pull_request_makes_me_a_commenter() {
        let activity = activity(
            &nodes(serde_json::json!({ "latestReviews": { "nodes": [
                { "state": "COMMENTED", "author": { "__typename": "User", "login": "ooloth" }, "submittedAt": "2026-11-21T21:06:41Z" }
            ] } })),
            "ooloth",
            "alice",
        );

        assert_eq!(activity.commenters, vec![Participant::Me]);
    }

    /// Shaped like an agent pull request on ooloth/hub: Copilot reviewed it with two inline
    /// comments, and I replied in one thread.
    fn copilot_threads() -> serde_json::Value {
        serde_json::json!({
            "reviewThreads": { "nodes": [
                { "isResolved": false, "path": "a.rs", "line": 1, "diffSide": "RIGHT", "comments": { "nodes": [
                    { "author": { "__typename": "Bot", "login": "copilot-pull-request-reviewer" }, "createdAt": "2026-05-16T20:33:50Z", "body": "Consider this" },
                    { "author": { "__typename": "User", "login": "ooloth" }, "createdAt": "2026-05-16T22:34:13Z", "body": "Done" }
                ] } },
                { "isResolved": false, "path": "b.rs", "line": 2, "diffSide": "RIGHT", "comments": { "nodes": [
                    { "author": { "__typename": "Bot", "login": "copilot-pull-request-reviewer" }, "createdAt": "2026-05-16T20:33:51Z", "body": "And this" }
                ] } },
                { "isResolved": true, "path": "c.rs", "line": 3, "diffSide": "RIGHT", "comments": { "nodes": [
                    { "author": { "__typename": "User", "login": "ada" }, "createdAt": "2026-05-16T20:33:52Z", "body": "Resolved" }
                ] } }
            ] },
            "recentReviews": { "nodes": [
                { "state": "COMMENTED", "author": { "__typename": "Bot", "login": "copilot-pull-request-reviewer" },
                  "submittedAt": "2026-05-16T20:33:50Z", "body": "## Pull request overview" },
                { "state": "COMMENTED", "author": { "__typename": "User", "login": "ooloth" },
                  "submittedAt": "2026-05-16T22:34:13Z", "body": "" }
            ] },
            "latestReviews": { "nodes": [
                { "state": "COMMENTED", "author": { "__typename": "Bot", "login": "copilot-pull-request-reviewer" },
                  "submittedAt": "2026-05-16T20:33:50Z" },
                { "state": "COMMENTED", "author": { "__typename": "User", "login": "ooloth" },
                  "submittedAt": "2026-05-16T22:34:13Z" }
            ] }
        })
    }

    fn copilot() -> Participant {
        Participant::Bot("copilot-pull-request-reviewer".to_string())
    }

    #[test]
    fn only_unresolved_threads_are_read_each_from_its_newest_comment() {
        let activity = read(copilot_threads());

        let lasts: Vec<_> = activity.open_threads.iter().map(OpenThread::last).collect();
        assert_eq!(lasts, vec![&Participant::Me, &copilot()]);
    }

    #[test]
    fn a_bots_review_body_is_not_feedback_and_my_reply_is_my_latest_activity() {
        let activity = read(copilot_threads());

        assert_eq!(activity.bodies, vec![]);
        assert_eq!(activity.my_latest, Some(at("2026-05-16T22:34:13Z")));
    }

    #[test]
    fn a_persons_review_body_counts_whatever_its_verdict() {
        let activity = read(serde_json::json!({
            "recentReviews": { "nodes": [
                { "state": "APPROVED", "author": { "__typename": "User", "login": "ada" },
                  "submittedAt": "2026-05-16T01:00:00Z", "body": "LGTM, one nit" },
                { "state": "COMMENTED", "author": { "__typename": "User", "login": "grace" },
                  "submittedAt": "2026-05-16T02:00:00Z", "body": "  " },
                { "state": "DISMISSED", "author": { "__typename": "User", "login": "alan" },
                  "submittedAt": "2026-05-16T03:00:00Z", "body": "Withdrawn" }
            ] }
        }));

        assert_eq!(
            activity.bodies,
            vec![ReviewBody {
                by: "ada".to_string(),
                at: at("2026-05-16T01:00:00Z"),
            }]
        );
    }

    #[test]
    fn my_latest_activity_is_my_newest_review_or_top_level_comment() {
        let activity = read(serde_json::json!({
            "recentReviews": { "nodes": [
                { "state": "COMMENTED", "author": { "__typename": "User", "login": "ooloth" },
                  "submittedAt": "2026-05-16T01:00:00Z", "body": "" }
            ] },
            "recentComments": { "nodes": [
                { "author": { "login": "ada" }, "createdAt": "2026-05-16T03:00:00Z" },
                { "author": { "login": "ooloth" }, "createdAt": "2026-05-16T02:00:00Z" },
                { "author": null, "createdAt": "2026-05-16T04:00:00Z" }
            ] }
        }));

        assert_eq!(activity.my_latest, Some(at("2026-05-16T02:00:00Z")));
    }

    #[test]
    fn each_reviewers_latest_verdict_is_read_with_who_gave_it() {
        let activity = read(serde_json::json!({
            "latestOpinionatedReviews": { "nodes": [
                { "state": "APPROVED", "author": { "__typename": "User", "login": "ada" }, "submittedAt": "2026-05-16T01:00:00Z" },
                { "state": "CHANGES_REQUESTED", "author": { "__typename": "Bot", "login": "reviewer-bot" }, "submittedAt": "2026-05-16T02:00:00Z" },
                { "state": "APPROVED", "author": null, "submittedAt": "2026-05-16T03:00:00Z" },
                { "state": "COMMENTED", "author": { "__typename": "User", "login": "grace" }, "submittedAt": "2026-05-16T04:00:00Z" }
            ] }
        }));

        assert_eq!(
            activity.verdicts,
            vec![
                LatestVerdict {
                    by: Participant::Person("ada".to_string()),
                    opinion: Opinion::Approved,
                    at: at("2026-05-16T01:00:00Z"),
                },
                LatestVerdict {
                    by: Participant::Bot("reviewer-bot".to_string()),
                    opinion: Opinion::ChangesRequested,
                    at: at("2026-05-16T02:00:00Z"),
                },
            ]
        );
    }

    /// GitHub stores each reply in a review thread as a review of its own, so a long discussion
    /// pushed later approvals out of the oldest 50 reviews (#379). Verdicts come from each
    /// reviewer's latest one instead, however many replies there are.
    #[test]
    fn verdicts_are_counted_however_many_thread_replies_there_are() {
        let replies: Vec<_> = (0..60)
            .map(|n| serde_json::json!({ "state": "COMMENTED", "author": { "__typename": "User", "login": "ada" },
                "submittedAt": format!("2026-05-16T01:{n:02}:00Z"), "body": "" }))
            .collect();
        let activity = read(serde_json::json!({
            "recentReviews": { "nodes": replies },
            "latestOpinionatedReviews": { "nodes": [
                { "state": "APPROVED", "author": { "__typename": "User", "login": "ada" }, "submittedAt": "2026-05-16T02:00:00Z" }
            ] }
        }));

        assert_eq!(activity.count(Opinion::Approved), 1);
    }

    /// A team's name needs the `read:org` scope, which hub's token does not have, so a team is
    /// read by its kind alone.
    #[test]
    fn the_query_never_asks_for_a_teams_name() {
        assert!(!ACTIVITY_FIELDS.contains("slug"), "{ACTIVITY_FIELDS}");
    }

    #[test]
    fn requests_are_read_as_me_people_bots_or_teams() {
        let activity = read(serde_json::json!({
            "reviewRequests": { "totalCount": 6, "nodes": [
                { "requestedReviewer": { "__typename": "User", "login": "ada" } },
                { "requestedReviewer": { "__typename": "User", "login": "ooloth" } },
                { "requestedReviewer": { "__typename": "Bot", "login": "Copilot" } },
                { "requestedReviewer": { "__typename": "Team" } },
                { "requestedReviewer": { "__typename": "EnterpriseTeam" } },
                { "requestedReviewer": null }
            ] }
        }));

        assert_eq!(
            activity.requests,
            vec![
                Requested::Person("ada".to_string()),
                Requested::Me,
                Requested::Bot("Copilot".to_string()),
                Requested::Team("Team".to_string()),
                Requested::Team("EnterpriseTeam".to_string()),
                Requested::Team("an unseen reviewer".to_string()),
            ]
        );
    }

    /// GitHub logins ignore case, so `Ooloth` in `hub.toml` is the account GitHub spells `ooloth`.
    #[test]
    fn my_login_in_another_case_is_still_me() {
        let activity = activity(
            &nodes(serde_json::json!({
                "reviewRequests": { "totalCount": 1, "nodes": [
                    { "requestedReviewer": { "__typename": "User", "login": "OOLOTH" } }
                ] },
                "recentReviews": { "nodes": [
                    { "state": "COMMENTED", "author": { "__typename": "User", "login": "ooloth" },
                      "submittedAt": "2026-05-16T01:00:00Z", "body": "" }
                ] },
                "latestReviews": { "nodes": [
                    { "state": "COMMENTED", "author": { "__typename": "User", "login": "ooloth" },
                      "submittedAt": "2026-05-16T01:00:00Z" }
                ] }
            })),
            "Ooloth",
            "alice",
        );

        assert_eq!(activity.requests, vec![Requested::Me]);
        assert_eq!(activity.commenters, vec![Participant::Me]);
        assert_eq!(activity.my_latest, Some(at("2026-05-16T01:00:00Z")));
    }

    #[test]
    fn a_thread_whose_comments_all_came_from_deleted_accounts_is_left_out() {
        let activity = read(serde_json::json!({
            "reviewThreads": { "nodes": [
                { "isResolved": false, "path": "a.rs", "line": 1, "diffSide": "RIGHT", "comments": { "nodes": [
                    { "author": null, "createdAt": "2026-05-16T01:00:00Z", "body": "Gone" }
                ] } }
            ] }
        }));

        assert_eq!(activity.open_threads, vec![]);
    }

    /// Unresolved threads are usually the newest, so a pull request with more threads than one
    /// query reads keeps the ones that can still wait on me.
    #[test]
    fn the_query_reads_the_newest_threads() {
        assert!(
            ACTIVITY_FIELDS.contains("reviewThreads(last: 50)"),
            "{ACTIVITY_FIELDS}"
        );
    }

    #[test]
    fn a_reviewer_listed_twice_keeps_only_their_newest_verdict() {
        let activity = read(serde_json::json!({
            "latestOpinionatedReviews": { "nodes": [
                { "state": "CHANGES_REQUESTED", "author": { "__typename": "User", "login": "ada" }, "submittedAt": "2026-05-16T01:00:00Z" },
                { "state": "APPROVED", "author": { "__typename": "User", "login": "ada" }, "submittedAt": "2026-05-16T02:00:00Z" }
            ] }
        }));

        assert_eq!(
            activity.verdicts,
            vec![LatestVerdict {
                by: Participant::Person("ada".to_string()),
                opinion: Opinion::Approved,
                at: at("2026-05-16T02:00:00Z"),
            }]
        );
    }

    /// Review request events in the shape GitHub's `timelineItems` returned for a pull request on
    /// 2026-12-15, oldest first, with the ids shortened and the logins replaced: I was asked, then
    /// ada, then a team, then I was asked again.
    fn request_events() -> serde_json::Value {
        serde_json::json!({ "reviewRequestEvents": { "nodes": [
            { "id": "RRE_first", "createdAt": "2026-12-15T01:00:00Z", "requestedReviewer": { "__typename": "User", "login": "ooloth" } },
            { "id": "RRE_ada", "createdAt": "2026-12-15T02:00:00Z", "requestedReviewer": { "__typename": "User", "login": "ada" } },
            { "id": "RRE_team", "createdAt": "2026-12-15T03:00:00Z", "requestedReviewer": { "__typename": "Team" } },
            { "id": "RRE_again", "createdAt": "2026-12-15T04:00:00Z", "requestedReviewer": { "__typename": "User", "login": "ooloth" } }
        ] } })
    }

    #[test]
    fn the_newest_request_for_me_by_name_is_the_one_read() {
        let request = read(request_events()).my_request;
        assert_eq!(
            request.as_ref().map(|request| request.id.as_str()),
            Some("RRE_again")
        );
    }

    /// `timelineItems` exactly as GitHub answered it for ooloth/dotfiles#383 on 2026-12-16, a
    /// request for my review by name.
    const CAPTURED_REQUEST: &str = r#"{"reviewRequestEvents":{"nodes":[{"id":"RRE_lADOEPXvoM8AAAABn7bhRs8AAAAJHojxew","createdAt":"2026-12-13T02:27:46Z","requestedReviewer":{"__typename":"User","login":"ooloth"}}]}}"#;

    #[test]
    fn the_time_of_the_newest_request_naming_me_is_read_from_its_event() {
        let request = read(serde_json::from_str(CAPTURED_REQUEST).unwrap()).my_request;
        assert_eq!(
            request,
            Some(ReviewRequest {
                id: ReviewRequestId::parse("RRE_lADOEPXvoM8AAAABn7bhRs8AAAAJHojxew").unwrap(),
                requested_at: at("2026-12-13T02:27:46Z"),
            })
        );
    }

    #[test]
    fn a_request_event_without_its_time_fails_the_read() {
        let nodes = serde_json::json!({
            "latestOpinionatedReviews": { "nodes": [] },
            "reviewRequests": { "totalCount": 0, "nodes": [] },
            "reviewThreads": { "nodes": [] },
            "recentReviews": { "nodes": [] },
            "latestReviews": { "nodes": [] },
            "recentComments": { "nodes": [] },
            "reviewRequestEvents": { "nodes": [
                { "id": "RRE_x", "requestedReviewer": { "__typename": "User", "login": "ooloth" } }
            ] }
        });
        assert!(serde_json::from_value::<ActivityNodes>(nodes).is_err());
    }

    #[test]
    fn requests_for_other_people_and_teams_are_no_request_for_me() {
        let activity = read(serde_json::json!({ "reviewRequestEvents": { "nodes": [
            { "id": "RRE_ada", "createdAt": "2026-12-15T01:00:00Z", "requestedReviewer": { "__typename": "User", "login": "ada" } },
            { "id": "RRE_team", "createdAt": "2026-12-15T01:00:00Z", "requestedReviewer": { "__typename": "Team" } },
            { "id": "RRE_unseen", "createdAt": "2026-12-15T01:00:00Z", "requestedReviewer": null }
        ] } }));
        assert_eq!(activity.my_request, None);
    }

    #[test]
    fn my_login_is_matched_without_regard_to_case() {
        let activity = read(serde_json::json!({ "reviewRequestEvents": { "nodes": [
            { "id": "RRE_upper", "createdAt": "2026-12-15T01:00:00Z", "requestedReviewer": { "__typename": "User", "login": "OOLOTH" } }
        ] } }));
        assert_eq!(
            activity
                .my_request
                .as_ref()
                .map(|request| request.id.as_str()),
            Some("RRE_upper")
        );
    }
}
