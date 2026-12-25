//! API credentials and their redaction.
//!
//! API keys and tokens must be redacted in diagnostics, plans, and HTTP
//! traces. Secrets are held in [`Secret`], which never prints its value, and
//! every message the client builds from remote or URL text passes through a
//! [`Redactor`].

use std::fmt;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use url::Url;

/// Shown in place of a secret value.
pub const REDACTED: &str = "<redacted>";

/// Characters RFC 3986 leaves unreserved; everything else is percent-encoded
/// in OAuth header parameters (RFC 5849, section 3.6).
const OAUTH_ENCODE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// A credential value whose `Debug` and `Display` output is redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The raw value, for building a request.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

/// An API key and user token pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    pub api_key: Secret,
    pub token: Secret,
}

impl Credentials {
    pub fn new(api_key: impl Into<String>, token: impl Into<String>) -> Self {
        Self {
            api_key: Secret::new(api_key),
            token: Secret::new(token),
        }
    }

    /// The `Authorization` header value Trello accepts for an API key and token.
    pub fn authorization(&self) -> String {
        format!(
            "OAuth oauth_consumer_key=\"{}\", oauth_token=\"{}\"",
            utf8_percent_encode(self.api_key.expose(), OAUTH_ENCODE),
            utf8_percent_encode(self.token.expose(), OAUTH_ENCODE),
        )
    }

    /// A redactor for both values.
    pub fn redactor(&self) -> Redactor {
        Redactor::new(self.secrets())
    }

    /// The API key and token, for a redactor that also hides other values.
    pub fn secrets(&self) -> [&str; 2] {
        [self.api_key.expose(), self.token.expose()]
    }
}

/// Values shorter than this are not redacted. Real Trello keys and tokens
/// are far longer, and replacing a one- or two-character value would garble
/// every diagnostic without protecting anything.
pub const MIN_REDACTED_LEN: usize = 8;

/// Replaces known secret values in text with [`REDACTED`].
#[derive(Debug, Clone, Default)]
pub struct Redactor {
    /// Raw and percent-encoded forms, longest first so a secret that contains
    /// another is replaced whole.
    needles: Vec<String>,
}

impl Redactor {
    pub fn new<'a>(secrets: impl IntoIterator<Item = &'a str>) -> Self {
        let mut needles: Vec<String> = secrets
            .into_iter()
            .filter(|secret| secret.chars().count() >= MIN_REDACTED_LEN)
            .flat_map(|secret| {
                [
                    secret.to_owned(),
                    utf8_percent_encode(secret, NON_ALPHANUMERIC).to_string(),
                    utf8_percent_encode(secret, OAUTH_ENCODE).to_string(),
                ]
            })
            .collect();
        needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        needles.dedup();
        Self { needles }
    }

    pub fn redact(&self, text: &str) -> String {
        self.needles.iter().fold(text.to_owned(), |text, needle| {
            text.replace(needle, REDACTED)
        })
    }

    /// A URL for diagnostics: scheme, host, port, and path, with secrets in the
    /// path redacted. User info and fragments are dropped, and a query string,
    /// which may hold signed parameters, is replaced as a whole.
    pub fn url(&self, url: &Url) -> String {
        let mut shown = format!("{}://", url.scheme());
        if let Some(host) = url.host_str() {
            shown.push_str(host);
        }
        if let Some(port) = url.port() {
            shown.push_str(&format!(":{port}"));
        }
        shown.push_str(url.path());
        if url.query().is_some() {
            shown.push('?');
            shown.push_str(REDACTED);
        }
        self.redact(&shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_never_print() {
        let credentials = Credentials::new("key-123", "token-456");
        let debug = format!("{credentials:?}");
        assert!(
            !debug.contains("key-123") && !debug.contains("token-456"),
            "{debug}"
        );
        assert_eq!(credentials.token.to_string(), REDACTED);
    }

    #[test]
    fn authorization_uses_oauth_header_parameters() {
        let credentials = Credentials::new("abc", "t\"k n");
        assert_eq!(
            credentials.authorization(),
            "OAuth oauth_consumer_key=\"abc\", oauth_token=\"t%22k%20n\""
        );
    }

    #[test]
    fn redactor_replaces_raw_and_encoded_forms() {
        let redactor = Credentials::new("key/1234", "token-12").redactor();
        assert_eq!(
            redactor.redact("key/1234 key%2F1234 token-12, plain"),
            "<redacted> <redacted> <redacted>, plain"
        );
    }

    #[test]
    fn redactor_prefers_the_longest_secret() {
        let redactor = Redactor::new(["abcdefgh", "abcdefghijkl"]);
        assert_eq!(
            redactor.redact("xabcdefghijklx abcdefgh"),
            "x<redacted>x <redacted>"
        );
    }

    #[test]
    fn short_values_are_not_redacted() {
        // Regression: a one-letter token replaced every "t" in messages.
        let redactor = Redactor::new(["", "t", "k", "1234567"]);
        assert_eq!(
            redactor.redact("GET https://api.trello.com 1234567"),
            "GET https://api.trello.com 1234567"
        );
    }

    #[test]
    fn url_hides_query_user_info_and_path_secrets() {
        let redactor = Redactor::new(["tok12345"]);
        let url =
            Url::parse("https://u:p@files.example:8443/1/tokens/tok12345?sig=s&key=k#f").unwrap();
        assert_eq!(
            redactor.url(&url),
            "https://files.example:8443/1/tokens/<redacted>?<redacted>"
        );
        let plain = Url::parse("https://api.trello.com/1/boards/b1").unwrap();
        assert_eq!(redactor.url(&plain), "https://api.trello.com/1/boards/b1");
    }
}
