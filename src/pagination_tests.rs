//! Paging rules from the inventory, driven by scripted pages, plus one
//! fetch over the wire.

use std::cell::RefCell;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::http::test_server::{Reply, TestServer};
use crate::http::{ClientOptions, Credentials, HttpClient, NetworkSettings};
use crate::inventory::{self, Route};

fn route(command: &str) -> &'static Route {
    inventory::embedded()
        .routes
        .iter()
        .find(|route| route.command == command)
        .unwrap()
}

fn rule(command: &str) -> &'static Pagination {
    route(command).pagination.as_ref().unwrap()
}

fn request(command: &str, args: &[&str]) -> ApiRequest {
    ApiRequest::for_route(route(command), args).unwrap()
}

/// Items `{"id": "a<n>"}` for `n` in `range`.
fn items(range: std::ops::Range<usize>) -> Vec<Value> {
    range.map(|n| json!({"id": format!("a{n}")})).collect()
}

/// Serve `pages` in order and record each request's query.
struct Script {
    pages: RefCell<std::vec::IntoIter<Value>>,
    queries: RefCell<Vec<Vec<(String, String)>>>,
}

impl Script {
    fn new(pages: Vec<Value>) -> Self {
        Self {
            pages: RefCell::new(pages.into_iter()),
            queries: RefCell::default(),
        }
    }

    fn run(&self, rule: &Pagination, first: ApiRequest) -> Result<Value> {
        fetch_all(rule, first_page(rule, first), |request| {
            self.queries
                .borrow_mut()
                .push(request.query_pairs().to_vec());
            Ok(self
                .pages
                .borrow_mut()
                .next()
                .expect("no more scripted pages"))
        })
    }

    /// The value of `name` in each request, or `None` where it was absent.
    fn param(&self, name: &str) -> Vec<Option<String>> {
        self.queries
            .borrow()
            .iter()
            .map(|query| {
                query
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.clone())
            })
            .collect()
    }
}

fn status(result: Result<Value>) -> (ExitStatus, String) {
    let error = result.unwrap_err();
    (error.status(), error.to_string())
}

#[test]
fn before_last_id_walks_back_from_the_last_item() {
    let rule = rule("boards actions list");
    let script = Script::new(vec![json!(items(0..1000)), json!(items(1000..1003))]);
    let result = script
        .run(rule, request("boards actions list", &["b1"]))
        .unwrap();
    assert_eq!(result, json!(items(0..1003)));
    assert_eq!(
        script.param("limit"),
        [Some("1000".into()), Some("1000".into())]
    );
    assert_eq!(script.param("before"), [None, Some("a999".into())]);
}

#[test]
fn a_short_first_page_is_the_whole_result() {
    let script = Script::new(vec![json!(items(0..3))]);
    let result = script
        .run(
            rule("boards actions list"),
            request("boards actions list", &["b1"]),
        )
        .unwrap();
    assert_eq!(result, json!(items(0..3)));
    assert_eq!(script.param("before"), [None]);
}

#[test]
fn an_empty_page_after_a_full_one_ends_the_fetch() {
    let script = Script::new(vec![json!(items(0..1000)), json!([])]);
    let result = script
        .run(
            rule("members notifications list"),
            request("members notifications list", &["me"]),
        )
        .unwrap();
    assert_eq!(result.as_array().unwrap().len(), 1000);
    assert_eq!(script.param("before"), [None, Some("a999".into())]);
}

#[test]
fn page_numbers_count_up_and_duplicates_are_kept() {
    let rule = rule("cards actions list");
    assert_eq!((rule.page_size, rule.limit_param.as_deref()), (50, None));
    // The second page repeats the first page's last item, as Trello can
    // when items arrive between requests.
    let script = Script::new(vec![
        json!(items(0..50)),
        json!(items(49..99)),
        json!(items(99..100)),
    ]);
    let result = script
        .run(rule, request("cards actions list", &["c1"]))
        .unwrap();
    let mut expected = items(0..50);
    expected.extend(items(49..100));
    assert_eq!(result, json!(expected));
    assert_eq!(
        script.param("page"),
        [Some("0".into()), Some("1".into()), Some("2".into())]
    );
}

