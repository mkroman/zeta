//! Test-only helpers shared by the crate's test modules.
//!
//! Unit-test helpers have to live under `src` to reach the crate's private items. The module is
//! declared under `#[cfg(test)]` in `lib.rs`, and the file-level gate below keeps it out of
//! production builds on its own.

#![cfg(test)]

/// Times `operation` over repeated runs and returns the best average in nanoseconds.
#[allow(clippy::cast_precision_loss)] // iteration counts are far below 2^52
pub(crate) fn measure(mut operation: impl FnMut() -> bool) -> f64 {
    use std::time::Instant;

    const ITERATIONS: usize = 100_000;
    const RUNS: usize = 5;

    let mut best = f64::MAX;

    for _ in 0..RUNS {
        let start = Instant::now();

        for _ in 0..ITERATIONS {
            std::hint::black_box(operation());
        }

        let nanos = start.elapsed().as_secs_f64() * 1e9;

        best = best.min(nanos / ITERATIONS as f64);
    }

    best
}
