//! Error types for the Reddit client.

use reqwest::StatusCode;
use serde_json::Error as JsonError;
use serde_path_to_error::Error as ErrorWithSerdePath;

/// Re-export of the shared transport error, which strips the token-bearing request URL
/// before anything formats it.
pub use zeta_http::RequestError;

/// Errors that can occur while using the Reddit API.
#[derive(thiserror::Error, Debug)]
#[non_exhaustive]
pub enum Error {
    /// The HTTP client could not be built.
    #[error("could not build http client")]
    BuildClient(#[source] RequestError),
    /// A request could not be sent, or its body could not be read.
    #[error("request error: {0}")]
    Reqwest(#[source] RequestError),
    /// The submission response could not be parsed.
    #[error("could not deserialize submission json: {0}")]
    DeserializeSubmission(#[source] ErrorWithSerdePath<JsonError>),
    /// The subreddit response could not be parsed.
    #[error("could not deserialize subreddit json: {0}")]
    DeserializeSubreddit(#[source] ErrorWithSerdePath<JsonError>),
    /// The subreddit does not exist.
    #[error("subreddit not found")]
    SubredditNotFound,
    /// The submission does not exist or no submission has the linked media.
    #[error("submission not found")]
    SubmissionNotFound,
    /// The image path is not a valid i.redd.it image path.
    #[error("invalid reddit image path")]
    InvalidImagePath,
    /// The submission, comment, or video id is not a valid Reddit id.
    #[error("invalid reddit id")]
    InvalidId,
    /// The subreddit name is not a valid Reddit subreddit name.
    #[error("invalid subreddit name")]
    InvalidSubreddit,
    /// The username is not a valid Reddit username.
    #[error("invalid username")]
    InvalidUsername,
    /// The server responded with a non-success status code other than `404`.
    #[error("http error: {0}")]
    Http(StatusCode),
    /// The response body is in an unexpected format.
    #[error("could not deserialize response as it is in unexpected format")]
    InvalidResponse,
    /// The response handling produced an [`ApiError`](zeta_http::ApiError) other than a status
    /// or request failure.
    ///
    /// [`parse_text`](zeta_http::parse_text) only returns `Status` or `Request` errors, both
    /// mapped to their own variants; this keeps a future [`zeta_http::ApiError`] variant (and
    /// the otherwise-unreachable `Deserialize`) in the source chain while keeping the same
    /// reply-grade sentence as [`Error::InvalidResponse`].
    #[error("could not deserialize response as it is in unexpected format")]
    UnexpectedResponse(#[source] zeta_http::ApiError),
    /// The short link did not redirect to a submission, comment, or gallery link.
    #[error("expected the short link to redirect to a submission or comment")]
    RedirectRedditLink,
    /// The authentication token request failed or its response could not be parsed.
    ///
    /// `Display` is reply-grade; the operator detail stays in the [`zeta_http::ApiError`] source.
    #[error("could not request authentication token")]
    Auth(#[from] zeta_http::ApiError),
    /// The response `Location` header is missing or not a valid absolute URL.
    #[error("the redirect location is invalid")]
    InvalidRedirect(#[source] zeta_http::RedirectError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_errors_display_the_status_without_a_source() {
        let error = Error::Http(StatusCode::INTERNAL_SERVER_ERROR);

        assert_eq!(error.to_string(), "http error: 500 Internal Server Error");
        assert!(std::error::Error::source(&error).is_none());
    }

    #[test]
    fn auth_errors_display_reply_grade_and_keep_the_api_source() {
        let error = Error::Auth(zeta_http::ApiError::Status {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            body: "secret body".to_owned(),
        });

        assert_eq!(error.to_string(), "could not request authentication token");
        assert!(!error.to_string().contains("secret body"));
        assert!(std::error::Error::source(&error).is_some());
    }

    #[test]
    fn unexpected_response_keeps_the_api_source_and_the_invalid_response_wording() {
        let error = Error::UnexpectedResponse(zeta_http::ApiError::Status {
            status: StatusCode::BAD_REQUEST,
            body: "secret body".to_owned(),
        });

        assert_eq!(
            error.to_string(),
            "could not deserialize response as it is in unexpected format"
        );
        assert!(!error.to_string().contains("secret body"));
        assert!(std::error::Error::source(&error).is_some());
    }
}
