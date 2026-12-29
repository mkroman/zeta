//! Error types for the Kagi client.

/// Re-export of the shared transport error, which strips the login-token request URL
/// before anything formats it.
pub use zeta_http::RequestError;

/// Errors that can occur while searching with Kagi.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The stream request could not be sent.
    #[error("could not send stream request")]
    StreamRequest(#[source] RequestError),
    /// The stream request returned a non-success HTTP status.
    ///
    /// Wraps the [`zeta_http::ApiError::Status`] so the status code and response detail stay
    /// in the source chain while `Display` remains the reply-grade sentence.
    #[error("stream request returned an error status")]
    StreamStatus(#[source] zeta_http::ApiError),
    /// The response body of the stream request could not be read.
    #[error("could not read response body of stream request")]
    StreamRequestBody(#[source] zeta_http::ApiError),
    /// The nonce request could not be sent.
    #[error("could not send nonce request")]
    RequestNonce(#[source] RequestError),
    /// The nonce response could not be read.
    #[error("could not read nonce response")]
    ReadNonce(#[source] zeta_http::ApiError),
    /// The session request could not be sent.
    #[error("could not send session request")]
    RequestSession(#[source] RequestError),
    /// The response did not include session cookies, indicating an invalid login token.
    #[error("response did not include session valid cookies - is the login token valid?")]
    SessionCookies,
    /// The response did not include a nonce.
    #[error("response did not include a nonce")]
    Nonce,
    /// A configured header value is invalid.
    #[error("invalid header value: {0}")]
    InvalidHeader(#[from] reqwest::header::InvalidHeaderValue),
    /// The HTTP client could not be built.
    #[error("could not build http client")]
    BuildClient(#[source] RequestError),
}

#[cfg(test)]
mod tests {
    use reqwest::StatusCode;
    use zeta_utils::error::Chain;

    use super::*;

    #[test]
    fn stream_status_keeps_its_reply_sentence_and_the_status_in_the_chain() {
        let error = Error::StreamStatus(zeta_http::ApiError::Status {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            body: "secret body".to_owned(),
        });

        assert_eq!(error.to_string(), "stream request returned an error status");
        assert!(!error.to_string().contains("secret body"));

        let chained = Chain(&error).to_string();
        assert!(chained.contains("500"), "{chained}");
    }

    #[test]
    fn read_nonce_keeps_its_reply_sentence_and_api_source() {
        let error = Error::ReadNonce(zeta_http::ApiError::Status {
            status: StatusCode::BAD_REQUEST,
            body: "secret body".to_owned(),
        });

        assert_eq!(error.to_string(), "could not read nonce response");
        assert!(std::error::Error::source(&error).is_some());
        assert!(Chain(&error).to_string().contains("400"));
        assert!(!error.to_string().contains("secret body"));
    }
}
