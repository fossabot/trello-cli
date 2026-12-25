//! Client behavior against a scripted local server: request construction on
//! the wire, decoding, status mapping, retries, timeouts, and redirects.

use std::sync::Mutex;

use serde_json::json;

use super::*;
use crate::http::REDACTED;
use crate::http::request::RequestBody;
use crate::http::test_server::{Received, Reply, TestServer};

const KEY: &str = "key-0123456789";
const TOKEN: &str = "token-abcdefghij";

fn credentials() -> Credentials {
    Credentials::new(KEY, TOKEN)
}

fn network(retries: u32) -> NetworkSettings {
    NetworkSettings {
        connect_timeout: Duration::from_secs(2),
        timeout: Some(Duration::from_secs(5)),
        retries,
    }
}

/// A client for `server` that records retry delays instead of sleeping.
fn client_for(base: Url, network: NetworkSettings) -> (HttpClient, Arc<Mutex<Vec<Duration>>>) {
    let options = ClientOptions {
        base_url: base,
        env_proxy: false,
        ..ClientOptions::new(network)
    };
    let delays = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&delays);
    let client = HttpClient::new(options)
        .unwrap()
        .with_pause(move |delay| log.lock().unwrap().push(delay));
    (client, delays)
}

fn get(path: &str) -> ApiRequest {
    ApiRequest::new(Method::Get, path, &[]).unwrap()
}

fn post(path: &str) -> ApiRequest {
    ApiRequest::new(Method::Post, path, &[]).unwrap()
}

fn assert_secret_free(text: &str) {
    assert!(!text.contains(KEY) && !text.contains(TOKEN), "{text}");
}

fn only(received: &[Received]) -> &Received {
    assert_eq!(received.len(), 1, "{received:#?}");
    &received[0]
}

