//! Shared test harness for the cache tests.

use std::future::Future;

/// The number of tasks the cache's concurrency tests spawn.
pub(crate) const CONCURRENT_TASKS: usize = 8;

/// Spawns [`CONCURRENT_TASKS`] copies of the future `task` produces and awaits them all,
/// returning their outputs in spawn order.
pub(crate) async fn spawn_and_join<T, Fut, F>(mut task: F) -> Vec<T>
where
    T: Send + 'static,
    Fut: Future<Output = T> + Send + 'static,
    F: FnMut() -> Fut,
{
    let mut handles = Vec::with_capacity(CONCURRENT_TASKS);

    for _ in 0..CONCURRENT_TASKS {
        handles.push(tokio::spawn(task()));
    }

    let mut results = Vec::with_capacity(CONCURRENT_TASKS);
    for handle in handles {
        results.push(handle.await.unwrap());
    }

    results
}
