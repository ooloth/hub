# Constraints

Facts about the systems hub depends on that limit which designs work. Each says how it was
established, so a reader can tell how far to trust it and when to check it again.

## GitHub

- **A review names the commit its reviewer was looking at, not the head when it was submitted.**
  So whether a review came after a push could only be decided by comparing times, never by
  comparing the review's commit with the head. Hub does not ask that question: whose move it is
  is read from a pull request's state in one refresh
  ([decision](decisions/030-whether-a-pull-request-is-my-turn-is-read-from-its-state-in-one-refresh.md)).
  Measured 2026-10-19 on the 40 most recently updated merged
  pull requests in astral-sh/ruff with more than two reviews: 198 of 547 reviews named a commit
  other than the branch head at the moment they were submitted, with the head at each moment read
  from the repository activity API. Some were submitted days after the newer push, as on
  astral-sh/ruff#26508.
- **Hub's GitHub token has only the `repo` scope, and one field that needs another scope fails the
  whole query.** On 2026-10-28 every pull request search failed because the query asked for a
  requested team's `slug`, which needs `read:org` or `read:discussion`; GitHub answered with
  `errors` and no data. A query checked through the `gh` CLI does not show this, since that token
  has broader scopes: check a new field against hub's own token, or against GitHub's documented
  scope for it, before adding it.
