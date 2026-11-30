use super::storage::{install, install_new};
use crate::{
    models::{is_emoji_name, EmojiAdminPage, EmojiImport, EmojiMetadata, EmojiMetadataUpdate},
    server::{
        auth, config, db, media,
        federation::{attachments::direct_https_url, network::media as network_media},
        schema::custom_emojis,
    },
};
use diesel::{prelude::*, sql_types::{BigInt, Nullable, Text}};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::{prelude::ServerFnError, server::axum::http::HeaderMap};

#[derive(Queryable, Selectable, QueryableByName)]
#[diesel(table_name = custom_emojis)]
struct MetadataRow {
    name: String,
    category: Option<String>,
    aliases: Vec<String>,
    license: Option<String>,
    sensitive: bool,
    local_only: bool,
    allowed_roles: Vec<String>,
    updated_at: chrono::DateTime<chrono::Utc>,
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
            updated_at: Some(row.updated_at.to_rfc3339()),
        }
    }
}

async fn metadata_for(conn: &mut AsyncPgConnection, name: &str) -> QueryResult<Option<EmojiMetadata>> {
    custom_emojis::table.find(name).select(MetadataRow::as_select()).first(conn)
        .await.optional().map(|row| row.map(EmojiMetadata::from))
}

pub async fn admin_list(after: Option<String>, q: Option<String>) -> Result<EmojiAdminPage, ServerFnError> {
    if !auth::require_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이모지 메타데이터를 볼 수 있습니다."));
    }
    let term = q.as_deref().map(str::trim).filter(|term| !term.is_empty());
    if term.is_some_and(|term| term.chars().count() > 100) {
        return Ok(EmojiAdminPage::default());
    }
    let mut conn = db::connection().await?;
    load_page(&mut conn, after.as_deref().unwrap_or_default(), term)
        .await
        .map_err(db::internal)
}

pub(super) async fn load_page(conn: &mut AsyncPgConnection, after: &str, term: Option<&str>) -> QueryResult<EmojiAdminPage> {
    const PAGE_SIZE: usize = 50;
    // Administrators see all native rows and their stored metadata, not the public archive projection.
    #[expect(clippy::disallowed_methods, reason = "Diesel cannot use correlated unnest in FROM to match individual aliases before applying the page limit")]
    let mut rows = diesel::sql_query(
        "SELECT name, category, aliases, license, sensitive, local_only, allowed_roles, updated_at
         FROM custom_emojis c WHERE name > $1
           AND ($2::text IS NULL OR strpos(lower(name), lower($2)) > 0
                OR strpos(lower(coalesce(category, '')), lower($2)) > 0
                OR EXISTS (SELECT FROM unnest(c.aliases) AS a(alias) WHERE strpos(lower(a.alias), lower($2)) > 0))
         ORDER BY name LIMIT $3",
    )
    .bind::<Text, _>(after)
    .bind::<Nullable<Text>, _>(term)
    .bind::<BigInt, _>(PAGE_SIZE as i64 + 1)
    .load::<MetadataRow>(conn)
    .await?;
    let next_cursor = if rows.len() > PAGE_SIZE {
        rows.truncate(PAGE_SIZE);
        rows.last().map(|row| row.name.clone())
    } else {
        None
    };
    Ok(EmojiAdminPage { emojis: rows.into_iter().map(EmojiMetadata::from).collect(), next_cursor })
}

pub(crate) async fn admin_metadata(name: String) -> Result<EmojiMetadata, ServerFnError> {
    if !auth::require_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이모지 메타데이터를 볼 수 있습니다."));
    }
    let mut conn = db::connection().await?;
    metadata_for(&mut conn, &name)
        .await
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(404, "등록된 이모지를 찾지 못했습니다."))
}

pub async fn import(input: EmojiImport) -> Result<EmojiMetadata, ServerFnError> {
    if !auth::mutation_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이모지를 가져올 수 있습니다."));
    }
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
    let (bytes, _http) = network_media::download(
        url,
        HeaderMap::new(),
        "image/png,image/apng,image/jpeg,image/webp,image/gif",
        limit,
    )
    .await
    .map_err(|status| auth::error(status.as_u16(), "원격 이모지 이미지를 받지 못했습니다."))?;
    let mime = media::emoji_mime(&bytes)?;
    install_new(&input.name, metadata, bytes, mime).await?;
    let mut conn = db::connection().await?;
    metadata_for(&mut conn, &input.name)
        .await
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(500, "이모지 메타데이터를 읽지 못했습니다."))
}

pub async fn update_metadata(
    name: String,
    input: EmojiMetadataUpdate,
) -> Result<EmojiMetadata, ServerFnError> {
    if !auth::mutation_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이모지 메타데이터를 바꿀 수 있습니다."));
    }
    if !is_emoji_name(&name) {
        return Err(auth::error(
            400,
            "이름은 영문자·숫자·밑줄 1~100자로 입력해 주세요.",
        ));
    }
    let category = clean_category(input.category.as_deref())?;
    let license = clean_license(input.license.as_deref())?;
    let aliases = clean_aliases(input.aliases)?;
    let roles = clean_roles(input.allowed_roles)?;
    let mut conn = db::connection().await?;
    let updated = diesel::update(custom_emojis::table.find(&name))
        .set((
            custom_emojis::category.eq(category.as_deref()),
            custom_emojis::license.eq(license.as_deref()),
            custom_emojis::aliases.eq(&aliases),
            custom_emojis::sensitive.eq(input.sensitive),
            custom_emojis::local_only.eq(input.local_only),
            custom_emojis::allowed_roles.eq(&roles),
            custom_emojis::updated_at.eq(diesel::dsl::now),
        ))
        .execute(&mut conn)
        .await
        .map_err(db::internal)?;
    if updated == 0 {
        return Err(auth::error(404, "이모지를 찾을 수 없습니다."));
    }
    metadata_for(&mut conn, &name)
        .await
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(500, "이모지 메타데이터를 읽지 못했습니다."))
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
    if value.chars().count() > 100 || value.chars().any(char::is_control) {
        return Err(auth::error(
            400,
            "분류는 제어 문자 없이 100자 이내로 입력해 주세요.",
        ));
    }
    Ok(Some(value.to_owned()))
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

#[expect(clippy::too_many_arguments, reason = "one parameter per upload query-string field")]
pub async fn upload(
    name: String,
    category: Option<String>,
    aliases: Option<String>,
    license: Option<String>,
    sensitive: Option<bool>,
    local_only: Option<bool>,
    allowed_roles: Option<String>,
    file: dioxus::fullstack::FileStream,
) -> Result<(), ServerFnError> {
    if !auth::mutation_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이모지를 등록할 수 있습니다."));
    }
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
    let (bytes, mime, _permit) = tokio::task::spawn_blocking(move || {
        let mime = media::emoji_mime(&bytes)?;
        Ok::<_, ServerFnError>((bytes, mime, permit))
    })
    .await
    .map_err(db::internal)??;
    install(&name, metadata, bytes, mime).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_normalization_keeps_limits_and_deduplicates() {
        assert_eq!(clean_category(Some("  pets  ")).unwrap().as_deref(), Some("pets"));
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
