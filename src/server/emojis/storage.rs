use super::{admin::MetadataInput, catalog::available};
use crate::{
    models::emoji::is_emoji_name,
    server::{
        auth, config, db, media,
        schema::{
            custom_emojis, emoji_object_cleanup, misskey_emoji_assets, misskey_public_emojis,
        },
        sql::coalesce_text,
    },
};
use diesel::{
    dsl::{case_when, now},
    prelude::*,
    sql_types::{Bool, Nullable, Text},
    upsert::excluded,
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::{prelude::ServerFnError, server::axum::http::StatusCode};
use std::{io::Read, path::Path};

diesel::define_sql_function! {
    fn btrim(value: Nullable<Text>) -> Nullable<Text>;
}
diesel::define_sql_function! {
    fn nullif(value: Nullable<Text>, blank: Text) -> Nullable<Text>;
}
diesel::define_sql_function! {
    #[sql_name = "coalesce"]
    fn coalesce_nullable(value: Nullable<Text>, fallback: Nullable<Text>) -> Nullable<Text>;
}

pub async fn register(name: &str, file: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(
        is_emoji_name(name),
        "Use 1–100 letters, digits or underscores for the shortcode"
    );
    let limit = config().upload_limit_bytes as usize;
    let mut bytes = Vec::new();
    std::fs::File::open(file)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() <= limit, "Emoji exceeds MAX_UPLOAD_BYTES");
    let mime = media::emoji_mime(&bytes)?;
    install(name, MetadataInput::default(), bytes, mime).await?;
    Ok(())
}

pub(super) async fn install(
    name: &str,
    metadata: MetadataInput,
    bytes: Vec<u8>,
    mime: &str,
) -> Result<(), ServerFnError> {
    install_inner(name, metadata, bytes, mime, true).await
}

pub(super) async fn install_new(
    name: &str,
    metadata: MetadataInput,
    bytes: Vec<u8>,
    mime: &str,
) -> Result<(), ServerFnError> {
    install_inner(name, metadata, bytes, mime, false).await
}

async fn install_inner(
    name: &str,
    metadata: MetadataInput,
    bytes: Vec<u8>,
    mime: &str,
    replace: bool,
) -> Result<(), ServerFnError> {
    let key = format!("emojis/originals/{}", uuid::Uuid::new_v4());
    let mut conn = db::connection().await?;
    diesel::insert_into(emoji_object_cleanup::table)
        .values(emoji_object_cleanup::storage_key.eq(&key))
        .execute(&mut conn)
        .await
        .map_err(db::internal)?;
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        // On rollback the reservation survives, so the worker can remove an interrupted write.
        let claimed = diesel::delete(emoji_object_cleanup::table.find(&key))
            .execute(conn)
            .await?;
        if claimed != 1 {
            return Err(auth::error(503, "이모지 등록을 다시 시도해 주세요.").into());
        }
        lock_name(conn, name).await?;
        if !replace {
            ensure_name_free(conn, name).await?;
        }
        let write = media::storage().write_with(&key, bytes).content_type(mime);
        tokio::time::timeout(std::time::Duration::from_secs(60), write)
            .await
            .map_err(db::internal)?
            .map_err(db::internal)?;
        // Retire whatever the previous install left behind, including the
        // legacy `emojis/{name}.webp` fallback for rows without a storage key.
        use custom_emojis as c;
        diesel::insert_into(emoji_object_cleanup::table)
            .values(c::table.find(name).select((coalesce_text(
                c::storage_key,
                "emojis/".into_sql::<Text>().concat(c::name).concat(".webp"),
            ),)))
            .into_columns((emoji_object_cleanup::storage_key,))
            .execute(conn)
            .await?;
        if replace {
            upsert(conn, name, mime, &key, &metadata).await?;
        } else {
            insert_new(conn, name, mime, &key, &metadata).await?;
        }
        Ok(())
    })
    .await
    .map_err(|e| e.0)
}

pub(super) async fn ensure_name_free(
    conn: &mut AsyncPgConnection,
    name: &str,
) -> Result<(), ServerFnError> {
    let taken: bool = diesel::select(
        diesel::dsl::exists(custom_emojis::table.find(name)).or(diesel::dsl::exists(
            misskey_emoji_assets::table
                .filter(misskey_emoji_assets::host.is_null())
                .filter(misskey_emoji_assets::name.eq(name)),
        )),
    )
    .get_result(conn)
    .await
    .map_err(db::internal)?;
    if taken {
        return Err(name_collision());
    }
    Ok(())
}

