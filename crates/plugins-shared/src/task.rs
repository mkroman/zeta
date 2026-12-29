//! The background-task flows shared by the plugins that answer from a task or refresh a cache.
//!
//! A handler that fetches or resolves before it can reply must not block the message loop, but
//! spawning one task per event would let a burst of events fan out without bound. The plugins
//! therefore queue the work behind a semaphore, acquire the permit before the task exists, and
//! reply from inside the task through the client's sender.
//!
//! Cached API data has a second background flow: [`refresh_or_warn!`](crate::refresh_or_warn)
//! wraps a refresh so a failure is logged with its source chain instead of failing a caller, and
//! [`spawn_ttl_refresh!`](crate::spawn_ttl_refresh) runs that refresh on a skipped-tick interval
//! in a task of its own.

use std::future::Future;
use std::sync::Arc;

use irc::client::{Client, Sender};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tracing::Instrument;

/// Waits for one of `permits` before the reply task exists.
///
/// This is part of the [`spawn_reply_task!`](crate::spawn_reply_task) expansion; call the macro
/// instead of this function.
///
/// # Panics
///
/// Panics if `permits` was closed, which no plugin does.
#[doc(hidden)]
pub async fn acquire(permits: Arc<Semaphore>) -> OwnedSemaphorePermit {
    permits
        .acquire_owned()
        .await
        .expect("the reply task semaphore is never closed")
}

/// Spawns `work` as a reply task holding `permit`.
///
/// This is the body of [`spawn_reply_task!`](crate::spawn_reply_task); call the macro instead of
/// this function so the span gets its name.
///
/// The permit is moved into the task and released by its drop, on success, error and
/// cancellation alike. `work` receives the client's sender and the channel, and replies through
/// [`send_reply_via`](zeta_plugin::irc::send_reply_via), logging a failed send itself.
#[doc(hidden)]
pub fn spawn<F, Fut>(
    permit: OwnedSemaphorePermit,
    client: &Client,
    channel: &str,
    span: tracing::Span,
    work: F,
) where
    F: FnOnce(Sender, String) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send,
{
    let sender = client.sender();
    let channel = channel.to_owned();

    tokio::spawn(
        async move {
            let _permit = permit;

            work(sender, channel).await;
        }
        .instrument(span),
    );
}

/// Spawns a task that replies to `channel`, waiting for one of `permits` first.
///
/// The span is named `$span` and carries the redacted URL: without it, the task's logs would
/// only ever reach stdout. It is a child of the caller's span, created while the caller is
/// current, so the work stays in the event's trace even though the handler returns (and its span
/// closes) first. The target stays under `zeta`: the span parents the HTTP client span, and
/// disabling it with a plugin log filter would leave that span as a trace root of its own.
///
/// `work` receives the client's sender and the channel, and must send its reply through
/// [`send_reply_via`](zeta_plugin::irc::send_reply_via), logging a failed send with `warn!`.
/// The returned future acquires the permit before the span is opened and the task is spawned, so
/// await it before the handler returns; the task itself keeps running in the background.
///
/// The span name is a literal because tracing metadata is static: a runtime `&str` cannot name
/// a span.
///
/// ```ignore
/// plugins_shared::spawn_reply_task!(
///     Arc::clone(&self.fetches),
///     client,
///     channel,
///     "titles.fetch",
///     &url,
///     move |sender, channel| async move {
///         let reply = render(&url).await;
///
///         if let Err(error) = send_reply_via(&sender, &channel, reply) {
///             warn!(exception.message = %error, "could not send the reply");
///         }
///     },
/// )
/// .await;
/// ```
#[macro_export]
macro_rules! spawn_reply_task {
    ($permits:expr, $client:expr, $channel:expr, $span:literal, $url:expr, $work:expr $(,)?) => {
        async move {
            let permit = $crate::task::acquire($permits).await;
            let span = $crate::task::__private::tracing::info_span!(
                target: "zeta.plugins",
                parent: $crate::task::__private::tracing::Span::current(),
                $span,
                url.full = %$crate::task::__private::RedactedUrlRef::from_url($url)
            );

            $crate::task::spawn(permit, $client, $channel, span, $work);
        }
    };
}

