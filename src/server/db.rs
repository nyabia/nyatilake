mod locks;
pub(crate) use locks::{
    advisory_hashtext_lock, advisory_lock, advisory_name_lock, advisory_name_lock_shared,
};

use diesel::{Connection, PgConnection};
use diesel_async::{
    pooled_connection::{deadpool, AsyncDieselConnectionManager},
    AsyncPgConnection,
};
use diesel_migrations::{embed_migrations, EmbeddedMigrations, MigrationHarness};
use dioxus::prelude::ServerFnError;
use std::sync::OnceLock;

pub type Pool = deadpool::Pool<AsyncPgConnection>;
pub type ConnectionHandle = deadpool::Object<AsyncPgConnection>;
static POOL: OnceLock<Pool> = OnceLock::new();
const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");

fn build_pool(database_url: &str, max_connections: usize) -> Result<Pool, ServerFnError> {
    let manager = AsyncDieselConnectionManager::<AsyncPgConnection>::new(database_url);
    Pool::builder(manager)
        .max_size(max_connections)
        .build()
        .map_err(internal)
}

pub async fn init_pool(database_url: &str, max_connections: usize) -> Result<(), ServerFnError> {
    if POOL.get().is_some() {
        return Ok(());
    }
    let pool = build_pool(database_url, max_connections)?;
    let _connection = pool.get().await.map_err(internal)?;
    let _ = POOL.set(pool);
    Ok(())
}

pub fn pool() -> Result<&'static Pool, ServerFnError> {
    POOL.get()
        .ok_or_else(|| ServerFnError::new("Database is not available"))
}

pub async fn connection() -> Result<ConnectionHandle, ServerFnError> {
    pool()?.get().await.map_err(internal)
}

pub async fn migrate(
    database_url: String,
    initial_quota: Option<i64>,
) -> Result<(), ServerFnError> {
    tokio::task::spawn_blocking(move || {
        let mut conn = PgConnection::establish(&database_url).map_err(internal)?;
        // The session lock is released when this dedicated migration connection closes.
        diesel::RunQueryDsl::execute(
            diesel::select(locks::pg_advisory_lock(0x4e59_4154_494c_414b_i64)),
            &mut conn,
        )
        .map_err(internal)?;
        if let Some(quota) = initial_quota {
            diesel::RunQueryDsl::execute(
                diesel::select(locks::set_config(
                    "nyatilake.initial_media_quota_bytes",
                    quota.to_string(),
                    false,
                )),
                &mut conn,
            )
            .map_err(internal)?;
        }
        conn.run_pending_migrations(MIGRATIONS).map_err(internal)?;
        Ok(())
    })
    .await
    .map_err(internal)?
}

pub fn internal(error: impl std::fmt::Display + 'static) -> ServerFnError {
    let database_error = (&error as &dyn std::any::Any).downcast_ref::<diesel::result::Error>();
    let category = match database_error {
        Some(diesel::result::Error::DatabaseError(kind, _)) => format!("database/{kind:?}"),
        Some(diesel::result::Error::NotFound) => "database/not_found".into(),
        Some(_) => "database/connection_or_query".into(),
        None => std::any::type_name_of_val(&error).into(),
    };
    tracing::error!(%category, "internal operation failed");
    ServerFnError::new("처리 중 오류가 발생했습니다. 잠시 후 다시 시도해 주세요.")
}

#[derive(Debug)]
pub struct TransactionError(pub ServerFnError);

impl From<diesel::result::Error> for TransactionError {
    fn from(error: diesel::result::Error) -> Self {
        Self(internal(error))
    }
}

impl From<ServerFnError> for TransactionError {
    fn from(error: ServerFnError) -> Self {
        Self(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::{sql_types::Integer, IntoSql};
    use diesel_async::{AsyncConnection, RunQueryDsl};

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn pool_recycles_completed_work_and_discards_cancelled_transaction() {
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        let pool = build_pool(&url, 1).unwrap();

        let mut conn = pool.get().await.unwrap();
        let original = deadpool::Object::id(&conn);
        let value: i32 = diesel::select(1_i32.into_sql::<Integer>())
            .get_result(&mut conn)
            .await
            .unwrap();
        assert_eq!(value, 1);
        let value = conn
            .transaction::<i32, diesel::result::Error, _>(async |conn| {
                diesel::select(2_i32.into_sql::<Integer>())
                    .get_result::<i32>(conn)
                    .await
            })
            .await
            .unwrap();
        assert_eq!(value, 2);
        drop(conn);

        let mut conn = pool.get().await.unwrap();
        assert_eq!(deadpool::Object::id(&conn), original);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        {
            let transaction = conn.transaction::<(), diesel::result::Error, _>(async |_conn| {
                let _ = started_tx.send(());
                std::future::pending().await
            });
            tokio::pin!(transaction);
            tokio::select! {
                result = &mut transaction => panic!("transaction ended unexpectedly: {result:?}"),
                result = started_rx => result.unwrap(),
            }
        }
        drop(conn);

        let mut conn = pool.get().await.unwrap();
        assert_ne!(deadpool::Object::id(&conn), original);
        let value: i32 = diesel::select(3_i32.into_sql::<Integer>())
            .get_result(&mut conn)
            .await
            .unwrap();
        assert_eq!(value, 3);
    }
}
