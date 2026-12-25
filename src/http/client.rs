//! The TLS transport: sends an [`ApiRequest`], follows the redirect rules, and
//! retries reads (README.md, "Network behavior").
//!
//! The client is synchronous for callers. Internally it drives async
//! `reqwest` on a current-thread runtime so each attempt, including every
//! redirect hop and the body transfer, runs under one deadline.

use std::error::Error as StdError;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, LOCATION, RETRY_AFTER};
use url::{Origin, Url};

use crate::error::{CliError, ExitStatus, Result};
use crate::http::credentials::{Credentials, Redactor};
use crate::http::request::ApiRequest;
use crate::http::response::{ApiResponse, media_type, status_error};
use crate::http::retry::{self, RetryAfter};
use crate::inventory::Method;

/// Where REST requests start.
pub const API_BASE: &str = "https://api.trello.com";
/// Redirects followed per attempt before the request fails.
pub const MAX_REDIRECTS: usize = 5;
/// Environment variable naming a PEM bundle of extra trust roots.
pub const CA_BUNDLE_ENV: &str = "TRELLO_CA_BUNDLE";

const USER_AGENT: &str = concat!("trello-cli/", env!("CARGO_PKG_VERSION"));
const AMBIGUOUS_MUTATION: &str = "the request may have reached Trello; verify whether the operation completed before retrying it";

/// Connection limits; flags override the defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkSettings {
    pub connect_timeout: Duration,
    /// Deadline for one attempt including the body; `None` uses the default
    /// for the kind of request.
    pub timeout: Option<Duration>,
    /// Retries after the first attempt, for reads only.
    pub retries: u32,
}

impl NetworkSettings {
    pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
    pub const DEFAULT_TRANSFER_TIMEOUT: Duration = Duration::from_secs(300);
    pub const DEFAULT_RETRIES: u32 = 2;

    /// The deadline for one attempt of a request.
    pub fn attempt_timeout(&self, transfer: bool) -> Duration {
        self.timeout.unwrap_or(if transfer {
            Self::DEFAULT_TRANSFER_TIMEOUT
        } else {
            Self::DEFAULT_TIMEOUT
        })
    }
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            connect_timeout: Self::DEFAULT_CONNECT_TIMEOUT,
            timeout: None,
            retries: Self::DEFAULT_RETRIES,
        }
    }
}

/// How to build an [`HttpClient`].
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// Scheme, host, and port requests start at.
    pub base_url: Url,
    pub network: NetworkSettings,
    /// PEM bundle whose roots are added to the platform trust store.
    pub ca_bundle: Option<PathBuf>,
    /// Whether `HTTPS_PROXY`, `NO_PROXY`, and related variables apply.
    pub env_proxy: bool,
}

impl ClientOptions {
    pub fn new(network: NetworkSettings) -> Self {
        Self {
            // A constant that is known to parse.
            base_url: Url::parse(API_BASE).expect("API_BASE is a valid URL"),
            network,
            ca_bundle: None,
            env_proxy: true,
        }
    }

    /// Options with the CA bundle from `TRELLO_CA_BUNDLE`, read through
    /// `env`. An empty value counts as unset.
    pub fn from_env(network: NetworkSettings, env: impl Fn(&str) -> Option<OsString>) -> Self {
        Self {
            ca_bundle: env(CA_BUNDLE_ENV)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from),
            ..Self::new(network)
        }
    }
}

type Pause = Arc<dyn Fn(Duration) + Send + Sync>;

/// Sends Trello REST requests.
pub struct HttpClient {
    runtime: tokio::runtime::Runtime,
    client: reqwest::Client,
    base: Url,
    network: NetworkSettings,
    pause: Pause,
}

impl std::fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpClient")
            .field("base", &self.base.as_str())
            .field("network", &self.network)
            .finish_non_exhaustive()
    }
}