/// Awaits `$cache.refresh($fetch)` and logs a warning when the refresh fails, or logs a warning
/// when an already-computed result is an error.
///
/// In the three-argument form the error's operator-grade `Chain` is logged as
/// `exception.message` under the given `$message`, leaving any stale cache entry in place.
/// `$fetch` is passed through to the cache's `refresh` method, usually a closure returning a
/// future.
///
/// The four-argument form adds an expected predicate before `$fetch`: it is called with the
/// error by reference, expected failures (domain misses and errors an inner layer already
/// logged) log at `debug`, and every other failure logs at `warn`. Use it when a refresh wraps
/// a client whose failures the client or HTTP layer has already reported.
///
/// The two-argument form takes an already-computed `Result` expression and logs its failure the
/// same way, for callers whose refresh path branches before it has a result to warn about.
///
/// ```ignore
/// plugins_shared::refresh_or_warn!(
///     self.coins,
///     "could not refresh the coins",
///     || async { self.client.coin_map().await.map(CoinCache::from) },
/// );
/// ```
///
/// ```ignore
/// plugins_shared::refresh_or_warn!(
///     self.coins,
///     "could not refresh the coins",
///     |error| matches!(error, Error::NotFound | Error::Request(_)),
///     || async { self.client.coin_map().await.map(CoinCache::from) },
/// );
/// ```
#[macro_export]
macro_rules! refresh_or_warn {
    ($cache:expr, $message:literal, $expected:expr, $fetch:expr $(,)?) => {
        if let Err(error) = $cache.refresh($fetch).await {
            if ($expected)(&error) {
                $crate::task::__private::tracing::debug!(
                    exception.message = %$crate::task::__private::Chain(&error),
                    $message
                );
            } else {
                $crate::task::__private::tracing::warn!(
                    exception.message = %$crate::task::__private::Chain(&error),
                    $message
                );
            }
        }
    };
    ($cache:expr, $message:literal, $fetch:expr $(,)?) => {
        if let Err(error) = $cache.refresh($fetch).await {
            $crate::task::__private::tracing::warn!(
                exception.message = %$crate::task::__private::Chain(&error),
                $message
            );
        }
    };
    ($result:expr, $message:literal $(,)?) => {
        if let Err(error) = $result {
            $crate::task::__private::tracing::warn!(
                exception.message = %$crate::task::__private::Chain(&error),
                $message
            );
        }
    };
}

