use super::{
    emoji_alias_matches,
    storage::{install, install_new, lock_name},
    CATEGORY_MAX_CHARS,
};
use crate::server::auth::request::{Admin, AdminMutation};
use crate::{
    models::emoji::{
        is_emoji_name, EmojiAdminPage, EmojiCategoryCount, EmojiImport, EmojiMetadata,
        EmojiMetadataUpdate,
    },
    server::{
        auth, config, db,
        federation::{attachments::direct_https_url, network::media as network_media},
        media,
        schema::{custom_emojis, local_emoji_admin as a, misskey_emoji_assets as e},
        sql::{coalesce_text, lower, strpos},
    },
};
use diesel::{
    dsl::{count_star, now},
    pg::Pg,
    prelude::*,
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::{prelude::ServerFnError, server::axum::http::HeaderMap};
use tokio::sync::OwnedSemaphorePermit;

const EMOJI_CATEGORY_BATCH_LIMIT: usize = 200;

#[derive(Queryable, Selectable)]
#[diesel(table_name = a)]
struct MetadataRow {
    name: String,
    category: Option<String>,
    aliases: Vec<String>,
    license: Option<String>,
    sensitive: bool,
    local_only: bool,
    allowed_roles: Vec<String>,
    updated_at: Option<chrono::DateTime<chrono::Utc>>,
    has_preview: bool,
}

impl From<MetadataRow> for EmojiMetadata {
    fn from(row: MetadataRow) -> Self {
        Self {
            name: row.name,
            category: row.category,
            aliases: row.aliases,
            license: row.license,
            sensitive: row.sensitive,
            local_only: row.local_only,
            allowed_roles: row.allowed_roles,
            updated_at: row.updated_at.map(|time| time.to_rfc3339()),
            has_preview: row.has_preview,
        }
    }
}

async fn metadata_for(
    conn: &mut AsyncPgConnection,
    name: &str,
) -> QueryResult<Option<EmojiMetadata>> {
    a::table
        .find(name)
        .select(MetadataRow::as_select())
        .first(conn)
        .await
        .optional()
        .map(|row| row.map(EmojiMetadata::from))
}

pub async fn admin_list(
    _admin: Admin,
    after: Option<String>,
    q: Option<String>,
    category: Option<String>,
    uncategorized: bool,
) -> Result<EmojiAdminPage, ServerFnError> {
    let term = q.as_deref().map(str::trim).filter(|term| !term.is_empty());
    if term.is_some_and(|term| term.chars().count() > 100) {
        return Ok(EmojiAdminPage::default());
    }
    let mut conn = db::connection().await?;
    load_page(
        &mut conn,
        after.as_deref().unwrap_or_default(),
        term,
        category.as_deref(),
        uncategorized,
    )
    .await
    .map_err(db::internal)
}

fn filtered_rows<'a>(
    term: Option<&'a str>,
    category: Option<&'a str>,
    uncategorized: bool,
) -> a::BoxedQuery<'a, Pg> {
    let mut query = a::table.into_boxed();
    if uncategorized {
        query = query.filter(a::category.is_null());
    } else if let Some(category) = category {
        query = query.filter(a::category.eq(category));
    }
    if let Some(term) = term {
        query = query.filter(
            strpos(lower(a::name), lower(term))
                .gt(0)
                .or(strpos(lower(coalesce_text(a::category, "")), lower(term)).gt(0))
                .or(emoji_alias_matches(a::aliases, lower(term)))
                .or(emoji_alias_matches(a::legacy_aliases, lower(term))),
        );
    }
    query
}

pub(super) async fn load_page(
    conn: &mut AsyncPgConnection,
    after: &str,
    term: Option<&str>,
    category: Option<&str>,
    uncategorized: bool,
) -> QueryResult<EmojiAdminPage> {
    const PAGE_SIZE: usize = 50;
    let mut rows = filtered_rows(term, category, uncategorized)
        .filter(a::name.gt(after))
        .order(a::name.asc())
        .limit(PAGE_SIZE as i64 + 1)
        .select(MetadataRow::as_select())
        .load::<MetadataRow>(conn)
        .await?;
    let next_cursor = if rows.len() > PAGE_SIZE {
        rows.truncate(PAGE_SIZE);
        rows.last().map(|row| row.name.clone())
    } else {
        None
    };
    Ok(EmojiAdminPage {
        emojis: rows.into_iter().map(EmojiMetadata::from).collect(),
        next_cursor,
    })
}

