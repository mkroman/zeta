//! Tests for the page metadata extraction: the token sink, the sidecar round trip and the
//! fixture.

use std::time::Duration;

use httpmock::prelude::*;
use url::Url;

use zeta_http::HttpConfig;

use super::PageMetadata;
use super::fetch::{extract, fetch_metadata};
use crate::portcullis::{Client, MAX_BODY, endpoint_url};

/// Tokenizes `html` and returns the captured metadata.
fn parse_metadata(html: &str) -> PageMetadata {
    extract(html)
}

/// Builds a client against `server`'s `/fetch` endpoint.
fn client(server: &MockServer) -> Client {
    Client::new(
        zeta_http::build_client(&HttpConfig::default()),
        Duration::from_secs(30),
        endpoint_url(&server.base_url()).expect("the mock server URI is a base URL"),
    )
}

#[test]
fn extracts_title() {
    let metadata = parse_metadata(
        "<!DOCTYPE html><html><head><title>Hello world</title></head><body></body></html>",
    );

    assert_eq!(metadata.title.as_deref(), Some("Hello world"));
}

#[test]
fn extracts_open_graph_metadata() {
    let metadata = parse_metadata(
        r#"<head><meta property="og:site_name" content="Maero">
            <meta property="og:title" content="Hello">
            <meta property="og:description" content="A description">
            <title>Ignored</title></head>"#,
    );

    assert_eq!(metadata.site_name.as_deref(), Some("Maero"));
    assert_eq!(metadata.og_title.as_deref(), Some("Hello"));
    assert_eq!(metadata.description.as_deref(), Some("A description"));
    assert_eq!(metadata.title.as_deref(), Some("Ignored"));

    // The `name` attribute is accepted as an alternative to `property`.
    let by_name =
        parse_metadata(r#"<head><meta name="og:description" content="A description"></head>"#);

    assert_eq!(by_name.description.as_deref(), Some("A description"));
}

#[test]
fn keeps_only_the_first_of_each_open_graph_field() {
    let metadata = parse_metadata(
        r#"<head><meta property="og:title" content="First">
            <meta property="og:title" content="Second"></head>"#,
    );

    assert_eq!(metadata.og_title.as_deref(), Some("First"));
}

#[test]
fn ignores_empty_open_graph_content() {
    let metadata = parse_metadata(r#"<head><meta property="og:description" content=" "> </head>"#);

    assert!(metadata.description.is_none());
}

#[test]
fn decodes_entities() {
    let metadata = parse_metadata(
        r#"<head><title>Fish &amp; Chips</title>
            <meta property="og:description" content="a &quot;quoted&quot; word"></head>"#,
    );

    assert_eq!(metadata.title.as_deref(), Some("Fish & Chips"));
    assert_eq!(metadata.description.as_deref(), Some("a \"quoted\" word"));
}

#[test]
fn captures_only_the_first_title() {
    let metadata = parse_metadata(
        "<html><head><title>First</title></head><body><svg><title>Second</title></svg></body></html>",
    );

    assert_eq!(metadata.title.as_deref(), Some("First"));
}

#[test]
fn stops_at_the_end_of_head() {
    let cases = [
        // A closing `</head>` stops capture.
        (
            "<html><head><title>Hello</title></head><body><title>Ignored</title></body></html>",
            "after </head>",
        ),
        // So does a `<body>` start.
        (
            "<html><head><title>Hello</title><body><title>Ignored</title></body></html>",
            "at <body>",
        ),
    ];

    for (html, label) in cases {
        let metadata = parse_metadata(html);
        assert_eq!(metadata.title.as_deref(), Some("Hello"), "{label}");
    }
}

#[test]
fn parses_the_fixture() {
    let html = zeta_test_support::fixture!("titles/page.html");

    let metadata = parse_metadata(&html);

    assert_eq!(metadata.title.as_deref(), Some("Maero — Notes"));
    assert_eq!(metadata.site_name.as_deref(), Some("Maero"));
    assert_eq!(
        metadata.og_title.as_deref(),
        Some("Notes from the \"field\"")
    );
    assert_eq!(metadata.description.as_deref(), Some("A & B"));
}

#[tokio::test]
async fn fetches_and_extracts_metadata_through_the_sidecar() {
    let server = MockServer::start_async().await;
    let html = zeta_test_support::fixture!("titles/page.html");

    let mock = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/fetch")
                .json_body(serde_json::json!({
                    "url": "https://maero.dk/notes",
                    "max_body": MAX_BODY,
                }));
            then.status(200)
                .header("content-type", "application/json")
                .json_body(serde_json::json!({
                    "url": "https://maero.dk/notes",
                    "status": 200,
                    "content_type": "text/html",
                    "cleared": false,
                    "blocked_by": null,
                    "body": html,
                }));
        })
        .await;

    let url = Url::parse("https://maero.dk/notes").expect("a URL");
    let metadata = fetch_metadata(&client(&server), &url)
        .await
        .expect("the fixture metadata");

    mock.assert_async().await;
    assert_eq!(metadata.title.as_deref(), Some("Maero — Notes"));
    assert_eq!(metadata.site_name.as_deref(), Some("Maero"));
}

#[tokio::test]
async fn reports_an_unsuccessful_origin_status() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/fetch")
                .json_body(serde_json::json!({
                    "url": "https://maero.dk/notes",
                    "max_body": MAX_BODY,
                }));
            then.status(200)
                .header("content-type", "application/json")
                .json_body(serde_json::json!({
                    "url": "https://maero.dk/notes",
                    "status": 403,
                    "content_type": "text/html",
                    "cleared": false,
                    "blocked_by": "cloudflare",
                    "body": "<html><head><title>Just a moment...</title></head></html>",
                }));
        })
        .await;

    let url = Url::parse("https://maero.dk/notes").expect("a URL");
    let error = fetch_metadata(&client(&server), &url)
        .await
        .expect_err("a 403 is not a page");

    mock.assert_async().await;
    assert_eq!(
        error.to_string(),
        "request failed with status 403 Forbidden"
    );
}

#[tokio::test]
async fn reports_a_sidecar_error_status() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/fetch")
                .json_body(serde_json::json!({
                    "url": "https://maero.dk/notes",
                    "max_body": MAX_BODY,
                }));
            then.status(502).body(r#"{"error":"unreachable"}"#);
        })
        .await;

    let url = Url::parse("https://maero.dk/notes").expect("a URL");
    let error = fetch_metadata(&client(&server), &url)
        .await
        .expect_err("a 502 is not a fetch");

    mock.assert_async().await;
    assert_eq!(error.to_string(), "502 Bad Gateway");
}