- **GitHub stops a GraphQL query that runs past 10 seconds, and the time grows with the pull
  requests it reads.** GitHub documents the limit and its 502 or 504 answer
  ([limits](https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api)),
  and hub's daemon log also holds empty and cut-off bodies from the same search (read 2026-11-30).
  On 2026-11-30, a search reading every field hub reads of 57 pull requests failed with 502 at
  10.9 s and took 9.1 s for 50, while reading those fields for 10 pull requests at a time through
  `nodes(ids:)` took 2.4 to 3.2 s per request, with six requests open at once
  ([#437](https://github.com/ooloth/hub/issues/437)). How hub's search is split to stay under it is
  in `clients/src/github/prs/search.rs`. Staying under the node limit does not prevent this: GitHub
  ran the failing search rather than refusing it for its node count.
- **`nodes(ids:)` accepts at most 100 IDs, and GitHub's documentation does not say so.** Asked for
  101 on 2026-11-30, GitHub answered `ARGUMENT_LIMIT`: "You may not provide more than 100 node ids;
  you provided 101."
- **GitHub's search ORs repeated `author:` qualifiers, ANDs repeated `-author:` ones, and finds a
  bot's pull requests as `app/<name>` or `<name>[bot]`, never by the bare name GraphQL reports.**
  On 2026-12-06, among rust-lang/rust's 1,499 open pull requests, `author:Kobzol` matched 20,
  `author:itsfuad` 3 and both together 23, while `-author:Kobzol` matched 1,479 and adding
  `-author:itsfuad` 1,476. On ooloth/hub, `author:app/dependabot` and `author:dependabot[bot]`
  each matched 12 of 36 pull requests, and `-author:dependabot` matched all 36, while GraphQL
  names that author `dependabot`. The author narrowing in
  `clients/src/github/prs/author_search.rs` rests on these.
- **GraphQL's search for `author:` a login GitHub knows no user by matches nothing and reports no
  error.** REST's search refuses the same query with 422, "The listed users cannot be searched
  either because the users do not exist or you do not have permission to view the users"; hub
  searches through GraphQL. GraphQL's `user(login:)` answers `null` for such a login, and for a
  bot's login too, with a `NOT_FOUND` error naming its alias beside the data, and REST's
  `GET /apps/<name>` answers 404 for an app GitHub does not have (all read 2026-12-06). A
  misspelled author in `[prs] teammates` or an `include_authors` would otherwise hide that
  author's pull requests with no sign, which is why the `github pr authors` source asks about
  each of them. Hub's `repo`-scoped token makes both lookups: on 2026-12-06 a daemon pass naming a
  teammate and `dependabot[bot]` reported no unknown author and no failed source, and one naming
  `zzqqnotauser93847` and `dependabott[bot]` reported both as unknown.
- **A negated login GitHub does not know matches nothing when it is a search's only `-author:`,
  and is ignored beside another one.** On sharkdp/fd on 2026-12-06,
  `is:open is:pr -is:draft -author:@me -review-requested:@me` matched 65 with or without
  `-author:zzqqnotauser93847`, `-author:renovate` or `-author:app/renovat`, and the same search
  without `-author:@me` and with `-author:zzqqnotauser93847` matched 0. Hub's search for other
  people's pull requests always holds `-author:@me`, so a misspelled exclusion hides nobody rather
  than everybody, and exclusions are not looked up.
- **GraphQL does not say when a commit was pushed.** `Commit.pushedDate` returns null (read
  2026-10-19 on ooloth/hub#53), and a commit's `committedDate` is set when it is made, not when it
  is pushed. The REST repository activity API,
  `GET /repos/{owner}/{repo}/activity?ref=refs/heads/{branch}`, records each push, force push and
  branch creation with its time and the commit it left, newest first. It reached back to the
  creation of ooloth/hub (2026-04-16) when read on 2026-10-19. Once a branch is deleted, its newest
  activity leaves the all-zero commit. Nothing in hub reads it.
- **The Dependabot alerts list pages only by cursor, refuses a repository whose alerts are off,
  and serves one page in about a second.** `GET /repos/{owner}/{repo}/dependabot/alerts` answers
  `400` "Pagination using the `page` parameter is not supported" to a `page` parameter, and its
  `Link` header's `rel="next"` carries an `after` cursor instead. A repository with Dependabot
  alerts turned off answers `403` "Dependabot alerts are disabled for this repository". Both were
  seen on 2026-12-15 through the `gh` CLI. On the same day a page of 100 open alerts took about a
  second, and the watched repository with the most open alerts had 531, six pages. The endpoint
  accepts a classic token with `repo` or `security_events`, as its `X-Accepted-OAuth-Scopes`
  header said. GitHub's REST reference for
  [the endpoint](https://docs.github.com/en/rest/dependabot/alerts#list-dependabot-alerts-for-a-repository)
  says a fine-grained token needs the "Dependabot alerts" repository permission (read).
- **Each Dependabot alert carries its whole advisory, so pages are large, and GitHub compresses
  them for a client that asks.** The five open alerts on ooloth/michaeluloth.com captured on
  2026-12-15 (`clients/src/github/dependabot_alerts/michaeluloth_com_alerts.json`) take 56,625
  bytes as JSON, from 3.4 KB to 36 KB each, and 17,501 bytes gzipped. On the same day
  `api.github.com` answered a request sent with `Accept-Encoding: gzip` with
  `content-encoding: gzip`.

- **Only GraphQL gives a sub-issue's place among its siblings.** GitHub's REST issue gives
  `parent_issue_url` and counts but no position, while GraphQL's `subIssues` lists them in the
  order GitHub shows; for `ooloth/hub#327` it matched the `sub_issues` endpoint (read 2026-12-20,
  issue #508).
- **A GraphQL page of 100 open issues with their relations costs 3 of the 5,000 hourly points and
  about a second.** Three reads of `ooloth/hub` on 2026-12-20 took 1.05 to 1.41 s each, `gh`
  starting up included, at 3 points each, with or without each issue's chain of parents eight
  levels deep (184,308 and 185,520 bytes). A repository's pages are read in turn, so this sets how
  many fit inside a source's time limit.
- **An issue holds at most 100 sub-issues, nested at most eight levels deep.** So one GraphQL page
  holds every ticket of an epic. GitHub documents both
  ([sub-issues](https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/adding-sub-issues),
  read 2026-12-30).
- **One epic with every sub-issue costs 1 of the 5,000 hourly points and about half a second.** Three
  reads of `ooloth/dotfiles#409` and its 24 sub-issues on 2026-12-30 took 0.42 to 0.52 s, `gh`
  starting up included.
- **GraphQL follows a repository's rename.** `repository(owner: "zeit", name: "ms")` answered as
  `vercel/ms` on 2026-12-20, so the name hub asks by and the name GitHub returns can differ.
- **The open-issue listing pages by creation time and ID, so a page boundary can't repeat an
  issue.** Its `endCursor` decodes to the last issue's `createdAt` and `databaseId` (read
  2026-12-20 on `ooloth/hub`): an issue opened mid-read sorts before the cursor and one closed
  mid-read drops out.

## terminal-notifier

Measured on 2026-10-28 with terminal-notifier 3.1.0 on macOS, by posting test cards in a throwaway
group and reading the screen by eye and the group with `terminal-notifier -list`.

- **Posting into a group whose card is showing presents the card again.** A plain post, without
  `-remove` first, made the old card disappear and the new one appear, the same as removing and
  then posting. An expanded card is the exception: it updates in place without appearing again, and
  shows the new content once collapsed. So a card can be re-presented on every refresh with one
  call.
- **A collapsed card shows 3 message rows of about 37 characters; an expanded one about 10.** Longer
  lines wrap, and the rest is cut off with an ellipsis. Anything that must be read without
  expanding the card fits in the title, the subtitle and three short rows.
- **A card's text has no formatting.** Bold digits are possible only as Unicode's mathematical bold
  characters, which come from a different typeface than the system font and are read by VoiceOver as
  math symbols.
- **`-list` run right after a post can miss the card.** Once, a `-list` immediately after a post
  printed nothing, and the same call 2 seconds later listed the card. Seen a single time, so the
  delay is not known; nothing should read `-list` right after posting to confirm the post.

## tmux

- **tmux 3.8a refuses a command longer than about 16 KB, counting every argument.** Beside a short
  shell command, a `new-window -e` value of 16,300 bytes was accepted and one of 16,350 bytes was
  refused with `command too long`. A value of 16,000 bytes beside a 2,400-byte shell command was
  refused too (measured 2026-12-21 on a tmux server of its own). Just under the limit, tmux
  refuses with `failed to send command` instead: a 16,330-byte value beside a short shell command
  was refused that way (measured 2026-12-21). So every command hub launches in tmux, its prompts
  included, has to fit under the limit. Rex's limit is in
  [decision 029](decisions/029-hub-opens-windows-in-whichever-of-tmux-or-rex-encloses-it.md).