pub async fn category_counts(_admin: Admin) -> Result<Vec<EmojiCategoryCount>, ServerFnError> {
    let mut conn = db::connection().await?;
    load_category_counts(&mut conn).await.map_err(db::internal)
}

pub(super) async fn load_category_counts(
    conn: &mut AsyncPgConnection,
) -> QueryResult<Vec<EmojiCategoryCount>> {
    let counts = a::table
        .group_by(a::category)
        .select((a::category, count_star()))
        .order(a::category.asc())
        .load::<(Option<String>, i64)>(conn)
        .await?;
    Ok(counts
        .into_iter()
        .map(|(category, count)| EmojiCategoryCount { category, count })
        .collect())
}

pub async fn category_members(
    _admin: Admin,
    q: Option<String>,
    category: Option<String>,
    uncategorized: bool,
) -> Result<Vec<String>, ServerFnError> {
    if category.is_some() == uncategorized {
        return Err(auth::error(400, "선택할 분류를 지정해 주세요."));
    }
    let term = q.as_deref().map(str::trim).filter(|term| !term.is_empty());
    if term.is_some_and(|term| term.chars().count() > 100) {
        return Ok(Vec::new());
    }
    let mut conn = db::connection().await?;
    let names = filtered_rows(term, category.as_deref(), uncategorized)
        .order(a::name.asc())
        .limit(EMOJI_CATEGORY_BATCH_LIMIT as i64 + 1)
        .select(a::name)
        .load::<String>(&mut conn)
        .await
        .map_err(db::internal)?;
    if names.len() > EMOJI_CATEGORY_BATCH_LIMIT {
        return Err(auth::error(
            400,
            "분류가 너무 큽니다. 검색으로 범위를 좁히거나 한 페이지씩 선택해 주세요.",
        ));
    }
    Ok(names)
}

pub(crate) async fn admin_metadata(
    _admin: Admin,
    name: String,
) -> Result<EmojiMetadata, ServerFnError> {
    let mut conn = db::connection().await?;
    metadata_for(&mut conn, &name)
        .await
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(404, "등록된 이모지를 찾지 못했습니다."))
}

pub async fn import(
    _admin: AdminMutation,
    input: EmojiImport,
) -> Result<EmojiMetadata, ServerFnError> {
    if !is_emoji_name(&input.name) {
        return Err(auth::error(
            400,
            "이름은 영문자·숫자·밑줄 1~100자로 입력해 주세요.",
        ));
    }
    let url = direct_https_url(&input.url)
        .ok_or_else(|| auth::error(400, "HTTPS 이미지 주소를 입력해 주세요."))?;
    import_image(input, url).await
}

/// Shared tail of both import paths: `url` is already the validated image
/// source, `input.name` is the editable destination shortcode. Never
/// overwrites an existing local row or a local legacy asset.
pub(super) async fn import_image(
    input: EmojiImport,
    url: url::Url,
) -> Result<EmojiMetadata, ServerFnError> {
    if !is_emoji_name(&input.name) {
        return Err(auth::error(
            400,
            "이름은 영문자·숫자·밑줄 1~100자로 입력해 주세요.",
        ));
    }
    {
        let mut conn = db::connection().await?;
        super::storage::ensure_name_free(&mut conn, &input.name).await?;
    }
    let metadata = import_metadata(&input)?;
    let limit = (config().upload_limit_bytes as usize).min(network_media::ICON_BYTES);
    let permit = media::upload_permit()?;
    let (bytes, _http) = network_media::download(
        url,
        HeaderMap::new(),
        "image/png,image/apng,image/jpeg,image/webp,image/gif",
        limit,
    )
    .await
    .map_err(|status| auth::error(status.as_u16(), "원격 이모지 이미지를 받지 못했습니다."))?;
    let (bytes, mime, permit) = validate_upload(bytes, permit).await?;
    install_new(&input.name, metadata, bytes, mime).await?;
    drop(permit);

    let mut conn = db::connection().await?;
    metadata_for(&mut conn, &input.name)
        .await
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(500, "이모지 메타데이터를 읽지 못했습니다."))
}

