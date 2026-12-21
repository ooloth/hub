use std::collections::HashSet;

use workflows::status::StatusItem;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct GroupKey(String);

impl GroupKey {
    pub(crate) const fn new(s: String) -> Self {
        Self(s)
    }
}

impl std::fmt::Display for GroupKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The goal a goal's row stands for: what [`domain::goals::find`] built for its epic, whatever a
/// search hides, and the open issues that need me, pulled out of it onto rows of their own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GoalRow {
    /// The goal, with its steps left and the open issues that stay under its epic.
    pub(crate) goal: domain::goals::Goal,
    /// The open issues pulled out of this goal, in the order `find` placed them.
    pub(crate) pulled_out: Vec<domain::goals::Part>,
}

/// What a row shows about the goal its issue belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GoalMark {
    /// The row is a goal's epic, and stands for the whole goal.
    Epic(Box<GoalRow>),
    /// The row is a step [`domain::goals::find`] marked ready.
    Ready,
    /// The row needs me and was pulled out of the goal whose epic this is. `ready` says whether it
    /// is a step that can start, as [`GoalMark::Ready`] does for a row inside a goal.
    InGoal {
        goal: domain::goals::IssueRef,
        title: String,
        ready: bool,
    },
}

/// Whether a row shows under a goal's epic, at any depth. An issue pulled out of its goal does not.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Nesting {
    UnderGoal,
    NotUnderGoal,
}

/// One signal as a row shows it, with what it shows about its goal.
#[derive(Clone, Debug)]
pub(crate) struct ListRow {
    pub(crate) item: StatusItem,
    pub(crate) mark: Option<GoalMark>,
}

