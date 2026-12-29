//! Database access for alerts.

use sqlx::types::chrono::{DateTime, Utc};
use tracing::trace;

use super::{
    error::Error,
    model::{Alert, NewAlert},
};
use zeta_plugin::instrument_database;

zeta_plugin::impl_repository! {
    /// Repository for storing and retrieving alerts in the database.
    AlertRepository,
    table = "alerts",
    entity = alert,
    error = Error,
}

impl AlertRepository {
    /// Inserts `alert` into the database, returning the stored instance.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] if the alert could not be inserted.
    #[instrument_database(operation = "INSERT", collection = "alerts")]
    pub(crate) async fn insert(&self, alert: NewAlert) -> Result<Alert, Error> {
        trace!("inserting alert into database");

        let query = sqlx::query_as(
            r"INSERT INTO alerts (
                nickname, username, hostname, channel, message, time
            ) VALUES (
                $1, $2, $3, $4, $5, $6
            ) RETURNING id, nickname, channel, message, time",
        );

        alert
            .attribution
            .bind(query)
            .bind(alert.message)
            .bind(alert.time)
            .fetch_one(&self.db)
            .await
            .map_err(Error::insert)
    }

    /// Returns the alerts that are due at or before `cutoff`, ordered by the time they are due.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] if the alerts could not be fetched.
    #[instrument_database(operation = "SELECT", collection = "alerts")]
    pub(crate) async fn list_due_before(&self, cutoff: DateTime<Utc>) -> Result<Vec<Alert>, Error> {
        trace!(alert.cutoff = ?cutoff, "loading alerts from database");

        sqlx::query_as(
            r"SELECT id, nickname, channel, message, time
              FROM alerts
              WHERE time <= $1
              ORDER BY time",
        )
        .bind(cutoff)
        .fetch_all(&self.db)
        .await
        .map_err(Error::load)
    }

    /// Returns the pending alerts of `nickname` in `channel`, ordered by the time they are due.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] if the alerts could not be fetched.
    #[instrument_database(operation = "SELECT", collection = "alerts")]
    pub(crate) async fn list_for(
        &self,
        channel: &str,
        nickname: &str,
    ) -> Result<Vec<Alert>, Error> {
        trace!(
            irc.channel = %channel,
            irc.sender.nick = %nickname,
            "loading pending alerts from database"
        );

        sqlx::query_as(
            r"SELECT id, nickname, channel, message, time
              FROM alerts
              WHERE channel = $1 AND nickname = $2
              ORDER BY time",
        )
        .bind(channel)
        .bind(nickname)
        .fetch_all(&self.db)
        .await
        .map_err(Error::load)
    }
}