pub async fn update_metadata(
    _admin: AdminMutation,
    name: String,
    input: EmojiMetadataUpdate,
) -> Result<EmojiMetadata, ServerFnError> {
    if !is_emoji_name(&name) {
        return Err(auth::error(
            400,
            "이름은 영문자·숫자·밑줄 1~100자로 입력해 주세요.",
        ));
    }
    let license = clean_license(input.license.as_deref())?;
    let aliases = clean_aliases(input.aliases)?;
    let roles = clean_roles(input.allowed_roles)?;
    let mut conn = db::connection().await?;
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        let category = resolve_category(conn, input.category.as_deref()).await?;
        lock_legacy_names(conn, std::slice::from_ref(&name)).await?;
        let native = diesel::update(custom_emojis::table.find(&name))
            .set((
                custom_emojis::category.eq(category.as_deref()),
                custom_emojis::category_explicit.eq(true),
                custom_emojis::license.eq(license.as_deref()),
                custom_emojis::aliases.eq(&aliases),
                custom_emojis::sensitive.eq(input.sensitive),
                custom_emojis::local_only.eq(input.local_only),
                custom_emojis::allowed_roles.eq(&roles),
                custom_emojis::updated_at.eq(now),
            ))
            .execute(conn)
            .await?;
        if native == 0 {
            diesel::update(e::table.filter(e::host.is_null()).filter(e::name.eq(&name)))
                .set((
                    e::category.eq(category.as_deref()),
                    e::license.eq(license.as_deref()),
                    e::aliases.eq(&aliases),
                    e::sensitive.eq(input.sensitive),
                    e::local_only.eq(input.local_only),
                    e::allowed_roles.eq(&roles),
                    e::updated_at.eq(chrono::Utc::now()),
                ))
                .execute(conn)
                .await?;
        }
        metadata_for(conn, &name)
            .await?
            .ok_or_else(|| auth::error(404, "이모지를 찾을 수 없습니다.").into())
    })
    .await
    .map_err(|error| error.0)
}

pub async fn update_categories(
    _admin: AdminMutation,
    names: Vec<String>,
    category: Option<String>,
) -> Result<usize, ServerFnError> {
    let mut conn = db::connection().await?;
    apply_categories(&mut conn, names, category.as_deref()).await
}

pub(super) async fn apply_categories(
    conn: &mut AsyncPgConnection,
    mut names: Vec<String>,
    category: Option<&str>,
) -> Result<usize, ServerFnError> {
    if names.is_empty() || names.len() > EMOJI_CATEGORY_BATCH_LIMIT {
        return Err(auth::error(
            400,
            format!("이모지를 1~{EMOJI_CATEGORY_BATCH_LIMIT}개 선택해 주세요."),
        ));
    }
    if !names.iter().all(|name| is_emoji_name(name)) {
        return Err(auth::error(400, "로컬 이모지 코드만 선택할 수 있습니다."));
    }
    names.sort_unstable();
    names.dedup();

    use custom_emojis as c;
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        let target = resolve_category(conn, category).await?;
        if category.is_some() && target.is_none() {
            return Err(auth::error(400, "분류를 입력하거나 분류 없음으로 옮겨 주세요.").into());
        }
        lock_legacy_names(conn, &names).await?;
        let native = diesel::update(c::table.filter(c::name.eq_any(&names)))
            .set((
                c::category.eq(target.as_deref()),
                c::category_explicit.eq(true),
            ))
            .returning(c::name)
            .load::<String>(conn)
            .await?;
        let legacy_count = if native.len() == names.len() {
            0
        } else {
            diesel::update(
                e::table
                    .filter(e::host.is_null())
                    .filter(e::name.eq_any(&names))
                    .filter(e::name.ne_all(&native)),
            )
            .set(e::category.eq(target.as_deref()))
            .execute(conn)
            .await?
        };
        if native.len() + legacy_count != names.len() {
            return Err(auth::error(
                409,
                "일부 이모지가 목록에서 사라졌습니다. 목록을 새로 고친 뒤 다시 선택해 주세요.",
            )
            .into());
        }
        Ok(names.len())
    })
    .await
    .map_err(|error| error.0)
}