impl HttpClient {
    pub fn new(options: ClientOptions) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| CliError::local("cannot start the HTTP runtime").with_source(error))?;
        let mut builder = reqwest::Client::builder()
            // Redirects are followed by hand to apply the specification's rules.
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(options.network.connect_timeout)
            .user_agent(USER_AGENT);
        if !options.env_proxy {
            builder = builder.no_proxy();
        }
        if let Some(path) = &options.ca_bundle {
            builder = builder.tls_certs_merge(load_ca_bundle(path)?);
        }
        let client = {
            let _guard = runtime.enter();
            builder.build().map_err(|error| {
                let message = match &options.ca_bundle {
                    Some(path) => format!("cannot use CA bundle {}", path.display()),
                    None => "cannot initialize the HTTP client".to_owned(),
                };
                CliError::local(message).with_source(error)
            })?
        };
        Ok(Self {
            runtime,
            client,
            base: options.base_url,
            network: options.network,
            pause: Arc::new(std::thread::sleep),
        })
    }

    /// Replace how the client waits between retries, so tests can record
    /// delays instead of sleeping.
    #[cfg(test)]
    pub(crate) fn with_pause(mut self, pause: impl Fn(Duration) + Send + Sync + 'static) -> Self {
        self.pause = Arc::new(pause);
        self
    }

    /// Send `request`, retrying reads, and return the successful response.
    ///
    /// Errors map to exit codes: 3 for rejected credentials or permissions,
    /// 4 for other Trello failures, and 5 for network, timeout, TLS, and
    /// redirect failures. Messages never contain the credentials.
    pub fn send(
        &self,
        request: &ApiRequest,
        credentials: Option<&Credentials>,
    ) -> Result<ApiResponse> {
        self.exchange(request, credentials, None)
    }

    /// Send `request` and stream a successful response body into `sink`
    /// instead of reading it into memory. The returned response has an
    /// empty body.
    ///
    /// Reads are retried as [`send`](Self::send) retries them, but only
    /// when `sink` can start over: a retry first calls
    /// [`DownloadSink::restart`], and a sink that has already passed bytes
    /// on ends the download with the original error.
    pub fn download(
        &self,
        request: &ApiRequest,
        credentials: Option<&Credentials>,
        sink: &mut dyn DownloadSink,
    ) -> Result<ApiResponse> {
        self.exchange(request, credentials, Some(sink))
    }

    fn exchange(
        &self,
        request: &ApiRequest,
        credentials: Option<&Credentials>,
        mut sink: Option<&mut dyn DownloadSink>,
    ) -> Result<ApiResponse> {
        // A token passed as a path argument may not be the configured one.
        let redactor = Redactor::new(
            credentials
                .into_iter()
                .flat_map(Credentials::secrets)
                .chain(request.path_secrets().iter().map(String::as_str)),
        );
        let deadline = self.network.attempt_timeout(request.is_transfer());
        let url = request.url(&self.base);
        let label = format!("{} {}", request.method(), redactor.url(&url));
        let mut attempts: u32 = 0;
        loop {
            attempts += 1;
            let attempt_sink = sink.as_deref_mut();
            let outcome = self.runtime.block_on(async {
                tokio::time::timeout(
                    deadline,
                    self.attempt(request, &url, credentials, &redactor, attempt_sink),
                )
                .await
            });
            let failure = match outcome {
                Ok(Ok(reply)) if (200..300).contains(&reply.status) => {
                    return Ok(ApiResponse {
                        status: reply.status,
                        media_type: reply.media_type,
                        body: reply.body,
                    });
                }
                Ok(Ok(reply)) => Failure::Status(reply),
                Ok(Err(failure)) => failure,
                Err(_) => Failure::Transient {
                    error: CliError::new(
                        ExitStatus::Network,
                        format!("{label} failed: timed out after {}", seconds(deadline)),
                    ),
                    sent: true,
                },
            };
            let mut can_retry = request.is_read() && attempts <= self.network.retries;
            let would_retry = match &failure {
                Failure::Status(reply) => retry::is_retryable_status(reply.status),
                Failure::Transient { .. } => true,
                Failure::Fatal(_) => false,
            };
            // A download is retried only if its sink can start over.
            let mut stuck: Option<String> = None;
            if can_retry
                && would_retry
                && let Some(sink) = sink.as_mut()
                && let Err(reason) = sink.restart()
            {
                can_retry = false;
                stuck = Some(reason);
            }
            let with_stuck = |error: CliError| match &stuck {
                Some(reason) => error.with_note(reason.clone()),
                None => error,
            };
            let wait = match failure {
                Failure::Status(reply) => {
                    let retryable = retry::is_retryable_status(reply.status);
                    let requested = reply
                        .retry_after
                        .as_deref()
                        .filter(|_| retryable)
                        .and_then(|value| retry::parse_retry_after(value, SystemTime::now()));
                    if let Some(RetryAfter::TooLong(wait)) = requested {
                        return Err(CliError::new(
                            ExitStatus::Api,
                            format!(
                                "{label} failed: Trello asked to wait {} before retrying, longer than the {} limit",
                                seconds(wait),
                                seconds(retry::MAX_RETRY_AFTER)
                            ),
                        ));
                    }
                    if !(retryable && can_retry) {
                        let error = status_error(
                            reply.status,
                            reply.media_type.as_deref(),
                            &reply.body,
                            &redactor,
                        );
                        return Err(with_stuck(finish(
                            error,
                            request,
                            attempts,
                            matches!(reply.status, 500 | 502 | 504),
                        )));
                    }
                    match requested {
                        Some(RetryAfter::Wait(wait)) => wait,
                        _ => retry::backoff(attempts - 1, retry::jitter()),
                    }
                }
                Failure::Transient { error, sent } => {
                    if !can_retry {
                        return Err(with_stuck(finish(error, request, attempts, sent)));
                    }
                    retry::backoff(attempts - 1, retry::jitter())
                }
                Failure::Fatal(error) => return Err(error),
            };
            (self.pause)(wait);
        }
    }

    /// One attempt: the request and any redirects it is allowed to follow.
    async fn attempt(
        &self,
        request: &ApiRequest,
        start: &Url,
        credentials: Option<&Credentials>,
        redactor: &Redactor,
        sink: Option<&mut (dyn DownloadSink + '_)>,
    ) -> std::result::Result<Reply, Failure> {
        let origin = start.origin();
        let mut url = start.clone();
        let mut authorize = true;
        let mut redirects = 0;
        loop {
            let mut builder = self
                .client
                .request(reqwest_method(request.method()), url.clone());
            if let Some(credentials) = credentials.filter(|_| authorize) {
                builder = builder.header(AUTHORIZATION, authorization(credentials)?);
            }
            if let Some(body) = request.request_body() {
                builder = builder
                    .header(CONTENT_TYPE, body.content_type.as_str())
                    .body(body.bytes.clone());
            }
            let label = || format!("{} {}", request.method(), redactor.url(&url));
            let response = builder
                .send()
                .await
                .map_err(|error| classify(&error, &label(), redactor))?;
            let status = response.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                redirects += 1;
                let target = follow(
                    request,
                    &url,
                    &origin,
                    status,
                    response.headers(),
                    redirects,
                    redactor,
                )
                .map_err(Failure::Fatal)?;
                // Authorization goes only to the original Trello origin.
                authorize = target.origin() == origin;
                url = target;
                continue;
            }
            let header = |name| {
                response
                    .headers()
                    .get(name)
                    .and_then(|value: &HeaderValue| value.to_str().ok())
                    .map(str::to_owned)
            };
            let media_type = header(CONTENT_TYPE).map(|value| media_type(&value));
            let retry_after = header(RETRY_AFTER);
            if let (Some(sink), true) = (sink, (200..300).contains(&status)) {
                let mut response = response;
                while let Some(chunk) = response
                    .chunk()
                    .await
                    .map_err(|error| classify(&error, &label(), redactor))?
                {
                    sink.write(&chunk).map_err(Failure::Fatal)?;
                }
                return Ok(Reply {
                    status,
                    media_type,
                    retry_after,
                    body: Vec::new(),
                });
            }
            let body = response
                .bytes()
                .await
                .map_err(|error| classify(&error, &label(), redactor))?;
            return Ok(Reply {
                status,
                media_type,
                retry_after,
                body: body.to_vec(),
            });
        }
    }
}

