//! Request construction shared by every resource group.
//!
//! An [`ApiRequest`] is a complete description of one Trello call: method,
//! encoded path, query parameters, optional body, and the redirect and timeout
//! rules that apply to it. Building one does no I/O, so dry-run can render the
//! same value the live client sends.

use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use url::Url;

use crate::error::{CliError, Result};
use crate::inventory::{Method, ResponseKind, Route};

/// Characters encoded in a path segment: everything outside RFC 3986
/// `pchar`, plus `/`, `?`, `#`, and `%` so a value always stays one segment
/// and is never read as an escape.
const SEGMENT_ENCODE: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// A request body. Bytes are held in memory so a redirect or retry can resend them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestBody {
    pub content_type: String,
    pub bytes: Vec<u8>,
}

impl RequestBody {
    pub fn json(value: &serde_json::Value) -> Self {
        Self {
            content_type: "application/json".to_owned(),
            // Serializing a `Value` cannot fail.
            bytes: serde_json::to_vec(value).unwrap_or_default(),
        }
    }

    pub fn raw(content_type: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self {
            content_type: content_type.into(),
            bytes,
        }
    }
}

/// One Trello REST call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiRequest {
    method: Method,
    path: String,
    query: Vec<(String, String)>,
    body: Option<RequestBody>,
    cross_origin_redirect: bool,
    transfer: bool,
    /// Path arguments that are secrets, such as the token of a `tokens`
    /// command, raw and as encoded in the path, for the client's redactor.
    path_secrets: Vec<String>,
}

impl ApiRequest {
    /// A request for `template` (such as `/1/boards/{id}`), filling its
    /// placeholders in order from `args`. Each value is percent-encoded as a
    /// single path segment.
    pub fn new(method: Method, template: &str, args: &[&str]) -> Result<Self> {
        let mut args = args.iter();
        let (path, path_secrets) = expand(template, |name| {
            args.next()
                .copied()
                .ok_or_else(|| CliError::usage(format!("missing path argument {name}")))
        })?;
        if args.next().is_some() {
            return Err(CliError::usage(format!(
                "too many path arguments for {template}"
            )));
        }
        Ok(Self {
            method,
            path,
            query: Vec::new(),
            body: None,
            cross_origin_redirect: false,
            transfer: false,
            path_secrets,
        })
    }

    /// A request for an inventory route. Path parameters the command binds to
    /// a fixed value use it; the rest are filled in order from `args`.
    pub fn for_route(route: &Route, args: &[&str]) -> Result<Self> {
        let mut args = args.iter();
        let (path, path_secrets) = expand(&route.path, |name| {
            let param = route.path_params.iter().find(|p| p.name == name);
            match param.and_then(|p| p.value.as_deref()) {
                Some(fixed) => Ok(fixed),
                None => args
                    .next()
                    .copied()
                    .ok_or_else(|| CliError::usage(format!("missing argument <{name}>"))),
            }
        })?;
        if args.next().is_some() {
            return Err(CliError::usage(format!(
                "too many arguments for `trello {}`",
                route.command
            )));
        }
        Ok(Self {
            method: route.method,
            path,
            query: Vec::new(),
            body: None,
            cross_origin_redirect: route.response.cross_origin_redirect,
            transfer: route.response.kind == ResponseKind::Binary,
            path_secrets,
        })
    }

    /// Add a query parameter. Repeating a name sends repeated keys.
    pub fn query(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.query.push((name.into(), value.into()));
        self
    }

    /// Set a query parameter, replacing every value it already has.
    pub fn set_query(&mut self, name: &str, value: impl Into<String>) {
        self.query.retain(|(existing, _)| existing != name);
        self.query.push((name.to_owned(), value.into()));
    }

    pub fn body(mut self, body: RequestBody) -> Self {
        self.body = Some(body);
        self
    }

    /// Permit a cross-origin redirect for this read, as documented download
    /// routes require. Authorization is never sent across origins.
    pub fn allow_cross_origin_redirect(mut self) -> Self {
        self.cross_origin_redirect = true;
        self
    }

    /// Mark the request as a file transfer, which has a longer default timeout.
    pub fn transfer(mut self) -> Self {
        self.transfer = true;
        self
    }

    pub fn method(&self) -> Method {
        self.method
    }

    /// The percent-encoded path, starting with `/`.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Secret path arguments, raw and encoded, that diagnostics must redact.
    pub fn path_secrets(&self) -> &[String] {
        &self.path_secrets
    }

    pub fn query_pairs(&self) -> &[(String, String)] {
        &self.query
    }

    pub fn request_body(&self) -> Option<&RequestBody> {
        self.body.as_ref()
    }

    pub fn allows_cross_origin_redirect(&self) -> bool {
        self.cross_origin_redirect
    }

    pub fn is_transfer(&self) -> bool {
        self.transfer
    }

    /// Whether the method is safe to retry and to follow through any redirect.
    pub fn is_read(&self) -> bool {
        self.method == Method::Get
    }

    /// The full URL against `base`, which supplies scheme, host, and port.
    pub fn url(&self, base: &Url) -> Url {
        let mut url = base.clone();
        url.set_path(&self.path);
        url.set_query(None);
        url.set_fragment(None);
        if !self.query.is_empty() {
            url.query_pairs_mut().extend_pairs(&self.query);
        }
        url
    }
}

/// Replace each `{name}` segment of `template` with the encoded value `value`
/// returns for it.
fn expand<'a>(
    template: &str,
    mut value: impl FnMut(&str) -> Result<&'a str>,
) -> Result<(String, Vec<String>)> {
    let mut path = String::with_capacity(template.len());
    let mut secrets = Vec::new();
    for segment in template.split('/').skip(1) {
        path.push('/');
        match segment.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            Some(name) => {
                let raw = value(name)?;
                let encoded = encode_segment(name, raw)?;
                if is_secret_param(name) {
                    secrets.push(raw.to_owned());
                    secrets.push(encoded.clone());
                }
                path.push_str(&encoded);
            }
            None => path.push_str(segment),
        }
    }
    Ok((path, secrets))
}

