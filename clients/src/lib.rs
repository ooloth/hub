//! External API clients — one module per service.

/// Google Cloud Platform log client.
pub mod gcp;
/// GitHub REST and GraphQL clients.
pub mod github;
/// Jira Cloud REST client.
pub mod jira;
/// Linear GraphQL client.
pub mod linear;
/// Loki log query client.
pub mod loki;

/// Private API clients (feature-gated).
#[cfg(feature = "private")]
// rustfmt reads this module even with the feature off, so hub skips it and hub-private checks it.
#[rustfmt::skip]
pub mod private;