/// Where [`HttpClient::download`] writes a successful response body.
pub trait DownloadSink {
    /// Prepare for another attempt, discarding what a failed one wrote.
    /// Returns why that is impossible, for example because bytes already
    /// reached stdout.
    fn restart(&mut self) -> std::result::Result<(), String>;
    /// Take the next chunk of the body. A failure ends the download.
    fn write(&mut self, chunk: &[u8]) -> Result<()>;
}

/// A response with any status, read in full.
#[derive(Debug)]
struct Reply {
    status: u16,
    media_type: Option<String>,
    retry_after: Option<String>,
    body: Vec<u8>,
}

#[derive(Debug)]
enum Failure {
    /// Trello answered with a status that is not a success.
    Status(Reply),
    /// A timeout or transient connection failure. `sent` is true when the
    /// request may have reached the server.
    Transient { error: CliError, sent: bool },
    /// A failure that retrying cannot fix.
    Fatal(CliError),
}

/// Add advice to a final error: how many attempts were made, or for a
/// mutation that may have been applied, to verify it before retrying.
fn finish(error: CliError, request: &ApiRequest, attempts: u32, ambiguous: bool) -> CliError {
    if !request.is_read() && ambiguous {
        error.with_note(AMBIGUOUS_MUTATION)
    } else if attempts > 1 {
        error.with_note(format!("gave up after {attempts} attempts"))
    } else {
        error
    }
}