/// Whether a path placeholder holds a credential. Trello's only one is the
/// `{token}` of the `tokens` routes.
pub(crate) fn is_secret_param(name: &str) -> bool {
    name.eq_ignore_ascii_case("token")
}

/// Encode a path argument as exactly one segment. Empty, `.`, and `..` are
/// rejected because URL parsing would drop or collapse them, even encoded.
fn encode_segment(name: &str, value: &str) -> Result<String> {
    if value.is_empty() || value == "." || value == ".." {
        return Err(CliError::usage(format!(
            "invalid value {value:?} for <{name}>: a path argument must not be empty, \".\", or \"..\""
        )));
    }
    Ok(utf8_percent_encode(value, SEGMENT_ENCODE).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ExitStatus;
    use crate::inventory;

    fn base() -> Url {
        Url::parse("https://api.trello.com").unwrap()
    }

    fn route(command: &str) -> &'static Route {
        inventory::embedded()
            .routes
            .iter()
            .find(|r| r.command == command)
            .unwrap()
    }

    #[test]
    fn path_arguments_are_encoded_as_single_segments() {
        let request = ApiRequest::new(
            Method::Get,
            "/1/cards/{id}/{field}",
            &["a b/c?d#e%f", "ünï"],
        )
        .unwrap();
        assert_eq!(
            request.path(),
            "/1/cards/a%20b%2Fc%3Fd%23e%25f/%C3%BCn%C3%AF"
        );
        assert_eq!(
            request.url(&base()).as_str(),
            "https://api.trello.com/1/cards/a%20b%2Fc%3Fd%23e%25f/%C3%BCn%C3%AF"
        );
    }

    #[test]
    fn token_path_arguments_are_kept_as_secrets() {
        let request =
            ApiRequest::for_route(route("tokens webhooks get"), &["tok en/1234", "w1"]).unwrap();
        assert_eq!(request.path(), "/1/tokens/tok%20en%2F1234/webhooks/w1");
        assert_eq!(request.path_secrets(), ["tok en/1234", "tok%20en%2F1234"]);

        let other = ApiRequest::for_route(route("webhooks get"), &["w1"]).unwrap();
        assert!(other.path_secrets().is_empty());
    }

    #[test]
    fn dot_segments_and_empty_ids_are_usage_errors() {
        for value in ["", ".", ".."] {
            let error = ApiRequest::new(Method::Get, "/1/boards/{id}", &[value]).unwrap_err();
            assert_eq!(error.status(), ExitStatus::Usage, "{value:?}");
            assert!(error.to_string().contains("<id>"), "{error}");
        }
    }

    #[test]
    fn argument_count_must_match_the_template() {
        let missing = ApiRequest::new(Method::Get, "/1/boards/{id}", &[]).unwrap_err();
        assert_eq!(missing.status(), ExitStatus::Usage);
        let extra = ApiRequest::new(Method::Get, "/1/boards/{id}", &["a", "b"]).unwrap_err();
        assert_eq!(extra.status(), ExitStatus::Usage);
    }

    #[test]
    fn query_keeps_order_and_repeated_keys() {
        let request = ApiRequest::new(Method::Get, "/1/search", &[])
            .unwrap()
            .query("query", "a b&c")
            .query("modelTypes", "cards")
            .query("modelTypes", "boards");
        let url = request.url(&base());
        assert_eq!(
            url.query(),
            Some("query=a+b%26c&modelTypes=cards&modelTypes=boards")
        );
        let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        assert_eq!(pairs, request.query_pairs());
    }

    #[test]
    fn set_query_replaces_every_value() {
        let mut request = ApiRequest::new(Method::Get, "/1/search", &[])
            .unwrap()
            .query("a", "1")
            .query("b", "2")
            .query("a", "3");
        request.set_query("a", "4");
        assert_eq!(
            request.query_pairs(),
            [
                ("b".to_owned(), "2".to_owned()),
                ("a".to_owned(), "4".to_owned())
            ]
        );
    }

    #[test]
    fn default_boards_route_binds_the_current_member() {
        let request = ApiRequest::for_route(route("boards list"), &[])
            .unwrap()
            .query("fields", "name,url");
        assert_eq!(request.method(), Method::Get);
        let url = request.url(&base());
        assert_eq!(url.path(), "/1/members/me/boards");
        let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        assert_eq!(pairs, [("fields".to_owned(), "name,url".to_owned())]);
        assert!(!request.is_transfer() && !request.allows_cross_origin_redirect());
    }

    #[test]
    fn download_routes_are_transfers_with_cross_origin_redirects() {
        let request =
            ApiRequest::for_route(route("boards exports download"), &["b1", "e1"]).unwrap();
        assert_eq!(request.path(), "/1/boards/b1/exports/e1/download");
        assert!(request.is_transfer());
        assert!(request.allows_cross_origin_redirect());
    }

    #[test]
    fn route_argument_count_is_checked() {
        let error = ApiRequest::for_route(route("boards exports download"), &["b1"]).unwrap_err();
        assert!(error.to_string().contains("<idExport>"), "{error}");
        let error = ApiRequest::for_route(route("boards list"), &["x"]).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Usage);
    }

    #[test]
    fn json_body_sets_media_type() {
        let body = RequestBody::json(&serde_json::json!({"name": "Card"}));
        assert_eq!(body.content_type, "application/json");
        assert_eq!(body.bytes, br#"{"name":"Card"}"#);
    }
}
