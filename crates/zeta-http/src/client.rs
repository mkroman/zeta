//! The plain `reqwest` client shared by the API plugins.
//!
//! [`send`] opens one `http.client` span around the request — so name resolution, connect, TLS,
//! the time to first byte and the body read are on the span — logs a failed request once before
//! the error comes back as a [`RequestError`], and hands the response to [`crate::response`]
//! with the span attached. [`client_builder`] carries the policy every API client shares,
//! [`builder`]/[`build_client`] build the shared client from [`HttpConfig`].

use std::fmt;
use std::ops::Deref;
use std::time::Duration;

use tracing::{Instrument, Level, Span, info_span};
use zeta_url::RedactedUrlRef;

#[cfg(feature = "http")]
use crate::HttpConfig;
use crate::{BoxFuture, RequestError};

/// A `Debug`-safe wrapper around the shared `reqwest::Client`.
///
/// `reqwest::Client`'s own `Debug` renders its configuration, including the default headers, so
/// a plugin storing a client with an authorization header would leak the credential through a
/// derived `Debug`. [`HttpClient`] keeps the client opaque: its `Debug` output names the wrapper
/// without printing any configuration, while `Deref` reaches the underlying client for requests.
/// Plugins that store the shared client and want `#[derive(Debug)]` convert it with `.into()`.
#[derive(Clone)]
pub struct HttpClient(reqwest::Client);

impl HttpClient {
    /// Wraps `client`, hiding its configuration from `Debug` output.
    #[must_use]
    pub const fn new(client: reqwest::Client) -> Self {
        Self(client)
    }

    /// Returns the wrapped `reqwest::Client`.
    #[must_use]
    pub fn into_inner(self) -> reqwest::Client {
        self.0
    }
}

impl Deref for HttpClient {
    type Target = reqwest::Client;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl From<reqwest::Client> for HttpClient {
    fn from(client: reqwest::Client) -> Self {
        Self::new(client)
    }
}

// Manual implementation: the wrapped client renders its default headers (including credentials),
// so only the wrapper is named.
impl fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpClient").finish_non_exhaustive()
    }
}

/// The client span of a response, carried in its extensions so the body read and the parse run
/// inside the span the request opened.
///
/// [`send`] cannot close the span when the response headers arrive: the body is read by the
/// caller, and a span that ends there would hide the download. The last clone is dropped when
/// the response is consumed, which closes the span after the body read.
///
/// Only the `http` feature reads the span back (from `response`); with the `request` feature
/// alone it would be dead weight, so it is not compiled there.
#[cfg(feature = "http")]
#[derive(Clone, Debug)]
pub(crate) struct ClientSpan(pub(crate) Span);

/// Opens the `http.client` span for `url` with the OpenTelemetry client attributes.
///
/// The request method is recorded when the caller knows it; a response handled without a
/// request span (see [`crate::response`]) has none. The status is recorded when the response
/// already exists, which is the fallback case.
pub(crate) fn client_span(
    method: Option<&reqwest::Method>,
    url: &reqwest::Url,
    status: Option<u16>,
) -> Span {
    let span = info_span!(
        "http.client",
        otel.kind = "client",
        http.request.method = tracing::field::Empty,
        url.full = %RedactedUrlRef::from_url(url),
        server.address = %url.host_str().unwrap_or_default(),
        server.port = url.port_or_known_default(),
        http.response.status_code = tracing::field::Empty,
        error.type = tracing::field::Empty,
    );

    if let Some(method) = method {
        span.record("http.request.method", tracing::field::display(method));
    }

    if let Some(status) = status {
        span.record("http.response.status_code", status);
    }

    span
}

/// Sends `request` inside an `http.client` span and returns the response.
///
/// Equivalent to [`send_at`] with [`Level::ERROR`]: a failed send is logged at error level.
///
/// # Errors
///
/// Returns the [`RequestError`] of the failed send, with its URL redacted.
#[inline]
pub fn send(
    request: reqwest::RequestBuilder,
) -> BoxFuture<'static, Result<reqwest::Response, RequestError>> {
    send_at(request, Level::ERROR)
}

