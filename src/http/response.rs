//! Response decoding and the mapping of Trello error statuses to exit codes.

use serde_json::Value;

use crate::error::{CliError, ExitStatus, Result};
use crate::http::credentials::Redactor;

/// Longest excerpt of an error body included in a diagnostic.
const ERROR_EXCERPT: usize = 300;

/// A successful (2xx) response with its body fully read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiResponse {
    pub status: u16,
    /// The media type without parameters, lowercased.
    pub media_type: Option<String>,
    pub body: Vec<u8>,
}

impl ApiResponse {
    /// Decode the body: JSON media types parse as JSON, an empty body is
    /// `null`, and other text is a string.
    pub fn decode(&self) -> Result<Value> {
        if self.body.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        if self.media_type.as_deref().is_some_and(is_json) {
            return serde_json::from_slice(&self.body).map_err(|error| {
                CliError::new(ExitStatus::Api, "Trello returned invalid JSON").with_source(error)
            });
        }
        match std::str::from_utf8(&self.body) {
            Ok(text) => Ok(Value::String(text.to_owned())),
            Err(_) => Err(CliError::new(
                ExitStatus::Api,
                format!(
                    "Trello returned a binary response ({}); this command expects JSON or text",
                    self.media_type.as_deref().unwrap_or("no content type")
                ),
            )),
        }
    }
}

