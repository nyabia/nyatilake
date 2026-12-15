pub(crate) mod avatar_decorations;
mod bundle;
mod mutations;

use super::{auth, db};
use crate::{
    contracts::extension_admin::{AdminPage, AdminSettings, Package},
    extensions::{
        separate_site, AttachmentAction, CaptchaProvider, DeckWidget, Manifest, OperationsPoint,
        PropertyCondition, WebDescriptor, ADMIN_PAGE, COMPOSER, DECK_WIDGET, PRESENTATION, PROFILE,
        SERVER_STATUS_PACK,
    },
};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::{
    prelude::ServerFnError,
    server::axum::{
        extract::Path,
        http::{
            header::{self, HeaderName},
            StatusCode,
        },
        response::{IntoResponse, Response},
    },
};
use serde_json::Value;

pub(crate) use mutations::{provision, run_cli, set_enabled};

diesel::table! {
    extension_registry (singleton) {
        singleton -> Bool,
        generation -> BigInt,
    }
}

diesel::table! {
    extension_wasm (digest) {
        digest -> Text,
        bytes -> Bytea,
    }
}

diesel::table! {
    extension_version_pins (id, version) {
        id -> Text,
        version -> Text,
        digest -> Text,
    }
}

diesel::table! {
    extension_property_kinds (iri) {
        iri -> Text,
        kind -> Text,
    }
}

diesel::table! {
    extension_property_terms (term) {
        term -> Text,
        iri -> Text,
    }
}

diesel::table! {
    extension_packages (id) {
        id -> Text,
        digest -> Text,
        manifest -> Jsonb,
        approved -> Array<Text>,
        enabled -> Bool,
        generation -> BigInt,
        server_wasm -> Nullable<Text>,
        web_wasm -> Nullable<Text>,
        deck_widgets -> Jsonb,
        local_note_text_digest -> Nullable<Text>,
    }
}

diesel::table! {
    extension_admin_assets (package_id, path) {
        package_id -> Text,
        path -> Text,
        digest -> Text,
        bytes -> Bytea,
    }
}

diesel::table! {
    extension_admin_settings (package_id) {
        package_id -> Text,
        revision -> BigInt,
        schema_version -> Integer,
        value -> Jsonb,
    }
}

diesel::allow_tables_to_appear_in_same_query!(
    extension_packages,
    extension_wasm,
    extension_admin_assets,
    extension_admin_settings
);

#[derive(Queryable, Selectable)]
#[diesel(table_name = extension_packages)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct Installed {
    id: String,
    digest: String,
    manifest: Value,
    approved: Vec<String>,
    enabled: bool,
    generation: i64,
}

fn decode(manifest: Value) -> Result<Manifest, ServerFnError> {
    serde_json::from_value(manifest).map_err(db::internal)
}

// Lock the catalog even when no enabled package matches. In a caller's
// transaction the lock remains held until its writes commit or roll back.
pub(crate) async fn lock_catalog(conn: &mut AsyncPgConnection) -> Result<(), ServerFnError> {
    extension_registry::table
        .find(true)
        .select(extension_registry::singleton)
        .for_share()
        .first::<bool>(conn)
        .await
        .map_err(db::internal)?;
    Ok(())
}

pub(crate) async fn active_manifests(
    conn: &mut AsyncPgConnection,
) -> Result<Vec<Manifest>, ServerFnError> {
    lock_catalog(conn).await?;
    let rows = extension_packages::table
        .filter(extension_packages::enabled.eq(true))
        .order(extension_packages::id)
        .select((extension_packages::manifest, extension_packages::approved))
        .load::<(Value, Vec<String>)>(conn)
        .await
        .map_err(db::internal)?;
    rows.into_iter()
        .map(|(json, approved)| {
            let mut manifest = decode(json)?;
            manifest
                .capabilities
                .retain(|group| approved.contains(group));
            if !manifest.grants(PROFILE) {
                for prop in &mut manifest.federation.properties {
                    prop.label = None;
                }
            }
            Ok(manifest)
        })
        .collect()
}

