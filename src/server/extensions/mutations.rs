use super::{
    bundle::Bundle, decode, extension_admin_assets as admin_assets, extension_packages as packages,
    extension_property_kinds as kinds, extension_property_terms as terms,
    extension_registry as catalog, extension_version_pins as pins, extension_wasm as wasm,
    Installed,
};
use crate::{
    extensions::{separate_site, Manifest, PropertyKind, ADMIN_PAGE, SERVER_STATUS_PACK},
    server::{auth, config::ExtensionCommand, db, outbox},
};
use anyhow::Context;
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;

const BUILTIN_ISCAT: &str = "io.github.nyabia.iscat";
// Exact v0.1.0 release manifest and shared guest (sha256: 59cd3d2d…6459689e).
// Unrecognized compiler outputs, patched packages and deliberate rollbacks are not upgraded.
const BUILTIN_ISCAT_V1_DIGEST: &str =
    "2874d84cfc61e8965cdfef4443e664dd3c6df4629afec532524bd261d28294fa";
const BUILTIN_DECK_PACK: &str = "io.github.nyabia.deck-clock";
const BUILTIN_DECK_PACK_V1_DIGEST: &str =
    "5c6351a3f7b02ba7eef5329893e1a8fd77b6325f8cb66182305b9cc139f94a45";

enum Action<'a> {
    Install {
        approve: &'a [String],
    },
    Update {
        approve_new: bool,
        approve_editor_destination: bool,
    },
    Provision {
        predecessor: Option<&'static str>,
    },
}

fn provision_candidate(installed: Option<&str>, predecessor: Option<&str>) -> bool {
    installed.is_none() || installed == predecessor
}

fn conflict(message: impl Into<String>) -> ServerFnError {
    auth::error(409, message)
}

fn missing(id: &str) -> ServerFnError {
    auth::error(404, format!("extension is not installed: {id}"))
}

async fn lock_writer(conn: &mut AsyncPgConnection) -> QueryResult<()> {
    catalog::table
        .find(true)
        .select(catalog::singleton)
        .for_update()
        .first::<bool>(conn)
        .await?;
    Ok(())
}

async fn next_generation(conn: &mut AsyncPgConnection) -> QueryResult<i64> {
    diesel::update(catalog::table.find(true))
        .set(catalog::generation.eq(catalog::generation + 1_i64))
        .returning(catalog::generation)
        .get_result(conn)
        .await
}

async fn pin_schema(
    conn: &mut AsyncPgConnection,
    manifest: &Manifest,
) -> Result<(), ServerFnError> {
    let properties = &manifest.federation.properties;
    if properties.is_empty() {
        return Ok(());
    }
    let pinned_kinds: HashMap<_, _> = kinds::table
        .filter(kinds::iri.eq_any(properties.iter().map(|p| p.iri.as_str())))
        .load::<(String, String)>(conn)
        .await
        .map_err(db::internal)?
        .into_iter()
        .collect();
    let mut new_kinds = Vec::new();
    for p in properties {
        let kind = match p.kind {
            PropertyKind::Boolean => "boolean",
            PropertyKind::String => "string",
        };
        match pinned_kinds.get(p.iri.as_str()) {
            Some(existing) if existing != kind => {
                return Err(conflict(format!(
                    "Person property {} is pinned as {existing}, not {kind}",
                    p.iri
                )));
            }
            None => new_kinds.push((kinds::iri.eq(&p.iri), kinds::kind.eq(kind))),
            _ => {}
        }
    }

    let legacy: Vec<_> = properties
        .iter()
        .filter_map(|p| p.term.as_deref().map(|term| (term, p.iri.as_str())))
        .collect();
    let mut new_terms = Vec::new();
    if !legacy.is_empty() {
        let pinned_terms: HashMap<_, _> = terms::table
            .filter(terms::term.eq_any(legacy.iter().map(|(term, _)| *term)))
            .load::<(String, String)>(conn)
            .await
            .map_err(db::internal)?
            .into_iter()
            .collect();
        for (term, iri) in legacy {
            match pinned_terms.get(term) {
                Some(existing) if existing != iri => {
                    return Err(conflict(format!(
                        "legacy Person term {term} is pinned to {existing}"
                    )));
                }
                None => new_terms.push((terms::term.eq(term), terms::iri.eq(iri))),
                _ => {}
            }
        }
    }

    if !new_kinds.is_empty() {
        diesel::insert_into(kinds::table)
            .values(&new_kinds)
            .execute(conn)
            .await
            .map_err(db::internal)?;
    }
    if !new_terms.is_empty() {
        diesel::insert_into(terms::table)
            .values(&new_terms)
            .execute(conn)
            .await
            .map_err(db::internal)?;
    }
    Ok(())
}

