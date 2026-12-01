//! Client for the local portcullis sidecar.
//!
//! The sidecar proxies one GET per call (`POST /fetch` with a JSON body) through its measured
//! Firefox transport and its challenge solvers. Its reply is one JSON object with the origin's
//! final URL, status, content type, clearance state, anti-bot attribution and body; the body is
//! decoded as UTF-8 and capped at two mebibytes by the sidecar.
//!
//! The client asks for a document-head-sized prefix ([`MAX_BODY`]). The sidecar stops reading the
//! origin once the prefix is buffered and drops the rest, so the first title or OpenGraph datum
//! does not wait for the whole page.
//!
//! The client uses the shared HTTP client, so the request is asynchronous and its connection
//! is pooled with the bot's other API traffic. It deliberately does not build a browser-
//! emulated client of its own: the sidecar is the identity that talks to the origin.

use std::fmt;
use std::time::Duration;

use serde::de::Error as _;
use serde::{Deserialize, Serialize};
use url::Url;

use zeta_http as http;
use zeta_http::ApiError;
use zeta_http::reqwest;
use zeta_http::reqwest::StatusCode;

/// The default base URL of the portcullis sidecar.
pub(crate) const DEFAULT_URL: &str = "http://127.0.0.1:7331";

/// How much of the origin body the sidecar relays.
///
/// Enough for the document head of a normal page; the sidecar stops reading the origin at this
/// bound, so a large page does not delay the title.
pub(crate) const MAX_BODY: usize = 128 * 1024;

/// Parses `input` as the sidecar's base URL and resolves its `/fetch` endpoint.
///
/// A missing trailing slash is added before the endpoint is joined, so a base URL configured
/// with a path keeps it (`http://host/proxy` resolves to `http://host/proxy/fetch`).
///
/// # Errors
///
/// Returns [`url::ParseError`] when `input` is not an absolute URL.
pub(crate) fn endpoint_url(input: &str) -> Result<Url, url::ParseError> {
    let mut base = Url::parse(input)?;

    if !base.path().ends_with('/') {
        base.set_path(&format!("{}/", base.path()));
    }

    base.join("fetch")
}

/// The JSON body of one `POST /fetch` request.
#[derive(Serialize)]
struct FetchRequest<'a> {
    /// The absolute target URL.
    url: &'a Url,
    /// The body prefix bound.
    max_body: usize,
}

/// One `/fetch` reply.
#[derive(Debug, Deserialize)]
pub(crate) struct Fetched {
    /// The origin's final status.
    #[serde(deserialize_with = "deserialize_status")]
    pub(crate) status: StatusCode,
    /// The origin body prefix, decoded as UTF-8 and bounded by the sidecar.
    pub(crate) body: String,
    /// The origin URL after redirects; unread because replies are labelled with the posted URL.
    #[allow(dead_code)]
    pub(crate) url: Url,
    /// The origin's `content-type` header.
    #[allow(dead_code)]
    pub(crate) content_type: String,
    /// Whether a clearance cookie accompanied the final request.
    #[allow(dead_code)]
    pub(crate) cleared: bool,
    /// The anti-bot vendor an unsuccessful response is attributed to.
    #[allow(dead_code)]
    pub(crate) blocked_by: Option<String>,
}

/// Deserializes the origin status from its numeric JSON value.
fn deserialize_status<'de, D>(deserializer: D) -> Result<StatusCode, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let code = u16::deserialize(deserializer)?;
    StatusCode::from_u16(code).map_err(D::Error::custom)
}

/// A client for the sidecar's `/fetch` endpoint.
#[derive(Clone)]
pub(crate) struct Client {
    /// The shared HTTP client; the sidecar is local, so no browser identity is needed.
    http: reqwest::Client,
    /// How long one fetch may take, including a challenge solve.
    timeout: Duration,
    /// The resolved `/fetch` endpoint.
    endpoint: Url,
}