pub(super) async fn link_providers(
    conn: &mut AsyncPgConnection,
) -> Result<Vec<crate::extensions::LinkPreviewProvider>, ServerFnError> {
    use crate::extensions::LINK_PREVIEW;
    let rows = extension_packages::table
        .filter(extension_packages::enabled)
        .filter(extension_packages::approved.contains(vec![LINK_PREVIEW]))
        .order(extension_packages::id)
        .select(extension_packages::manifest)
        .load::<Value>(conn)
        .await
        .map_err(db::internal)?;
    rows.into_iter()
        .map(decode)
        .filter_map(|m| m.map(|m| m.link_preview).transpose())
        .collect()
}

pub(crate) async fn list_installed(
    conn: &mut AsyncPgConnection,
) -> Result<Vec<Package>, ServerFnError> {
    let rows = extension_packages::table
        .order(extension_packages::id)
        .select(Installed::as_select())
        .load::<Installed>(conn)
        .await
        .map_err(db::internal)?;
    rows.into_iter()
        .map(|row| {
            let manifest = decode(row.manifest)?;
            let operations = manifest
                .operations
                .iter()
                .copied()
                .filter(|p| {
                    row.enabled
                        && manifest.grants(p.capability())
                        && row.approved.iter().any(|g| g == p.capability())
                })
                .collect();
            let admin_page = (row.enabled && row.approved.iter().any(|g| g == ADMIN_PAGE))
                .then(|| {
                    manifest.admin_page.as_ref().map(|page| AdminPage {
                        entry: page.entry.clone(),
                        label: page.label.as_ref().unwrap_or(&manifest.name).clone(),
                        icon: page.icon.unwrap_or_default(),
                    })
                })
                .flatten();
            let attachment = manifest
                .webapp
                .and_then(|web| web.actions.into_iter().next())
                .map(|action| action.into_action(row.id.clone()));
            Ok(Package {
                id: row.id,
                name: manifest.name,
                version: manifest.version,
                digest: row.digest,
                enabled: row.enabled,
                capabilities: row.approved,
                operations,
                properties: manifest
                    .federation
                    .properties
                    .into_iter()
                    .map(|p| p.iri)
                    .collect(),
                attachment,
                admin_page,
            })
        })
        .collect()
}

pub(crate) async fn attachment_actions() -> Result<Vec<AttachmentAction>, ServerFnError> {
    let app = url::Url::parse(&super::config().public_url).map_err(db::internal)?;
    let mut conn = db::connection().await?;
    active_attachment_actions(&mut conn, &app).await
}

async fn active_attachment_actions(
    conn: &mut AsyncPgConnection,
    app: &url::Url,
) -> Result<Vec<AttachmentAction>, ServerFnError> {
    lock_catalog(conn).await?;
    let rows = extension_packages::table
        .filter(extension_packages::enabled.eq(true))
        .filter(extension_packages::approved.contains([COMPOSER].as_slice()))
        .order(extension_packages::id)
        .select((extension_packages::id, extension_packages::manifest))
        .load::<(String, Value)>(conn)
        .await
        .map_err(db::internal)?;
    let mut actions = Vec::new();
    for (id, json) in rows {
        let manifest = decode(json)?;
        if !manifest.grants(COMPOSER) {
            continue;
        }
        let Some(action) = manifest
            .webapp
            .and_then(|web| web.actions.into_iter().next())
        else {
            continue;
        };
        if action
            .editor()
            .is_some_and(|editor| separate_site(app, &editor))
        {
            actions.push(action.into_action(id));
        }
    }
    Ok(actions)
}

pub(crate) async fn deck_widgets(include_admin: bool) -> Result<Vec<DeckWidget>, ServerFnError> {
    let mut conn = db::connection().await?;
    active_deck_widgets(&mut conn, include_admin).await
}

