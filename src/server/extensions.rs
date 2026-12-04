mod bundle;
mod mutations;

use super::db;
use crate::{
    api::extension_admin::Package,
    extensions::{separate_site, AttachmentAction, DeckWidget, Manifest, PropertyCondition, WebDescriptor, COMPOSER, DECK_WIDGET, PRESENTATION, PROFILE},
};
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::{
    prelude::ServerFnError,
    server::axum::{extract::Path, http::{header, StatusCode}, response::{IntoResponse, Response}},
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

diesel::allow_tables_to_appear_in_same_query!(extension_packages, extension_wasm);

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
    extension_registry::table.find(true)
        .select(extension_registry::singleton).for_share()
        .first::<bool>(conn).await.map_err(db::internal)?;
    Ok(())
}

pub(crate) async fn active_manifests(conn: &mut AsyncPgConnection) -> Result<Vec<Manifest>, ServerFnError> {
    lock_catalog(conn).await?;
    let rows = extension_packages::table
        .filter(extension_packages::enabled.eq(true))
        .order(extension_packages::id)
        .select((extension_packages::manifest, extension_packages::approved))
        .load::<(Value, Vec<String>)>(conn).await.map_err(db::internal)?;
    rows.into_iter().map(|(json, approved)| {
        let mut manifest = decode(json)?;
        manifest.capabilities.retain(|group| approved.contains(group));
        if !manifest.grants(PROFILE) {
            for prop in &mut manifest.federation.properties {
                prop.label = None;
            }
        }
        Ok(manifest)
    }).collect()
}

pub(super) async fn link_providers(conn: &mut AsyncPgConnection) -> Result<Vec<crate::extensions::LinkPreviewProvider>, ServerFnError> {
    use crate::extensions::LINK_PREVIEW;
    let rows = extension_packages::table.filter(extension_packages::enabled)
        .filter(extension_packages::approved.contains(vec![LINK_PREVIEW]))
        .order(extension_packages::id).select(extension_packages::manifest)
        .load::<Value>(conn).await.map_err(db::internal)?;
    rows.into_iter().map(decode).filter_map(|m| m.map(|m| m.link_preview).transpose()).collect()
}

pub(crate) async fn list_installed(conn: &mut AsyncPgConnection) -> Result<Vec<Package>, ServerFnError> {
    let rows = extension_packages::table.order(extension_packages::id)
        .select(Installed::as_select()).load::<Installed>(conn).await.map_err(db::internal)?;
    rows.into_iter().map(|row| {
        let manifest = decode(row.manifest)?;
        let operations = manifest.operations.iter().copied().filter(|p| row.enabled
            && manifest.grants(p.capability()) && row.approved.iter().any(|g| g == p.capability())).collect();
        let attachment = manifest.webapp.and_then(|web| web.actions.into_iter().next())
            .map(|action| action.into_action(row.id.clone()));
        Ok(Package {
            id: row.id,
            name: manifest.name,
            version: manifest.version,
            digest: row.digest,
            enabled: row.enabled,
            capabilities: row.approved,
            operations,
            properties: manifest.federation.properties.into_iter().map(|p| p.iri).collect(),
            attachment,
        })
    }).collect()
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
        .load::<(String, Value)>(conn).await.map_err(db::internal)?;
    let mut actions = Vec::new();
    for (id, json) in rows {
        let manifest = decode(json)?;
        if !manifest.grants(COMPOSER) {
            continue;
        }
        let Some(action) = manifest.webapp.and_then(|web| web.actions.into_iter().next()) else {
            continue;
        };
        if action.editor().is_some_and(|editor| separate_site(app, &editor)) {
            actions.push(action.into_action(id));
        }
    }
    Ok(actions)
}

pub(crate) async fn deck_widgets() -> Result<Vec<DeckWidget>, ServerFnError> {
    let mut conn = db::connection().await?;
    active_deck_widgets(&mut conn).await
}