impl From<StatusItem> for ListRow {
    fn from(item: StatusItem) -> Self {
        Self { item, mark: None }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum FlatRow {
    Single(ListRow),
    GroupHeader {
        key: GroupKey,
        /// The header of the group this one sits in, if it is nested.
        parent_key: Option<GroupKey>,
        /// How many groups it sits in: 0 at the top of the list.
        depth: usize,
        /// Whether it is the last row in the group it sits in.
        is_last: bool,
        /// Every row nested under it, at any depth.
        count: usize,
        urgency: domain::Urgency,
        expanded: bool,
        first_item: StatusItem,
        /// The signal the header stands for, such as a goal's epic, which keys act on. A header
        /// without one stands only for its rows.
        head: Option<ListRow>,
    },
    GroupChild {
        parent_key: GroupKey,
        /// How many groups it sits in: 1 directly under a top-level header.
        depth: usize,
        item: ListRow,
        is_last: bool,
    },
}

impl FlatRow {
    /// The signal keys act on in this row: its own, or the one a header stands for.
    pub(crate) const fn signal(&self) -> Option<&ListRow> {
        match self {
            Self::Single(row) | Self::GroupChild { item: row, .. } => Some(row),
            Self::GroupHeader { head, .. } => head.as_ref(),
        }
    }
}

/// A single log line, parsed once at construction.
#[derive(Clone, Debug)]
pub(crate) enum LogLine {
    Json(serde_json::Value),
    Raw(String),
}

impl LogLine {
    pub(crate) fn parse(s: &str) -> Self {
        match serde_json::from_str(s) {
            Ok(json) => Self::Json(json),
            Err(_) => Self::Raw(s.to_string()),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) enum Category {
    Prs,
    Issues,
    Errors,
}

impl Category {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Prs => "PRs",
            Self::Issues => "Issues & security",
            Self::Errors => "Errors",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum DisplayItem {
    Single(ListRow),
    Group {
        label: GroupKey,
        /// The signal the group stands for, such as a goal's epic, shown as its header.
        head: Option<ListRow>,
        children: Vec<Self>,
    },
}

impl DisplayItem {
    /// `item` as a row of its own with no goal mark.
    pub(crate) fn single(item: StatusItem) -> Self {
        Self::Single(item.into())
    }

    /// A group with no head signal, opened and closed by `label`, holding `items` as rows of
    /// their own. Its header shows how its first row looks, not `label`.
    pub(crate) fn group(label: GroupKey, items: Vec<StatusItem>) -> Self {
        Self::Group {
            label,
            head: None,
            children: items.into_iter().map(Self::single).collect(),
        }
    }

    /// Every signal row under this item at any depth, its head excluded.
    pub(crate) fn nested_rows(&self) -> usize {
        match self {
            Self::Single(_) => 0,
            Self::Group { children, .. } => children
                .iter()
                .map(|child| match child {
                    Self::Single(_) => 1,
                    Self::Group { head, .. } => usize::from(head.is_some()) + child.nested_rows(),
                })
                .sum(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ListSnapshot {
    pub(crate) items: Vec<DisplayItem>,
    /// The selected row's index in the rows flattened from `items` and `expanded_groups`, where
    /// an expanded group's children are rows, not in `items`, where a group is one.
    pub(crate) selected: usize,
    pub(crate) filter: Filter,
    pub(crate) expanded_groups: HashSet<GroupKey>,
    pub(crate) detail_mode: crate::state::DetailMode,
}

#[derive(Clone, Debug)]
pub(crate) enum RowSeparator {
    Bullet,
    Toggle(bool),
    /// A row inside a group: indented by its depth, with `└` when it is the last in its group and
    /// `│` otherwise, and with `▸` or `▾` after it when it heads a nested group of its own.
    Tree {
        depth: usize,
        last: bool,
        toggle: Option<bool>,
    },
}

/// One part of a row, such as its title, `#42` or the review counts, which ` · ` separates from the
/// next part in the same list. It is drawn in the style its row gives it, except a piece that
/// carries a reviewer's stance, which is drawn in that stance's colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InlineSegment {
    pub(crate) pieces: Vec<InlinePiece>,
}

/// A run of text in an [`InlineSegment`], drawn in the colour of a reviewer's stance when it has
/// one, and in its segment's style otherwise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InlinePiece {
    pub(crate) text: String,
    pub(crate) stance: Option<domain::pr_reviewer::Stance>,
}

impl InlineSegment {
    /// Its text, every piece in order.
    pub(crate) fn text(&self) -> String {
        self.pieces
            .iter()
            .map(|piece| piece.text.as_str())
            .collect()
    }
}

impl From<String> for InlineSegment {
    fn from(text: String) -> Self {
        Self {
            pieces: vec![InlinePiece { text, stance: None }],
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct LineParts {
    pub(crate) separator: RowSeparator,
    pub(crate) primary: Vec<InlineSegment>,
    pub(crate) secondary: Vec<InlineSegment>,
    pub(crate) source: Option<String>,
    /// Text the `/` filter matches but the row does not show, such as the
    /// owner a repo row leaves out. Never rendered.
    pub(crate) search_only: Vec<String>,
    pub(crate) category: String,
    pub(crate) subcategory: Option<String>,
    pub(crate) age: String,
}

impl LineParts {
    pub(crate) fn flat(&self) -> String {
        joined(&self.primary) + &joined(&self.secondary)
    }

    pub(crate) fn all_text(&self) -> String {
        let primary: Vec<String> = self.primary.iter().map(InlineSegment::text).collect();
        let secondary: Vec<String> = self.secondary.iter().map(InlineSegment::text).collect();
        let mut parts: Vec<&str> = vec![&self.category];
        parts.extend(self.subcategory.as_deref());
        parts.extend(primary.iter().map(String::as_str));
        parts.extend(secondary.iter().map(String::as_str));
        if let Some(s) = &self.source {
            parts.push(s);
        }
        parts.extend(self.search_only.iter().map(String::as_str));
        parts.push(&self.age);
        parts.join(" ")
    }
}

/// `segments`' text joined by ` · `.
fn joined(segments: &[InlineSegment]) -> String {
    segments
        .iter()
        .map(InlineSegment::text)
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Which broad category the selected item belongs to — used by the input
/// layer to decide which context-specific keybindings to emit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SelectedItemKind {
    Pr,
    Issue,
    Other,
}

impl SelectedItemKind {
    pub(crate) const fn from_item(item: &StatusItem) -> Self {
        match item {
            StatusItem::Pr(_) => Self::Pr,
            StatusItem::Issue(_) => Self::Issue,
            _ => Self::Other,
        }
    }

    pub(crate) const fn from_row(row: &FlatRow) -> Self {
        match row.signal() {
            Some(row) => Self::from_item(&row.item),
            None => Self::Other,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Filter {
    pub(crate) category: Option<Category>,
    pub(crate) query: Option<String>,
}

impl Filter {
    pub(crate) const fn is_empty(&self) -> bool {
        self.category.is_none() && self.query.is_none()
    }
}

pub(crate) struct QueryTerms {
    positives: Vec<String>,
    negatives: Vec<String>,
}

impl QueryTerms {
    pub(crate) fn parse(q: &str) -> Self {
        let mut positives = Vec::new();
        let mut negatives = Vec::new();
        for token in q.split_whitespace() {
            match token.strip_prefix('-') {
                Some(neg) if !neg.is_empty() => negatives.push(neg.to_lowercase()),
                Some(_) => {} // bare '-', ignored
                None => positives.push(token.to_lowercase()),
            }
        }
        Self {
            positives,
            negatives,
        }
    }

    pub(crate) fn matches(&self, lowercased_text: &str) -> bool {
        self.positives
            .iter()
            .all(|p| lowercased_text.contains(p.as_str()))
            && self
                .negatives
                .iter()
                .all(|n| !lowercased_text.contains(n.as_str()))
    }
}
