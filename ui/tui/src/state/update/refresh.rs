use anyhow::{Context, Result};
use chrono::Utc;
use workflows::freshness::{classify, RefreshOutcome};
use workflows::status::{Refresh, SCHEMA_VERSION};

use crate::display::{build_unified, flatten};
use crate::state::{App, Effect, RefreshState, Screen};

pub(super) fn refresh_screen_in_place(
    screen: &mut Screen,
    raw: &[workflows::status::StatusItem],
    review_text: impl Fn(&domain::PullRequest) -> Option<String>,
) {
    match screen {
        Screen::UnifiedList {
            items,
            flat_rows,
            selected,
            filter,
            expanded_groups,
            ..
        } => {
            // `selected` indexes the flattened rows, so it is capped by them, not by the items.
            let new_items = build_unified(raw.to_vec(), filter, review_text);
            *flat_rows = flatten(&new_items, expanded_groups);
            *selected = (*selected).min(flat_rows.len().saturating_sub(1));
            *items = new_items;
        }
        Screen::MergingPr { parent, .. } => {
            let new_items = build_unified(raw.to_vec(), &parent.filter, review_text);
            let row_count = flatten(&new_items, &parent.expanded_groups).len();
            parent.selected = parent.selected.min(row_count.saturating_sub(1));
            parent.items = new_items;
        }
    }
}

/// Shows everything in `report`, and returns the names of the sources that failed, for the caller
/// to show as the state of its own refresh. Startup, a refresh whose signals are shown and a read of
/// the database all come through here, and it names every field, so one added to the report can't be
/// missed by any of them.
pub(crate) fn take_in_report(
    app: &mut App,
    report: workflows::status::StatusReport,
    refreshed_at: chrono::DateTime<Utc>,
) -> Vec<String> {
    let workflows::status::StatusReport {
        items,
        errors,
        unknown_authors,
        goals,
    } = report;
    app.data.last_updated = Some(refreshed_at);
    app.data.unknown_authors = unknown_authors;
    app.data.raw_items = items;
    refresh_screen_in_place(&mut app.ui.screen, &app.data.raw_items, |pr| {
        crate::display::review_text(
            pr,
            &app.data.agent_statuses,
            &app.data.auto_review.dispositions,
        )
    });
    app.show_goals(goals);
    errors
}

pub(super) fn apply_report(
    app: &mut App,
    report: workflows::status::StatusReport,
    refreshed_at: chrono::DateTime<Utc>,
) {
    let errors = take_in_report(app, report, refreshed_at);
    app.data.refresh_state = if errors.is_empty() {
        RefreshState::Idle
    } else {
        RefreshState::Partial(errors)
    };
}

/// Shows a refresh and caches it, unless it came back with nothing worth caching. Then the
/// earlier signals and their time stay on screen, and only the failed sources are named.
pub(super) fn apply_refresh(app: &mut App, fetched: Refresh) -> Result<Vec<Effect>> {
    // `classify` drops the report when the refresh keeps the earlier signals, and what the author
    // check found holds either way.
    let unknown_authors = fetched.report.unknown_authors.clone();
    let goals = fetched.report.goals.clone();
    match classify(fetched) {
        RefreshOutcome::Refreshed(fresh) => {
            let payload = fresh.payload()?;
            apply_report(app, fresh.into_report(), Utc::now());
            Ok(vec![Effect::WriteCache(payload)])
        }
        RefreshOutcome::NothingRefreshed { sources } => {
            app.data.unknown_authors = unknown_authors;
            // This refresh brought no signals and a source failed, which on a device with open
            // issues means GitHub is out, so the goals already on screen stay. Whether the list
            // itself can be read is true whether or not GitHub answered, so a problem with it, or
            // the end of one, always shows.
            match (&app.data.goals, &goals) {
                (Some(Ok(_)), Ok(_)) => {}
                (None | Some(Err(_)), Ok(_)) | (_, Err(_)) => app.show_goals(goals),
            }
            app.data.refresh_state = RefreshState::Partial(
                sources
                    .failed()
                    .iter()
                    .map(|failure| failure.source().to_string())
                    .collect(),
            );
            Ok(vec![])
        }
    }
}

/// Takes in what a read of the database found: the daemon's record always, and the cached
/// signals when they are newer than the ones on screen. A read that failed leaves everything on
/// screen and keeps the reason until a read succeeds.
///
/// # Errors
/// If cached signals of this build's schema version do not parse, which only a bug can cause.
pub(super) fn apply_database_read(
    app: &mut App,
    read: Result<store::snapshot::Snapshot, String>,
) -> Result<()> {
    let snapshot = match read {
        Ok(snapshot) => snapshot,
        Err(reason) => {
            app.data.database_error = Some(reason);
            return Ok(());
        }
    };
    app.data.database_error = None;
    app.data.daemon = snapshot.daemon;
    let Some(cached) = snapshot.cached else {
        return Ok(());
    };
    let newer = app
        .data
        .last_updated
        .is_none_or(|shown| cached.refreshed_at > shown);
    if cached.schema_version != SCHEMA_VERSION || !newer {
        return Ok(());
    }
    let report: workflows::status::StatusReport = serde_json::from_str(&cached.payload)
        .context("failed to deserialize the cached signals")?;
    // The TUI's own refresh is still running, and says so until it finishes.
    if matches!(app.data.refresh_state, RefreshState::InProgress) {
        let _failed = take_in_report(app, report, cached.refreshed_at);
    } else {
        apply_report(app, report, cached.refreshed_at);
    }
    Ok(())
}
