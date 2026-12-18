//! Shared HTTP client for Trello REST requests.
//!
//! - [`ApiRequest`] builds the method, encoded path, query, and body for a
//!   route without I/O, so dry-run and live execution share it.
//! - [`HttpClient`] sends it over TLS, applies the redirect and retry rules,
//!   and decodes the response into an [`ApiResponse`].
//! - [`Credentials`] travel in the `Authorization` header and are redacted
//!   from every diagnostic the client produces.

mod client;
mod credentials;
mod request;
mod response;
mod retry;
#[cfg(test)]
pub(crate) mod test_server;

pub use client::{
    API_BASE, CA_BUNDLE_ENV, ClientOptions, DownloadSink, HttpClient, MAX_REDIRECTS,
    NetworkSettings,
};
pub use credentials::{Credentials, REDACTED, Redactor, Secret};
pub use request::{ApiRequest, RequestBody};
pub use response::ApiResponse;
