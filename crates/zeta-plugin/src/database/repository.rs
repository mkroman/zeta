//! Repository scaffolding shared by the DB-backed plugins.
//!
//! [`Attribution`] groups the user and channel columns every insert records, [`delete_ids`]
//! removes rows by primary key, [`delete_by`] removes rows by any key column, and
//! [`impl_repository!`](crate::impl_repository) and
//! [`impl_repository_error!`](crate::impl_repository_error) generate the repository struct and
//! its error constructors.

use crate::event::Sender;

use super::Database;

/// The attribution of an inserted row to the user and channel it came from.
///
/// The `(nickname, username, hostname, channel)` columns are repeated by every plugin that
/// records who posted a link or created a row, so the `New*` insert models carry them as one
/// field. Row models keep the four columns as their own fields: they derive `FromRow` from the
/// queried column order, which the attribution does not change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribution {
    /// The nickname of the user.
    pub nickname: String,
    /// The username (ident) of the user.
    pub username: String,
    /// The hostname of the user.
    pub hostname: String,
    /// The channel the user acted in.
    pub channel: String,
}

impl Attribution {
    /// Constructs an attribution from its parts.
    #[must_use]
    pub fn new(nickname: &str, username: &str, hostname: &str, channel: &str) -> Self {
        Self {
            nickname: nickname.to_owned(),
            username: username.to_owned(),
            hostname: hostname.to_owned(),
            channel: channel.to_owned(),
        }
    }

    /// Attributes `channel` to `sender`.
    #[must_use]
    pub fn from_sender(sender: Sender<'_>, channel: &str) -> Self {
        Self::new(sender.nick, sender.username, sender.hostname, channel)
    }

    /// Binds the attribution's four columns in insert order onto `query`.
    ///
    /// The columns are bound in `(nickname, username, hostname, channel)` order, matching the
    /// attribution columns of the insert models.
    pub fn bind<'q, O>(
        &'q self,
        query: sqlx::query::QueryAs<'q, sqlx::Postgres, O, sqlx::postgres::PgArguments>,
    ) -> sqlx::query::QueryAs<'q, sqlx::Postgres, O, sqlx::postgres::PgArguments> {
        query
            .bind(&self.nickname)
            .bind(&self.username)
            .bind(&self.hostname)
            .bind(&self.channel)
    }

    /// Binds the attribution's four columns in insert order onto an untyped `query`.
    ///
    /// The `sqlx::query` counterpart of [`bind`](Self::bind), for inserts that do not fetch
    /// rows. The columns are bound in `(nickname, username, hostname, channel)` order, matching
    /// the attribution columns of the insert models.
    pub fn bind_query<'q>(
        &'q self,
        query: sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>,
    ) -> sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments> {
        query
            .bind(&self.nickname)
            .bind(&self.username)
            .bind(&self.hostname)
            .bind(&self.channel)
    }
}

/// Deletes the rows with the given `ids` from `table`, returning the number of deleted rows.
///
/// `table` must be a table known at compile time; it is never sourced from user input.
///
/// # Errors
///
/// Returns the `sqlx::Error` if the query fails.
pub async fn delete_ids(
    db: &Database,
    table: &'static str,
    ids: &[i32],
) -> Result<u64, sqlx::Error> {
    // The table name is a compile-time constant from the calling module, never user input.
    let query = sqlx::AssertSqlSafe(format!("DELETE FROM {table} WHERE id = ANY($1)"));

    sqlx::query(query)
        .bind(ids)
        .execute(db)
        .await
        .map(|result| result.rows_affected())
}