async fn lock_legacy_names(conn: &mut AsyncPgConnection, names: &[String]) -> QueryResult<()> {
    // Restore takes the archive row lock before the name lock too. Keep
    // that order so it cannot materialize a legacy-only target mid-edit.
    let legacy = e::table
        .filter(e::host.is_null())
        .filter(e::name.eq_any(names))
        .order(e::name.asc())
        .select(e::name)
        .for_update()
        .load::<String>(conn)
        .await?;
    for name in legacy {
        lock_name(conn, &name).await?;
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct MetadataInput {
    pub(super) category: Option<String>,
    pub(super) aliases: Option<Vec<String>>,
    pub(super) license: Option<String>,
    pub(super) sensitive: Option<bool>,
    pub(super) local_only: Option<bool>,
    pub(super) allowed_roles: Option<Vec<String>>,
}

fn clean_category(value: Option<&str>) -> Result<Option<String>, ServerFnError> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if value.chars().count() > CATEGORY_MAX_CHARS || value.chars().any(char::is_control) {
        return Err(auth::error(
            400,
            format!("분류는 제어 문자 없이 {CATEGORY_MAX_CHARS}자 이내로 입력해 주세요."),
        ));
    }
    Ok(Some(value.to_owned()))
}

async fn resolve_category(
    conn: &mut AsyncPgConnection,
    category: Option<&str>,
) -> Result<Option<String>, db::TransactionError> {
    let cleaned = clean_category(category);
    // Existing archive groups remain selectable even if their text would
    // be normalized or rejected as a newly entered category.
    if let Some(value) = category {
        if !value.trim().is_empty()
            && cleaned.as_ref().ok().and_then(|text| text.as_deref()) != Some(value)
            && diesel::select(diesel::dsl::exists(a::table.filter(a::category.eq(value))))
                .get_result::<bool>(conn)
                .await?
        {
            return Ok(Some(value.to_owned()));
        }
    }
    Ok(cleaned?)
}

pub(super) fn clean_license(value: Option<&str>) -> Result<Option<String>, ServerFnError> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if value.chars().count() > 1024
        || value
            .chars()
            .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
    {
        return Err(auth::error(
            400,
            "라이선스는 제어 문자 없이 1,024자 이내로 입력해 주세요.",
        ));
    }
    Ok(Some(value.to_owned()))
}

fn split_metadata_list(value: Option<String>) -> Option<Vec<String>> {
    value.map(|value| {
        value
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .collect()
    })
}

fn clean_aliases(values: Vec<String>) -> Result<Vec<String>, ServerFnError> {
    let mut aliases: Vec<String> = Vec::new();
    for value in values {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if value.chars().count() > 100 || value.chars().any(char::is_control) {
            return Err(auth::error(
                400,
                "별칭은 제어 문자 없이 100자 이내로 입력해 주세요.",
            ));
        }
        if !aliases.iter().any(|alias| alias.as_str() == value) {
            aliases.push(value.to_owned());
        }
        if aliases.len() > 50 {
            return Err(auth::error(400, "별칭은 50개까지 입력할 수 있습니다."));
        }
    }
    Ok(aliases)
}