#[test]
fn offsets_advance_by_the_page_size_from_the_documented_start() {
    let rule = rule("enterprises organizations list");
    let script = Script::new(vec![
        json!(items(0..100)),
        json!(items(100..200)),
        json!(items(200..250)),
    ]);
    let result = script
        .run(rule, request("enterprises organizations list", &["e1"]))
        .unwrap();
    assert_eq!(result, json!(items(0..250)));
    assert_eq!(
        script.param("startIndex"),
        [Some("1".into()), Some("101".into()), Some("201".into())]
    );
    assert_eq!(script.param("count"), vec![Some("100".to_owned()); 3]);
}

#[test]
fn envelopes_append_declared_arrays_and_keep_the_first_page_otherwise() {
    let rule = rule("search all");
    let script = Script::new(vec![
        json!({"cards": items(0..1000), "boards": [{"id": "b1"}], "options": {"terms": []}}),
        json!({"cards": items(1000..1002), "boards": [{"id": "b2"}], "options": {"page": 2}}),
    ]);
    let first = request("search all", &[]).query("query", "release");
    let result = script.run(rule, first).unwrap();
    assert_eq!(
        result,
        json!({"cards": items(0..1002), "boards": [{"id": "b1"}], "options": {"terms": []}})
    );
    assert_eq!(
        script.param("cards_page"),
        [Some("0".into()), Some("1".into())]
    );
    assert_eq!(
        script.param("cards_limit"),
        vec![Some("1000".to_owned()); 2]
    );
    assert_eq!(script.param("query"), vec![Some("release".to_owned()); 2]);
}

#[test]
fn cursor_fields_are_removed_from_the_result() {
    let rule = Pagination {
        array_paths: vec!["results.items".into()],
        cursor_fields: vec!["next".into()],
        ..rule("search all").clone()
    };
    let script = Script::new(vec![
        json!({"results": {"items": [1, 2]}, "next": "x", "total": 2}),
    ]);
    let result = script.run(&rule, request("search all", &[])).unwrap();
    assert_eq!(result, json!({"results": {"items": [1, 2]}, "total": 2}));
}

#[test]
fn search_stops_at_trellos_documented_page_limit() {
    let rule = rule("search all");
    assert_eq!(rule.max_pages, Some(100));
    let pages = (0..100)
        .map(|page| json!({"cards": items(page * 1000..(page + 1) * 1000)}))
        .collect();
    let script = Script::new(pages);
    let (status, message) = status(script.run(rule, request("search all", &[])));
    assert_eq!(status, ExitStatus::Api);
    assert!(
        message.contains("100 pages, the most Trello allows"),
        "{message}"
    );
    assert_eq!(script.queries.borrow().len(), 100);
}

#[test]
fn more_than_the_item_cap_fails() {
    let rule = rule("boards actions list");
    let pages = (0..101)
        .map(|page| json!(items(page * 1000..(page + 1) * 1000)))
        .collect();
    let script = Script::new(pages);
    let (status, message) = status(script.run(rule, request("boards actions list", &["b1"])));
    assert_eq!(status, ExitStatus::Api);
    assert!(message.contains("more than 100000 items"), "{message}");
    assert_eq!(script.queries.borrow().len(), 101);
}

#[test]
fn more_than_the_page_cap_fails() {
    let rule = Pagination {
        page_size: 1,
        ..rule("cards actions list").clone()
    };
    let pages = (0..MAX_PAGES as usize)
        .map(|n| json!(items(n..n + 1)))
        .collect();
    let script = Script::new(pages);
    let (status, message) = status(script.run(&rule, request("cards actions list", &["c1"])));
    assert_eq!(status, ExitStatus::Api);
    assert!(message.contains("more than 1000 pages"), "{message}");
    assert_eq!(script.queries.borrow().len(), MAX_PAGES as usize);
}

#[test]
fn a_repeated_page_means_the_cursor_is_stalled() {
    for command in ["boards actions list", "cards actions list"] {
        let rule = rule(command);
        let size = rule.page_size as usize;
        let script = Script::new(vec![json!(items(0..size)), json!(items(0..size))]);
        let (status, message) = status(script.run(rule, request(command, &["x"])));
        assert_eq!(status, ExitStatus::Api, "{command}");
        assert!(message.contains("not advancing"), "{command}: {message}");
    }
}