#[test]
fn sends_method_path_query_and_authorization() {
    let server = TestServer::start(vec![Reply::json(200, r#"[{"name":"B","url":"u"}]"#)]);
    let (client, _) = client_for(server.url(), network(2));
    let request = ApiRequest::new(Method::Get, "/1/members/{id}/boards", &["me"])
        .unwrap()
        .query("fields", "name,url");

    let response = client.send(&request, Some(&credentials())).unwrap();

    assert_eq!(response.status, 200);
    assert_eq!(
        response.decode().unwrap(),
        json!([{"name": "B", "url": "u"}])
    );
    let received = server.received();
    let request = only(&received);
    assert_eq!(request.method, "GET");
    assert_eq!(request.target, "/1/members/me/boards?fields=name%2Curl");
    assert_eq!(
        request.header("authorization"),
        Some(format!("OAuth oauth_consumer_key=\"{KEY}\", oauth_token=\"{TOKEN}\"").as_str())
    );
    assert!(
        request
            .header("user-agent")
            .unwrap()
            .starts_with("trello-cli/")
    );
    assert_secret_free(&request.target);
}

#[test]
fn sends_without_authorization_when_no_credentials_are_given() {
    let server = TestServer::start(vec![Reply::json(200, "{}")]);
    let (client, _) = client_for(server.url(), network(0));
    client.send(&get("/1/emoji"), None).unwrap();
    assert_eq!(only(&server.received()).header("authorization"), None);
}

#[test]
fn sends_json_body_with_content_type() {
    let server = TestServer::start(vec![Reply::json(200, r#"{"id":"c1"}"#)]);
    let (client, _) = client_for(server.url(), network(2));
    let request = post("/1/cards")
        .query("idList", "l1")
        .body(RequestBody::json(&json!({"name": "Card"})));

    let response = client.send(&request, Some(&credentials())).unwrap();

    assert_eq!(response.decode().unwrap(), json!({"id": "c1"}));
    let received = server.received();
    let request = only(&received);
    assert_eq!(request.method, "POST");
    assert_eq!(request.target, "/1/cards?idList=l1");
    assert_eq!(request.header("content-type"), Some("application/json"));
    assert_eq!(request.body, br#"{"name":"Card"}"#);
}

#[test]
fn empty_and_text_responses_decode() {
    let server = TestServer::start(vec![
        Reply::new(200),
        Reply::new(200)
            .header("Content-Type", "text/plain")
            .body("done"),
    ]);
    let (client, _) = client_for(server.url(), network(0));
    let empty = client.send(&get("/1/a"), None).unwrap();
    assert_eq!(empty.decode().unwrap(), serde_json::Value::Null);
    let text = client.send(&get("/1/b"), None).unwrap();
    assert_eq!(text.decode().unwrap(), json!("done"));
}

#[test]
fn rejected_credentials_exit_3_with_redacted_detail() {
    let server = TestServer::start(vec![
        Reply::new(401).body(&format!("invalid token {TOKEN} for key {KEY}")),
    ]);
    let (client, delays) = client_for(server.url(), network(2));

    let error = client
        .send(&get("/1/members/me"), Some(&credentials()))
        .unwrap_err();

    assert_eq!(error.status(), ExitStatus::Auth);
    let message = error.to_string();
    assert_secret_free(&message);
    assert!(message.contains("401 Unauthorized"), "{message}");
    assert!(
        message.contains(&format!("invalid token {REDACTED}")),
        "{message}"
    );
    assert!(delays.lock().unwrap().is_empty(), "401 is not retried");
}

#[test]
fn secrets_in_the_path_are_redacted_from_errors() {
    let server = TestServer::start(vec![Reply::new(404).body("not found")]);
    let (client, _) = client_for(server.url(), network(0));
    let request = ApiRequest::new(Method::Delete, "/1/tokens/{token}", &[TOKEN]).unwrap();

    let error = client.send(&request, Some(&credentials())).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Api);
    assert_secret_free(&error.to_string());

    // Network failures name the URL; it must be redacted too.
    let (offline, _) = client_for(closed_port(), network(0));
    let error = offline.send(&request, Some(&credentials())).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Network);
    let message = error.to_string();
    assert_secret_free(&message);
    assert!(
        message.contains(&format!("/1/tokens/{REDACTED}")),
        "{message}"
    );
}

#[test]
fn a_token_path_argument_other_than_the_configured_one_is_redacted() {
    // `trello tokens get <token>` may inspect a token the profile does not use.
    const OTHER: &str = "other-token-0123456789";
    let server = TestServer::start(vec![Reply::json(
        400,
        &format!(r#"{{"message":"invalid token {OTHER}"}}"#),
    )]);
    let (client, _) = client_for(server.url(), network(0));
    let request = ApiRequest::new(Method::Get, "/1/tokens/{token}", &[OTHER]).unwrap();

    let message = client
        .send(&request, Some(&credentials()))
        .unwrap_err()
        .to_string();
    assert!(!message.contains(OTHER), "{message}");
    assert!(
        message.contains(&format!("invalid token {REDACTED}")),
        "{message}"
    );

    let (offline, _) = client_for(closed_port(), network(0));
    let message = offline.send(&request, None).unwrap_err().to_string();
    assert!(!message.contains(OTHER), "{message}");
    assert!(
        message.contains(&format!("/1/tokens/{REDACTED}")),
        "{message}"
    );
}

#[test]
fn other_api_failures_exit_4_with_trello_message() {
    let server = TestServer::start(vec![Reply::json(400, r#"{"message":"invalid id"}"#)]);
    let (client, _) = client_for(server.url(), network(2));
    let error = client.send(&get("/1/boards/x"), None).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Api);
    assert!(
        error.to_string().ends_with("(400 Bad Request): invalid id"),
        "{error}"
    );
}

#[test]
fn reads_retry_transient_statuses_with_backoff() {
    let server = TestServer::start(vec![
        Reply::new(503),
        Reply::new(502),
        Reply::json(200, r#"{"ok":true}"#),
    ]);
    let (client, delays) = client_for(server.url(), network(2));

    let response = client
        .send(&get("/1/boards/b1"), Some(&credentials()))
        .unwrap();

    assert_eq!(response.decode().unwrap(), json!({"ok": true}));
    assert_eq!(server.received().len(), 3);
    let delays = delays.lock().unwrap();
    assert_eq!(delays.len(), 2);
    let ms: Vec<u128> = delays.iter().map(Duration::as_millis).collect();
    assert!((125..=250).contains(&ms[0]), "{ms:?}");
    assert!((250..=500).contains(&ms[1]), "{ms:?}");
}

#[test]
fn reads_give_up_after_the_retry_budget() {
    let server = TestServer::start(vec![Reply::new(500), Reply::new(500), Reply::new(500)]);
    let (client, delays) = client_for(server.url(), network(2));

    let error = client.send(&get("/1/boards/b1"), None).unwrap_err();

    assert_eq!(error.status(), ExitStatus::Api);
    assert!(
        error.to_string().contains("gave up after 3 attempts"),
        "{error}"
    );
    assert_eq!(server.received().len(), 3);
    assert_eq!(delays.lock().unwrap().len(), 2);
}

#[test]
fn zero_retries_makes_one_attempt() {
    let server = TestServer::start(vec![Reply::new(503), Reply::json(200, "{}")]);
    let (client, _) = client_for(server.url(), network(0));
    let error = client.send(&get("/1/boards/b1"), None).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Api);
    assert_eq!(server.received().len(), 1);
}

#[test]
fn client_errors_are_not_retried() {
    let server = TestServer::start(vec![Reply::new(404), Reply::json(200, "{}")]);
    let (client, delays) = client_for(server.url(), network(2));
    client.send(&get("/1/boards/b1"), None).unwrap_err();
    assert_eq!(server.received().len(), 1);
    assert!(delays.lock().unwrap().is_empty());
}

#[test]
fn mutations_are_not_retried_and_ask_for_verification() {
    let server = TestServer::start(vec![Reply::new(502), Reply::json(200, "{}")]);
    let (client, delays) = client_for(server.url(), network(2));

    let error = client
        .send(&post("/1/cards"), Some(&credentials()))
        .unwrap_err();

    assert_eq!(error.status(), ExitStatus::Api);
    assert!(
        error
            .to_string()
            .contains("verify whether the operation completed"),
        "{error}"
    );
    assert_eq!(server.received().len(), 1);
    assert!(delays.lock().unwrap().is_empty());
}

#[test]
fn rate_limited_mutation_is_not_ambiguous() {
    let server = TestServer::start(vec![Reply::new(429)]);
    let (client, _) = client_for(server.url(), network(2));
    let error = client.send(&post("/1/cards"), None).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Api);
    assert!(error.to_string().contains("rate limit"), "{error}");
    assert!(!error.to_string().contains("verify"), "{error}");
}

#[test]
fn retry_after_is_honored() {
    let server = TestServer::start(vec![
        Reply::new(429).header("Retry-After", "3"),
        Reply::json(200, "[]"),
    ]);
    let (client, delays) = client_for(server.url(), network(2));
    client.send(&get("/1/boards/b1"), None).unwrap();
    assert_eq!(*delays.lock().unwrap(), [Duration::from_secs(3)]);
}

#[test]
fn retry_after_beyond_the_limit_is_a_rate_limit_failure() {
    let server = TestServer::start(vec![
        Reply::new(429).header("Retry-After", "120"),
        Reply::json(200, "[]"),
    ]);
    let (client, delays) = client_for(server.url(), network(2));

    let error = client.send(&get("/1/boards/b1"), None).unwrap_err();

    assert_eq!(error.status(), ExitStatus::Api);
    assert!(error.to_string().contains("wait 120 s"), "{error}");
    assert_eq!(server.received().len(), 1);
    assert!(delays.lock().unwrap().is_empty());
}

#[test]
fn exhausted_rate_limit_exits_4() {
    let server = TestServer::start(vec![
        Reply::new(429).header("Retry-After", "0"),
        Reply::new(429).header("Retry-After", "0"),
    ]);
    let (client, _) = client_for(server.url(), network(1));
    let error = client.send(&get("/1/boards/b1"), None).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Api);
    assert!(error.to_string().contains("rate limit exceeded"), "{error}");
}

#[test]
fn attempts_time_out_including_the_response_and_retry() {
    let slow = Duration::from_secs(3);
    let server = TestServer::start(vec![
        Reply::json(200, "{}").delay(slow),
        Reply::json(200, "{}").delay(slow),
    ]);
    let settings = NetworkSettings {
        timeout: Some(Duration::from_millis(200)),
        ..network(1)
    };
    let (client, delays) = client_for(server.url(), settings);

    let started = std::time::Instant::now();
    let error = client.send(&get("/1/boards/b1"), None).unwrap_err();

    assert!(started.elapsed() < slow, "the deadline did not apply");
    assert_eq!(error.status(), ExitStatus::Network);
    assert!(
        error.to_string().contains("timed out after 200 ms"),
        "{error}"
    );
    assert_eq!(server.received().len(), 2);
    assert_eq!(delays.lock().unwrap().len(), 1);
}

#[test]
fn timed_out_mutation_asks_for_verification() {
    let server = TestServer::start(vec![Reply::json(200, "{}").delay(Duration::from_secs(3))]);
    let settings = NetworkSettings {
        timeout: Some(Duration::from_millis(200)),
        ..network(2)
    };
    let (client, _) = client_for(server.url(), settings);
    let error = client.send(&post("/1/cards"), None).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Network);
    assert!(
        error
            .to_string()
            .contains("verify whether the operation completed"),
        "{error}"
    );
    assert_eq!(server.received().len(), 1);
}

/// A base URL on a port nothing listens on.
fn closed_port() -> Url {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    drop(listener);
    url
}

#[test]
fn connection_failures_exit_5_after_retries() {
    let (client, delays) = client_for(closed_port(), network(2));
    let error = client.send(&get("/1/boards/b1"), None).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Network);
    assert!(error.to_string().contains("cannot connect"), "{error}");
    assert_eq!(delays.lock().unwrap().len(), 2);
}

#[test]
fn unsent_mutation_is_not_ambiguous() {
    let (client, _) = client_for(closed_port(), network(2));
    let error = client.send(&post("/1/cards"), None).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Network);
    assert!(!error.to_string().contains("verify"), "{error}");
}

#[test]
fn reads_follow_same_origin_redirects_with_authorization() {
    let server = TestServer::start(vec![
        Reply::redirect(302, "/1/boards/b2?x=1"),
        Reply::redirect(301, "/1/boards/b3"),
        Reply::json(200, r#"{"id":"b3"}"#),
    ]);
    let (client, _) = client_for(server.url(), network(0));

    let response = client
        .send(&get("/1/boards/b1"), Some(&credentials()))
        .unwrap();

    assert_eq!(response.decode().unwrap(), json!({"id": "b3"}));
    let received = server.received();
    let targets: Vec<&str> = received.iter().map(|r| r.target.as_str()).collect();
    assert_eq!(
        targets,
        ["/1/boards/b1", "/1/boards/b2?x=1", "/1/boards/b3"]
    );
    assert!(received.iter().all(|r| r.header("authorization").is_some()));
}

#[test]
fn reads_reject_cross_origin_redirects_outside_download_routes() {
    let other = TestServer::start(vec![Reply::json(200, "{}")]);
    let server = TestServer::start(vec![Reply::redirect(
        302,
        &other.at("/file?sig=signed-secret"),
    )]);
    let (client, _) = client_for(server.url(), network(2));

    let error = client
        .send(&get("/1/boards/b1"), Some(&credentials()))
        .unwrap_err();

    assert_eq!(error.status(), ExitStatus::Network);
    let message = error.to_string();
    assert!(message.contains("cross-origin redirect"), "{message}");
    assert!(!message.contains("signed-secret"), "{message}");
    assert!(other.received().is_empty());
    assert_eq!(
        server.received().len(),
        1,
        "rejected redirects are not retried"
    );
}

#[test]
fn download_routes_follow_cross_origin_redirects_without_credentials() {
    let storage = TestServer::start(vec![
        Reply::new(200)
            .header("Content-Type", "text/plain")
            .body("bytes"),
    ]);
    let server = TestServer::start(vec![Reply::redirect(
        302,
        &storage.at("/exports/e1.json?Signature=abc%2Fdef&Expires=9"),
    )]);
    let (client, _) = client_for(server.url(), network(0));
    let request = get("/1/boards/b1/exports/e1/download").allow_cross_origin_redirect();

    let response = client.send(&request, Some(&credentials())).unwrap();

    assert_eq!(response.body, b"bytes");
    assert!(only(&server.received()).header("authorization").is_some());
    let received = storage.received();
    let hop = only(&received);
    assert_eq!(hop.target, "/exports/e1.json?Signature=abc%2Fdef&Expires=9");
    assert_eq!(hop.header("authorization"), None);
    assert_eq!(hop.header("cookie"), None);
}

/// A download sink recording what each attempt wrote, with a stdout-like
/// rule: it can restart only before its first byte.
#[derive(Default)]
struct Recorder {
    attempts: Vec<Vec<u8>>,
    restartable_after_bytes: bool,
}

impl Recorder {
    fn written(&self) -> usize {
        self.attempts.iter().map(Vec::len).sum()
    }
}

impl DownloadSink for Recorder {
    fn restart(&mut self) -> std::result::Result<(), String> {
        if self.written() > 0 && !self.restartable_after_bytes {
            return Err("bytes already went out".to_owned());
        }
        self.attempts.push(Vec::new());
        Ok(())
    }

    fn write(&mut self, chunk: &[u8]) -> Result<()> {
        if self.attempts.is_empty() {
            self.attempts.push(Vec::new());
        }
        self.attempts.last_mut().unwrap().extend_from_slice(chunk);
        Ok(())
    }
}

fn binary(body: &str) -> Reply {
    Reply::new(200)
        .header("Content-Type", "application/octet-stream")
        .body(body)
}

#[test]
fn downloads_stream_the_body_to_the_sink() {
    let server = TestServer::start(vec![binary("export bytes")]);
    let (client, _) = client_for(server.url(), network(2));
    let mut sink = Recorder::default();

    let response = client
        .download(
            &get("/1/x/download").transfer(),
            Some(&credentials()),
            &mut sink,
        )
        .unwrap();

    assert_eq!(response.status, 200);
    assert!(response.body.is_empty(), "the body went to the sink");
    assert_eq!(sink.attempts, [b"export bytes".to_vec()]);
}

#[test]
fn downloads_retry_before_the_first_byte() {
    let server = TestServer::start(vec![Reply::new(503), binary("whole")]);
    let (client, delays) = client_for(server.url(), network(2));
    let mut sink = Recorder::default();

    client
        .download(&get("/1/x/download"), Some(&credentials()), &mut sink)
        .unwrap();

    assert_eq!(server.received().len(), 2);
    assert_eq!(delays.lock().unwrap().len(), 1);
    assert_eq!(sink.attempts.concat(), b"whole");
}

#[test]
fn downloads_stop_once_bytes_cannot_be_taken_back() {
    let server = TestServer::start(vec![binary("0123456789").truncate(4), binary("never")]);
    let (client, delays) = client_for(server.url(), network(2));
    let mut sink = Recorder::default();

    let error = client
        .download(&get("/1/x/download"), Some(&credentials()), &mut sink)
        .unwrap_err();

    assert_eq!(error.status(), ExitStatus::Network);
    assert!(
        error.to_string().contains("bytes already went out"),
        "{error}"
    );
    assert_eq!(server.received().len(), 1);
    assert!(delays.lock().unwrap().is_empty());
    assert_eq!(sink.attempts.concat(), b"0123");
}

#[test]
fn restartable_downloads_retry_after_a_broken_body() {
    let server = TestServer::start(vec![binary("0123456789").truncate(4), binary("0123456789")]);
    let (client, _) = client_for(server.url(), network(2));
    let mut sink = Recorder {
        restartable_after_bytes: true,
        ..Recorder::default()
    };

    client
        .download(&get("/1/x/download"), Some(&credentials()), &mut sink)
        .unwrap();

    assert_eq!(sink.attempts, [b"0123".to_vec(), b"0123456789".to_vec()]);
}

#[test]
fn download_failures_keep_the_api_error() {
    let server = TestServer::start(vec![Reply::json(404, r#"{"message":"no export"}"#)]);
    let (client, _) = client_for(server.url(), network(2));
    let mut sink = Recorder::default();

    let error = client
        .download(&get("/1/x/download"), Some(&credentials()), &mut sink)
        .unwrap_err();

    assert_eq!(error.status(), ExitStatus::Api);
    assert!(
        sink.attempts.is_empty(),
        "error bodies never reach the sink"
    );
}

#[test]
fn downloads_follow_cross_origin_redirects_to_storage() {
    let storage = TestServer::start(vec![binary("stored")]);
    let server = TestServer::start(vec![Reply::redirect(302, &storage.at("/e1.json?sig=1"))]);
    let (client, _) = client_for(server.url(), network(0));
    let request = get("/1/boards/b1/exports/e1/download").allow_cross_origin_redirect();
    let mut sink = Recorder::default();

    client
        .download(&request, Some(&credentials()), &mut sink)
        .unwrap();

    assert_eq!(sink.attempts.concat(), b"stored");
    assert_eq!(only(&storage.received()).header("authorization"), None);
}

#[test]
fn multipart_bodies_reach_the_wire_intact() {
    let server = TestServer::start(vec![Reply::json(200, "{}")]);
    let (client, _) = client_for(server.url(), network(0));
    let body = crate::transfer::encode(&[crate::transfer::Part::Text {
        name: "name".to_owned(),
        value: "x".to_owned(),
    }])
    .unwrap();
    let content_type = body.content_type.clone();
    let bytes = body.bytes.clone();

    client
        .send(&post("/1/x").body(body), Some(&credentials()))
        .unwrap();

    let received = server.received();
    let hit = only(&received);
    assert_eq!(hit.header("content-type"), Some(content_type.as_str()));
    assert_eq!(hit.body, bytes);
}

#[test]
fn reads_retry_bodies_cut_short() {
    let server = TestServer::start(vec![
        Reply::json(200, r#"{"id":"b1"}"#).truncate(3),
        Reply::json(200, r#"{"id":"b1"}"#),
    ]);
    let (client, _) = client_for(server.url(), network(2));

    let response = client
        .send(&get("/1/boards/b1"), Some(&credentials()))
        .unwrap();

    assert_eq!(response.decode().unwrap(), json!({"id": "b1"}));
    assert_eq!(server.received().len(), 2);
}

#[test]
fn mutations_follow_only_same_origin_307_and_308() {
    let server = TestServer::start(vec![
        Reply::redirect(307, "/1/cards/moved"),
        Reply::redirect(308, "/1/cards/again"),
        Reply::json(200, r#"{"id":"c1"}"#),
    ]);
    let (client, _) = client_for(server.url(), network(0));
    let request = post("/1/cards").body(RequestBody::json(&json!({"name": "Card"})));

    client.send(&request, Some(&credentials())).unwrap();

    let received = server.received();
    assert_eq!(received.len(), 3);
    for hop in &received {
        assert_eq!(hop.method, "POST");
        assert_eq!(hop.body, br#"{"name":"Card"}"#);
        assert!(hop.header("authorization").is_some());
    }
}

#[test]
fn mutations_reject_other_redirects() {
    for status in [301, 302, 303] {
        let server = TestServer::start(vec![Reply::redirect(status, "/1/cards/moved")]);
        let (client, _) = client_for(server.url(), network(0));
        let error = client.send(&post("/1/cards"), None).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Network, "{status}");
        assert!(error.to_string().contains("only 307 and 308"), "{error}");
        assert_eq!(server.received().len(), 1);
    }
    let other = TestServer::start(vec![Reply::json(200, "{}")]);
    let server = TestServer::start(vec![Reply::redirect(307, &other.at("/1/cards"))]);
    let (client, _) = client_for(server.url(), network(0));
    let error = client.send(&post("/1/cards"), None).unwrap_err();
    assert!(error.to_string().contains("cross-origin"), "{error}");
    assert!(other.received().is_empty());
}

#[test]
fn redirect_chains_stop_after_five_hops() {
    let replies = (0..=MAX_REDIRECTS)
        .map(|hop| Reply::redirect(302, &format!("/1/hop/{hop}")))
        .collect();
    let server = TestServer::start(replies);
    let (client, _) = client_for(server.url(), network(2));
    let error = client.send(&get("/1/start"), None).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Network);
    assert!(
        error.to_string().contains("more than 5 redirects"),
        "{error}"
    );
    assert_eq!(server.received().len(), MAX_REDIRECTS + 1);
}

#[test]
fn five_redirects_are_allowed() {
    let mut replies: Vec<Reply> = (0..MAX_REDIRECTS)
        .map(|hop| Reply::redirect(302, &format!("/1/hop/{hop}")))
        .collect();
    replies.push(Reply::json(200, "{}"));
    let server = TestServer::start(replies);
    let (client, _) = client_for(server.url(), network(0));
    client.send(&get("/1/start"), None).unwrap();
}

#[test]
fn https_downgrades_are_rejected() {
    let base = Url::parse("https://api.trello.com").unwrap();
    let origin = base.origin();
    let mut headers = HeaderMap::new();
    headers.insert(
        LOCATION,
        HeaderValue::from_static("http://api.trello.com/1/boards"),
    );
    let request = get("/1/boards");
    let error = follow(
        &request,
        &request.url(&base),
        &origin,
        302,
        &headers,
        1,
        &Redactor::default(),
    )
    .unwrap_err();
    assert_eq!(error.status(), ExitStatus::Network);
    assert!(error.to_string().contains("HTTPS downgrade"), "{error}");

    headers.insert(LOCATION, HeaderValue::from_static("ftp://api.trello.com/x"));
    let error = follow(
        &request,
        &request.url(&base),
        &origin,
        302,
        &headers,
        1,
        &Redactor::default(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("unsupported scheme"), "{error}");
}

#[test]
fn redirect_without_location_is_rejected() {
    let server = TestServer::start(vec![Reply::new(302)]);
    let (client, _) = client_for(server.url(), network(0));
    let error = client.send(&get("/1/boards"), None).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Network);
    assert!(error.to_string().contains("no valid Location"), "{error}");
}

#[test]
fn tls_errors_are_found_anywhere_in_the_chain() {
    #[derive(Debug)]
    struct Wrapper(Box<dyn StdError + Send + Sync>);
    impl std::fmt::Display for Wrapper {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("wrapper")
        }
    }
    impl StdError for Wrapper {
        fn source(&self) -> Option<&(dyn StdError + 'static)> {
            Some(self.0.as_ref())
        }
    }
    let tls = rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer);
    // The shape hyper-util reports on a certificate failure: an `io::Error`
    // wrapping an `io::Error` wrapping the rustls error.
    let inner = std::io::Error::new(std::io::ErrorKind::InvalidData, tls);
    let outer = std::io::Error::other(inner);
    assert!(is_tls_failure(&Wrapper(Box::new(outer))));
    let refused = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
    assert!(!is_tls_failure(&Wrapper(Box::new(refused))));
}

#[test]
fn default_timeouts_follow_specification() {
    let settings = NetworkSettings::default();
    assert_eq!(settings.connect_timeout, Duration::from_secs(10));
    assert_eq!(settings.attempt_timeout(false), Duration::from_secs(30));
    assert_eq!(settings.attempt_timeout(true), Duration::from_secs(300));
    assert_eq!(settings.retries, 2);
    let explicit = NetworkSettings {
        timeout: Some(Duration::from_secs(7)),
        ..settings
    };
    assert_eq!(explicit.attempt_timeout(true), Duration::from_secs(7));
}

#[test]
fn ca_bundle_comes_from_the_environment() {
    let env = |vars: &'static [(&str, &str)]| {
        move |name: &str| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    };
    let set = ClientOptions::from_env(
        NetworkSettings::default(),
        env(&[(CA_BUNDLE_ENV, "/ca.pem")]),
    );
    assert_eq!(set.ca_bundle, Some(PathBuf::from("/ca.pem")));
    assert_eq!(set.base_url.as_str(), "https://api.trello.com/");
    assert!(set.env_proxy);
    let empty = ClientOptions::from_env(NetworkSettings::default(), env(&[(CA_BUNDLE_ENV, "")]));
    assert_eq!(empty.ca_bundle, None);
}

fn with_bundle(path: PathBuf) -> Result<HttpClient> {
    HttpClient::new(ClientOptions {
        ca_bundle: Some(path),
        ..ClientOptions::new(NetworkSettings::default())
    })
}

#[test]
fn valid_ca_bundle_is_accepted() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/http/testdata/ca.pem");
    with_bundle(path).unwrap();
}

#[test]
fn unreadable_or_invalid_ca_bundles_exit_1() {
    let dir = tempfile::tempdir().unwrap();
    let missing = with_bundle(dir.path().join("missing.pem")).unwrap_err();
    assert_eq!(missing.status(), ExitStatus::Local);
    assert!(
        missing.to_string().contains("cannot read CA bundle"),
        "{missing}"
    );

    for (name, contents) in [
        ("empty.pem", ""),
        ("text.pem", "not a certificate\n"),
        (
            "garbage.pem",
            "-----BEGIN CERTIFICATE-----\nbm90IGEgY2VydGlmaWNhdGU=\n-----END CERTIFICATE-----\n",
        ),
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, contents).unwrap();
        let error = with_bundle(path).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Local, "{name}: {error}");
        assert!(error.to_string().contains("CA bundle"), "{name}: {error}");
    }
}
