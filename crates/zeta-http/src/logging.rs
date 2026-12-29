//! Dynamic-level logging for failures reported at a runtime-chosen level.

/// Logs an event at the given [`tracing::Level`], expanding to the matching level macro.
///
/// A tracing callsite needs a constant level, so a runtime `Level` is mapped to the matching
/// macro; every arm carries the same fields and message. Crate-private: the macro is an
/// implementation detail of the error and JSON paths.
macro_rules! log_at {
    ($level:expr, $($fields:tt)*) => {
        match $level {
            tracing::Level::ERROR => tracing::error!($($fields)*),
            tracing::Level::WARN => tracing::warn!($($fields)*),
            tracing::Level::INFO => tracing::info!($($fields)*),
            tracing::Level::DEBUG => tracing::debug!($($fields)*),
            _ => tracing::trace!($($fields)*),
        }
    };
}

pub(crate) use log_at;