#[test]
fn a_cursor_that_does_not_move_is_stalled() {
    // Different items, but the same last id as the previous page.
    let mut second = items(1000..1999);
    second.push(json!({"id": "a999"}));
    let script = Script::new(vec![json!(items(0..1000)), json!(second)]);
    let (status, message) = status(script.run(
        rule("boards actions list"),
        request("boards actions list", &["b1"]),
    ));
    assert_eq!(status, ExitStatus::Api);
    assert!(message.contains("stayed at \"a999\""), "{message}");
}

#[test]
fn pages_of_the_wrong_shape_fail() {
    let full_without_ids: Vec<Value> = (0..1000).map(|n| json!({"n": n})).collect();
    for (command, page, expected) in [
        (
            "boards actions list",
            json!({"actions": []}),
            "should be an array, not an object",
        ),
        (
            "boards actions list",
            json!(full_without_ids),
            "items with string ids",
        ),
        ("search all", json!([]), "should be an object, not an array"),
        ("search all", json!({"boards": []}), "an array at \"cards\""),
        (
            "search all",
            json!({"cards": null}),
            "an array at \"cards\", not null",
        ),
    ] {
        let script = Script::new(vec![page]);
        let (status, message) = status(script.run(
            rule(command),
            request(command, &["x"][..route(command).positionals().count()]),
        ));
        assert_eq!(status, ExitStatus::Api, "{command}");
        assert!(message.contains(expected), "{command}: {message}");
    }
}

#[test]
fn a_failed_page_fails_the_whole_fetch() {
    let rule = rule("boards actions list");
    let mut calls = 0;
    let result = fetch_all(
        rule,
        first_page(rule, request("boards actions list", &["b1"])),
        |_| {
            calls += 1;
            if calls == 1 {
                Ok(json!(items(0..1000)))
            } else {
                Err(CliError::new(ExitStatus::Network, "connection reset"))
            }
        },
    );
    assert_eq!(result.unwrap_err().status(), ExitStatus::Network);
}

#[test]
fn descriptions_name_the_rule() {
    let text = describe(rule("search all"));
    assert!(
        text.contains("every page of cards, 1000 per page"),
        "{text}"
    );
    assert!(text.contains("counting cards_page up by 1"), "{text}");
    assert!(text.contains("fail after 100 pages"), "{text}");
    let text = describe(rule("boards actions list"));
    assert!(
        text.contains("setting before to the id of the last item"),
        "{text}"
    );
    assert!(
        text.contains("fail after 1000 pages or 100000 items"),
        "{text}"
    );
}

#[test]
fn every_inventory_rule_names_query_parameters() {
    for route in &inventory::embedded().routes {
        let Some(rule) = &route.pagination else {
            continue;
        };
        for name in rule.page_controls() {
            assert!(
                route.params.iter().any(|p| p.name == name),
                "{}: {name}",
                route.command
            );
        }
    }
}

#[test]
fn pages_are_fetched_over_http_with_retries() {
    let first: Vec<Value> = items(0..1000);
    let server = TestServer::start(vec![
        Reply::json(200, &serde_json::to_string(&first).unwrap()),
        Reply::new(503),
        Reply::json(200, r#"[{"id":"last"}]"#),
    ]);
    let options = ClientOptions {
        base_url: server.url(),
        env_proxy: false,
        ..ClientOptions::new(NetworkSettings {
            connect_timeout: Duration::from_secs(2),
            timeout: Some(Duration::from_secs(5)),
            retries: 1,
        })
    };
    let client = HttpClient::new(options).unwrap().with_pause(|_| {});
    let credentials = Credentials::new("key-0123456789", "token-abcdefghij");
    let rule = rule("boards actions list");
    let result = fetch_all(
        rule,
        first_page(rule, request("boards actions list", &["b1"])),
        |page| crate::api::call(&client, page, Some(&credentials)),
    )
    .unwrap();
    assert_eq!(result.as_array().unwrap().len(), 1001);
    let targets: Vec<String> = server.received().into_iter().map(|r| r.target).collect();
    assert_eq!(
        targets,
        [
            "/1/boards/b1/actions?limit=1000",
            "/1/boards/b1/actions?limit=1000&before=a999",
            "/1/boards/b1/actions?limit=1000&before=a999",
        ]
    );
}
