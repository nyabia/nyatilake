use super::Stored;
use crate::server::{
    emojis::admin,
    schema::{
        federation_actors, federation_objects, known_remote_emoji_licenses,
        known_remote_emoji_sources, misskey_emoji_assets,
    },
    sql::{coalesce_text, lower},
};
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use futures_util::TryStreamExt;

pub(super) async fn legacy_original(
    conn: &mut AsyncPgConnection,
    host: &str,
    row: &Stored,
) -> QueryResult<Option<String>> {
    if row.source_rank != 0 {
        return Ok(None);
    }
    use misskey_emoji_assets as e;
    e::table
        .find(&row.source_id)
        .filter(lower(coalesce_text(e::host, "")).eq(host))
        .filter(e::name.eq(&row.name))
        .select(e::original_url)
        .first(conn)
        .await
        .optional()
}

pub(super) async fn cached_license(
    conn: &mut AsyncPgConnection,
    key: &str,
    icon: &str,
) -> QueryResult<Option<String>> {
    use known_remote_emoji_licenses as l;
    l::table
        .find((key, icon))
        .select(l::license)
        .first(conn)
        .await
        .optional()
}

pub(super) async fn retain_license(
    conn: &mut AsyncPgConnection,
    key: &str,
    icon: &str,
    license: String,
) -> QueryResult<String> {
    use known_remote_emoji_licenses as l;
    let inserted = diesel::insert_into(l::table)
        .values((
            l::page_key.eq(key),
            l::icon_url.eq(icon),
            l::license.eq(&license),
        ))
        .on_conflict_do_nothing()
        .execute(conn)
        .await?;
    if inserted == 1 {
        Ok(license)
    } else {
        l::table
            .find((key, icon))
            .select(l::license)
            .first(conn)
            .await
    }
}

pub(super) async fn observed_license(
    conn: &mut AsyncPgConnection,
    host: &str,
    key: &str,
    original: &str,
    row: &Stored,
) -> QueryResult<Option<String>> {
    if original.len() > 2048 {
        return Ok(None);
    }
    let cached = cached_license(conn, key, original).await?;
    let license = ap_observation(conn, host, original, row).await?;
    let Some(license) = license else {
        return Ok(cached);
    };
    if cached.as_deref() != Some(license.as_str()) {
        use known_remote_emoji_licenses as l;
        diesel::insert_into(l::table)
            .values((
                l::page_key.eq(key),
                l::icon_url.eq(original),
                l::license.eq(&license),
            ))
            .on_conflict((l::page_key, l::icon_url))
            .do_update()
            .set(l::license.eq(&license))
            .execute(conn)
            .await?;
    }
    Ok(Some(license))
}

async fn ap_observation(
    conn: &mut AsyncPgConnection,
    host: &str,
    original: &str,
    row: &Stored,
) -> QueryResult<Option<String>> {
    let document: Option<serde_json::Value> = match row.source_rank {
        2 => federation_objects::table
            .find(&row.source_id)
            .select(federation_objects::raw_json)
            .first(conn)
            .await
            .optional()?,
        3 => federation_actors::table
            .filter(federation_actors::actor_uri.eq(&row.source_id))
            .select(federation_actors::raw_json)
            .first(conn)
            .await
            .optional()?,
        _ => return alternate_ap_license(conn, host, &row.name, original).await,
    };
    Ok(document
        .as_ref()
        .and_then(|doc| ap_license(doc, &row.name, original)))
}

async fn alternate_ap_license(
    conn: &mut AsyncPgConnection,
    host: &str,
    name: &str,
    original: &str,
) -> QueryResult<Option<String>> {
    use federation_actors as a;
    use federation_objects as o;
    use known_remote_emoji_sources as s;

    // Use the source primary-key prefix before reading matching AP documents.
    let documents = s::table
        .filter(s::host.eq(host).and(s::name.eq(name)))
        .filter(s::icon_url.eq(original).and(s::source_rank.ge(2)))
        .left_join(o::table.on(s::source_rank.eq(2).and(o::object_uri.eq(s::source_id))))
        .left_join(a::table.on(s::source_rank.eq(3).and(a::actor_uri.eq(s::source_id))))
        .order((s::source_rank.asc(), s::source_id.desc()))
        .select((o::raw_json.nullable(), a::raw_json.nullable()))
        .load_stream::<(Option<serde_json::Value>, Option<serde_json::Value>)>(conn)
        .await?;
    futures_util::pin_mut!(documents);
    while let Some((note, actor)) = documents.try_next().await? {
        if let Some(license) = note
            .or(actor)
            .as_ref()
            .and_then(|doc| ap_license(doc, name, original))
        {
            return Ok(Some(license));
        }
    }
    Ok(None)
}

pub(super) fn ap_license(
    document: &serde_json::Value,
    name: &str,
    original: &str,
) -> Option<String> {
    let tags = document.get("tag")?;
    let tags = tags
        .as_array()
        .map_or_else(|| std::slice::from_ref(tags), Vec::as_slice);
    let tag = tags.iter().take(256).find(|tag| {
        tag.get("type").and_then(serde_json::Value::as_str) == Some("Emoji")
            && tag
                .get("name")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|candidate| candidate.trim_matches(':') == name)
            && tag
                .pointer("/icon/type")
                .and_then(serde_json::Value::as_str)
                == Some("Image")
            && tag
                .pointer("/icon/url")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|url| url.starts_with("https://") || url.starts_with("http://"))
    })?;
    if tag.pointer("/icon/url").and_then(serde_json::Value::as_str) != Some(original) {
        return None;
    }
    let value = tag
        .pointer("/_misskey_license/freeText")
        .and_then(serde_json::Value::as_str);
    admin::clean_license(value).ok().flatten()
}
