//! The download path against a scripted local server.

use std::path::Path;

use super::*;
use crate::http::test_server::{Reply, TestServer};
use crate::http::{Credentials, NetworkSettings};

fn client_for(server: &TestServer, retries: u32) -> HttpClient {
    let network = NetworkSettings {
        connect_timeout: std::time::Duration::from_secs(2),
        timeout: Some(std::time::Duration::from_secs(5)),
        retries,
    };
    HttpClient::new(ClientOptions {
        base_url: server.url(),
        env_proxy: false,
        ..ClientOptions::new(network)
    })
    .unwrap()
    .with_pause(|_| {})
}

fn export_request() -> ApiRequest {
    let route = inventory::embedded()
        .routes
        .iter()
        .find(|route| route.command == "boards exports download")
        .unwrap();
    ApiRequest::for_route(route, &["b1", "e1"]).unwrap()
}

fn names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

fn binary(body: &str) -> Reply {
    Reply::new(200)
        .header("Content-Type", "application/octet-stream")
        .body(body)
}

#[test]
fn file_downloads_publish_the_retried_bytes_only() {
    let server = TestServer::start(vec![
        binary("partial-and-more").truncate(7),
        binary("{\"export\":1}"),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("export.json");
    let credentials = Credentials::new("k", "t");

    download_to(
        &client_for(&server, 2),
        &export_request(),
        Some(&credentials),
        &Destination::File(path.clone()),
    )
    .unwrap();

    assert_eq!(std::fs::read(&path).unwrap(), b"{\"export\":1}");
    assert_eq!(names(dir.path()), ["export.json"]);
    assert_eq!(
        server.received()[0].target,
        "/1/boards/b1/exports/e1/download"
    );
}

#[test]
fn failed_file_downloads_remove_the_staged_bytes() {
    let server = TestServer::start(vec![binary("partial-and-more").truncate(7)]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("export.json");

    let error = download_to(
        &client_for(&server, 0),
        &export_request(),
        None,
        &Destination::File(path),
    )
    .unwrap_err();

    assert_eq!(error.status(), ExitStatus::Network);
    assert!(names(dir.path()).is_empty());
}