fn reqwest_method(method: Method) -> reqwest::Method {
    match method {
        Method::Get => reqwest::Method::GET,
        Method::Post => reqwest::Method::POST,
        Method::Put => reqwest::Method::PUT,
        Method::Delete => reqwest::Method::DELETE,
    }
}

fn authorization(credentials: &Credentials) -> std::result::Result<HeaderValue, Failure> {
    let mut value = HeaderValue::from_str(&credentials.authorization()).map_err(|_| {
        // Percent-encoding leaves only visible ASCII, so this is unreachable
        // in practice; the message must not include the value.
        Failure::Fatal(CliError::new(
            ExitStatus::Auth,
            "the API key or token cannot be sent in a header",
        ))
    })?;
    value.set_sensitive(true);
    Ok(value)
}

/// Check a redirect against the rules and return its target.
fn follow(
    request: &ApiRequest,
    current: &Url,
    origin: &Origin,
    status: u16,
    headers: &HeaderMap,
    redirects: usize,
    redactor: &Redactor,
) -> Result<Url> {
    let from = redactor.url(current);
    let rejected = |reason: String| {
        CliError::new(
            ExitStatus::Network,
            format!(
                "rejected redirect from {} {from}: {reason}",
                request.method()
            ),
        )
    };
    if redirects > MAX_REDIRECTS {
        return Err(rejected(format!("more than {MAX_REDIRECTS} redirects")));
    }
    let target = headers
        .get(LOCATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|location| current.join(location).ok())
        .ok_or_else(|| rejected(format!("{status} response has no valid Location")))?;
    let to = redactor.url(&target);
    if !matches!(target.scheme(), "https" | "http") {
        return Err(rejected(format!("unsupported scheme in {to}")));
    }
    if current.scheme() == "https" && target.scheme() != "https" {
        return Err(rejected(format!("HTTPS downgrade to {to}")));
    }
    let same_origin = target.origin() == *origin;
    if request.is_read() {
        if !same_origin && !request.allows_cross_origin_redirect() {
            return Err(rejected(format!("cross-origin redirect to {to}")));
        }
    } else if !same_origin {
        return Err(rejected(format!("cross-origin redirect to {to}")));
    } else if !matches!(status, 307 | 308) {
        return Err(rejected(format!(
            "{status} redirect to {to} would change the request; only 307 and 308 are followed for {}",
            request.method()
        )));
    }
    Ok(target)
}

