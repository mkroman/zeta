use std::error::Error as StdError;

use thiserror::Error;

/// A boxed, trait-object error for plugin initialization.
///
/// Used internally in plugin `new()` methods to allow heterogeneous errors
/// before wrapping into [`Error::Plugin`].
pub type BoxError = Box<dyn StdError + Send + Sync>;

/// An error that occurred during plugin activity.
#[derive(Error, Debug)]
#[non_exhaustive]
pub enum Error {
    /// An IRC protocol or communication error.
    #[error("IRC error: {0}")]
    Irc(#[from] irc::error::Error),
    /// A plugin-specific error, boxed from the plugin's own error type.
    #[error("Plugin error: {0}")]
    Plugin(#[from] BoxError),
    /// A plugin's `[plugins.<name>]` section did not deserialize into its settings type.
    ///
    /// [`Display`](std::fmt::Display) is reply-grade and names the plugin; the deserialization
    /// detail, including the path to the offending value, stays in [`source`](StdError::source).
    #[error("invalid settings for plugin `{plugin}`")]
    InvalidSettings {
        /// The name of the plugin whose settings are invalid.
        plugin: &'static str,
        /// The deserialization error.
        #[source]
        source: Box<figment::Error>,
    },
    /// A required secret was neither configured nor set in its environment variable.
    ///
    /// [`Display`](std::fmt::Display) is reply-grade and names the setting to configure; it
    /// never carries a secret value.
    #[error("the `{name}` setting is not configured")]
    MissingSecret {
        /// The name of the environment variable (or the plugin setting) the secret is read from.
        name: String,
    },
}

/// Wraps any error into [`Error::Plugin`].
///
/// Accepts errors that implement [`StdError + Send + Sync`] and boxes them
/// into a [`BoxError`], then wraps into [`Error::Plugin`].
#[must_use]
pub fn plugin_err<E: StdError + Send + Sync + 'static>(e: E) -> Error {
    Error::Plugin(Box::new(e))
}

/// An error that carries only a message, used by [`plugin_err_message`].
#[derive(Debug)]
struct MessageError(String);

impl std::fmt::Display for MessageError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl StdError for MessageError {}

/// Wraps a plain message into [`Error::Plugin`].
///
/// Lets callers turn a message or a third-party crate's string error into an [`enum@Error`]
/// without constructing an `std::io::Error`.
#[must_use]
pub fn plugin_err_message(message: impl Into<String>) -> Error {
    Error::Plugin(Box::new(MessageError(message.into())))
}

/// Logs a failed lookup once, at the level its expectation calls for.
///
/// `$expected` covers domain misses and failures an inner layer already logged: those log at
/// `debug`, while every other failure logs at `warn`. `$expected` is evaluated once. The logged
/// `exception.message` is the operator-grade [`Chain`](crate::Chain) of `$error`, and `$context`
/// is the log's message (`"{}", $context`). Because the macro expands in the caller's module,
/// the events use the caller's tracing target — a plugin's own target responds to
/// `plugins=debug`.
///
/// ```ignore
/// zeta_plugin::log_lookup_failure!(
///     error,
///     is_expected_miss(&error),
///     "could not fetch the details"
/// );
/// ```
#[macro_export]
macro_rules! log_lookup_failure {
    ($error:expr, $expected:expr, $context:expr $(,)?) => {
        if $expected {
            $crate::__private::tracing::debug!(
                exception.message = %$crate::Chain(&$error),
                "{}", $context
            );
        } else {
            $crate::__private::tracing::warn!(
                exception.message = %$crate::Chain(&$error),
                "{}", $context
            );
        }
    };
}

/// Resolves a secret from an optional configured value, falling back to an environment variable.
///
/// The configured value takes precedence when it is set and non-empty; otherwise the value of the
/// `name` environment variable is used. Empty values count as unset on both sides, so a blank
/// configured value or environment variable never becomes the secret. This lets users keep
/// secrets out of `config.toml` (for example through a secret manager) while still allowing them
/// to be configured directly.
///
/// # Errors
///
/// Returns [`Error::MissingSecret`] if neither the configured value nor the environment variable
/// is set. The error names the setting to configure, never the secret.
pub fn resolve_secret(value: Option<&str>, name: &str) -> Result<String, Error> {
    zeta_utils::settings::resolve_optional_setting(value, name).ok_or_else(|| {
        Error::MissingSecret {
            name: name.to_owned(),
        }
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use serde::de::Error as _;
    use tracing_subscriber::layer::SubscriberExt as _;

    use super::*;

    /// An environment variable name that tests can rely on not being set.
    const UNSET: &str = "ZETA_TEST_RESOLVE_SECRET_UNSET";

    #[test]
    fn configured_secret_takes_precedence() {
        let secret = resolve_secret(Some("configured"), UNSET).expect("configured secret");

        assert_eq!(secret, "configured");
    }

    #[test]
    fn plugin_err_message_wraps_the_message_in_the_plugin_variant() {
        let error = plugin_err_message("third-party failure");

        let Error::Plugin(inner) = &error else {
            panic!("a plain message is wrapped in the plugin variant: {error:?}");
        };

        assert!(error.to_string().contains("third-party failure"), "{error}");
        assert!(
            StdError::source(inner.as_ref()).is_none(),
            "the plain message has no source of its own: {inner:?}"
        );
    }

    /// The lookup-failure macro logs at the level `$expected` selects, under the caller's
    /// target, with the context message and the error's source chain.
    #[test]
    fn lookup_failure_macro_uses_the_callers_target_and_source_chain() {
        const DETAIL: &str = "operator detail";

        let error = Error::InvalidSettings {
            plugin: "test_plugin",
            source: Box::new(figment::Error::custom(DETAIL)),
        };
        let expected_calls = Cell::new(0);
        let buffer = zeta_test_support::LogBuffer::default();
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(buffer.clone()),
        );

        tracing::subscriber::with_default(subscriber, || {
            crate::log_lookup_failure!(
                error,
                {
                    expected_calls.set(expected_calls.get() + 1);
                    true
                },
                "looked up the expected miss"
            );
            crate::log_lookup_failure!(
                error,
                {
                    expected_calls.set(expected_calls.get() + 1);
                    false
                },
                "looked up the failure"
            );
        });

        assert_eq!(
            expected_calls.get(),
            2,
            "$expected is evaluated once per call"
        );

        let logged =
            String::from_utf8(buffer.0.lock().expect("log buffer lock").clone()).expect("utf-8");

        let expected_line = logged
            .lines()
            .find(|line| line.contains("looked up the expected miss"))
            .expect("the expected miss is logged");
        assert!(expected_line.contains("DEBUG"), "{logged}");
        assert!(
            expected_line.contains("zeta_plugin::error::tests"),
            "{logged}"
        );
        assert!(
            expected_line.contains("invalid settings for plugin `test_plugin`"),
            "{logged}"
        );
        assert!(expected_line.contains(DETAIL), "{logged}");

        let failure_line = logged
            .lines()
            .find(|line| line.contains("looked up the failure"))
            .expect("the failure is logged");
        assert!(failure_line.contains("WARN"), "{logged}");
        assert!(!failure_line.contains("DEBUG"), "{logged}");
        assert!(
            failure_line.contains("zeta_plugin::error::tests"),
            "{logged}"
        );
        assert!(
            failure_line.contains("invalid settings for plugin `test_plugin`"),
            "{logged}"
        );
        assert!(failure_line.contains(DETAIL), "{logged}");
    }

    #[test]
    fn missing_secret_is_an_error() {
        let error = resolve_secret(None, UNSET).expect_err("missing secret");

        assert_eq!(
            error.to_string(),
            format!("the `{UNSET}` setting is not configured")
        );
    }

    #[test]
    fn empty_secret_without_environment_is_an_error() {
        let error = resolve_secret(Some(""), UNSET).expect_err("missing secret");

        assert_eq!(
            error.to_string(),
            format!("the `{UNSET}` setting is not configured")
        );
    }

    /// The reply text a channel may see per variant, the internal text that must stay out of it,
    /// and the operator detail the log recovers through [`Chain`](crate::Chain).
    #[test]
    fn error_display_is_reply_grade_and_the_chain_keeps_the_detail() {
        const DETAIL: &str = "invalid type: string \"not a number\", expected u32";

        let cases = [
            (
                Error::InvalidSettings {
                    plugin: "test_plugin",
                    source: Box::new(figment::Error::custom(DETAIL)),
                },
                "invalid settings for plugin `test_plugin`",
                Some(DETAIL),
            ),
            (
                Error::MissingSecret {
                    name: UNSET.to_owned(),
                },
                "the `ZETA_TEST_RESOLVE_SECRET_UNSET` setting is not configured",
                None,
            ),
        ];

        for (error, reply, detail) in cases {
            // A channel may see `Display`: it names the failure without the source text.
            assert_eq!(error.to_string(), reply);

            let Some(detail) = detail else {
                continue;
            };

            assert!(
                !reply.contains(detail),
                "the reply must not carry the source text: {reply}"
            );

            // The operator log recovers the detail through the chain.
            let chain = crate::Chain(&error).to_string();
            assert!(chain.contains(detail), "{chain}");
        }
    }
}
