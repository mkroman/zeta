//! Search the web and images through Kagi.
//!
//! The `.g <query>` command posts the title and URL of the top web result, and `.gis <query>`
//! posts the first Kagi Images result (with its image URL), both as a reply prefixed with the
//! Kagi name. No results and search errors are sent as a plain reply.
//!
//! Kagi is a cookie-authenticated service: the client holds a session token — set in
//! `[plugins.kagi]`, falling back to the `KAGI_SESSION_TOKEN` environment variable — and
//! refreshes the session after `session_duration` (with an `Accept-Language` header taken from
//! the `language` setting). A missing token fails plugin initialization and the plugin is
//! skipped at startup; the HTTP timeout and user agent come from the shared `[http]` settings.

use std::future::Future;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use zeta_plugin::irc::{labeled_reply, plain_reply, send_lookup_reply, unstyle_text};
use zeta_plugin::{Client, CommandEvent, Context, ZetaError, plugin, plugin_err, resolve_secret};

/// Settings for the kagi plugin, from its `[plugins.kagi]` configuration section.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    /// The Kagi session token (the `kagi_session` cookie value).
    ///
    /// Falls back to the `KAGI_SESSION_TOKEN` environment variable when unset.
    pub session_token: Option<String>,
    /// How long a search session stays valid before it is refreshed.
    #[serde(with = "humantime_serde")]
    pub session_duration: Duration,
    /// The `Accept-Language` header sent with requests.
    pub language: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            session_token: None,
            session_duration: kagi::SESSION_DURATION,
            language: kagi::LANGUAGE.to_string(),
        }
    }
}

/// Kagi search integration.
#[derive(Debug)]
pub struct Kagi {
    /// Kagi search client.
    client: kagi::Client,
}

#[plugin(name = "kagi", settings = Settings)]
impl Kagi {
    fn new(ctx: &Context, settings: &Settings) -> Result<Self, ZetaError> {
        let token = resolve_secret(settings.session_token.as_deref(), "KAGI_SESSION_TOKEN")?;
        let mut options = kagi::ClientOptions::default();
        options.timeout = Some(ctx.config().http().timeout);
        options.user_agent = Some(ctx.config().http().user_agent.clone());
        options.session_duration = Some(settings.session_duration);
        options.language = Some(settings.language.clone());
        let client = kagi::Client::try_new_with_options(token, options).map_err(plugin_err)?;

        Ok(Self { client })
    }

    /// Replies to `.g` with the top search result for the query.
    #[command(
        ".g",
        "Search with Kagi and link the top result",
        event,
        usage_hint = "<query>"
    )]
    async fn search(
        &self,
        _ctx: &Context,
        client: &Client,
        command: &CommandEvent,
    ) -> Result<(), ZetaError> {
        self.reply_with_search(
            client,
            command,
            self.client.search(command.args()),
            |result| format!("{} - {}", unstyle_text(&result.title), result.url),
            "kagi search failed",
        )
        .await
    }

    /// Replies to `.gis` with the first image result for the query.
    #[command(
        ".gis",
        "Search Kagi Images and link the first result",
        event,
        usage_hint = "<query>"
    )]
    async fn search_images(
        &self,
        _ctx: &Context,
        client: &Client,
        command: &CommandEvent,
    ) -> Result<(), ZetaError> {
        self.reply_with_search(
            client,
            command,
            self.client.images(command.args()),
            |result| format!("{} - {}", unstyle_text(&result.title), result.image_url),
            "kagi image search failed",
        )
        .await
    }

    /// Replies with the first of `lookup`'s results described by `describe`, or a plain reply on
    /// no results or a failed lookup.
    async fn reply_with_search<T>(
        &self,
        client: &Client,
        command: &CommandEvent,
        lookup: impl Future<Output = Result<Vec<T>, kagi::Error>>,
        describe: impl FnOnce(&T) -> String,
        context: &'static str,
    ) -> Result<(), ZetaError> {
        send_lookup_reply(
            client,
            command.channel(),
            lookup,
            |results| {
                results.first().map_or_else(
                    || plain_reply("No results"),
                    |result| labeled_reply("Kagi", describe(result)),
                )
            },
            |err| {
                zeta_plugin::log_lookup_failure!(err, is_expected(&err), context);
                plain_reply(err)
            },
        )
        .await?;

        Ok(())
    }
}

/// Returns whether `err` wraps a failure the HTTP layer already logged: the transport/nonce/
/// session requests and the API responses, while local construction errors stay unexpected.
const fn is_expected(err: &kagi::Error) -> bool {
    matches!(
        err,
        kagi::Error::StreamRequest(_)
            | kagi::Error::StreamStatus(_)
            | kagi::Error::StreamRequestBody(_)
            | kagi::Error::RequestNonce(_)
            | kagi::Error::ReadNonce(_)
            | kagi::Error::RequestSession(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeta_test_support::settings_tests;

    settings_tests! {
        Settings,
        settings,
        default: {
            assert!(settings.session_token.is_none());
            assert_eq!(settings.session_duration, kagi::SESSION_DURATION);
            assert_eq!(settings.language, kagi::LANGUAGE);
        }
        deserialize: {
            "session_token": "secret",
            "session_duration": "1h",
            "language": "da-DK,da;q=0.9",
        } assert: {
            assert_eq!(settings.session_token.as_deref(), Some("secret"));
            assert_eq!(settings.session_duration, Duration::from_hours(1));
            assert_eq!(settings.language, "da-DK,da;q=0.9");
        }
    }

    #[test]
    fn expected_errors_are_the_wrapped_http_failures() {
        assert!(is_expected(&kagi::Error::StreamRequest(
            zeta_test_support::request_error()
        )));
        assert!(is_expected(&kagi::Error::StreamStatus(
            zeta_test_support::api_error()
        )));
        assert!(is_expected(&kagi::Error::StreamRequestBody(
            zeta_test_support::api_error()
        )));
        assert!(is_expected(&kagi::Error::RequestNonce(
            zeta_test_support::request_error()
        )));
        assert!(is_expected(&kagi::Error::ReadNonce(
            zeta_test_support::api_error()
        )));
        assert!(is_expected(&kagi::Error::RequestSession(
            zeta_test_support::request_error()
        )));

        assert!(!is_expected(&kagi::Error::SessionCookies));
        assert!(!is_expected(&kagi::Error::Nonce));
        assert!(!is_expected(&kagi::Error::BuildClient(
            zeta_test_support::request_error()
        )));
    }
}
