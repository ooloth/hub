//! Domain types and pure logic for hub.

/// What hub records about each agent session it starts.
pub mod agent_session;
/// What a pull request's agent session is doing, as its row shows it.
pub mod agent_status;
/// How far hub trusts a pull request's author.
pub mod author_trust;
/// Whether a pull request or issue is mine or someone else's.
pub mod authorship;
/// Which requests for my review hub starts a session for on its own.
pub mod auto_review;
/// Where and how many review sessions hub starts on its own.
pub mod auto_review_config;
/// Whether automatic reviews run, and if they cannot, why.
pub mod auto_review_mode;
/// CI failure signals from GitHub Actions.
pub mod ci;
/// One failed attempt by the daemon to obtain its credentials.
pub mod credential_attempt;
/// Why the daemon could not obtain its credentials from 1Password.
pub mod credential_failure;
/// The notification posted when the daemon has gone without credentials for a while.
pub mod credential_notification;
/// What the daemon's health record says about it.
pub mod daemon_health;
/// One refresh pass of the daemon, as it is logged and recorded.
pub mod daemon_pass;
/// One open Dependabot security alert, and the values it is read into.
pub mod dependabot_alert;
/// How much of one changed file's diff hub could read.
pub mod file_patch;
/// GCP Cloud Logging query configuration.
pub mod gcp;
/// A GitHub login: the shape of the name GitHub gives an account.
pub mod github_login;
/// The program every investigation starts in place of `claude`, chosen per device.
pub mod investigation_launcher;
/// The MCP servers an investigation may use, chosen per device.
pub mod investigation_mcp_servers;
/// Investigation prompts, assembled from parts that say where each came from.
pub mod investigation_prompt;
/// What hub calls the windows it opens: a tmux window's name, and a Rex tab's label.
pub mod investigation_window;
/// GitHub and Linear issue types and label helpers.
pub mod issue;
/// What an occurrence is called, and the signature that says which occurrences are the same kind.
pub mod kind_signature;
/// How often each kind of error occurred, and examples of it.
pub mod kind_tally;
/// The credential values a failure reason must never contain.
pub mod known_secrets;
/// One kind of error a log query found, as the list shows it.
pub mod log_error_kind;
/// One entry a log query returned, in the form occurrences are assembled from.
pub mod log_line;
/// What one log query returned, and whether it returned everything it matched.
pub mod log_read;
/// Loki query configuration and log entry types.
pub mod loki;
/// One error as it happened once, joined back together from the log lines it was written as.
pub mod occurrence;
/// How hub started an `op` process.
pub mod op_spawn;
/// Why a whole refresh pass failed, in a form safe to log and store.
pub mod pass_failure;
/// Pull request types and repository slug newtype.
pub mod pr;
/// Who is asked to review a pull request, who spoke last in its threads, and each verdict.
pub mod pr_activity;
/// Whose pull requests a repository shows, from the author lists in `hub.toml`.
pub mod pr_authors;
/// The notification group the card about waiting pull requests is posted in, and leftover cards.
pub mod pr_group;
/// Which pull request something is about.
pub mod pr_id;
/// Everyone who reviewed a pull request, and where each of them stands on it.
pub mod pr_reviewer;
/// Whether a pull request is waiting on me, and why.
pub mod pr_turn;
/// What a window hub opens on a pull request does there.
pub mod pr_window_activity;
/// Which set of hub's own state a process reads and writes.
pub mod profile;
/// The label a project goes by in tmux window names and Rex tab labels.
pub mod project_short_name;
/// Why a pull request is waiting on me, as the card counts it.
pub mod reason_kind;
/// Whether hub starts a review session for a request on its own, and if not, why.
pub mod review_disposition;
/// One request for my review by name, as GitHub recorded it.
pub mod review_request;
/// The id GitHub gives one request for a review.
pub mod review_request_id;
/// A review skill hub can start on a pull request.
pub mod review_skill;
/// The label a Rex tab hub opens carries.
pub mod rex_label;
/// The Rex pane the TUI runs in.
pub mod rex_pane;
/// A Rex session's id.
pub mod rex_session_id;
/// What the screen showed when an `op read` reached its deadline.
pub mod screen_at_deadline;
/// Serde helpers for non-standard wire formats (e.g. duration as seconds).
pub mod serde_helpers;
/// One recorded agent session, as automatic reviews read it back.
pub mod session_record;
/// A source that failed during a refresh, and why, in a form safe to log and store.
pub mod source_failure;
/// Which sources a refresh heard from, and which failed.
pub mod source_outcomes;
/// What the terminal around the TUI last said about the tabs open in it.
pub mod terminal_view;
/// Which pull requests one refresh found waiting on me.
pub mod turns_seen;
/// Text hub did not write.
pub mod untrusted;
/// Urgency ranking used across all signal types.
pub mod urgency;
/// One vulnerable package in one repository, with every open alert about it.
pub mod vulnerable_package;
/// The one card that says how many pull requests are waiting on me, and why.
pub mod waiting_card;
/// Which pull requests the card counts as waiting on me.
pub mod waiting_on_me;
/// The project a window belongs to.
pub mod window_project;
/// The segments a window name is built from, and the hashes that keep them apart.
mod window_segment;

// At the crate root because hub-private's workflows name it as `domain::duration_secs` in their
// `#[serde(with = ...)]` attributes. This repo's own types use `crate::serde_helpers::duration_secs`.
pub use serde_helpers::duration_secs;

pub use agent_session::*;
pub use agent_status::*;
pub use author_trust::*;
pub use authorship::*;
pub use auto_review::*;
pub use auto_review_config::*;
pub use auto_review_mode::*;
pub use ci::*;
pub use dependabot_alert::*;
pub use file_patch::*;
pub use gcp::*;
pub use github_login::*;
pub use investigation_launcher::*;
pub use investigation_mcp_servers::*;
pub use investigation_prompt::*;
pub use investigation_window::*;
pub use issue::*;
pub use kind_signature::*;
pub use kind_tally::*;
pub use log_error_kind::*;
pub use log_line::*;
pub use log_read::*;
pub use loki::*;
pub use occurrence::*;
pub use pr::*;
pub use pr_authors::*;
pub use pr_window_activity::*;
pub use profile::*;
pub use project_short_name::*;
pub use review_disposition::*;
pub use review_request::*;
pub use review_request_id::*;
pub use review_skill::*;
pub use rex_label::*;
pub use rex_pane::*;
pub use rex_session_id::*;
pub use session_record::*;
pub use terminal_view::*;
pub use untrusted::*;
pub use urgency::*;
pub use vulnerable_package::*;
pub use window_project::*;