fn clean_roles(values: Vec<String>) -> Result<Vec<String>, ServerFnError> {
    let mut roles: Vec<String> = Vec::new();
    for value in values {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if value.chars().count() > 128 || value.chars().any(char::is_control) {
            return Err(auth::error(
                400,
                "역할 ID는 제어 문자 없이 128자 이내로 입력해 주세요.",
            ));
        }
        if !roles.iter().any(|role| role.as_str() == value) {
            roles.push(value.to_owned());
        }
        if roles.len() > 50 {
            return Err(auth::error(400, "역할 ID는 50개까지 입력할 수 있습니다."));
        }
    }
    Ok(roles)
}

pub(super) fn import_metadata(input: &EmojiImport) -> Result<MetadataInput, ServerFnError> {
    Ok(MetadataInput {
        category: clean_category(input.category.as_deref())?,
        aliases: Some(clean_aliases(input.aliases.clone())?),
        license: clean_license(input.license.as_deref())?,
        sensitive: Some(input.sensitive),
        local_only: Some(input.local_only),
        allowed_roles: Some(clean_roles(input.allowed_roles.clone())?),
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "one parameter per upload query-string field"
)]
pub async fn upload(
    _admin: AdminMutation,
    name: String,
    category: Option<String>,
    aliases: Option<String>,
    license: Option<String>,
    sensitive: Option<bool>,
    local_only: Option<bool>,
    allowed_roles: Option<String>,
    file: dioxus::fullstack::FileStream,
) -> Result<(), ServerFnError> {
    if !is_emoji_name(&name) {
        return Err(auth::error(
            400,
            "이름은 영문자·숫자·밑줄 1~100자로 입력해 주세요.",
        ));
    }
    let metadata = MetadataInput {
        category: clean_category(category.as_deref())?,
        aliases: split_metadata_list(aliases)
            .map(clean_aliases)
            .transpose()?,
        license: clean_license(license.as_deref())?,
        sensitive,
        local_only,
        allowed_roles: split_metadata_list(allowed_roles)
            .map(clean_roles)
            .transpose()?,
    };
    let (bytes, permit) = media::read_upload(file).await?;
    let (bytes, mime, _permit) = validate_upload(bytes, permit).await?;
    install(&name, metadata, bytes, mime).await
}

async fn validate_upload(
    bytes: Vec<u8>,
    permit: OwnedSemaphorePermit,
) -> Result<(Vec<u8>, &'static str, OwnedSemaphorePermit), ServerFnError> {
    tokio::task::spawn_blocking(move || {
        let mime = media::emoji_mime(&bytes)?;
        Ok((bytes, mime, permit))
    })
    .await
    .map_err(db::internal)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn emoji_validation_keeps_original_and_slot_for_install() {
        let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let original = include_bytes!("../../../assets/pwa/icon-192.png");
        let permit = slots.clone().try_acquire_owned().unwrap();
        let (bytes, mime, permit) = validate_upload(original.to_vec(), permit).await.unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(bytes.as_slice(), original);
        assert!(slots.try_acquire().is_err());

        assert!(validate_upload(Vec::new(), permit).await.is_err());
        assert_eq!(slots.available_permits(), 1);
    }

    #[test]
    fn metadata_normalization_keeps_limits_and_deduplicates() {
        assert_eq!(
            clean_category(Some("  pets  ")).unwrap().as_deref(),
            Some("pets")
        );
        assert_eq!(clean_category(Some("   ")).unwrap(), None);
        assert_eq!(
            clean_license(Some(" CC-BY 4.0 ")).unwrap().as_deref(),
            Some("CC-BY 4.0")
        );
        assert_eq!(
            clean_aliases(vec![" parrot ".into(), "parrot".into(), "".into()]).unwrap(),
            vec!["parrot".to_owned()]
        );
        assert_eq!(
            clean_roles(vec!["role-a".into(), "role-a".into()]).unwrap(),
            vec!["role-a".to_owned()]
        );
        assert!(clean_aliases(vec!["x".repeat(101)]).is_err());
        assert!(clean_category(Some(&"x".repeat(101))).is_err());
        assert!(clean_license(Some(&"x".repeat(1025))).is_err());
    }
}
