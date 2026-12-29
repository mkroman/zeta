//! Client for the Kagi Search API.

use std::fmt;
use std::time::{Duration, Instant};

use reqwest::header::{
    ACCEPT, ACCEPT_LANGUAGE, CACHE_CONTROL, HeaderValue, PRAGMA, REFERER, SET_COOKIE,
    UPGRADE_INSECURE_REQUESTS,
};
use secrecy::{ExposeSecret, SecretString};
use tokio::sync::Mutex;
use tracing::{Level, debug};

use crate::{
    BASE_URL, ClientOptions, Error, HTTP_TIMEOUT, ImageResult, LANGUAGE, SESSION_DURATION,
    SearchResult, USER_AGENT,
    parse::{
        KagiMessage, extract_nonce, parse_image_result_messages, parse_search_result_messages,
        parse_stream, url_with_query,
    },
};

/// The `Accept` header sent for document (navigation) requests.
const ACCEPT_DOCUMENT: HeaderValue =
    HeaderValue::from_static("text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8");
/// The `Accept` header sent for server-sent event stream requests.
const ACCEPT_EVENT_STREAM: HeaderValue = HeaderValue::from_static("text/event-stream");

#[derive(Clone, Debug)]
struct Session {
    /// The nonce used for the first stream request of the session.
    nonce: Option<String>,
    /// When the nonce was created.
    created_at: Instant,
}

/// Client for searching with Kagi.
pub struct Client {
    /// HTTP client with a cookie jar.
    http: reqwest::Client,
    /// Kagi login token.
    token: SecretString,
    /// Session details.
    session: Mutex<Option<Session>>,
    /// The duration of a single session.
    session_duration: Duration,
    /// The `Accept-Language` header sent with requests.
    language: HeaderValue,
}

// Manual implementation so the Kagi login token is never printed.
impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("session_duration", &self.session_duration)
            .field("language", &self.language)
            .finish_non_exhaustive()
    }
}

impl Session {
    fn is_valid(&self, session_duration: Duration) -> bool {
        self.created_at.elapsed() < session_duration
    }

    /// Returns the nonce on the first call and `None` afterwards, mirroring a browser which
    /// only sends the page's `sse_nonce` on its initial connection.
    const fn take_nonce(&mut self) -> Option<String> {
        self.nonce.take()
    }
}

/// Maps a failed stream body read to its error variant, keeping the whole [`zeta_http::ApiError`]
/// as the source so the status code and response detail stay in the chain.
const fn stream_body_error(error: zeta_http::ApiError) -> Error {
    match error {
        error @ zeta_http::ApiError::Status { .. } => Error::StreamStatus(error),
        error => Error::StreamRequestBody(error),
    }
}

impl Client {
    /// Constructs a new [`Client`] for searching with Kagi using the given session token and
    /// default options.
    ///
    /// The token is the value of the `kagi_session` cookie from an authenticated browser session.
    ///
    /// # Errors
    ///
    /// Returns [`Error::BuildClient`] if the HTTP client fails to build.
    pub fn try_new(token: impl Into<SecretString>) -> Result<Self, Error> {
        Self::try_new_with_options(token, ClientOptions::default())
    }

    /// Constructs a new [`Client`] for searching with Kagi using the given session token and
    /// options.
    ///
    /// The token is the value of the `kagi_session` cookie from an authenticated browser session.
    ///
    /// # Errors
    ///
    /// Returns [`Error::BuildClient`] if the HTTP client fails to build, and
    /// [`Error::InvalidHeader`] if a configured header value is invalid.
    pub fn try_new_with_options(
        token: impl Into<SecretString>,
        options: ClientOptions,
    ) -> Result<Self, Error> {
        let timeout = options.timeout.unwrap_or(HTTP_TIMEOUT);
        let user_agent = options.user_agent.unwrap_or_else(|| USER_AGENT.to_string());
        let session_duration = options.session_duration.unwrap_or(SESSION_DURATION);
        let language = options.language.unwrap_or_else(|| LANGUAGE.to_string());

        let client = zeta_http::try_build(
            zeta_http::client_builder(timeout, Some(&user_agent)).cookie_store(true),
        )
        .map_err(Error::BuildClient)?;

        Ok(Self {
            http: client,
            token: token.into(),
            session: Mutex::new(None),
            session_duration,
            language: HeaderValue::from_str(&language)?,
        })
    }

