use domain::agent_ready_labels;
use workflows::status::StatusItem;

use crate::display::{
    build_unified, flatten, item_url, Filter, FlatRow, GoalMark, ListRow, ListSnapshot,
};
use crate::state::{
    Action, App, DetailMode, Effect, Launch, PrOwnership, PrReviewTarget, Screen, SubmenuState,
};

impl App {
    pub(super) fn rebuild_unified(&mut self, new_filter: Filter) {
        let items = build_unified(self.data.raw_items.clone(), &new_filter, |pr| {
            crate::display::review_text(
                pr,
                &self.data.agent_statuses,
                &self.data.auto_review.dispositions,
            )
        });
        if let Screen::UnifiedList {
            items: ref mut i,
            flat_rows: ref mut fr,
            selected: ref mut s,
            filter: ref mut f,
            expanded_groups: ref eg,
            ..
        } = self.ui.screen
        {
            *fr = flatten(&items, eg);
            *i = items;
            *s = 0;
            *f = new_filter;
        }
    }

    pub(super) fn sync_query_to_filter(&mut self) {
        let query_text = self.ui.query_input.clone().filter(|q| !q.is_empty());
        if let Screen::UnifiedList { filter, .. } = &mut self.ui.screen {
            let cat = filter.category;
            self.rebuild_unified(Filter {
                category: cat,
                query: query_text,
            });
        }
    }

    pub(super) const fn reset_detail_scroll(&mut self) {
        if let Screen::UnifiedList {
            detail_mode: DetailMode::Visible { detail_scroll },
            ..
        } = &mut self.ui.screen
        {
            *detail_scroll = 0;
        }
    }

    pub(super) fn handle_unified_list(
        &mut self,
        action: Action,
        key: crate::input::KeyPress,
    ) -> Vec<Effect> {
        match action {
            Action::MoveUp
            | Action::MoveDown
            | Action::MoveToTop
            | Action::MoveToBottom
            | Action::MovePageUp
            | Action::MovePageDown => self.handle_navigation(action),
            Action::Enter | Action::ScrollDetailDown | Action::ScrollDetailUp => {
                self.handle_detail_panel(action)
            }
            Action::ExpandGroup => self.handle_expand_group(),
            Action::CollapseGroup => self.handle_collapse_group(),
            Action::OpenUrl
            | Action::OpenReviewPicker
            | Action::CommitReview(_)
            | Action::CancelReview
            | Action::MergePr
            | Action::ApproveForAgent
            | Action::Investigate
            | Action::ShowSession => self.handle_list_action(action, key),
            _ => unreachable!(),
        }
    }

    fn handle_navigation(&mut self, action: Action) -> Vec<Effect> {
        match action {
            Action::MoveUp => self.move_up(),
            Action::MoveDown => self.move_down(),
            Action::MoveToTop => self.move_to_top(),
            Action::MoveToBottom => self.move_to_bottom(),
            Action::MovePageUp => self.move_page_up(),
            Action::MovePageDown => self.move_page_down(),
            _ => unreachable!(),
        }
        self.reset_detail_scroll();
        vec![]
    }

    fn handle_detail_panel(&mut self, action: Action) -> Vec<Effect> {
        match action {
            Action::Enter => {
                let is_hidden = matches!(
                    &self.ui.screen,
                    Screen::UnifiedList {
                        detail_mode: DetailMode::Hidden,
                        ..
                    }
                );
                if is_hidden {
                    if let Screen::UnifiedList { detail_mode, .. } = &mut self.ui.screen {
                        *detail_mode = DetailMode::Visible { detail_scroll: 0 };
                    }
                }
            }
            Action::ScrollDetailDown => {
                if let Screen::UnifiedList {
                    detail_mode: DetailMode::Visible { detail_scroll },
                    ..
                } = &mut self.ui.screen
                {
                    *detail_scroll = detail_scroll.saturating_add(1);
                }
            }
            Action::ScrollDetailUp => {
                if let Screen::UnifiedList {
                    detail_mode: DetailMode::Visible { detail_scroll },
                    ..
                } = &mut self.ui.screen
                {
                    *detail_scroll = detail_scroll.saturating_sub(1);
                }
            }
            _ => unreachable!(),
        }
        vec![]
    }