fn name_collision() -> ServerFnError {
    auth::error(409, "이미 같은 이름의 로컬 이모지가 있습니다.")
}

async fn insert_new(
    conn: &mut AsyncPgConnection,
    name: &str,
    mime: &str,
    key: &str,
    metadata: &MetadataInput,
) -> Result<(), ServerFnError> {
    use custom_emojis as c;
    let inserted = diesel::insert_into(c::table)
        .values((
            c::name.eq(name),
            c::mime_type.eq(mime),
            c::storage_key.eq(key),
            c::archive_override.eq(true),
            c::category.eq(metadata.category.as_deref()),
            c::license.eq(metadata.license.as_deref()),
            c::aliases.eq(metadata.aliases.as_deref().unwrap_or_default()),
            c::sensitive.eq(metadata.sensitive.unwrap_or_default()),
            c::local_only.eq(metadata.local_only.unwrap_or_default()),
            c::allowed_roles.eq(metadata.allowed_roles.as_deref().unwrap_or_default()),
        ))
        .on_conflict(c::name)
        .do_nothing()
        .execute(conn)
        .await
        .map_err(db::internal)?;
    if inserted == 0 {
        return Err(name_collision());
    }
    Ok(())
}

pub(super) async fn upsert(
    conn: &mut AsyncPgConnection,
    name: &str,
    mime: &str,
    key: &str,
    metadata: &MetadataInput,
) -> QueryResult<()> {
    use custom_emojis as c;
    use misskey_emoji_assets as e;
    use misskey_public_emojis as p;

    // The public view honors the previous override. A public legacy category
    // seeds the first replacement, but not later replacements.
    let archive_category = e::table
        .inner_join(p::table.on(p::name.eq(e::name)))
        .filter(e::host.is_null())
        .filter(e::name.eq(name))
        .select(nullif(btrim(e::category), ""))
        .single_value();
    diesel::insert_into(c::table)
        .values((
            c::name.eq(name),
            c::mime_type.eq(mime),
            c::storage_key.eq(key),
            c::archive_override.eq(true),
            c::category.eq(coalesce_nullable(
                metadata.category.as_deref(),
                archive_category,
            )),
            c::license.eq(metadata.license.as_deref()),
            c::aliases.eq(metadata.aliases.as_deref().unwrap_or_default()),
            c::sensitive.eq(metadata.sensitive.unwrap_or_default()),
            c::local_only.eq(metadata.local_only.unwrap_or_default()),
            c::allowed_roles.eq(metadata.allowed_roles.as_deref().unwrap_or_default()),
            c::updated_at.eq(now),
        ))
        .on_conflict(c::name)
        .do_update()
        .set((
            c::mime_type.eq(excluded(c::mime_type)),
            c::storage_key.eq(excluded(c::storage_key)),
            c::archive_override.eq(excluded(c::archive_override)),
            c::category.eq(case_when(
                metadata.category.is_some().into_sql::<Bool>(),
                excluded(c::category),
            )
            .when(c::category_explicit, c::category)
            .otherwise(coalesce_nullable(c::category, excluded(c::category)))),
            c::license.eq(coalesce_nullable(excluded(c::license), c::license)),
            c::aliases.eq(case_when(
                metadata.aliases.is_some().into_sql::<Bool>(),
                excluded(c::aliases),
            )
            .otherwise(c::aliases)),
            c::sensitive.eq(case_when(
                metadata.sensitive.is_some().into_sql::<Bool>(),
                excluded(c::sensitive),
            )
            .otherwise(c::sensitive)),
            c::local_only.eq(case_when(
                metadata.local_only.is_some().into_sql::<Bool>(),
                excluded(c::local_only),
            )
            .otherwise(c::local_only)),
            c::allowed_roles.eq(case_when(
                metadata.allowed_roles.is_some().into_sql::<Bool>(),
                excluded(c::allowed_roles),
            )
            .otherwise(c::allowed_roles)),
            c::updated_at.eq(excluded(c::updated_at)),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

const CLEANUP_BATCH: i64 = 100;

pub(in crate::server) async fn cleanup_objects() -> Result<bool, ServerFnError> {
    let mut conn = db::connection().await?;
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        let rows = delete_due(conn).await?;
        if !rows.is_empty() {
            // OpenDAL's S3 deleter batches multiple keys and reports per-key
            // errors; a failure rolls back every claim for an idempotent retry.
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                media::storage().delete_iter(rows.iter().map(String::as_str)),
            )
            .await
            .map_err(db::internal)?
            .map_err(db::internal)?;
        }
        Ok(rows.len() == CLEANUP_BATCH as usize)
    })
    .await
    .map_err(|e| e.0)
}