    /// Attaches the session authorization header to the request, mirroring the browser which
    /// sends it with every request.
    fn authorize(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        request.header("X-Kagi-Authorization", self.token.expose_secret())
    }

    /// Builds a request shaped like a browser document navigation.
    fn document_request(&self, url: &str) -> reqwest::RequestBuilder {
        self.authorize(self.http.get(url))
            .header(ACCEPT, ACCEPT_DOCUMENT)
            .header(ACCEPT_LANGUAGE, self.language.clone())
            .header("Sec-Fetch-Dest", HeaderValue::from_static("document"))
            .header("Sec-Fetch-Mode", HeaderValue::from_static("navigate"))
            .header("Sec-Fetch-Site", HeaderValue::from_static("none"))
            .header("Sec-Fetch-User", HeaderValue::from_static("?1"))
            .header(UPGRADE_INSECURE_REQUESTS, HeaderValue::from_static("1"))
    }

    /// Builds a request shaped like a browser `EventSource` connection.
    fn stream_request(&self, url: reqwest::Url) -> reqwest::RequestBuilder {
        self.authorize(self.http.get(url))
            .header(ACCEPT, ACCEPT_EVENT_STREAM)
            .header(ACCEPT_LANGUAGE, self.language.clone())
            .header("Sec-Fetch-Dest", HeaderValue::from_static("empty"))
            .header("Sec-Fetch-Mode", HeaderValue::from_static("cors"))
            .header("Sec-Fetch-Site", HeaderValue::from_static("same-origin"))
            .header(PRAGMA, HeaderValue::from_static("no-cache"))
            .header(CACHE_CONTROL, HeaderValue::from_static("no-cache"))
            .header("Priority", HeaderValue::from_static("u=4"))
    }

    async fn fetch_new_session_data(&self) -> Result<String, Error> {
        // Issue a request with the login token to receive session cookies. The token is part of
        // the query string, so the request is intentionally not logged here.
        let token_url = url_with_query("/search", &[("token", self.token.expose_secret())]);
        let req = self.document_request(token_url.as_str());
        debug!("requesting session cookies");

        let res = zeta_http::send_at(req, Level::DEBUG)
            .await
            .map_err(Error::RequestSession)?;
        if !res.headers().contains_key(SET_COOKIE) {
            return Err(Error::SessionCookies);
        }

        // Request the main page to receive a nonce for the first stream request.
        debug!("requesting nonce");
        let req = self.document_request(BASE_URL);
        let res = zeta_http::send_at(req, Level::DEBUG)
            .await
            .map_err(Error::RequestNonce)?;
        let body = zeta_http::parse_text(res).await.map_err(Error::ReadNonce)?;

        extract_nonce(&body).ok_or(Error::Nonce)
    }

    /// Returns the nonce to include with the next stream request, refreshing the session if
    /// necessary.
    ///
    /// The nonce is only returned once per session, mirroring a browser which sends the page's
    /// `sse_nonce` on its initial connection only.
    // `Option::map_or_else` is not viable here: the `None` arm has to store the refreshed
    // session back into the guard.
    #[allow(clippy::option_if_let_else)]
    async fn take_nonce(&self) -> Result<Option<String>, Error> {
        {
            let mut guard = self.session.lock().await;

            if let Some(session) = guard
                .as_mut()
                .filter(|session| session.is_valid(self.session_duration))
            {
                return Ok(session.take_nonce());
            }
        }

        debug!("session expired or missing, refreshing...");
        let nonce = self.fetch_new_session_data().await?;

        // Double check and use the current session if it was refreshed while we were fetching
        // the new one.
        let taken = {
            let mut guard = self.session.lock().await;

            if let Some(session) = guard
                .as_mut()
                .filter(|session| session.is_valid(self.session_duration))
            {
                session.take_nonce()
            } else {
                let mut session = Session {
                    nonce: Some(nonce),
                    created_at: Instant::now(),
                };
                let taken = session.take_nonce();
                *guard = Some(session);

                taken
            }
        };

        Ok(taken)
    }