/// Sends `request` inside an `http.client` span, logging a failed send at `level`.
///
/// The span starts before the request is executed, so it covers name resolution, connect, TLS,
/// the time to first byte and — through the `ClientSpan` stored in the response — the body
/// read and parse. It carries the OpenTelemetry client attributes — `otel.kind`,
/// `http.request.method`, `url.full` (redacted), `server.address` and `server.port` — plus
/// `http.response.status_code` once a response exists and `error.type` when the send fails. It is
/// exported as `http.client`: the method is an attribute, and a method-only name would hide the
/// operation the call belongs to; the caller's span in the trace says what is being fetched.
///
/// A failed send is logged once inside the span — with `url.full` (the request URL without its
/// query, fragment, or userinfo), `error.type`, and the error's full rendering — before the
/// error comes back as a [`RequestError`]: these APIs carry their key in the query string, and
/// the error reaches `Display` (and `Debug`) in plugin and dispatcher logs, while a log line
/// still needs to say which request failed and why. The failure is logged at `level`.
///
/// # Errors
///
/// Returns the [`RequestError`] of the failed send, with its URL redacted.
///
/// Outlined on purpose: every API plugin reaches this through its own response type, and with
/// LTO the compiler otherwise clones the request-build and span state machine into each caller.
/// The box allocates once per request, which is negligible next to the round trip it awaits.
#[inline(never)]
pub fn send_at(
    request: reqwest::RequestBuilder,
    level: Level,
) -> BoxFuture<'static, Result<reqwest::Response, RequestError>> {
    Box::pin(async move {
        let (client, request) = request.build_split();
        let request = match request {
            Ok(request) => request,
            // A request that cannot be built never reaches the network, so there is nothing for a
            // client span to measure; the log still names the URL when the error carries one.
            Err(error) => return Err(RequestError::from(error).logged(level)),
        };

        let span = client_span(Some(request.method()), request.url(), None);

        match client.execute(request).instrument(span.clone()).await {
            Ok(response) => {
                span.record("http.response.status_code", response.status().as_u16());

                // The body helpers read the span back; without the `http` feature there is no body
                // helper, so the span ends with the response headers.
                #[cfg(feature = "http")]
                let response = attach_span(response, span);

                Ok(response)
            }
            Err(error) => {
                let error = RequestError::from(error);

                span.record("error.type", error.error_type());

                // Logged inside the span: the event marks the span as failed and is exported with
                // its attributes, also when the caller has no enabled span of its own.
                Err(span.in_scope(|| error.logged(level)))
            }
        }
    })
}

/// Attaches the client span to `response`, so the body read stays in the span the request
/// opened.
#[cfg(feature = "http")]
fn attach_span(mut response: reqwest::Response, span: Span) -> reqwest::Response {
    response.extensions_mut().insert(ClientSpan(span));

    response
}

/// Returns a client builder with the policy the standalone API clients share: no redirects, the
/// given timeout, and the given user agent when one is configured.
///
/// The APIs these clients talk to report a redirect as the response the caller asked for, so
/// following it would hide the `Location` header; and a bounded timeout keeps a stalled
/// connection from holding the caller. Callers add what their own API needs on top — a cookie
/// store, default headers, or response compression.
///
/// [`builder`] is the same policy for the shared client configured by [`HttpConfig`], whose user
/// agent is never optional.
#[must_use = "the builder does nothing until `.build()` is called"]
#[cfg(any(feature = "request", feature = "http"))]
pub fn client_builder(timeout: Duration, user_agent: Option<&str>) -> reqwest::ClientBuilder {
    let mut builder = reqwest::ClientBuilder::new()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout);

    if let Some(user_agent) = user_agent {
        builder = builder.user_agent(user_agent);
    }

    builder
}

/// Builds a client from `builder`, reporting a build failure as a [`RequestError`].
///
/// # Errors
///
/// Returns the [`RequestError`] wrapping the client build failure, e.g. from the TLS backend.
#[cfg(any(feature = "request", feature = "http"))]
pub fn try_build(builder: reqwest::ClientBuilder) -> Result<reqwest::Client, RequestError> {
    builder.build().map_err(RequestError::from)
}

/// Returns a default HTTP client configured by [`HttpConfig`].
///
/// # Panics
///
/// Panics if the default HTTP client fails to build.
#[must_use]
#[cfg(feature = "http")]
pub fn build_client(config: &HttpConfig) -> reqwest::Client {
    try_build(builder(config)).expect("could not build http client")
}

/// Returns a default HTTP client builder configured by [`HttpConfig`].
#[must_use = "the builder does nothing until `.build()` is called"]
#[cfg(feature = "http")]
pub fn builder(config: &HttpConfig) -> reqwest::ClientBuilder {
    client_builder(config.timeout, Some(&config.user_agent))
}

#[cfg(test)]
mod tests {
    use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};

    use super::HttpClient;

    #[test]
    fn debug_output_does_not_render_the_client_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_static("Bearer super-secret-token"),
        );

        let client = reqwest::Client::builder()
            .default_headers(headers)
            .build()
            .expect("client builds");
        let client = HttpClient::new(client);

        let debug = format!("{client:?}");

        assert!(!debug.contains("super-secret-token"), "{debug}");
        assert!(!debug.contains("authorization"), "{debug}");
        assert_eq!(debug, "HttpClient { .. }");
    }
}
