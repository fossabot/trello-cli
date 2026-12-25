//! Shared exit codes and the error type every command returns.

use std::fmt;

use crate::http::Redactor;

/// Process exit status, as documented in README.md ("Exit status").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitStatus {
    /// Successful execution or valid dry-run.
    Success,
    /// Local I/O or rendering failure, corrupt config, unavailable credential store, and similar.
    Local,
    /// Invalid usage, argument, body or query syntax, or missing input when prompts are disabled.
    Usage,
    /// Missing credentials or Trello authentication or permission failure.
    Auth,
    /// Other Trello API failure.
    Api,
    /// Network failure, timeout, TLS failure, or rejected redirect.
    Network,
    /// Query evaluation, time limit, or memory limit failure.
    Query,
    /// User cancellation or SIGINT.
    Cancelled,
}

impl ExitStatus {
    pub fn code(self) -> u8 {
        match self {
            ExitStatus::Success => 0,
            ExitStatus::Local => 1,
            ExitStatus::Usage => 2,
            ExitStatus::Auth => 3,
            ExitStatus::Api => 4,
            ExitStatus::Network => 5,
            ExitStatus::Query => 6,
            ExitStatus::Cancelled => 130,
        }
    }
}

/// A failure that ends the command, carrying the exit status it maps to.
#[derive(Debug)]
pub struct CliError {
    status: ExitStatus,
    message: String,
    source: Option<Box<dyn std::error::Error + Send + Sync>>,
    note: Option<String>,
}

impl CliError {
    pub fn new(status: ExitStatus, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            source: None,
            note: None,
        }
    }

    /// Invalid usage or argument (exit 2).
    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(ExitStatus::Usage, message)
    }

    /// Local I/O, config, or rendering failure (exit 1).
    pub fn local(message: impl Into<String>) -> Self {
        Self::new(ExitStatus::Local, message)
    }

    /// Attach the underlying cause, shown after the message.
    pub fn with_source(mut self, source: impl std::error::Error + Send + Sync + 'static) -> Self {
        self.source = Some(Box::new(source));
        self
    }

    /// Attach advice for the user, shown on its own line after the message.
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    pub fn status(&self) -> ExitStatus {
        self.status
    }

    /// The same error with `redactor` applied to its message, cause, and
    /// note, for errors built from user input or response text outside the
    /// HTTP client. The exit status is kept; the cause becomes part of the
    /// message.
    pub fn redact(self, redactor: &Redactor) -> Self {
        let message = match &self.source {
            Some(source) => format!("{}: {source}", self.message),
            None => self.message,
        };
        Self {
            status: self.status,
            message: redactor.redact(&message),
            source: None,
            note: self.note.map(|note| redactor.redact(&note)),
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;
        if let Some(source) = &self.source {
            write!(f, ": {source}")?;
        }
        if let Some(note) = &self.note {
            write!(f, "\nnote: {note}")?;
        }
        Ok(())
    }
}

impl std::error::Error for CliError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn std::error::Error + 'static))
    }
}

pub type Result<T, E = CliError> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_match_specification() {
        let expected = [
            (ExitStatus::Success, 0),
            (ExitStatus::Local, 1),
            (ExitStatus::Usage, 2),
            (ExitStatus::Auth, 3),
            (ExitStatus::Api, 4),
            (ExitStatus::Network, 5),
            (ExitStatus::Query, 6),
            (ExitStatus::Cancelled, 130),
        ];
        for (status, code) in expected {
            assert_eq!(status.code(), code, "{status:?}");
        }
    }

    #[test]
    fn redact_hides_secrets_in_message_cause_and_note_and_keeps_the_status() {
        let secret = "secret-0123456789";
        let error = CliError::new(ExitStatus::Api, format!("no list named {secret:?}"))
            .with_source(std::io::Error::other(format!("cause {secret}")))
            .with_note(format!("open lists: {secret}"));
        let redacted = error.redact(&Redactor::new([secret]));
        assert_eq!(redacted.status(), ExitStatus::Api);
        assert_eq!(
            redacted.to_string(),
            "no list named \"<redacted>\": cause <redacted>\nnote: open lists: <redacted>"
        );
    }

    #[test]
    fn display_includes_source() {
        let io = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        let error = CliError::local("cannot write config").with_source(io);
        assert_eq!(error.to_string(), "cannot write config: denied");
        assert_eq!(error.status(), ExitStatus::Local);
    }

    #[test]
    fn display_puts_note_on_its_own_line() {
        let error = CliError::new(ExitStatus::Network, "timed out").with_note("check it");
        assert_eq!(error.to_string(), "timed out\nnote: check it");
    }
}
