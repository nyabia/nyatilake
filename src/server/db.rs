mod locks;
pub(crate) use locks::{advisory_hashtext_lock, advisory_lock, advisory_name_lock};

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

pub async fn init_pool(database_url: &str, max_connections: usize) -> Result<(), ServerFnError> {
    if POOL.get().is_some() {
        return Ok(());
    }
    let manager = AsyncDieselConnectionManager::<AsyncPgConnection>::new(database_url);
    let pool = Pool::builder(manager)
        .max_size(max_connections)
        .build()
        .map_err(internal)?;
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
