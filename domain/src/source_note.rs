//! A fault a source recovered from while still answering.

use std::fmt;

use crate::known_secrets::KnownSecrets;

/// A fault `source` recovered from while still answering a refresh, such as a done issue it left
/// out, redacted of every known secret. It prints as `<source>: <note>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceNote {
    source: String,
    note: String,
}

impl SourceNote {
    /// What `source` recovered from, in a few words, with every secret in `secrets` replaced, so
    /// outside text the note quotes, such as a tool's error, cannot carry a credential into the
    /// daemon's log.
    ///
    /// # Panics
    /// Panics if a secret survives redaction, which only a bug in redaction can cause.
    #[must_use]
    pub fn new(source: impl Into<String>, note: &str, secrets: &KnownSecrets) -> Self {
        let source = source.into();
        let note = secrets.redact(note);
        secrets.assert_absent_from(&note, &source);
        Self { source, note }
    }

    /// The source's name, as the report names it.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// What it recovered from, redacted.
    #[must_use]
    pub fn note(&self) -> &str {
        &self.note
    }
}

impl fmt::Display for SourceNote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.source, self.note)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_holds_no_known_secret() {
        let note = SourceNote::new(
            "gcp (shop · prod)",
            "the read for exception lines failed: token sk-test-123 refused",
            &KnownSecrets::new(["sk-test-123".to_string()]),
        );

        assert!(!note.note().contains("sk-test-123"), "{}", note.note());
        assert!(note
            .note()
            .starts_with("the read for exception lines failed: token "));
    }

    #[test]
    fn a_note_prints_its_source_then_what_happened() {
        let note = SourceNote::new(
            "jira issues (PROJ)",
            "1 issue done, left out",
            &KnownSecrets::new(Vec::new()),
        );
        assert_eq!(
            note.to_string(),
            "jira issues (PROJ): 1 issue done, left out"
        );
    }
}
