use super::{
    catalog::available,
    storage::{archive, native_asset, Archive},
    tag, EMOJI_CONTEXT,
};
use crate::{
    models::emoji::is_emoji_name,
    server::{
        config, db, media,
        schema::{custom_emojis, misskey_public_emojis},
    },
};
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::server::axum::{
    extract::Path,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

fn local_tag(
    name: &str,
    base: &str,
    mime: &str,
    storage_key: Option<&str>,
    license: Option<&str>,
    updated_at: Option<chrono::DateTime<chrono::Utc>>,
) -> anyhow::Result<Value> {
    let mut emoji = tag(name, base, mime);
    if config().uses_public_media() {
        let fallback;
        let key = match storage_key {
            Some(key) => key,
            None => {
                fallback = format!("emojis/{name}.webp");
                &fallback
            }
        };
        emoji["icon"]["url"] = Value::String(media::public_object_url(key)?.into());
    }
    if let Some(license) = license {
        emoji["_misskey_license"] = json!({"freeText":license});
    }
    if let Some(updated) = updated_at {
        emoji["updated"] = json!(updated.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    }
    Ok(emoji)
}

fn archived_tag(name: &str, base: &str, archived: Archive) -> Value {
    let mut emoji = tag(name, base, &archived.mime);
    emoji["icon"]["url"] = json!(archived.icon_url);
    emoji["_misskey_license"] = json!({"freeText":archived.license});
    if let Some(updated) = archived.updated_at {
        emoji["updated"] = json!(updated.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    }
    emoji
}

pub(in crate::server) async fn published_tag(
    conn: &mut AsyncPgConnection,
    name: &str,
) -> anyhow::Result<Option<Value>> {
    let base = config().public_url.trim_end_matches('/');
    if let Some(archived) = archive(conn, name).await? {
        return Ok(Some(archived_tag(name, base, archived)));
    }
    native_asset(conn, name)
        .await?
        .map(|asset| {
            local_tag(
                name,
                base,
                &asset.mime_type,
                asset.storage_key.as_deref(),
                asset.license.as_deref(),
                Some(asset.updated_at),
            )
        })
        .transpose()
}

pub(in crate::server) async fn add_note_tags(
    conn: &mut AsyncPgConnection,
    document: &nyatilake_mfm::Document,
    object: &mut Value,
) -> anyhow::Result<()> {
    let names: Vec<_> = nyatilake_mfm::custom_emoji_names(document)
        .into_iter()
        .filter(|name| is_emoji_name(name))
        .collect();
    if names.is_empty() {
        return Ok(());
    }

    let tags = tags_for_names(conn, &names).await?;
    if tags.is_empty() {
        return Ok(());
    }

    if let Some(current) = object["tag"].as_array_mut() {
        current.extend(tags);
    } else {
        object["tag"] = Value::Array(tags);
    }
    push_context(object, context());
    Ok(())
}

/// Emoji tags for the shortcodes an account shows in its display name and MFM
/// bio, plus the raw bio as `_misskey_summary` so peers keep its MFM source.
/// Misskey puts these on the `Person`, not on notes.
pub(in crate::server) async fn add_profile_tags(
    conn: &mut AsyncPgConnection,
    display_name: &str,
    bio: &str,
    parsed_bio: &nyatilake_mfm::Document,
    object: &mut Value,
) -> anyhow::Result<()> {
    let names = profile_emoji_names(display_name, parsed_bio);
    let tags = tags_for_names(conn, &names).await?;
    if tags.is_empty() && bio.is_empty() {
        return Ok(());
    }

    if !tags.is_empty() {
        if let Some(current) = object["tag"].as_array_mut() {
            current.extend(tags);
        } else {
            object["tag"] = Value::Array(tags);
        }
    }
    if !bio.is_empty() {
        object["_misskey_summary"] = json!(bio);
    }
    let mut profile = context();
    profile["_misskey_summary"] = json!("misskey:_misskey_summary");
    push_context(object, profile);
    Ok(())
}

fn profile_emoji_names<'a>(
    display_name: &'a str,
    bio: &'a nyatilake_mfm::Document,
) -> Vec<&'a str> {
    let mut names = nyatilake_mfm::custom_emoji_names(bio);
    crate::models::emoji::visit_emoji_shortcodes(display_name, |_, name| {
        names.insert(name);
    });
    names
        .into_iter()
        .filter(|name| is_emoji_name(name))
        .collect()
}

fn push_context(object: &mut Value, context: Value) {
    let entry = &mut object["@context"];
    match entry {
        Value::Array(current) => current.push(context),
        Value::Null => *entry = Value::Array(vec![context]),
        _ => *entry = Value::Array(vec![entry.take(), context]),
    }
}

async fn tags_for_names(
    conn: &mut AsyncPgConnection,
    names: &[&str],
) -> anyhow::Result<Vec<Value>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }

    let local = custom_emojis::table
        .filter(available())
        .filter(custom_emojis::name.eq_any(names))
        .order(custom_emojis::name.asc())
        .select((
            custom_emojis::name,
            custom_emojis::mime_type,
            custom_emojis::storage_key,
            custom_emojis::license,
            custom_emojis::local_only,
            custom_emojis::allowed_roles,
            custom_emojis::updated_at,
        ))
        .load::<(
            String,
            String,
            Option<String>,
            Option<String>,
            bool,
            Vec<String>,
            chrono::DateTime<chrono::Utc>,
        )>(conn)
        .await?;
    if local.is_empty() {
        return Ok(Vec::new());
    }

    let archives = misskey_public_emojis::table
        .filter(misskey_public_emojis::name.eq_any(names))
        .select((
            misskey_public_emojis::name,
            misskey_public_emojis::icon_url,
            misskey_public_emojis::mime,
            misskey_public_emojis::license,
            misskey_public_emojis::updated_at,
        ))
        .load::<(
            String,
            String,
            String,
            Option<String>,
            Option<chrono::DateTime<chrono::Utc>>,
        )>(conn)
        .await?;

    let mut archives: std::collections::HashMap<_, _> = archives
        .into_iter()
        .filter(|(_, icon_url, ..)| nyatilake_mfm::is_safe_url(icon_url))
        .map(|(name, icon_url, mime, license, updated_at)| {
            (
                name,
                Archive {
                    icon_url,
                    mime,
                    license,
                    updated_at,
                },
            )
        })
        .collect();

    let base = config().public_url.trim_end_matches('/');
    local
        .into_iter()
        .filter(|(_, _, _, _, local_only, _, _)| !*local_only)
        .map(
            |(name, mime, storage_key, license, _, _, updated)| match archives.remove(&name) {
                Some(archive) if license.is_none() => Ok(archived_tag(&name, base, archive)),
                _ => local_tag(
                    &name,
                    base,
                    &mime,
                    storage_key.as_deref(),
                    license.as_deref(),
                    Some(updated),
                ),
            },
        )
        .collect::<anyhow::Result<Vec<_>>>()
}

pub(in crate::server) fn context() -> Value {
    json!({"misskey":"https://misskey-hub.net/ns#", "toot":EMOJI_CONTEXT, "Emoji":"toot:Emoji",
        "schema":"http://schema.org#", "_misskey_license":"misskey:_misskey_license",
        "freeText":{"@id":"misskey:freeText","@type":"schema:text"}})
}

pub async fn object(Path(name): Path<String>) -> Result<Response, StatusCode> {
    if !is_emoji_name(&name) {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let mut emoji = published_tag(&mut conn, &name)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    emoji["@context"] = json!(["https://www.w3.org/ns/activitystreams", context()]);
    Ok((
        [(header::CONTENT_TYPE, "application/activity+json")],
        Json(emoji),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_names_cover_display_shortcodes_and_bio_mfm_only() {
        assert_eq!(
            profile_emoji_names(
                "냥봇 :cat:",
                &nyatilake_mfm::parse("안녕 :cat: :dog: `:ghost:`")
            ),
            ["cat", "dog"]
        );
        assert!(profile_emoji_names("plain", &nyatilake_mfm::parse("")).is_empty());
        assert!(profile_emoji_names(":", &nyatilake_mfm::parse(":bad-name:")).is_empty());
    }
}
