//! A fault a source recovered from while still answering.

use std::fmt;

use crate::known_secrets::KnownSecrets;

/// A fault `source` recovered from while still answering a refresh, such as a done issue it left
/// out. It prints as `<source>: <note>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceNote {
    /// The source's name, as the report names it.
    pub source: String,
    /// What it recovered from, in a few words.
    pub note: String,
}

impl SourceNote {
    /// This note with every secret in `secrets` replaced, so outside text it quotes, such as a
    /// tool's error, cannot carry a credential into the daemon's log.
    ///
    /// # Panics
    /// Panics if a secret survives redaction, which only a bug in redaction can cause.
    #[must_use]
    pub fn redacted(self, secrets: &KnownSecrets) -> Self {
        let note = secrets.redact(&self.note);
        secrets.assert_absent_from(&note, &self.source);
        Self { note, ..self }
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
    fn a_redacted_note_holds_no_known_secret() {
        let note = SourceNote {
            source: "gcp (shop · prod)".to_string(),
            note: "the read for exception lines failed: token sk-test-123 refused".to_string(),
        };

        let redacted = note.redacted(&KnownSecrets::new(["sk-test-123".to_string()]));

        assert!(!redacted.note.contains("sk-test-123"), "{}", redacted.note);
        assert!(redacted
            .note
            .starts_with("the read for exception lines failed: token "));
    }

    #[test]
    fn a_note_prints_its_source_then_what_happened() {
        let note = SourceNote {
            source: "jira issues (PROJ)".to_string(),
            note: "1 issue done, left out".to_string(),
        };
        assert_eq!(
            note.to_string(),
            "jira issues (PROJ): 1 issue done, left out"
        );
    }
}