/// Map a transport error to a failure, with a redacted message.
fn classify(error: &reqwest::Error, label: &str, redactor: &Redactor) -> Failure {
    let cause = redactor.redact(&describe(error));
    let network = |what: &str| {
        CliError::new(
            ExitStatus::Network,
            format!("{label} failed: {what}: {cause}"),
        )
    };
    if is_tls_failure(error) {
        Failure::Fatal(network("TLS failure"))
    } else if error.is_connect() {
        // Includes connect timeouts: the request was never sent.
        Failure::Transient {
            error: network("cannot connect"),
            sent: false,
        }
    } else if error.is_timeout() {
        Failure::Transient {
            error: network("timed out"),
            sent: true,
        }
    } else if error.is_request() || error.is_body() || error.is_decode() {
        // A body cut short, such as by a dropped connection, is reported
        // as a decode error.
        Failure::Transient {
            error: network("connection failed"),
            sent: true,
        }
    } else {
        Failure::Fatal(network("request failed"))
    }
}

/// The error and its causes, without URLs.
fn describe(error: &reqwest::Error) -> String {
    let mut text = String::new();
    let mut current: Option<&(dyn StdError + 'static)> = error.source();
    // reqwest's own message repeats the URL, which may hold secrets; its
    // causes carry the detail.
    let _ = write!(
        text,
        "{}",
        if error.is_timeout() {
            "operation timed out"
        } else {
            "transport error"
        }
    );
    while let Some(cause) = current {
        let message = cause.to_string();
        if !text.ends_with(&message) {
            let _ = write!(text, ": {message}");
        }
        current = cause.source();
    }
    text
}

/// Whether a rustls error appears anywhere in the chain. Certificate and
/// handshake failures are terminal, never retried.
fn is_tls_failure(error: &(dyn StdError + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(error) = current {
        if error.is::<rustls::Error>() {
            return true;
        }
        // `io::Error::source` skips the error it wraps, and the TLS stack
        // wraps rustls errors in nested `io::Error`s, so descend into it.
        current = match error.downcast_ref::<std::io::Error>() {
            Some(io) => match io.get_ref() {
                Some(inner) => Some(inner as &(dyn StdError + 'static)),
                None => None,
            },
            None => error.source(),
        };
    }
    false
}

/// Read a PEM bundle of trust roots. Unreadable, invalid, or empty bundles
/// are local errors (exit 1).
fn load_ca_bundle(path: &Path) -> Result<Vec<reqwest::Certificate>> {
    let invalid = |reason: &str| {
        CliError::local(format!(
            "invalid CA bundle {} ({CA_BUNDLE_ENV}): {reason}",
            path.display()
        ))
    };
    let pem = std::fs::read(path).map_err(|error| {
        CliError::local(format!(
            "cannot read CA bundle {} ({CA_BUNDLE_ENV})",
            path.display()
        ))
        .with_source(error)
    })?;
    let certificates =
        reqwest::Certificate::from_pem_bundle(&pem).map_err(|error| invalid(&error.to_string()))?;
    if certificates.is_empty() {
        return Err(invalid("no PEM certificates found"));
    }
    Ok(certificates)
}

fn seconds(duration: Duration) -> String {
    let millis = duration.as_millis();
    if millis.is_multiple_of(1000) {
        format!("{} s", millis / 1000)
    } else {
        format!("{} ms", millis)
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