/// The media type of a `Content-Type` value, without parameters.
pub fn media_type(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

fn is_json(media_type: &str) -> bool {
    media_type == "application/json" || media_type.ends_with("+json")
}

/// The advice for a token that lacks the permission a change needs.
pub const WRITE_HINT: &str = "the token may be read-only; run `trello auth login --scope read,write` for one that can make changes";

/// The error for a final non-success status.
pub fn status_error(
    status: u16,
    media_type: Option<&str>,
    body: &[u8],
    redactor: &Redactor,
) -> CliError {
    let reason = reqwest::StatusCode::from_u16(status)
        .ok()
        .and_then(|code| code.canonical_reason())
        .map(|reason| format!("{status} {reason}"))
        .unwrap_or_else(|| status.to_string());
    let detail = error_detail(media_type, body, redactor)
        .map(|detail| format!(": {detail}"))
        .unwrap_or_default();
    match status {
        401 | 403 => {
            let error = CliError::new(
                ExitStatus::Auth,
                format!("Trello rejected the credentials or permissions ({reason}){detail}"),
            );
            // Trello's reply when a read-only token tries to make a change,
            // such as "unauthorized card permission requested".
            if detail.to_ascii_lowercase().contains("permission requested") {
                error.with_note(WRITE_HINT)
            } else {
                error
            }
        }
        429 => CliError::new(
            ExitStatus::Api,
            format!("Trello rate limit exceeded ({reason}){detail}"),
        ),
        _ => CliError::new(
            ExitStatus::Api,
            format!("Trello request failed ({reason}){detail}"),
        ),
    }
}

/// Trello's explanation of an error: the `message` or `error` field of a JSON
/// body, or a short excerpt of a text body. Secrets are redacted before the
/// excerpt is cut, so a secret across the cut leaves no prefix behind.
fn error_detail(media_type: Option<&str>, body: &[u8], redactor: &Redactor) -> Option<String> {
    if media_type.is_some_and(is_json)
        && let Ok(Value::Object(object)) = serde_json::from_slice::<Value>(body)
    {
        for field in ["message", "error"] {
            if let Some(Value::String(text)) = object.get(field) {
                return excerpt(&redactor.redact(text));
            }
        }
    }
    excerpt(&redactor.redact(std::str::from_utf8(body).ok()?))
}

fn excerpt(text: &str) -> Option<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return None;
    }
    Some(match text.char_indices().nth(ERROR_EXCERPT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn response(media_type: Option<&str>, body: &[u8]) -> ApiResponse {
        ApiResponse {
            status: 200,
            media_type: media_type.map(str::to_owned),
            body: body.to_vec(),
        }
    }

    #[test]
    fn json_bodies_decode_as_json() {
        let decoded = response(Some("application/json"), br#"[{"id":"b1"}]"#)
            .decode()
            .unwrap();
        assert_eq!(decoded, json!([{"id": "b1"}]));
        let problem = response(Some("application/problem+json"), br#"{"a":1}"#);
        assert_eq!(problem.decode().unwrap(), json!({"a": 1}));
    }

    #[test]
    fn empty_and_text_bodies_decode_to_null_and_string() {
        assert_eq!(response(None, b"").decode().unwrap(), Value::Null);
        assert_eq!(
            response(Some("application/json"), b" \n").decode().unwrap(),
            Value::Null
        );
        assert_eq!(
            response(Some("text/plain"), b"ok").decode().unwrap(),
            json!("ok")
        );
    }

    #[test]
    fn invalid_json_and_binary_bodies_are_api_errors() {
        let invalid = response(Some("application/json"), b"{")
            .decode()
            .unwrap_err();
        assert_eq!(invalid.status(), ExitStatus::Api);
        let binary = response(Some("image/png"), &[0x89, 0xff, 0x00])
            .decode()
            .unwrap_err();
        assert_eq!(binary.status(), ExitStatus::Api);
        assert!(binary.to_string().contains("image/png"), "{binary}");
    }

    #[test]
    fn media_type_drops_parameters() {
        assert_eq!(
            media_type("Application/JSON; charset=utf-8"),
            "application/json"
        );
    }

    #[test]
    fn auth_statuses_exit_3_and_others_exit_4() {
        let redactor = Redactor::default();
        for (status, expected) in [
            (401, ExitStatus::Auth),
            (403, ExitStatus::Auth),
            (400, ExitStatus::Api),
            (404, ExitStatus::Api),
            (429, ExitStatus::Api),
            (500, ExitStatus::Api),
        ] {
            let error = status_error(status, None, b"", &redactor);
            assert_eq!(error.status(), expected, "{status}");
        }
    }

    #[test]
    fn error_messages_include_trello_detail_redacted() {
        let redactor = Redactor::new(["secret-token"]);
        let error = status_error(
            401,
            Some("application/json"),
            br#"{"message":"invalid token secret-token"}"#,
            &redactor,
        );
        assert_eq!(
            error.to_string(),
            "Trello rejected the credentials or permissions (401 Unauthorized): invalid token <redacted>"
        );
        let text = status_error(
            404,
            Some("text/plain"),
            b"The requested resource\nwas not found.",
            &redactor,
        );
        assert_eq!(
            text.to_string(),
            "Trello request failed (404 Not Found): The requested resource was not found."
        );
    }

    #[test]
    fn missing_write_permission_suggests_a_read_write_login() {
        let redactor = Redactor::default();
        for (status, media_type, body) in [
            (
                401,
                Some("text/plain"),
                &b"unauthorized card permission requested"[..],
            ),
            (
                403,
                Some("application/json"),
                br#"{"message":"Unauthorized board permission requested"}"#,
            ),
        ] {
            let error = status_error(status, media_type, body, &redactor);
            assert_eq!(error.status(), ExitStatus::Auth);
            assert!(
                error
                    .to_string()
                    .ends_with("\nnote: the token may be read-only; run `trello auth login --scope read,write` for one that can make changes"),
                "{error}"
            );
        }
        for (status, body) in [(401, &b"invalid token"[..]), (404, b"permission requested")] {
            let error = status_error(status, Some("text/plain"), body, &redactor);
            assert!(!error.to_string().contains("note:"), "{error}");
        }
    }

    #[test]
    fn long_error_bodies_are_truncated() {
        let body = "x".repeat(1000);
        let error = status_error(500, None, body.as_bytes(), &Redactor::default());
        assert!(error.to_string().ends_with('…'));
        assert!(error.to_string().len() < 400);
    }

    #[test]
    fn a_secret_across_the_excerpt_cut_leaves_no_prefix() {
        // Regression: the excerpt was cut before redaction, so a secret that
        // straddled the cut kept its first characters.
        let secret = "ATTAsecret0123456789";
        let redactor = Redactor::new([secret]);
        for body in [
            format!("{}{secret} trailing", "x".repeat(ERROR_EXCERPT - 6)),
            format!(
                r#"{{"message":"{}{secret} trailing"}}"#,
                "x".repeat(ERROR_EXCERPT - 6)
            ),
        ] {
            let media_type = body.starts_with('{').then_some("application/json");
            let message = status_error(400, media_type, body.as_bytes(), &redactor).to_string();
            assert!(!message.contains("ATTAse"), "{message}");
            assert!(message.contains("<redac"), "{message}");
        }
    }
}
