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
// rustfmt opens this file whatever the features and fails without hub-private linked, so hub
// skips it and hub-private formats its own code.
#[rustfmt::skip]
pub mod private;