    fn handle_expand_group(&mut self) -> Vec<Effect> {
        let to_expand = {
            let Screen::UnifiedList {
                flat_rows,
                selected,
                ..
            } = &self.ui.screen
            else {
                return vec![];
            };
            match flat_rows.get(*selected) {
                Some(FlatRow::GroupHeader {
                    key,
                    expanded: false,
                    ..
                }) => Some(key.clone()),
                _ => None,
            }
        };
        if let Some(key) = to_expand {
            if let Screen::UnifiedList {
                items,
                flat_rows,
                expanded_groups,
                ..
            } = &mut self.ui.screen
            {
                let _ = expanded_groups.insert(key);
                *flat_rows = flatten(items, expanded_groups);
            }
        }
        vec![]
    }

    fn handle_collapse_group(&mut self) -> Vec<Effect> {
        let to_collapse = {
            let Screen::UnifiedList {
                flat_rows,
                selected,
                expanded_groups,
                ..
            } = &self.ui.screen
            else {
                return vec![];
            };
            match flat_rows.get(*selected) {
                Some(FlatRow::GroupHeader {
                    key,
                    expanded: true,
                    ..
                }) => Some((key.clone(), false)),
                Some(
                    FlatRow::GroupChild { parent_key, .. }
                    | FlatRow::GroupHeader {
                        parent_key: Some(parent_key),
                        expanded: false,
                        ..
                    },
                ) if expanded_groups.contains(parent_key) => Some((parent_key.clone(), true)),
                _ => None,
            }
        };
        if let Some((key, jump_to_parent)) = to_collapse {
            if let Screen::UnifiedList {
                items,
                flat_rows,
                selected,
                expanded_groups,
                ..
            } = &mut self.ui.screen
            {
                let _ = expanded_groups.remove(&key);
                *flat_rows = flatten(items, expanded_groups);
                if jump_to_parent {
                    if let Some(idx) = flat_rows
                        .iter()
                        .position(|r| matches!(r, FlatRow::GroupHeader { key: k, .. } if k == &key))
                    {
                        *selected = idx;
                    }
                }
            }
        }
        vec![]
    }

    fn handle_list_action(&mut self, action: Action, key: crate::input::KeyPress) -> Vec<Effect> {
        match action {
            Action::OpenUrl => match self.selected_url() {
                Some(url) => vec![Effect::OpenUrl(url.to_string())],
                None => vec![],
            },
            Action::ShowSession => match self.ui.screen.selected_status_item() {
                Some(StatusItem::Pr(pr)) => vec![Effect::ShowSession(PrReviewTarget::from_pr(&pr))],
                _ => vec![],
            },
            Action::OpenReviewPicker => {
                let Some(StatusItem::Pr(pr)) = self.ui.screen.selected_status_item() else {
                    return vec![];
                };
                self.ui.submenu = SubmenuState::ReviewPicker(PrReviewTarget::from_pr(&pr));
                vec![]
            }
            Action::CommitReview(review) => {
                // The target was captured when the picker opened, so a refresh
                // that reorders the list mid-pick cannot redirect the launch.
                let SubmenuState::ReviewPicker(target) = &self.ui.submenu else {
                    return vec![];
                };
                let effect = Effect::Launch(
                    Launch::Review {
                        target: target.clone(),
                        review,
                    },
                    key,
                );
                self.ui.submenu = SubmenuState::None;
                vec![effect]
            }
            Action::CancelReview => {
                self.ui.submenu = SubmenuState::None;
                vec![]
            }
            Action::MergePr => {
                let Some(StatusItem::Pr(pr)) = self.ui.screen.selected_status_item() else {
                    return vec![];
                };
                let Screen::UnifiedList {
                    items,
                    selected,
                    filter,
                    expanded_groups,
                    detail_mode,
                    ..
                } = &self.ui.screen
                else {
                    return vec![];
                };
                let snapshot = ListSnapshot {
                    items: items.clone(),
                    selected: *selected,
                    filter: filter.clone(),
                    expanded_groups: expanded_groups.clone(),
                    detail_mode: detail_mode.clone(),
                };
                self.ui.screen = Screen::MergingPr {
                    parent: snapshot,
                    pr,
                };
                vec![]
            }
            Action::ApproveForAgent => {
                let Some(StatusItem::Issue(issue)) = self.ui.screen.selected_status_item() else {
                    return vec![];
                };
                let labels = agent_ready_labels(&issue.labels);
                vec![Effect::SetIssueLabels {
                    repo: issue.repo.to_string(),
                    number: issue.number,
                    labels,
                }]
            }
            Action::Investigate => self.handle_investigate(key),
            _ => unreachable!(),
        }
    }