async fn changed(conn: &mut AsyncPgConnection, id: &str) -> Result<(), ServerFnError> {
    outbox::emit_event(conn, "extensions.changed", id, 1, json!({})).await
}

pub(crate) async fn set_enabled(
    conn: &mut AsyncPgConnection,
    id: &str,
    expected_digest: &str,
    enabled: bool,
) -> Result<(), ServerFnError> {
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        lock_writer(conn).await?;
        let row = packages::table
            .find(id)
            .select(Installed::as_select())
            .first::<Installed>(conn)
            .await
            .optional()?
            .ok_or_else(|| missing(id))?;
        if row.digest != expected_digest {
            return Err(conflict("installed extension digest changed").into());
        }
        if row.enabled != enabled {
            if enabled {
                pin_schema(conn, &decode(row.manifest)?).await?;
            }
            let generation = next_generation(conn).await?;
            diesel::update(packages::table.find(id))
                .set((
                    packages::enabled.eq(enabled),
                    packages::generation.eq(generation),
                ))
                .execute(conn)
                .await?;
            changed(conn, id).await?;
        }
        Ok(())
    })
    .await
    .map_err(|e| e.0)
}

fn approved<'a>(
    manifest: &'a Manifest,
    existing: Option<(&Installed, &Manifest)>,
    action: &Action<'_>,
) -> Result<Vec<&'a str>, ServerFnError> {
    let requested = &manifest.capabilities;
    match action {
        Action::Install { approve } if !approve.is_empty() => {
            for group in *approve {
                if !requested.contains(group) {
                    return Err(auth::error(
                        400,
                        format!("capability not requested by the package: {group}"),
                    ));
                }
            }
            if manifest.admin_page.is_some()
                && !approve.iter().any(|group| group.as_str() == ADMIN_PAGE)
            {
                return Err(conflict("admin-page code can act as the signed-in administrator; explicitly approve admin-page for this digest"));
            }
            Ok(requested
                .iter()
                .filter(|group| approve.contains(group))
                .map(String::as_str)
                .collect())
        }
        Action::Install { .. } => {
            if manifest.grants(crate::extensions::AVATAR_DECORATIONS) {
                return Err(conflict(
                    "avatar decorations require --approve avatar-decorations",
                ));
            }
            if manifest.admin_page.is_some() {
                return Err(conflict("admin-page code can act as the signed-in administrator; explicitly approve admin-page for this digest"));
            }
            Ok(requested.iter().map(String::as_str).collect())
        }
        Action::Provision { .. } => Ok(requested
            .iter()
            .filter(|group| {
                group.as_str() != ADMIN_PAGE
                    && existing.is_none_or(|(row, _)| row.approved.contains(group))
            })
            .map(String::as_str)
            .collect()),
        Action::Update { approve_new, .. } => {
            let (row, previous) = existing.ok_or_else(|| missing(&manifest.id))?;
            if !approve_new
                && manifest.avatar_decorations.as_ref().is_some_and(|next| {
                    next.peers.iter().any(|peer| {
                        !previous
                            .avatar_decorations
                            .as_ref()
                            .is_some_and(|old| old.peers.contains(peer))
                    })
                })
            {
                return Err(conflict(
                    "new avatar decoration peer origins require --approve-new-capabilities",
                ));
            }
            let mut active = Vec::new();
            for group in requested {
                if group.as_str() == ADMIN_PAGE {
                    if !approve_new {
                        return Err(conflict("updated admin-page code can act as the signed-in administrator; review this digest before using --approve-new-capabilities"));
                    }
                    active.push(group.as_str());
                } else if row.approved.contains(group) {
                    active.push(group.as_str());
                } else if !previous.grants(group) {
                    if !approve_new {
                        return Err(conflict(format!(
                            "new capability {group} requires --approve-new-capabilities"
                        )));
                    }
                    active.push(group.as_str());
                }
            }
            Ok(active)
        }
    }
}