    /// Fetches one of the socket stream endpoints (`search` or `images`) and returns the messages
    /// parsed from the buffered response body.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if a session could not be established, the stream request could not
    /// be sent, or the response could not be read.
    async fn fetch_stream(&self, endpoint: &str, query: &str) -> Result<Vec<KagiMessage>, Error> {
        let nonce = self.take_nonce().await?;
        let url = url_with_query(&format!("/socket/{endpoint}"), &[("q", query)]);
        let referer = url_with_query(&format!("/{endpoint}"), &[("q", query)]);
        let req = self.stream_request(url).header(REFERER, referer.as_str());
        let req = if let Some(nonce) = nonce {
            req.query(&[("nonce", nonce)])
        } else {
            req
        };

        debug!(kagi.endpoint = %endpoint, "connecting to stream");
        let res = zeta_http::send_at(req, Level::DEBUG)
            .await
            .map_err(Error::StreamRequest)?;
        let body = zeta_http::parse_text(res)
            .await
            .map_err(stream_body_error)?;

        Ok(parse_stream(&body))
    }

    /// Searches Kagi with the given query and returns the parsed search results.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if a session could not be established, the stream request could not
    /// be sent, or the response could not be read.
    pub async fn search(&self, query: &str) -> Result<Vec<SearchResult>, Error> {
        let messages = self.fetch_stream("search", query).await?;

        Ok(parse_search_result_messages(&messages))
    }

    /// Searches Kagi images with the given query and returns the parsed image results.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if a session could not be established, the stream request could not
    /// be sent, or the response could not be read.
    pub async fn images(&self, query: &str) -> Result<Vec<ImageResult>, Error> {
        let messages = self.fetch_stream("images", query).await?;

        Ok(parse_image_result_messages(&messages))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_session_nonce_is_only_taken_once() {
        let mut session = Session {
            nonce: Some("nonce".to_string()),
            created_at: Instant::now(),
        };

        assert_eq!(session.take_nonce().as_deref(), Some("nonce"));
        assert_eq!(session.take_nonce(), None);
    }

    #[test]
    fn test_invalid_language_is_rejected() {
        let options = ClientOptions {
            language: Some("invalid\nlanguage".to_string()),
            ..ClientOptions::default()
        };

        assert!(matches!(
            Client::try_new_with_options("token", options),
            Err(Error::InvalidHeader(_))
        ));
    }

    #[test]
    fn stream_body_errors_keep_the_whole_api_error() {
        let status = zeta_http::ApiError::Status {
            status: reqwest::StatusCode::INTERNAL_SERVER_ERROR,
            body: "secret body".to_owned(),
        };

        match stream_body_error(status) {
            Error::StreamStatus(zeta_http::ApiError::Status { status, .. }) => {
                assert_eq!(status, reqwest::StatusCode::INTERNAL_SERVER_ERROR);
            }
            other => panic!("expected StreamStatus, got {other:?}"),
        }

        let parse = zeta_http::json::from_str::<serde_json::Value>("not json")
            .expect_err("the body is not json");
        let error = stream_body_error(zeta_http::ApiError::Deserialize(parse));

        assert!(matches!(error, Error::StreamRequestBody(_)), "{error:?}");
        assert!(std::error::Error::source(&error).is_some());
    }
}
