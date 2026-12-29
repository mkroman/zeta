//! The DNS lookup logging and span flow shared by the plugins that resolve names.
//!
//! A lookup logs its question at debug, runs inside a `dns.lookup` span carrying the `OTel`
//! `dns.question.name` attribute, and logs the resolved addresses at debug through
//! [`log_answers`], which builds the answer list only when debug logging is enabled for its
//! target.
//!
//! Events and spans emit under the `plugins_shared::dns` target, covered by the default
//! `plugins=info` filter; use `plugins_shared=debug` for per-operation detail.

use std::future::Future;

use tracing::Instrument;

/// Runs `lookup` inside a `dns.lookup` span for `name`, after logging the question at debug.
///
/// `question` is the debug message naming the lookup, e.g. `"resolving domain"`. The span
/// carries `dns.question.name`, the OpenTelemetry convention for the name a DNS query asks for:
/// <https://opentelemetry.io/docs/specs/semconv/registry/attributes/dns/>.
///
/// The event and span emit under the `plugins_shared::dns` target, covered by the default
/// `plugins=info` filter; set `plugins_shared=debug` for per-operation detail.
///
/// # Errors
///
/// Returns the error produced by `lookup` unchanged.
pub async fn lookup<T, E>(
    name: &str,
    question: &'static str,
    lookup: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    // `dns.question.name` is the OpenTelemetry convention for the name a DNS query asks
    // for: https://opentelemetry.io/docs/specs/semconv/registry/attributes/dns/
    tracing::debug!(dns.question.name = %name, "{}", question);

    let span = tracing::info_span!("dns.lookup", dns.question.name = %name);

    lookup.instrument(span).await
}

/// Logs the resolved addresses at debug when any were resolved.
///
/// `addresses` builds the answer list and is called only when debug logging is enabled for the
/// `plugins_shared::dns` target, so callers pass a closure over their lookup instead of gating
/// the collection themselves.
///
/// `dns.answers` is the OpenTelemetry convention for the addresses a lookup resolved to:
/// <https://opentelemetry.io/docs/specs/semconv/registry/attributes/dns/>. It is a string array
/// per convention; tracing macros have no array value type, so it goes through Debug as a single
/// string.
///
/// The event emits under the `plugins_shared::dns` target, covered by the default `plugins=info`
/// filter; set `plugins_shared=debug` for per-operation detail.
pub fn log_answers(addresses: impl FnOnce() -> Vec<String>, message: &'static str) {
    if !tracing::enabled!(tracing::Level::DEBUG) {
        return;
    }

    let addresses = addresses();
    if !addresses.is_empty() {
        tracing::debug!(dns.answers = ?addresses, "{}", message);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use tracing_subscriber::layer::SubscriberExt as _;

    use super::*;

    #[tokio::test]
    async fn lookup_returns_the_inner_result_and_logs_the_question() {
        let buffer = zeta_test_support::LogBuffer::default();
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(buffer.clone()),
        );
        let guard = tracing::subscriber::set_default(subscriber);

        let calls = Cell::new(0);
        let value = lookup("example.com", "resolving domain", async {
            calls.set(calls.get() + 1);

            Ok::<_, ()>(42)
        })
        .await
        .expect("the lookup result is returned unchanged");

        drop(guard);

        assert_eq!(value, 42);
        assert_eq!(calls.get(), 1);

        let logged =
            String::from_utf8(buffer.0.lock().expect("log buffer lock").clone()).expect("utf-8");
        assert!(logged.contains("resolving domain"), "{logged}");
        assert!(logged.contains("example.com"), "{logged}");
    }

    #[tokio::test]
    async fn lookup_runs_the_future_inside_the_question_span() {
        let recorder = zeta_test_support::SpanRecorder::default();
        let subscriber = tracing_subscriber::registry().with(recorder.clone());

        let inner_span_id = {
            let _guard = tracing::subscriber::set_default(subscriber);

            lookup("example.com", "resolving domain", async {
                let current = tracing::Span::current();

                assert_eq!(
                    current.metadata().map(tracing::metadata::Metadata::name),
                    Some("dns.lookup")
                );
                Ok::<_, ()>(current.id())
            })
            .await
            .expect("the lookup succeeds")
        };

        let spans = recorder.spans();
        let span = spans
            .iter()
            .find(|span| span.name() == "dns.lookup")
            .expect("the dns.lookup span should be recorded");
        assert_eq!(span.field("dns.question.name"), Some("example.com"));
        assert_eq!(inner_span_id.as_ref(), Some(span.id()));
    }

    #[test]
    fn log_answers_only_logs_when_there_are_addresses() {
        let buffer = zeta_test_support::LogBuffer::default();
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(buffer.clone()),
        );
        let guard = tracing::subscriber::set_default(subscriber);

        log_answers(Vec::new, "resolved domain");
        log_answers(|| vec!["203.0.113.1".to_owned()], "resolved domain");

        drop(guard);

        let logged =
            String::from_utf8(buffer.0.lock().expect("log buffer lock").clone()).expect("utf-8");
        assert_eq!(logged.matches("resolved domain").count(), 1, "{logged}");
        assert!(logged.contains("203.0.113.1"), "{logged}");
    }

    #[test]
    fn log_answers_skips_collecting_answers_when_debug_is_disabled() {
        let buffer = zeta_test_support::LogBuffer::default();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .with_writer(buffer.clone())
            .finish();
        let guard = tracing::subscriber::set_default(subscriber);

        let built = Cell::new(false);
        log_answers(
            || {
                built.set(true);
                vec!["203.0.113.1".to_owned()]
            },
            "resolved domain",
        );

        drop(guard);

        assert!(
            !built.get(),
            "the answers closure must not run at info level"
        );

        let logged =
            String::from_utf8(buffer.0.lock().expect("log buffer lock").clone()).expect("utf-8");
        assert!(logged.is_empty(), "{logged}");
    }
}
