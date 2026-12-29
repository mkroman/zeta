//! A client for querying the Danish dictionary web service (ordnet.dk).
//!
//! This module provides a high-level async interface for making requests to the dictionary and
//! parsing the results into structured data.

use zeta_http::HttpClient;

use crate::{DictionaryDocument, Error};

/// Parses a dictionary page on a blocking thread.
///
/// Parsing a full page is synchronous CPU work (`Html::parse_document`); on the blocking pool
/// it cannot stall the async executor while it runs. A failed task — e.g. a panic in the HTML
/// parser — is reported as [`Error::Parse`].
async fn parse_on_blocking_thread(
    parse: impl FnOnce() -> Result<DictionaryDocument, Error> + Send + 'static,
) -> Result<DictionaryDocument, Error> {
    tokio::task::spawn_blocking(parse)
        .await
        .map_err(|error| Error::Parse(error.to_string()))?
}

/// The URL of the dictionary's query endpoint.
const QUERY_URL: &str = "https://ws.dsl.dk/ddo/query";
/// The name of the query parameter used to specify the word to look up.
const QUERY_WORD_PARAM: &str = "q";

/// An asynchronous client for the Danish Dictionary (Den Danske Ordbog).
///
/// This client handles the construction of HTTP requests, sending them to the dictionary service,
/// and parsing the HTML response.
#[derive(Debug)]
pub struct Client {
    /// The underlying [`reqwest::Client`] used for making HTTP requests.
    client: HttpClient,
}

impl Client {
    /// Constructs a new `Client` with default settings.
    ///
    /// This method configures the client with gzip support, the shared 30-second timeout, and
    /// disables redirects.
    ///
    /// # Errors
    ///
    /// Returns an [`Error::BuildClient`] if the underlying `reqwest` client fails to build. See
    /// [`reqwest::ClientBuilder::build`] for more details on potential failures.
    pub fn try_new() -> Result<Self, Error> {
        let client = zeta_http::try_build(
            zeta_http::client_builder(zeta_http::DEFAULT_TIMEOUT, None).gzip(true),
        )
        .map_err(Error::BuildClient)?;

        Ok(Self::with_client(client))
    }

    /// Constructs a `Client` using a pre-configured `reqwest::Client`.
    ///
    /// This is useful if you want to share an HTTP client between multiple services or require
    /// custom configuration (e.g., proxies, custom headers).
    ///
    /// # Arguments
    ///
    /// * `client` - An existing `reqwest::Client` instance.
    #[must_use]
    pub fn with_client(client: reqwest::Client) -> Self {
        Self {
            client: client.into(),
        }
    }

    /// Queries the dictionary for a specific word and returns the parsed result.
    ///
    /// This function performs the entire process of sending a request, awaiting the response, and
    /// parsing the HTML body into a [`DictionaryDocument`].
    ///
    /// # Arguments
    ///
    /// * `word` - The word to look up in the dictionary (e.g., "hest").
    ///
    /// # Errors
    ///
    /// This function can fail in several ways, returning an [`Error`]:
    /// - [`Error::Request`]: If the HTTP request fails due to network issues, a timeout, or
    ///   reading the response body fails.
    /// - [`Error::Status`]: If the server returns a non-successful status code (e.g. 404, 500).
    /// - [`Error::MissingElement`]: If the response body is received but the HTML
    ///   is malformed or does not match the expected structure, preventing parsing.
    /// - [`Error::Parse`]: If the blocking parse task fails, e.g. because the HTML parser
    ///   panicked.
    pub async fn query(&self, word: &str) -> Result<DictionaryDocument, Error> {
        let request = self
            .client
            .get(QUERY_URL)
            .query(&[(QUERY_WORD_PARAM, word)]);
        let response = zeta_http::send_at(request, tracing::Level::DEBUG)
            .await
            .map_err(Error::Request)?;

        let body = zeta_http::parse_text(response)
            .await
            .map_err(|error| match error {
                zeta_http::ApiError::Status { status, .. } => Error::Status(status),
                zeta_http::ApiError::Request(error) => Error::Request(error),
                // `parse_text` only returns `Status` or `Request`; `Deserialize` is
                // unreachable today but keeps its message if response handling ever parses.
                zeta_http::ApiError::Deserialize(error) => Error::Parse(error.to_string()),
                // `ApiError` is `#[non_exhaustive]`: keep a future variant's message instead of
                // discarding it.
                other => Error::Parse(format!("unexpected api error: {other}")),
            })?;

        parse_on_blocking_thread(move || DictionaryDocument::from_html(body)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn parses_the_response_body_on_a_blocking_thread() {
        let html = zeta_test_support::fixture!("queries/hest.html");

        let document = parse_on_blocking_thread(move || DictionaryDocument::from_html(html))
            .await
            .expect("parsed document");

        assert_eq!(document.entries.len(), 1);
        assert_eq!(document.entries[0].head.keyword, "hest");
    }

    #[tokio::test]
    async fn failed_parse_tasks_are_reported_as_parse_errors() {
        let error = parse_on_blocking_thread(|| panic!("parser panicked"))
            .await
            .expect_err("a panicking parse task should fail");

        assert!(matches!(&error, Error::Parse(_)), "{error:?}");
        assert!(
            error
                .to_string()
                .starts_with("could not parse the dictionary page:")
        );
    }

    #[tokio::test]
    async fn parser_errors_keep_their_own_variant() {
        // A page that parses but lacks the expected structure is the parser's error, not a
        // failed task.
        let html = r#"<html><body><span class="ar"></span></body></html>"#;

        let error = parse_on_blocking_thread(move || DictionaryDocument::from_html(html))
            .await
            .expect_err("a malformed entry should fail");

        assert!(matches!(&error, Error::MissingElement(_)), "{error:?}");
    }
}