async fn install(
    conn: &mut AsyncPgConnection,
    bundle: &Bundle,
    action: Action<'_>,
    app: &url::Url,
) -> Result<(), ServerFnError> {
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        lock_writer(conn).await?;
        let manifest = &bundle.manifest;
        let id = &manifest.id;
        let row = packages::table.find(id).select(Installed::as_select())
            .first::<Installed>(conn).await.optional()?;
        let automatic = match (&action, &row) {
            (Action::Provision { predecessor }, row) => {
                if !provision_candidate(row.as_ref().map(|row| row.digest.as_str()), *predecessor) {
                    return Ok(());
                }
                true
            }
            (Action::Install { .. }, Some(_)) => return Err(conflict("extension already installed; use extensions update").into()),
            (Action::Update { .. }, None) => return Err(missing(id).into()),
            (Action::Update { .. }, Some(row)) if row.digest == bundle.digest => return Ok(()),
            _ => false,
        };

        // An exact predecessor can also be the result of a deliberate rollback.
        if let Some(row) = row.as_ref().filter(|_| automatic) {
            let other_version = diesel::dsl::exists(pins::table.filter(pins::id.eq(id)).filter(pins::digest.ne(&row.digest)));
            if diesel::select(other_version).get_result::<bool>(conn).await? {
                return Ok(());
            }
        }

        if let Some(attachment) = manifest.attachment() {
            if !attachment.editor().is_some_and(|editor| separate_site(app, &editor)) {
                if automatic {
                    tracing::warn!(extension = id.as_str(), "built-in attachment editor must be on a separate HTTPS site; not provisioning");
                    return Ok(());
                }
                return Err(auth::error(400, "attachment editor must be on a separate HTTPS site").into());
            }
        }

        let pinned = pins::table.find((id, &manifest.version)).select(pins::digest)
            .first::<String>(conn).await.optional()?;
        if pinned.as_ref().is_some_and(|digest| digest != &bundle.digest) {
            if automatic {
                tracing::warn!(extension = id.as_str(), version = manifest.version.as_str(), "built-in extension version pinned to another digest; not provisioning");
                return Ok(());
            }
            return Err(conflict(format!("{} {} is already pinned to another digest", id, manifest.version)).into());
        }

        let previous = row.as_ref().map(|row| Manifest::deserialize(&row.manifest).map_err(db::internal)).transpose()?;
        if automatic && previous.as_ref().is_some_and(|old| {
            manifest.capabilities.iter().any(|group| !old.grants(group))
                || manifest.attachment().is_some_and(|new| old.attachment().is_none_or(|old| old.url != new.url))
        }) {
            tracing::warn!(extension = id.as_str(), "built-in extension update requires new approvals; not provisioning");
            return Ok(());
        }
        if let (Action::Update { approve_editor_destination: false, .. }, Some(attachment)) =
            (&action, manifest.attachment())
        {
            if previous.as_ref().and_then(Manifest::attachment).is_none_or(|old| old.url != attachment.url) {
                return Err(conflict(format!(
                    "editor destination {} requires --approve-editor-destination",
                    attachment.url
                )).into());
            }
        }
        let approved = approved(manifest, row.as_ref().zip(previous.as_ref()), &action)?;
        let enabled = row.as_ref().map_or_else(
            || !manifest.grants(crate::extensions::AVATAR_DECORATIONS),
            |row| row.enabled,
        );
        pin_schema(conn, manifest).await?;

        for artifact in &bundle.artifacts {
            diesel::insert_into(wasm::table)
                .values((wasm::digest.eq(&artifact.digest), wasm::bytes.eq(artifact.bytes.as_ref())))
                .on_conflict(wasm::digest).do_nothing().execute(conn).await?;
        }
        if pinned.is_none() {
            diesel::insert_into(pins::table)
                .values((pins::id.eq(id), pins::version.eq(&manifest.version), pins::digest.eq(&bundle.digest)))
                .execute(conn).await?;
        }
        let generation = if enabled { next_generation(conn).await? } else { row.as_ref().map_or(0, |row| row.generation) };
        let mut encoded = serde_json::to_value(manifest).map_err(db::internal)?;
        // Keep the registry manifest readable during a rolling replacement.
        if let Some(web) = encoded["webapp"].as_object_mut() {
            web.remove("widgets");
            web.remove("local_note_text");
        }
        let widgets = serde_json::to_value(&bundle.widgets).map_err(db::internal)?;
        let text_digest = manifest.webapp.as_ref().is_some_and(|web| web.local_note_text)
            .then_some(bundle.digest.as_str());
        let fields = (
            packages::digest.eq(&bundle.digest), packages::manifest.eq(&encoded),
            packages::approved.eq(&approved), packages::enabled.eq(enabled), packages::generation.eq(generation),
            packages::server_wasm.eq(bundle.server_digest()), packages::web_wasm.eq(bundle.web_digest()),
            packages::deck_widgets.eq(widgets),
            packages::local_note_text_digest.eq(text_digest),
        );
        if row.is_some() {
            diesel::update(packages::table.find(id)).set(fields).execute(conn).await?;
        } else {
            diesel::insert_into(packages::table).values((packages::id.eq(id), fields)).execute(conn).await?;
        }
        diesel::delete(admin_assets::table.filter(admin_assets::package_id.eq(id))).execute(conn).await?;
        for asset in &bundle.admin_assets {
            diesel::insert_into(admin_assets::table).values((
                admin_assets::package_id.eq(id),
                admin_assets::path.eq(&asset.path),
                admin_assets::digest.eq(&asset.digest),
                admin_assets::bytes.eq(asset.bytes.as_ref()),
            )).execute(conn).await?;
        }
        changed(conn, id).await?;
        Ok(())
    }).await.map_err(|e| e.0)
}