/// Spawns a task that refreshes a cache on a fixed interval until the runtime shuts down, and
/// returns its [`JoinHandle`](tokio::task::JoinHandle).
///
/// The task opens a start span named `$start_span` and logs `$start_message` at debug inside it.
/// It then ticks a [`tokio::time::interval`] with [`MissedTickBehavior::Skip`], so a delayed
/// tick is skipped instead of bursting to catch up. The first tick fires immediately, so the
/// refresh runs once on startup and then once per interval. Each tick runs [`refresh_or_warn!`]
/// inside a `$tick_span` span, logging `$warn_message` on failure. `$fetch` is evaluated on each
/// tick.
///
/// `$cache` and `$fetch` are moved into the spawned future along with whatever they capture;
/// bind cloned `Arc`s to local variables before invoking the macro so the task owns them. Only
/// the tick span carries the `zeta.plugins` target: it parents the HTTP client span, and a
/// plugin log filter that disabled it would turn the HTTP span into a trace root of its own.
/// The start span uses the caller's target.
///
/// The returned handle can be stored to abort the task on shutdown; dropping it detaches the
/// task.
///
/// [`MissedTickBehavior::Skip`]: tokio::time::MissedTickBehavior::Skip
///
/// ```ignore
/// let cache = Arc::clone(&self.video_categories);
/// let refresh_task = plugins_shared::spawn_ttl_refresh!(
///     cache,
///     CATEGORIES_CHECK_INTERVAL,
///     "video_category.refresh.start",
///     "starting video category refresh task",
///     "video_category.refresh",
///     "could not refresh video categories",
///     || async { fetch_video_categories(&client, &api_key).await.map(Arc::new) },
/// );
/// ```
#[macro_export]
macro_rules! spawn_ttl_refresh {
    (
        $cache:expr,
        $interval:expr,
        $start_span:literal,
        $start_message:literal,
        $tick_span:literal,
        $warn_message:literal,
        $fetch:expr $(,)?
    ) => {
        $crate::task::__private::tokio::spawn(async move {
            $crate::task::__private::tracing::info_span!($start_span)
                .in_scope(|| $crate::task::__private::tracing::debug!($start_message));

            let mut interval = $crate::task::__private::tokio::time::interval($interval);
            interval.set_missed_tick_behavior(
                $crate::task::__private::tokio::time::MissedTickBehavior::Skip,
            );

            loop {
                interval.tick().await;

                $crate::task::__private::tracing::Instrument::instrument(
                    async {
                        $crate::refresh_or_warn!($cache, $warn_message, $fetch);
                    },
                    $crate::task::__private::tracing::info_span!(
                        target: "zeta.plugins",
                        $tick_span
                    ),
                )
                .await;
            }
        })
    };
}

/// Items the macro expansions need, so invoking them does not rely on the caller's dependencies.
#[doc(hidden)]
pub mod __private {
    pub use tokio;
    pub use tracing;
    pub use zeta_plugin::Chain;
    pub use zeta_url::RedactedUrlRef;
}

#[cfg(test)]
mod tests {
    use std::fmt;
    use std::future::Future;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use tracing_subscriber::layer::SubscriberExt as _;

    /// A cache stub whose refresh records calls and runs the fetch closure.
    struct StubCache {
        refreshes: Arc<AtomicUsize>,
    }

    impl StubCache {
        async fn refresh<E, F, Fut>(&self, fetch: F) -> Result<(), E>
        where
            F: FnOnce() -> Fut,
            Fut: Future<Output = Result<(), E>>,
        {
            self.refreshes.fetch_add(1, Ordering::SeqCst);

            fetch().await
        }
    }

    /// A minimal error for the refresh macros' success path.
    #[derive(Debug)]
    struct RefreshError;

