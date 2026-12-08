//! Page metadata extraction.
//!
//! Fetches a page through the portcullis sidecar, tokenizes the returned prefix with a push-based
//! HTML tokenizer, and captures the title and OpenGraph metadata of the document head. The sink
//! stops capturing as soon as the head has ended.
//!
//! The module is split by concern: `sink` captures the document head as it is tokenized, `fetch`
//! requests the page and tokenizes the body, and `tests` covers both. This module holds the
//! [`PageMetadata`] model and the fetch [`Error`].

mod fetch;
mod sink;
#[cfg(test)]
mod tests;

use thiserror::Error;

use zeta_http::ApiError;
use zeta_http::reqwest::StatusCode;

pub(crate) use self::fetch::fetch_metadata;

/// Page title and OpenGraph metadata extracted from a document head.
#[derive(Debug, Default)]
pub(crate) struct PageMetadata {
    /// The contents of the first `<title>` element.
    pub title: Option<String>,
    /// The `content` of the first `og:title` meta tag.
    pub og_title: Option<String>,
    /// The `content` of the first `og:site_name` meta tag.
    pub site_name: Option<String>,
    /// The `content` of the first `og:description` meta tag.
    pub description: Option<String>,
}

/// Errors that can occur while fetching a page.
///
/// [`Display`](std::fmt::Display) is reply-grade: it names the failure without a response body,
/// URL or sidecar detail, so a plugin may pass it to the channel. The operator detail stays in
/// [`std::error::Error::source`].
#[derive(Debug, Error)]
pub(crate) enum Error {
    /// The portcullis request failed or its reply could not be read.
    #[error(transparent)]
    Api(#[from] ApiError),
    /// The origin answered with an unsuccessful status code.
    #[error("request failed with status {status}")]
    OriginStatus {
        /// The origin's status code.
        status: StatusCode,
    },
    /// The tokenizer task failed.
    #[error("could not tokenize the response")]
    Task(#[from] tokio::task::JoinError),
}