async fn uninstall(
    conn: &mut AsyncPgConnection,
    id: &str,
    digest: &str,
) -> Result<(), ServerFnError> {
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        lock_writer(conn).await?;
        if diesel::delete(packages::table.find(id).filter(packages::digest.eq(digest)))
            .execute(conn)
            .await?
            == 0
        {
            return Err(conflict("extension absent or installed digest changed").into());
        }
        next_generation(conn).await?;
        changed(conn, id).await?;
        Ok(())
    })
    .await
    .map_err(|e| e.0)
}

type Loader = fn() -> anyhow::Result<Bundle>;

async fn provision_builtin(
    conn: &mut AsyncPgConnection,
    app: &url::Url,
    id: &str,
    load: Loader,
    predecessor: Option<&'static str>,
) -> anyhow::Result<()> {
    let digest = packages::table
        .find(id)
        .select(packages::digest)
        .first::<String>(conn)
        .await
        .optional()
        .map_err(db::internal)?;
    if !provision_candidate(digest.as_deref(), predecessor) {
        return Ok(());
    }

    let bundle = tokio::task::spawn_blocking(load)
        .await?
        .with_context(|| format!("validate built-in extension {id}"))?;
    anyhow::ensure!(
        bundle.manifest.id == id,
        "unexpected built-in extension ID: {}",
        bundle.manifest.id
    );
    install(conn, &bundle, Action::Provision { predecessor }, app).await?;
    Ok(())
}

async fn provision_deck_pack(conn: &mut AsyncPgConnection, app: &url::Url) -> anyhow::Result<()> {
    provision_builtin(
        conn,
        app,
        BUILTIN_DECK_PACK,
        Bundle::builtin_deck_pack,
        Some(BUILTIN_DECK_PACK_V1_DIGEST),
    )
    .await
}

pub(crate) async fn provision() -> anyhow::Result<()> {
    let mut conn = db::connection().await?;
    let app = url::Url::parse(&crate::server::config().public_url)?;
    provision_builtin(
        &mut conn,
        &app,
        BUILTIN_ISCAT,
        Bundle::builtin,
        Some(BUILTIN_ISCAT_V1_DIGEST),
    )
    .await?;
    provision_deck_pack(&mut conn, &app).await?;
    provision_builtin(
        &mut conn,
        &app,
        SERVER_STATUS_PACK,
        Bundle::builtin_server_status,
        None,
    )
    .await
}

pub(crate) async fn run_cli(command: &ExtensionCommand) -> anyhow::Result<()> {
    let mut conn = db::connection().await?;
    match command {
        ExtensionCommand::Install { directory, .. }
        | ExtensionCommand::Update { directory, .. } => {
            let directory = directory.clone();
            let bundle =
                tokio::task::spawn_blocking(move || Bundle::from_dir(&directory)).await??;
            let action = match command {
                ExtensionCommand::Install { approve, .. } => Action::Install { approve },
                ExtensionCommand::Update {
                    approve_new_capabilities,
                    approve_editor_destination,
                    ..
                } => Action::Update {
                    approve_new: *approve_new_capabilities,
                    approve_editor_destination: *approve_editor_destination,
                },
                _ => unreachable!(),
            };
            let app = url::Url::parse(&crate::server::config().public_url)?;
            install(&mut conn, &bundle, action, &app).await?;
            println!(
                "{} {} {}",
                bundle.manifest.id, bundle.manifest.version, bundle.digest
            );
        }
        ExtensionCommand::Enable { id, digest } | ExtensionCommand::Disable { id, digest } => {
            let enabled = matches!(command, ExtensionCommand::Enable { .. });
            set_enabled(&mut conn, id, digest, enabled).await?;
        }
        ExtensionCommand::Uninstall { id, digest } => uninstall(&mut conn, id, digest).await?,
        ExtensionCommand::List => {
            for p in super::list_installed(&mut conn).await? {
                println!(
                    "{} {} {} {}\t{}",
                    p.id,
                    p.version,
                    p.digest,
                    if p.enabled { "enabled" } else { "disabled" },
                    p.capabilities.join(",")
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