    pub(super) fn handle_investigate(&mut self, key: crate::input::KeyPress) -> Vec<Effect> {
        match selected_launch(self) {
            Some(launch) => vec![Effect::Launch(launch, key)],
            None => {
                self.ui.flash = Some("No investigation mapped".to_string());
                vec![]
            }
        }
    }

    pub(super) fn selected_url(&self) -> Option<&str> {
        match &self.ui.screen {
            Screen::UnifiedList {
                flat_rows,
                selected,
                ..
            } => item_url(&flat_rows.get(*selected)?.signal()?.item),
            Screen::MergingPr { pr, .. } => Some(&pr.url),
        }
    }
}

/// What `i` would launch for the selected row, or `None` when it has no investigation.
pub(crate) fn selected_launch(app: &App) -> Option<Launch> {
    launch_for(&app.ui.screen.selected_row()?)
}

/// The session `i` launches for a row, or `None` for a row it doesn't cover: on a goal's row, the
/// session that recommends the goal's next step, and on any other row, its signal's investigation.
fn launch_for(row: &ListRow) -> Option<Launch> {
    match (&row.item, &row.mark) {
        (StatusItem::Issue(epic), Some(GoalMark::Epic(goal))) => {
            assert_eq!(
                epic.issue_ref(),
                goal.issue,
                "a goal's mark sits on its epic's own row"
            );
            Some(Launch::Goal {
                goal: (**goal).clone(),
                author: epic.author.clone(),
            })
        }
        (item, _) => investigation_for(item),
    }
}