async fn active_deck_widgets(conn: &mut AsyncPgConnection) -> Result<Vec<DeckWidget>, ServerFnError> {
    use extension_packages as p;
    lock_catalog(conn).await?;
    let rows = p::table
        .filter(p::enabled.eq(true))
        .filter(p::approved.contains([DECK_WIDGET].as_slice()))
        .order(p::id)
        .select((p::id, p::digest, p::manifest, p::deck_widgets))
        .load::<(String, String, Value, Value)>(conn).await.map_err(db::internal)?;

    let mut widgets = Vec::new();
    for (id, digest, manifest, modules) in rows {
        if !decode(manifest)?.grants(DECK_WIDGET) {
            continue;
        }
        let modules: Vec<bundle::InstalledWidget> = serde_json::from_value(modules).map_err(db::internal)?;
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

pub(crate) async fn active_compose_descriptors(conn: &mut AsyncPgConnection) -> Result<Vec<ComposeDescriptor>, ServerFnError> {
    lock_catalog(conn).await?;
    let rows = extension_packages::table
        .filter(extension_packages::enabled.eq(true))
        .filter(extension_packages::server_wasm.is_not_null())
        .filter(extension_packages::approved.contains([COMPOSER].as_slice()))
        .order(extension_packages::id)
        .select(Installed::as_select()).load::<Installed>(conn).await.map_err(db::internal)?;
    rows.into_iter().map(|row| {
        let server = decode(row.manifest)?.server.ok_or_else(|| db::internal("missing compose declaration"))?;
        Ok(ComposeDescriptor { id: row.id, digest: row.digest, generation: row.generation, when: server.when })
    }).collect()
}

pub(crate) async fn active_web_descriptors(conn: &mut AsyncPgConnection) -> Result<Vec<WebDescriptor>, ServerFnError> {
    lock_catalog(conn).await?;
    let rows = extension_packages::table
        .filter(extension_packages::enabled.eq(true))
        .filter(extension_packages::approved.contains([PRESENTATION].as_slice()))
        .order(extension_packages::id)
        .select((Installed::as_select(), extension_packages::local_note_text_digest))
        .load::<(Installed, Option<String>)>(conn).await.map_err(db::internal)?;
    let mut out = Vec::new();
    for (row, text_digest) in rows {
        let Some(web) = decode(row.manifest)?.webapp else { continue; };
        if web.module.is_none() && !web.avatar_ears {
            continue;
        }
        let module_url = web.module.map(|_| format!("/extensions/wasm/{}", row.digest));
        let local_note_text = text_digest.as_deref() == Some(row.digest.as_str());
        out.push(WebDescriptor { id: row.id, digest: row.digest, generation: row.generation,
            module_url, local_note_text, when: web.when, avatar_ears: web.avatar_ears });
    }
    Ok(out)
}

pub(crate) async fn compose_bytes(conn: &mut AsyncPgConnection, selected: &ComposeDescriptor) -> Result<Option<Vec<u8>>, ServerFnError> {
    use extension_packages as p;
    verified(p::table
        .inner_join(extension_wasm::table.on(p::server_wasm.eq(extension_wasm::digest.nullable())))
        .filter(p::id.eq(&selected.id))
        .filter(p::digest.eq(&selected.digest))
        .filter(p::generation.eq(selected.generation))
        .filter(p::enabled.eq(true))
        .filter(p::approved.contains([COMPOSER].as_slice()))
        .select((extension_wasm::digest, extension_wasm::bytes))
        .first(conn).await.optional().map_err(db::internal)?)
}

async fn web_bytes(conn: &mut AsyncPgConnection, digest: &str) -> Result<Option<Vec<u8>>, ServerFnError> {
    use extension_packages as p;
    verified(p::table
        .inner_join(extension_wasm::table.on(p::web_wasm.eq(extension_wasm::digest.nullable())))
        .filter(p::digest.eq(digest))
        .filter(p::enabled.eq(true))
        .filter(p::approved.contains([PRESENTATION].as_slice()))
        .select((extension_wasm::digest, extension_wasm::bytes))
        .first(conn).await.optional().map_err(db::internal)?)
}

fn verified(artifact: Option<(String, Vec<u8>)>) -> Result<Option<Vec<u8>>, ServerFnError> {
    let Some((digest, bytes)) = artifact else { return Ok(None); };
    if bundle::checksum(&bytes) != digest {
        return Err(db::internal("stored extension module digest mismatch"));
    }
    Ok(Some(bytes))
}

pub(super) async fn serve_web(Path(digest): Path<String>) -> Response {
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let bytes = async {
        let mut conn = db::connection().await?;
        web_bytes(&mut conn, &digest).await
    }.await;
    let response = match bytes {
        Ok(Some(bytes)) => ([(header::CONTENT_TYPE, "application/wasm")], bytes).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    ([(header::CACHE_CONTROL, "no-store")], response).into_response()
}