async fn delete_due(conn: &mut AsyncPgConnection) -> QueryResult<Vec<String>> {
    use emoji_object_cleanup as c;
    let candidate = diesel::alias!(c as due_object);
    let remove_after = candidate.field(c::remove_after);
    let due = candidate
        .filter(remove_after.le(now))
        .order(remove_after.asc())
        .select(candidate.field(c::storage_key))
        .limit(CLEANUP_BATCH)
        .for_update()
        .skip_locked();
    diesel::delete(c::table.filter(c::storage_key.eq_any(due)))
        .returning(c::storage_key)
        .load(conn)
        .await
}

pub async fn lock_name(conn: &mut AsyncPgConnection, name: &str) -> QueryResult<()> {
    db::advisory_name_lock(conn, name, 6384451).await
}

pub(super) struct Archive {
    pub(super) icon_url: String,
    pub(super) mime: String,
    pub(super) license: Option<String>,
    pub(super) updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

pub(super) async fn archive(
    conn: &mut AsyncPgConnection,
    name: &str,
) -> QueryResult<Option<Archive>> {
    misskey_public_emojis::table
        .find(name)
        .select((
            misskey_public_emojis::icon_url,
            misskey_public_emojis::mime,
            misskey_public_emojis::license,
            misskey_public_emojis::updated_at,
        ))
        .first::<(
            String,
            String,
            Option<String>,
            Option<chrono::DateTime<chrono::Utc>>,
        )>(conn)
        .await
        .optional()
        .map(|row| {
            row.map(|(icon_url, mime, license, updated_at)| Archive {
                icon_url,
                mime,
                license,
                updated_at,
            })
            .filter(|a| nyatilake_mfm::is_safe_url(&a.icon_url))
        })
}

pub(super) struct NativeAsset {
    pub(super) mime_type: String,
    pub(super) storage_key: Option<String>,
    pub(super) license: Option<String>,
    pub(super) updated_at: chrono::DateTime<chrono::Utc>,
}

pub(super) async fn native_asset(
    conn: &mut AsyncPgConnection,
    name: &str,
) -> QueryResult<Option<NativeAsset>> {
    custom_emojis::table
        .find(name)
        .filter(available())
        .select((
            custom_emojis::mime_type,
            custom_emojis::storage_key,
            custom_emojis::license,
            custom_emojis::updated_at,
        ))
        .first::<(
            String,
            Option<String>,
            Option<String>,
            chrono::DateTime<chrono::Utc>,
        )>(conn)
        .await
        .optional()
        .map(|row| {
            row.map(
                |(mime_type, storage_key, license, updated_at)| NativeAsset {
                    mime_type,
                    storage_key,
                    license,
                    updated_at,
                },
            )
        })
}

pub(super) async fn local_asset(name: &str) -> Result<(String, String), StatusCode> {
    if !is_emoji_name(name) {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let (mime, key) = custom_emojis::table
        .find(name)
        .filter(available())
        .select((custom_emojis::mime_type, custom_emojis::storage_key))
        .first::<(String, Option<String>)>(&mut conn)
        .await
        .optional()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok((mime, key.unwrap_or_else(|| format!("emojis/{name}.webp"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL and S3 test bucket via S3_*; run alone"]
    async fn cleanup_batches_s3_deletes_and_preserves_locked_and_future_objects() {
        use clap::Parser;
        use emoji_object_cleanup as c;

        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        let config =
            crate::server::config::Config::parse_from(["test", "--database-url", &database]);
        let db_url = url::Url::parse(&database).unwrap();
        let endpoint = url::Url::parse(config.s3_endpoint.as_deref().unwrap()).unwrap();
        for url in [&db_url, &endpoint] {
            assert!(matches!(
                url.host_str(),
                Some("localhost" | "127.0.0.1" | "[::1]")
            ));
        }
        assert!(db_url.path().contains("_test"));
        assert!(crate::server::CONFIG.set(config).is_ok());

        db::migrate(database.clone(), None).await.unwrap();
        db::init_pool(&database, 4).await.unwrap();
        media::initialize().await.unwrap();

        let prefix = format!("tests/emoji-cleanup/{}/", uuid::Uuid::new_v4());
        // Missing objects model idempotent retries; only four real writes are needed.
        let keys: Vec<_> = (0..CLEANUP_BATCH + 2)
            .map(|i| format!("{prefix}{i}"))
            .collect();
        let objects = &keys[..4];
        for key in objects {
            media::storage().write(key, vec![1_u8]).await.unwrap();
        }
        let mut conn = db::connection().await.unwrap();
        let rows: Vec<_> = keys
            .iter()
            .enumerate()
            .map(|(i, key)| {
                (
                    c::storage_key.eq(key),
                    c::remove_after.eq(chrono::Utc::now()
                        + if i == 3 {
                            chrono::Duration::hours(1)
                        } else {
                            chrono::Duration::hours(-1)
                        }),
                )
            })
            .collect();
        diesel::insert_into(c::table)
            .values(rows)
            .execute(&mut conn)
            .await
            .unwrap();

        let mut locker = AsyncPgConnection::establish(&database).await.unwrap();
        locker.begin_test_transaction().await.unwrap();
        c::table
            .find(&keys[0])
            .select(c::storage_key)
            .for_update()
            .get_result::<String>(&mut locker)
            .await
            .unwrap();

        assert!(cleanup_objects().await.unwrap());
        for (i, key) in objects.iter().enumerate() {
            let expected = i == 0 || i == 3;
            assert_eq!(media::storage().exists(key).await.unwrap(), expected);
            assert_eq!(
                diesel::select(diesel::dsl::exists(c::table.find(key)))
                    .get_result::<bool>(&mut conn)
                    .await
                    .unwrap(),
                expected,
            );
        }
        drop(locker);
        assert!(!cleanup_objects().await.unwrap());
        assert!(!media::storage().exists(&keys[0]).await.unwrap());
        assert!(media::storage().exists(&keys[3]).await.unwrap());
        diesel::delete(c::table.find(&keys[3]))
            .execute(&mut conn)
            .await
            .unwrap();
        media::storage().delete(&keys[3]).await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn cleanup_claims_one_hundred_due_objects_and_skips_locked_rows() {
        use emoji_object_cleanup as c;
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        let mut locker = AsyncPgConnection::establish(&database).await.unwrap();
        let names: Vec<_> = (0..=102).map(|i| format!("cleanup_case_{i:03}")).collect();
        let clock = chrono::Utc::now();
        let rows: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, key)| {
                (
                    c::storage_key.eq(key),
                    c::remove_after.eq(clock + chrono::Duration::minutes(i as i64 - 101)
                        - chrono::Duration::seconds(30)),
                )
            })
            .collect();
        diesel::insert_into(c::table)
            .values(rows)
            .execute(&mut conn)
            .await
            .unwrap();

        locker.begin_test_transaction().await.unwrap();
        c::table
            .find(&names[0])
            .select(c::storage_key)
            .for_update()
            .get_result::<String>(&mut locker)
            .await
            .unwrap();
        let mut first =
            tokio::time::timeout(std::time::Duration::from_secs(2), delete_due(&mut conn))
                .await
                .unwrap()
                .unwrap();
        first.sort_unstable();
        assert_eq!(first, names[1..101]);
        assert_eq!(delete_due(&mut conn).await.unwrap(), [names[101].as_str()]);
        drop(locker);
        assert_eq!(delete_due(&mut conn).await.unwrap(), [names[0].as_str()]);
        assert!(delete_due(&mut conn).await.unwrap().is_empty());
        diesel::delete(c::table.find(&names[102]))
            .execute(&mut conn)
            .await
            .unwrap();
    }
}
