mod locks;
pub(crate) use locks::{advisory_lock, advisory_name_lock};

use super::schema::*;
use chrono::{DateTime, Utc};
use diesel::{Connection, PgConnection, Queryable, Selectable};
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
                diesel::select(locks::set_config("nyatilake.initial_media_quota_bytes", quota.to_string(), false)),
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

#[derive(Clone, Queryable, Selectable)]
#[diesel(table_name = accounts)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct UserRow {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub bio: String,
    pub password_hash: String,
    pub is_admin: bool,
    pub display_mode: String,
    pub media_quota_bytes: Option<i64>,
    pub media_quota_unlimited: bool,
    pub avatar_media_id: Option<String>,
    pub banner_media_id: Option<String>,
    pub host: Option<String>,
    pub is_suspended: bool,
    pub is_bot: bool,
    pub is_cat: bool,
    pub extension_properties: serde_json::Value,
    pub extension_revision: i64,
}

#[derive(Clone, Debug, Queryable, Selectable)]
#[diesel(table_name = notes)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct NoteRow {
    pub id: String,
    pub author_id: String,
    pub audience_id: String,
    pub is_mfm: bool,
    pub misskey_id: Option<String>,
    pub renote_of: Option<String>,
    pub pure_renote: bool,
    pub allow_quotes: bool,
    pub text: String,
    pub cw: Option<String>,
    pub visibility: String,
    pub reply_to: Option<String>,
    pub created_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub version: i64,
    pub reply_recipient_ids: Option<Vec<String>>,
}

#[derive(Clone, Debug, Queryable, Selectable)]
#[diesel(table_name = media)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct MediaRow {
    pub id: String,
    pub owner_id: String,
    pub storage_key: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub sensitive: bool,
    pub alt: String,
    pub note_id: Option<String>,
    pub preview_storage_key: Option<String>,
    pub preview_size_bytes: Option<i64>,
    pub preview_width: Option<i32>,
    pub preview_height: Option<i32>,
    pub blurhash: Option<String>,
}

impl MediaRow {
    pub fn attachment(&self) -> crate::models::Attachment {
        crate::models::Attachment {
            id: self.id.clone(),
            url: format!("/media/{}", self.id),
            download_url: Some(format!("/media/{}/download", self.id)),
            preview_url: self
                .preview_storage_key
                .as_ref()
                .map(|_| format!("/media/{}/preview", self.id)),
            mime_type: self.mime_type.clone(),
            width: self.width,
            height: self.height,
            sensitive: self.sensitive,
            size_bytes: Some(self.size_bytes),
            unavailable: false,
            alt: self.alt.clone(),
            blurhash: self.blurhash.clone(),
        }
    }
}

impl UserRow {
    pub fn display_mode(&self) -> crate::models::DisplayMode {
        if self.display_mode == "deck" {
            crate::models::DisplayMode::Deck
        } else {
            crate::models::DisplayMode::Single
        }
    }

    pub fn account(&self, following: bool) -> crate::models::Account {
        crate::models::Account {
            avatar_url: self
                .avatar_media_id
                .as_deref()
                .map(|id| format!("/media/{id}")),
            banner_url: self
                .banner_media_id
                .as_deref()
                .map(|id| format!("/media/{id}")),
            id: self.id.clone(),
            username: self.username.clone(),
            host: self.host.clone(),
            is_bot: self.is_bot,
            is_cat: self.is_cat,
            extension_properties: super::federation::properties::public_projection(
                &self.extension_properties,
            ),
            extension_revision: self.extension_revision,
            display_name: self.display_name.clone(),
            name_emojis: Vec::new(),
            bio: self.bio.clone(),
            is_admin: self.is_admin,
            following,
        }
    }
}