    impl fmt::Display for RefreshError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("refresh failed")
        }
    }

    impl std::error::Error for RefreshError {}

    /// The deepest error in a refresh failure chain.
    #[derive(Debug)]
    struct RootError;

    impl fmt::Display for RootError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("root failure")
        }
    }

    impl std::error::Error for RootError {}

    /// A refresh error whose source carries the operator detail.
    #[derive(Debug)]
    struct LookupError {
        source: RootError,
    }

    impl fmt::Display for LookupError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("lookup failed")
        }
    }

    impl std::error::Error for LookupError {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.source)
        }
    }

    #[tokio::test]
    async fn refresh_or_warn_awaits_the_refresh() {
        let refreshes = Arc::new(AtomicUsize::new(0));
        let cache = StubCache {
            refreshes: Arc::clone(&refreshes),
        };

        crate::refresh_or_warn!(&cache, "test refresh failed", || async {
            Ok::<(), RefreshError>(())
        },);

        assert_eq!(refreshes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn refresh_or_warn_logs_the_source_chain_on_failure() {
        let buffer = zeta_test_support::LogBuffer::default();
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(buffer.clone()),
        );
        let guard = tracing::subscriber::set_default(subscriber);

        let refreshes = Arc::new(AtomicUsize::new(0));
        let cache = StubCache {
            refreshes: Arc::clone(&refreshes),
        };

        crate::refresh_or_warn!(&cache, "test refresh failed", || async {
            Err::<(), LookupError>(LookupError { source: RootError })
        });

        drop(guard);

        let logged =
            String::from_utf8(buffer.0.lock().expect("log buffer lock").clone()).expect("utf-8");
        assert!(logged.contains("WARN"), "{logged}");
        assert!(logged.contains("test refresh failed"), "{logged}");
        assert!(logged.contains("lookup failed: root failure"), "{logged}");
        assert_eq!(refreshes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn refresh_or_warn_uses_the_expected_predicate_for_the_log_level() {
        let buffer = zeta_test_support::LogBuffer::default();
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(buffer.clone()),
        );
        let guard = tracing::subscriber::set_default(subscriber);

        let refreshes = Arc::new(AtomicUsize::new(0));
        let cache = StubCache {
            refreshes: Arc::clone(&refreshes),
        };

        crate::refresh_or_warn!(
            &cache,
            "expected refresh miss",
            |_error: &LookupError| true,
            || async { Err::<(), LookupError>(LookupError { source: RootError }) },
        );
        crate::refresh_or_warn!(
            &cache,
            "local refresh failure",
            |_error: &LookupError| false,
            || async { Err::<(), LookupError>(LookupError { source: RootError }) },
        );

        drop(guard);

        let logged =
            String::from_utf8(buffer.0.lock().expect("log buffer lock").clone()).expect("utf-8");

        let expected_line = logged
            .lines()
            .find(|line| line.contains("expected refresh miss"))
            .expect("the expected refresh failure is logged");
        assert!(expected_line.contains("DEBUG"), "{logged}");
        assert!(!expected_line.contains("WARN"), "{logged}");
        assert!(
            expected_line.contains("lookup failed: root failure"),
            "{logged}"
        );

        let local_line = logged
            .lines()
            .find(|line| line.contains("local refresh failure"))
            .expect("the local refresh failure is logged");
        assert!(local_line.contains("WARN"), "{logged}");
        assert!(!local_line.contains("DEBUG"), "{logged}");
        assert!(
            local_line.contains("lookup failed: root failure"),
            "{logged}"
        );
        assert_eq!(refreshes.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn refresh_or_warn_logs_a_precomputed_failure_with_its_source_chain() {
        let buffer = zeta_test_support::LogBuffer::default();
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(buffer.clone()),
        );
        let guard = tracing::subscriber::set_default(subscriber);

        crate::refresh_or_warn!(
            Err::<(), LookupError>(LookupError { source: RootError }),
            "test refresh failed",
        );
        crate::refresh_or_warn!(Ok::<(), LookupError>(()), "test refresh succeeded");

        drop(guard);

        let logged =
            String::from_utf8(buffer.0.lock().expect("log buffer lock").clone()).expect("utf-8");
        assert_eq!(logged.matches("WARN").count(), 1, "{logged}");
        assert!(logged.contains("test refresh failed"), "{logged}");
        assert!(!logged.contains("test refresh succeeded"), "{logged}");
        assert!(logged.contains("lookup failed: root failure"), "{logged}");
    }

    #[tokio::test]
    async fn spawn_ttl_refresh_runs_the_composed_refresh() {
        let refreshes = Arc::new(AtomicUsize::new(0));
        let cache = StubCache {
            refreshes: Arc::clone(&refreshes),
        };

        let refresh_task: tokio::task::JoinHandle<()> = crate::spawn_ttl_refresh!(
            cache,
            Duration::from_millis(1),
            "test.refresh.start",
            "starting test refresh",
            "test.refresh",
            "test refresh failed",
            || async { Ok::<(), RefreshError>(()) },
        );

        tokio::time::timeout(Duration::from_secs(1), async {
            while refreshes.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the first tick refreshes immediately");

        refresh_task.abort();
        let _ = refresh_task.await;
    }
}
