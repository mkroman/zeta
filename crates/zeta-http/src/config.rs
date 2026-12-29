//! HTTP client configuration.
//!
//! The host deserializes this section and hands it to the plugins through their context; the
//! shared client builders in this crate consume it directly.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The `User-Agent` header [`HttpConfig`] sends by default, and the shared client builder's
/// default when an API has no identity of its own.
pub const DEFAULT_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64; rv:162.0) Gecko/20100101 Firefox/162.0";

/// The duration before an HTTP request times out by default.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// HTTP client configuration.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct HttpConfig {
    /// Duration before an HTTP request times out.
    #[serde(with = "humantime_serde")]
    pub timeout: Duration,
    /// The `User-Agent` header sent with HTTP requests.
    pub user_agent: String,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_TIMEOUT,
            user_agent: DEFAULT_USER_AGENT.to_string(),
        }
    }
}

/// Optional overrides for building an HTTP client.
///
/// Unset options keep the client's own defaults. The timeout defaults to [`DEFAULT_TIMEOUT`];
/// an unset `user_agent` leaves the HTTP client's own default user agent, which is not
/// necessarily [`DEFAULT_USER_AGENT`] — a client crate may default to its own crate/version
/// identity instead.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClientOptions {
    /// The request timeout; unset keeps [`DEFAULT_TIMEOUT`].
    pub timeout: Option<Duration>,
    /// The `User-Agent` header; unset leaves the client's default user agent (not necessarily
    /// [`DEFAULT_USER_AGENT`]).
    pub user_agent: Option<String>,
}

#[cfg(feature = "http")]
impl HttpConfig {
    /// Validates the values the shared HTTP client is built from.
    ///
    /// The client builder cannot represent an invalid `user_agent`, and failing at configuration
    /// load is preferable to panicking on the first request — the shared client is built lazily.
    ///
    /// # Errors
    ///
    /// Returns an error when `user_agent` is not a valid HTTP header value.
    pub fn validate(&self) -> Result<(), reqwest::header::InvalidHeaderValue> {
        reqwest::header::HeaderValue::try_from(self.user_agent.as_str()).map(|_| ())
    }
}