async fn active_deck_widgets(
    conn: &mut AsyncPgConnection,
    include_admin: bool,
) -> Result<Vec<DeckWidget>, ServerFnError> {
    use extension_packages as p;
    lock_catalog(conn).await?;
    let members = p::id
        .ne(SERVER_STATUS_PACK)
        .and(p::approved.contains(vec![DECK_WIDGET]));
    let admin = p::id
        .eq(SERVER_STATUS_PACK)
        .and(p::approved.contains(vec![OperationsPoint::NodeLoad.capability()]));
    let query = p::table.filter(p::enabled.eq(true)).into_boxed();
    let query = if include_admin {
        query.filter(members.or(admin))
    } else {
        query.filter(members)
    };
    let rows = query
        .order(p::id)
        .select((p::id, p::digest, p::manifest, p::deck_widgets))
        .load::<(String, String, Value, Value)>(conn)
        .await
        .map_err(db::internal)?;

    let mut widgets = Vec::new();
    for (id, digest, manifest, modules) in rows {
        if !decode(manifest)?.grants_deck_widgets() {
            continue;
        }
        let modules: Vec<bundle::InstalledWidget> =
            serde_json::from_value(modules).map_err(db::internal)?;
        widgets.extend(modules.into_iter().map(|entry| DeckWidget {
            id: format!("{id}/{}", entry.id),
            label: entry.label,
            digest: digest.clone(),
            module: entry.module,
        }));
    }
    Ok(widgets)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ComposeDescriptor {
    pub id: String,
    pub digest: String,
    pub generation: i64,
    pub when: Option<PropertyCondition>,
}

pub(crate) async fn active_compose_descriptors(
    conn: &mut AsyncPgConnection,
) -> Result<Vec<ComposeDescriptor>, ServerFnError> {
    lock_catalog(conn).await?;
    let rows = extension_packages::table
        .filter(extension_packages::enabled.eq(true))
        .filter(extension_packages::server_wasm.is_not_null())
        .filter(extension_packages::approved.contains([COMPOSER].as_slice()))
        .order(extension_packages::id)
        .select(Installed::as_select())
        .load::<Installed>(conn)
        .await
        .map_err(db::internal)?;
    rows.into_iter()
        .map(|row| {
            let server = decode(row.manifest)?
                .server
                .ok_or_else(|| db::internal("missing compose declaration"))?;
            Ok(ComposeDescriptor {
                id: row.id,
                digest: row.digest,
                generation: row.generation,
                when: server.when,
            })
        })
        .collect()
}

pub(crate) async fn active_web_descriptors(
    conn: &mut AsyncPgConnection,
) -> Result<Vec<WebDescriptor>, ServerFnError> {
    lock_catalog(conn).await?;
    let rows = extension_packages::table
        .filter(extension_packages::enabled.eq(true))
        .filter(
            extension_packages::approved
                .contains([PRESENTATION].as_slice())
                .or(extension_packages::approved
                    .contains([crate::extensions::AVATAR_DECORATIONS].as_slice())),
        )
        .order(extension_packages::id)
        .select((
            Installed::as_select(),
            extension_packages::local_note_text_digest,
        ))
        .load::<(Installed, Option<String>)>(conn)
        .await
        .map_err(db::internal)?;
    let mut out = Vec::new();
    for (row, text_digest) in rows {
        let manifest = decode(row.manifest)?;
        let web = manifest
            .webapp
            .filter(|_| row.approved.iter().any(|group| group == PRESENTATION));
        let avatar_ears = web.as_ref().is_some_and(|web| web.avatar_ears);
        let avatar_decorations = manifest.avatar_decorations.is_some()
            && row
                .approved
                .iter()
                .any(|group| group == crate::extensions::AVATAR_DECORATIONS);
        let module_url = web
            .as_ref()
            .and_then(|web| web.module.as_ref())
            .map(|_| format!("/extensions/wasm/{}", row.digest));
        if module_url.is_none() && !avatar_ears && !avatar_decorations {
            continue;
        }
        let local_note_text = text_digest.as_deref() == Some(row.digest.as_str());
        out.push(WebDescriptor {
            id: row.id,
            digest: row.digest,
            generation: row.generation,
            module_url,
            local_note_text,
            when: web.and_then(|web| web.when),
            avatar_ears,
            avatar_decorations,
        });
    }
    Ok(out)
}

pub(crate) async fn compose_bytes(
    conn: &mut AsyncPgConnection,
    selected: &ComposeDescriptor,
) -> Result<Option<Vec<u8>>, ServerFnError> {
    use extension_packages as p;
    verified(
        p::table
            .inner_join(
                extension_wasm::table.on(p::server_wasm.eq(extension_wasm::digest.nullable())),
            )
            .filter(p::id.eq(&selected.id))
            .filter(p::digest.eq(&selected.digest))
            .filter(p::generation.eq(selected.generation))
            .filter(p::enabled.eq(true))
            .filter(p::approved.contains([COMPOSER].as_slice()))
            .select((extension_wasm::digest, extension_wasm::bytes))
            .first(conn)
            .await
            .optional()
            .map_err(db::internal)?,
    )
}

async fn web_bytes(
    conn: &mut AsyncPgConnection,
    digest: &str,
) -> Result<Option<Vec<u8>>, ServerFnError> {
    use extension_packages as p;
    verified(
        p::table
            .inner_join(extension_wasm::table.on(p::web_wasm.eq(extension_wasm::digest.nullable())))
            .filter(p::digest.eq(digest))
            .filter(p::enabled.eq(true))
            .filter(p::approved.contains([PRESENTATION].as_slice()))
            .select((extension_wasm::digest, extension_wasm::bytes))
            .first(conn)
            .await
            .optional()
            .map_err(db::internal)?,
    )
}

fn verified(artifact: Option<(String, Vec<u8>)>) -> Result<Option<Vec<u8>>, ServerFnError> {
    let Some((digest, bytes)) = artifact else {
        return Ok(None);
    };
    if bundle::checksum(&bytes) != digest {
        return Err(db::internal("stored extension module digest mismatch"));
    }
    Ok(Some(bytes))
}

pub(super) async fn serve_admin_asset(
    Path((id, digest, path)): Path<(String, String, String)>,
    headers: dioxus::server::axum::http::HeaderMap,
) -> Response {
    if headers.contains_key(HeaderName::from_static("service-worker")) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let user = match super::auth::current_user_from_headers(&headers).await {
        Ok(Some(user)) if user.is_admin => user,
        Ok(Some(_)) => return StatusCode::FORBIDDEN.into_response(),
        Ok(None) => return StatusCode::UNAUTHORIZED.into_response(),
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let _ = user;
    if !valid_digest(&digest) || !valid_admin_asset_path(&path) {
        return StatusCode::NOT_FOUND.into_response();
    }

    let asset = async {
        let mut conn = db::connection().await?;
        conn.transaction::<_, db::TransactionError, _>(async |conn| {
            Ok(admin_asset(conn, &id, &digest, &path).await?)
        })
        .await
        .map_err(|err| err.0)
    }
    .await;
    let Some((mime, bytes)) = (match asset {
        Ok(value) => value,
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    (
        [
            (
                HeaderName::from_static("cache-control"),
                "private, no-store",
            ),
            (HeaderName::from_static("content-type"), mime),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (
                HeaderName::from_static("content-security-policy"),
                ADMIN_PAGE_CSP,
            ),
        ],
        bytes,
    )
        .into_response()
}

const ADMIN_PAGE_CSP: &str = "default-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; object-src 'none'; worker-src 'none'; child-src 'none'; manifest-src 'none'; frame-src 'none'";

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_admin_asset_path(path: &str) -> bool {
    let extension = path.rsplit('.').next();
    path.len() <= 200
        && !path.is_empty()
        && !service_worker_path(path)
        && matches!(extension, Some("html" | "css" | "js" | "wasm"))
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

fn service_worker_path(path: &str) -> bool {
    path.split('/').any(|part| {
        matches!(
            part.to_ascii_lowercase().as_str(),
            "sw.js" | "service-worker.js" | "serviceworker.js"
        )
    })
}

fn admin_asset_mime(path: &str) -> Option<&'static str> {
    match path.rsplit('.').next()? {
        "html" => Some("text/html; charset=utf-8"),
        "css" => Some("text/css; charset=utf-8"),
        "js" => Some("text/javascript; charset=utf-8"),
        "wasm" => Some("application/wasm"),
        _ => None,
    }
}

async fn admin_asset(
    conn: &mut AsyncPgConnection,
    id: &str,
    digest: &str,
    path: &str,
) -> Result<Option<(&'static str, Vec<u8>)>, ServerFnError> {
    lock_catalog(conn).await?;
    let Some((installed_digest, enabled, approved, manifest)) = extension_packages::table
        .find(id)
        .select((
            extension_packages::digest,
            extension_packages::enabled,
            extension_packages::approved,
            extension_packages::manifest,
        ))
        .first::<(String, bool, Vec<String>, Value)>(conn)
        .await
        .optional()
        .map_err(db::internal)?
    else {
        return Ok(None);
    };
    if installed_digest != digest || !enabled || !approved.iter().any(|group| group == ADMIN_PAGE) {
        return Ok(None);
    }
    let manifest = decode(manifest)?;
    let Some(page) = manifest.admin_page else {
        return Ok(None);
    };
    if page.entry != path && !page.assets.iter().any(|asset| asset == path) {
        return Ok(None);
    }
    let Some(mime) = admin_asset_mime(path) else {
        return Ok(None);
    };
    let Some((stored_digest, bytes)) = extension_admin_assets::table
        .find((id, path))
        .select((
            extension_admin_assets::digest,
            extension_admin_assets::bytes,
        ))
        .first::<(String, Vec<u8>)>(conn)
        .await
        .optional()
        .map_err(db::internal)?
    else {
        return Ok(None);
    };
    if bundle::checksum(&bytes) != stored_digest {
        return Err(db::internal("stored admin page asset digest mismatch"));
    }
    Ok(Some((mime, bytes)))
}

async fn authorized_admin_page(
    conn: &mut AsyncPgConnection,
    id: &str,
    digest: &str,
) -> Result<Manifest, ServerFnError> {
    lock_catalog(conn).await?;
    let Some((installed_digest, enabled, approved, manifest)) = extension_packages::table
        .find(id)
        .select((
            extension_packages::digest,
            extension_packages::enabled,
            extension_packages::approved,
            extension_packages::manifest,
        ))
        .first::<(String, bool, Vec<String>, Value)>(conn)
        .await
        .optional()
        .map_err(db::internal)?
    else {
        return Err(auth::error(404, "관리자 페이지를 찾지 못했습니다."));
    };
    let manifest = decode(manifest)?;
    if installed_digest != digest
        || !enabled
        || !approved.iter().any(|group| group == ADMIN_PAGE)
        || manifest.admin_page.is_none()
    {
        return Err(auth::error(404, "관리자 페이지를 찾지 못했습니다."));
    }
    Ok(manifest)
}

const MAX_ADMIN_SETTINGS_BYTES: usize = 64 * 1024;

fn validate_admin_settings_variant(
    manifest: &Manifest,
    value: &Value,
) -> Result<(), ServerFnError> {
    if manifest.signup_captcha == Some(CaptchaProvider::LocalQuiz) {
        crate::server::signup_quiz::validate_settings(value)
            .map_err(|message| auth::error(400, message))?;
    }
    Ok(())
}

pub(crate) async fn get_admin_settings(
    conn: &mut AsyncPgConnection,
    id: &str,
    digest: &str,
) -> Result<AdminSettings, ServerFnError> {
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        let _manifest = authorized_admin_page(conn, id, digest).await?;
        let stored = extension_admin_settings::table
            .find(id)
            .select((
                extension_admin_settings::revision,
                extension_admin_settings::schema_version,
                extension_admin_settings::value,
            ))
            .first::<(i64, i32, Value)>(conn)
            .await
            .optional()?;
        Ok(stored.map_or(
            AdminSettings {
                revision: 0,
                schema_version: 1,
                value: Value::Null,
            },
            |(revision, schema_version, value)| AdminSettings {
                revision,
                schema_version,
                value,
            },
        ))
    })
    .await
    .map_err(|error| error.0)
}
pub(crate) async fn update_admin_settings(
    conn: &mut AsyncPgConnection,
    id: &str,
    digest: &str,
    revision: i64,
    schema_version: i32,
    value: Value,
) -> Result<AdminSettings, ServerFnError> {
    if schema_version < 1 {
        return Err(auth::error(400, "설정 형식 버전은 양수여야 합니다."));
    }
    if revision < 0 {
        return Err(auth::error(400, "설정 판 번호가 올바르지 않습니다."));
    }
    let size = serde_json::to_vec(&value).map_err(db::internal)?.len();
    if size > MAX_ADMIN_SETTINGS_BYTES {
        return Err(auth::error(413, "관리자 확장 설정이 너무 큽니다."));
    }
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        let manifest = authorized_admin_page(conn, id, digest).await?;
        extension_packages::table
            .find(id)
            .select(extension_packages::id)
            .for_update()
            .first::<String>(conn)
            .await?;
        let stored = extension_admin_settings::table
            .find(id)
            .select((
                extension_admin_settings::revision,
                extension_admin_settings::value,
            ))
            .for_update()
            .first::<(i64, Value)>(conn)
            .await
            .optional()?;
        let current = stored.as_ref().map_or(0, |(revision, _)| *revision);
        if current != revision {
            return Err(auth::error(409, "설정이 다른 관리자에 의해 변경되었습니다.").into());
        }
        if current == i64::MAX {
            return Err(auth::error(409, "설정 판 번호가 더 이상 증가할 수 없습니다.").into());
        }
        if manifest.signup_captcha == Some(CaptchaProvider::LocalQuiz) && schema_version != 1 {
            return Err(auth::error(400, "지원하지 않는 퀴즈 설정 형식입니다.").into());
        }
        validate_admin_settings_variant(&manifest, &value)?;
        let next = current + 1;
        if stored.is_some() {
            diesel::update(extension_admin_settings::table.find(id))
                .set((
                    extension_admin_settings::revision.eq(next),
                    extension_admin_settings::schema_version.eq(schema_version),
                    extension_admin_settings::value.eq(&value),
                ))
                .execute(conn)
                .await?;
        } else {
            diesel::insert_into(extension_admin_settings::table)
                .values((
                    extension_admin_settings::package_id.eq(id),
                    extension_admin_settings::revision.eq(next),
                    extension_admin_settings::schema_version.eq(schema_version),
                    extension_admin_settings::value.eq(&value),
                ))
                .execute(conn)
                .await?;
        }
        Ok(AdminSettings {
            revision: next,
            schema_version,
            value,
        })
    })
    .await
    .map_err(|error| error.0)
}

pub(super) async fn serve_web(Path(digest): Path<String>) -> Response {
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let bytes = async {
        let mut conn = db::connection().await?;
        web_bytes(&mut conn, &digest).await
    }
    .await;
    let response = match bytes {
        Ok(Some(bytes)) => ([(header::CONTENT_TYPE, "application/wasm")], bytes).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    ([(header::CACHE_CONTROL, "no-store")], response).into_response()
}