/// Deletes the rows whose `column` is in `keys` from `table`, returning the number of deleted
/// rows.
///
/// `table` and `column` must be known at compile time; they are never sourced from user input.
///
/// # Errors
///
/// Returns the `sqlx::Error` if the query fails.
pub async fn delete_by<K>(
    db: &Database,
    table: &'static str,
    column: &'static str,
    keys: &[K],
) -> Result<u64, sqlx::Error>
where
    K: for<'q> sqlx::Encode<'q, sqlx::Postgres>
        + sqlx::Type<sqlx::Postgres>
        + sqlx::postgres::PgHasArrayType
        + Send
        + Sync,
{
    // The table and column names are compile-time constants from the calling module, never user
    // input.
    let query = sqlx::AssertSqlSafe(format!("DELETE FROM {table} WHERE {column} = ANY($1)"));

    sqlx::query(query)
        .bind(keys)
        .execute(db)
        .await
        .map(|result| result.rows_affected())
}

/// Generates a repository struct backed by the shared database pool.
///
/// The compact form generates the struct and its constructor:
///
/// ```ignore
/// zeta_plugin::impl_repository! {
///     /// Repository for storing and retrieving alerts in the database.
///     AlertRepository
/// }
/// ```
///
/// The metadata form also generates `delete_ids`, deleting rows by their `i32` primary key
/// through [`delete_ids`]:
///
/// ```ignore
/// zeta_plugin::impl_repository! {
///     /// Repository for storing and retrieving alerts in the database.
///     AlertRepository,
///     table = "alerts",
///     entity = alert,
///     error = Error,
/// }
/// ```
///
/// `entity` is the singular entity name used for the `delete_ids` trace field (`alert.ids`);
/// `table` is used for the log message (`deleting alerts from database`) and the database
/// collection. The generated struct has a private `db` field and a `pub const fn new(db:
/// Database)`, so the repository's own `impl` block contains only queries. The metadata form's
/// `error` type must carry the `delete` constructor generated by
/// [`impl_repository_error!`](crate::impl_repository_error) in the same crate.
#[macro_export]
macro_rules! impl_repository {
    (
        $(#[$meta:meta])*
        $name:ident
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone)]
        pub struct $name {
            /// The database connection pool.
            db: $crate::database::Database,
        }

        impl $name {
            /// Creates a new repository backed by the given database pool.
            #[must_use]
            pub const fn new(db: $crate::database::Database) -> Self {
                Self { db }
            }
        }
    };
    (
        $(#[$meta:meta])*
        $name:ident,
        table = $table:literal,
        entity = $entity:ident,
        error = $error:ty $(,)?
    ) => {
        $crate::impl_repository! {
            $(#[$meta])*
            $name
        }

        impl $name {
            /// Deletes the rows with the given `ids`, returning the number removed.
            ///
            /// # Errors
            ///
            /// Returns the repository error wrapping a failed delete.
            #[::zeta_plugin::instrument_database(operation = "DELETE", collection = $table)]
            pub(crate) async fn delete_ids(&self, ids: &[i32]) -> Result<u64, $error> {
                $crate::__private::tracing::trace!(
                    $entity.ids = ?ids,
                    concat!("deleting ", $table, " from database")
                );

                $crate::database::delete_ids(&self.db, $table, ids)
                    .await
                    .map_err(<$error>::delete)
            }
        }
    };
}

/// Generates the database error constructors for a repository error enum.
///
/// The generated `load`, `insert` and `delete` constructors wrap a [`sqlx::Error`] into a
/// [`DbError`](super::DbError) naming `$entity`, wrapped into `$error::Database` — the variant
/// every repository error enum carries. The macro keeps that wiring in one place instead of
/// three near-identical constructor blocks per plugin.
#[macro_export]
macro_rules! impl_repository_error {
    ($error:ty, $entity:literal) => {
        impl $error {
            /// Constructs the error for a failed load from the database.
            pub(crate) const fn load(source: $crate::sqlx::Error) -> Self {
                Self::Database($crate::database::DbError::load($entity, source))
            }

            /// Constructs the error for a failed insert into the database.
            pub(crate) const fn insert(source: $crate::sqlx::Error) -> Self {
                Self::Database($crate::database::DbError::insert($entity, source))
            }

            /// Constructs the error for a failed delete from the database.
            pub(crate) const fn delete(source: $crate::sqlx::Error) -> Self {
                Self::Database($crate::database::DbError::delete($entity, source))
            }
        }
    };
}
