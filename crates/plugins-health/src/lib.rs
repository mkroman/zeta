//! Reports the bot's process health.
//!
//! The `.health` command replies with a snapshot of the process: physical and virtual memory
//! in MiB (via `memory-stats`), the tokio runtime's worker count, alive task count, and global
//! queue depth — and, when the `database` feature is compiled in, the sqlx connection pool
//! stats (established/max connections, idle, or `closed`).
//!
//! The command description changes with the database feature, so `.help` advertises the right
//! fields either way.

use std::fmt::Display;

use tokio::runtime::Handle;

#[cfg(feature = "database")]
use zeta_plugin::database::Database;

use zeta_plugin::irc::{emphasized, labeled_reply, send_reply};
use zeta_plugin::{Client, Context, ZetaError, plugin};

/// The `.health` command description.
#[cfg(feature = "database")]
const HEALTH_DESCRIPTION: &str = "Show memory usage, runtime task stats, and database pool stats";

/// The `.health` command description.
#[cfg(not(feature = "database"))]
const HEALTH_DESCRIPTION: &str = "Show memory usage and runtime task stats";

/// The health plugin: reports process telemetry for `.health` commands.
#[derive(Default, Debug)]
pub struct Health;

#[plugin(name = "health")]
impl Health {
    /// Replies to `.health` commands with a snapshot of the process telemetry.
    #[command(".health", HEALTH_DESCRIPTION)]
    async fn health(&self, ctx: &Context, client: &Client, channel: &str) -> Result<(), ZetaError> {
        #[cfg(not(feature = "database"))]
        let _ = ctx;

        if let Some(snapshot) = Snapshot::capture() {
            #[cfg(feature = "database")]
            let snapshot = Snapshot {
                db: Some(PoolStats::capture(ctx.db())),
                ..snapshot
            };

            send_reply(client, channel, labeled_reply("Health", snapshot))?;
        }

        Ok(())
    }
}

/// Process telemetry snapshot.
#[derive(Debug)]
pub struct Snapshot {
    /// The RSS memory usage, in MiB.
    pub phys_mem: f64,
    /// The VMS memory usage, in MiB.
    pub virt_mem: f64,
    /// The number of tasks currently scheduled in the runtime's global queue.
    pub global_queue_depth: usize,
    /// The current number of alive tasks in the runtime.
    pub num_alive_tasks: usize,
    /// The number of worker threads used by the runtime.
    pub num_workers: usize,
    /// Database connection pool statistics.
    #[cfg(feature = "database")]
    pub db: Option<PoolStats>,
}

/// Database connection pool statistics.
#[cfg(feature = "database")]
#[derive(Debug)]
pub struct PoolStats {
    /// The number of connections currently established by the pool.
    pub size: u32,
    /// The number of established connections not currently in use.
    pub idle: usize,
    /// The maximum number of connections the pool may establish.
    pub max: u32,
    /// Whether the pool has been closed.
    pub closed: bool,
}

#[cfg(feature = "database")]
impl PoolStats {
    /// Captures the statistics of the database connection pool.
    #[must_use]
    pub fn capture(db: &Database) -> Self {
        Self {
            size: db.size(),
            idle: db.num_idle(),
            max: db.options().get_max_connections(),
            closed: db.is_closed(),
        }
    }
}

impl Snapshot {
    /// Captures a snapshot of the process' memory usage and runtime task stats.
    ///
    /// Returns `None` when the platform cannot report memory usage, in which case the command
    /// replies with nothing.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn capture() -> Option<Self> {
        let memory = memory_stats::memory_stats()?;

        // Capture memory information
        let phys_mem = memory.physical_mem as f64 / 1024.0 / 1024.0;
        let virt_mem = memory.virtual_mem as f64 / 1024.0 / 1024.0;

        // Capture tokio runtime information
        let metrics = Handle::current().metrics();
        let num_workers = metrics.num_workers();
        let num_alive_tasks = metrics.num_alive_tasks();
        let global_queue_depth = metrics.global_queue_depth();

        Some(Self {
            phys_mem,
            virt_mem,
            global_queue_depth,
            num_alive_tasks,
            num_workers,
            #[cfg(feature = "database")]
            db: None,
        })
    }
}

impl Display for Snapshot {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let phys_mem = self.phys_mem;
        let virt_mem = self.virt_mem;

        write!(
            fmt,
            "Memory usage:{} ",
            emphasized(format_args!(" {phys_mem:.2} MiB"))
        )?;
        write!(
            fmt,
            "({} virtual) ",
            emphasized(format_args!("{virt_mem:.2} MiB"))
        )?;

        write!(
            fmt,
            "Workers:{} ",
            emphasized(format_args!(" {}", self.num_workers))
        )?;
        write!(
            fmt,
            "Tasks:{} ",
            emphasized(format_args!(" {}", self.num_alive_tasks))
        )?;
        write!(fmt, "({} scheduled)", emphasized(self.global_queue_depth))?;

        #[cfg(feature = "database")]
        if let Some(db) = &self.db {
            if db.closed {
                write!(fmt, " DB:{}", emphasized(" closed"))?;
            } else {
                write!(
                    fmt,
                    " DB:{}/{} ",
                    emphasized(format_args!(" {}", db.size)),
                    emphasized(db.max)
                )?;
                write!(fmt, "({} idle)", emphasized(db.idle))?;
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use wildmatch::WildMatch;
    use zeta_plugin::irc;

    #[tokio::test]
    async fn it_should_format_message() {
        let snapshot = Snapshot::capture().expect("could not capture");
        let snapshot_message = irc::strip_formatting(&snapshot.to_string());
        let wildmatcher =
            WildMatch::new("Memory usage: * MiB (* MiB virtual) Workers: * Tasks: * (* scheduled)");
        assert!(wildmatcher.matches(&snapshot_message));
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn it_should_format_database_pool_stats() {
        let mut snapshot = Snapshot::capture().expect("could not capture");
        snapshot.db = Some(PoolStats {
            size: 3,
            idle: 2,
            max: 10,
            closed: false,
        });

        let snapshot_message = irc::strip_formatting(&snapshot.to_string());
        let wildmatcher = WildMatch::new(
            "Memory usage: * MiB (* MiB virtual) Workers: * Tasks: * (* scheduled) DB: 3/10 (2 idle)",
        );
        assert!(wildmatcher.matches(&snapshot_message));
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn it_should_format_closed_database_pool() {
        let mut snapshot = Snapshot::capture().expect("could not capture");
        snapshot.db = Some(PoolStats {
            size: 0,
            idle: 0,
            max: 10,
            closed: true,
        });

        let snapshot_message = irc::strip_formatting(&snapshot.to_string());
        let wildmatcher = WildMatch::new(
            "Memory usage: * MiB (* MiB virtual) Workers: * Tasks: * (* scheduled) DB: closed",
        );
        assert!(wildmatcher.matches(&snapshot_message));
    }
}