/// The investigation `i` launches for a signal, or `None` for a signal it doesn't cover.
fn investigation_for(item: &StatusItem) -> Option<Launch> {
    match item {
        StatusItem::Ci(c) => Some(Launch::Ci {
            repo: c.repo.to_string(),
            workflow: c.workflow_name.clone(),
            run_url: c.url.clone(),
        }),
        StatusItem::Issue(i) => Some(Launch::Issue {
            repo: i.repo.to_string(),
            number: i.number,
            author: i.author.clone(),
        }),
        StatusItem::Pr(pr) => Some(Launch::Pr {
            repo: pr.repo.to_string(),
            number: pr.number,
            ownership: PrOwnership::from_kind(pr.kind),
            author: pr.author.clone(),
            head_branch: pr.head_branch.clone(),
        }),
        StatusItem::LogError(kind) => Some(Launch::LogError { kind: kind.clone() }),
        #[cfg(feature = "private")]
        StatusItem::MediaBlocked(b) => Some(Launch::MediaBlocked {
            title: b.title.clone(),
            error: b.error.clone(),
        }),
        StatusItem::Security(package) => Some(Launch::Security {
            package: package.clone(),
        }),
        StatusItem::Linear(_) | StatusItem::Jira(_) => None,
        #[cfg(feature = "private")]
        StatusItem::MediaMissing(_)
        | StatusItem::MediaHealth(_)
        | StatusItem::MediaBacklog { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use workflows::status::StatusItem;

    use super::launch_for;
    use crate::display::{build_unified, DisplayItem, Filter, GoalMark, ListRow};
    use crate::state::Launch;

    /// Every row `items` shows, heads of groups included, at any depth.
    fn rows(items: &[DisplayItem]) -> Vec<ListRow> {
        items
            .iter()
            .flat_map(|item| match item {
                DisplayItem::Single(row) => vec![row.clone()],
                DisplayItem::Group { head, children, .. } => {
                    head.iter().cloned().chain(rows(children)).collect()
                }
            })
            .collect()
    }

    /// The row the list shows for issue `number` among `items`.
    fn row_of(items: Vec<StatusItem>, number: u64) -> ListRow {
        rows(&build_unified(items, &Filter::default(), |_| None))
            .into_iter()
            .find(|row| matches!(&row.item, StatusItem::Issue(issue) if issue.number == number))
            .unwrap_or_else(|| panic!("no row for #{number}"))
    }

    /// #429, whose one open issue needs me, so its row has nothing nested under it.
    fn goal_with_everything_pulled_out() -> Vec<StatusItem> {
        let epic = crate::test_support::hub_issue(429, "Every key works", None);
        let mut mine = crate::test_support::hub_issue(430, "Fix the help popup", Some(429));
        mine.urgency = domain::Urgency::Medium;
        vec![StatusItem::Issue(mine), StatusItem::Issue(epic)]
    }

    #[rstest]
    #[case::a_goal_row(crate::test_support::goal_and_loose_issues(), 327)]
    #[case::a_goal_row_with_every_issue_pulled_out(goal_with_everything_pulled_out(), 429)]
    fn i_on_a_goal_row_starts_the_session_that_recommends_its_next_step(
        #[case] items: Vec<StatusItem>,
        #[case] epic: u64,
    ) {
        let row = row_of(items, epic);
        let Some(GoalMark::Epic(shown)) = &row.mark else {
            panic!("#{epic}'s row carries no goal: {:?}", row.mark);
        };
        assert_eq!(
            launch_for(&row),
            Some(Launch::Goal {
                goal: (**shown).clone(),
                author: "ooloth".to_string(),
            })
        );
    }

    #[rstest]
    #[case::a_ready_step(361)]
    #[case::a_blocked_step(366)]
    #[case::a_parent_inside_a_goal(400)]
    #[case::a_step_under_a_parent(402)]
    #[case::an_issue_pulled_out_of_its_goal(403)]
    #[case::a_low_issue_in_no_goal(10)]
    #[case::an_issue_in_no_goal_that_needs_me(11)]
    fn i_on_any_other_issue_row_starts_its_issue_investigation(#[case] number: u64) {
        let row = row_of(crate::test_support::goal_and_loose_issues(), number);
        assert_eq!(
            launch_for(&row),
            Some(Launch::Issue {
                repo: "ooloth/hub".to_string(),
                number,
                author: "ooloth".to_string(),
            })
        );
    }

    /// The hint beside `i` names what `i` starts on each kind of issue row.
    #[rstest]
    #[case::a_goal_row(327, "next step")]
    #[case::a_step_in_a_goal(361, "investigate")]
    #[case::a_parent_inside_a_goal(400, "investigate")]
    #[case::an_issue_pulled_out_of_its_goal(403, "investigate")]
    #[case::an_issue_in_no_goal(10, "investigate")]
    fn the_i_hint_names_what_i_starts(#[case] number: u64, #[case] hint: &str) {
        let row = row_of(crate::test_support::goal_and_loose_issues(), number);
        assert_eq!(launch_for(&row).map(|launch| launch.hint()), Some(hint));
    }
}