impl Client {
    /// Creates a client for the sidecar endpoint `endpoint`.
    #[must_use]
    pub(crate) const fn new(http: reqwest::Client, timeout: Duration, endpoint: Url) -> Self {
        Self {
            http,
            timeout,
            endpoint,
        }
    }

    /// Fetches `url` through the sidecar.
    ///
    /// # Errors
    ///
    /// Returns an [`ApiError`] if the sidecar cannot be reached, answers with a non-success
    /// status, or its reply cannot be parsed.
    pub(crate) async fn fetch(&self, url: &Url) -> Result<Fetched, ApiError> {
        let body = FetchRequest {
            url,
            max_body: MAX_BODY,
        };
        let request = self
            .http
            .post(self.endpoint.clone())
            .timeout(self.timeout)
            .json(&body);
        let response = http::send(request).await?;

        http::parse_response(response).await
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("endpoint", &self.endpoint)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use httpmock::prelude::*;
    use url::Url;

    use zeta_http::HttpConfig;
    use zeta_http::reqwest::StatusCode;

    use super::{Client, MAX_BODY, endpoint_url};

    /// Builds a client against `server`'s `/fetch` endpoint.
    fn client(server: &MockServer) -> Client {
        Client::new(
            zeta_http::build_client(&HttpConfig::default()),
            Duration::from_secs(30),
            endpoint_url(&server.base_url()).expect("the mock server URI is a base URL"),
        )
    }

    #[test]
    fn resolves_the_fetch_endpoint_from_the_base_url() {
        assert_eq!(
            endpoint_url("http://127.0.0.1:7331")
                .expect("a base URL")
                .as_str(),
            "http://127.0.0.1:7331/fetch"
        );
        assert_eq!(
            endpoint_url("http://127.0.0.1:7331/")
                .expect("a base URL")
                .as_str(),
            "http://127.0.0.1:7331/fetch"
        );
        assert_eq!(
            endpoint_url("http://127.0.0.1:7331/proxy")
                .expect("a base URL")
                .as_str(),
            "http://127.0.0.1:7331/proxy/fetch"
        );
        assert!(endpoint_url("not a url").is_err());
    }

    #[tokio::test]
    async fn fetch_posts_the_target_as_json() {
        let server = MockServer::start_async().await;
        let mock = server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/fetch")
                    .json_body(serde_json::json!({
                        "url": "https://example.com/a?b=c&d=e",
                        "max_body": MAX_BODY,
                    }));
                then.status(200)
                    .header("content-type", "application/json")
                    .json_body(serde_json::json!({
                        "url": "https://example.com/a?b=c&d=e",
                        "status": 200,
                        "content_type": "text/html",
                        "cleared": true,
                        "blocked_by": null,
                        "body": "<html><head><title>Hello</title></head></html>",
                    }));
            })
            .await;

        let url = Url::parse("https://example.com/a?b=c&d=e").expect("a URL");
        let fetched = client(&server).fetch(&url).await.expect("a reply");

        mock.assert_async().await;
        assert_eq!(fetched.status, StatusCode::OK);
        assert!(fetched.cleared);
        assert!(fetched.blocked_by.is_none());
        assert!(fetched.body.contains("<title>Hello</title>"));
    }

    #[tokio::test]
    async fn fetch_reports_a_sidecar_error_status() {
        let server = MockServer::start_async().await;
        let mock = server
            .mock_async(|when, then| {
                when.method(POST).path("/fetch");
                then.status(502).body(r#"{"error":"unreachable"}"#);
            })
            .await;

        let url = Url::parse("https://example.com/").expect("a URL");
        let error = client(&server)
            .fetch(&url)
            .await
            .expect_err("a 502 is not a fetch reply");

        mock.assert_async().await;
        assert!(
            matches!(
                error,
                zeta_http::ApiError::Status { status, .. }
                    if status == StatusCode::BAD_GATEWAY
            ),
            "{error:?}"
        );
    }
}
