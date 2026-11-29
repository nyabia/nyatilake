use super::origin;
use crate::server::schema::{accounts, federation_local_keys, federation_objects, notes};
use diesel::{
    prelude::*,
    dsl::{case_when, jsonb_typeof},
    sql_types::Text,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use std::collections::HashMap;
use url::Url;

#[derive(QueryableByName)]
pub(super) struct Id {
    #[diesel(sql_type=Text)]
    pub id: String,
}

pub(super) struct ActorId {
    pub uri: String,
    pub key: String,
}

pub(super) fn local_actor_uri(id: &str, legacy: Option<&str>) -> String {
    match legacy {
        Some(old) => format!("{}/users/{old}", origin()),
        None => format!("{}/ap/actors/{id}", origin()),
    }
}

pub(super) async fn actor(conn: &mut AsyncPgConnection, id: &str) -> QueryResult<ActorId> {
    let imported = federation_local_keys::table
        .filter(federation_local_keys::account_id.eq(id))
        .filter(federation_local_keys::misskey_id.is_not_null())
        .select((
            federation_local_keys::misskey_id.assume_not_null(),
            federation_local_keys::misskey_key_suffix.assume_not_null(),
        ))
        .first::<(String, String)>(conn)
        .await
        .optional()?;
    let (uri, suffix) = match imported {
        Some((misskey_id, misskey_key_suffix)) => (
            local_actor_uri(id, Some(&misskey_id)),
            misskey_key_suffix,
        ),
        None => (
            local_actor_uri(id, None),
            "#main-key".to_owned(),
        ),
    };
    Ok(ActorId {
        key: format!("{uri}{suffix}"),
        uri,
    })
}

pub(super) fn note_uri(id: &str, misskey_id: Option<&str>) -> String {
    match misskey_id {
        Some(old) => format!("{}/notes/{old}", origin()),
        None => format!("{}/ap/notes/{id}", origin()),
    }
}

pub(super) fn create_uri(id: &str, misskey_id: Option<&str>) -> String {
    match misskey_id {
        Some(old) => format!("{}/notes/{old}/activity", origin()),
        None => format!("{}/ap/activities/create/{id}", origin()),
    }
}

pub(super) fn activity_uri(id: &str, misskey_id: Option<&str>, pure_renote: bool) -> String {
    if pure_renote && misskey_id.is_none() {
        format!("{}/ap/activities/announce/{id}", origin())
    } else {
        create_uri(id, misskey_id)
    }
}

fn source_url(host: &str, object_uri: &str, web_url: Option<&str>) -> Option<String> {
    let object = Url::parse(object_uri).ok()?;
    if !nyatilake_mfm::is_safe_url(object_uri) || !object.authority().eq_ignore_ascii_case(host) {
        return None;
    }
    let web = web_url
        .filter(|candidate| nyatilake_mfm::is_safe_url(candidate))
        .and_then(|candidate| Url::parse(candidate).ok())
        .filter(|candidate| candidate.origin() == object.origin());
    Some(web.unwrap_or(object).into())
}

pub(in crate::server) async fn source_urls(
    conn: &mut AsyncPgConnection,
    ids: &[&str],
) -> QueryResult<HashMap<String, String>> {
    #[derive(Queryable)]
    struct Source {
        note_id: String,
        host: String,
        object_uri: String,
        web_url: Option<String>,
    }
    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let raw = federation_objects::raw_json;
    let web_url = case_when(
        jsonb_typeof(raw.retrieve_as_object("url")).eq("string"),
        raw.retrieve_as_text("url"),
    )
    .otherwise(raw.retrieve_by_path_as_text(&["url", "href"][..]))
    .nullable();
    let rows = federation_objects::table
        .inner_join(accounts::table.on(accounts::id.eq(federation_objects::actor_id)))
        .filter(federation_objects::note_id.eq_any(ids))
        .filter(accounts::host.is_not_null())
        .select((
            federation_objects::note_id,
            accounts::host.assume_not_null(),
            federation_objects::object_uri,
            web_url,
        ))
        .load::<Source>(conn)
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            source_url(&row.host, &row.object_uri, row.web_url.as_deref())
                .map(|url| (row.note_id, url))
        })
        .collect())
}

pub(super) async fn object_uri(conn: &mut AsyncPgConnection, id: &str) -> QueryResult<String> {
    let (object_uri, misskey_id) = notes::table
        .left_join(federation_objects::table.on(federation_objects::note_id.eq(notes::id)))
        .filter(notes::id.eq(id))
        .select((federation_objects::object_uri.nullable(), notes::misskey_id))
        .first::<(Option<String>, Option<String>)>(conn)
        .await?;
    Ok(object_uri.unwrap_or_else(|| note_uri(id, misskey_id.as_deref())))
}

pub(super) fn path_id<'a>(uri: &'a str, origin: &str, path: &str) -> Option<&'a str> {
    uri.strip_prefix(origin)?.strip_prefix(path).filter(|s| {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    })
}

pub(super) async fn resolve_note(
    conn: &mut AsyncPgConnection,
    uri: &str,
) -> QueryResult<Option<String>> {
    let origin = origin();
    let row = if let Some(id) = path_id(uri, &origin, "/ap/notes/") {
        notes::table
            .inner_join(accounts::table)
            .filter(notes::id.eq(id))
            .filter(notes::misskey_id.is_null())
            .filter(accounts::host.is_null())
            .select(notes::id)
            .first::<String>(conn)
            .await
            .optional()?
    } else if let Some(id) = path_id(uri, &origin, "/notes/") {
        notes::table
            .inner_join(accounts::table)
            .filter(notes::misskey_id.eq(Some(id)))
            .filter(accounts::host.is_null())
            .select(notes::id)
            .first::<String>(conn)
            .await
            .optional()?
    } else {
        federation_objects::table
            .filter(federation_objects::object_uri.eq(uri))
            .select(federation_objects::note_id)
            .first::<String>(conn)
            .await
            .optional()?
    };
    Ok(row)
}

pub(super) async fn imported_user(
    conn: &mut AsyncPgConnection,
    id: &str,
) -> QueryResult<Option<(String, String)>> {
    let row = accounts::table
        .inner_join(
            federation_local_keys::table
                .on(federation_local_keys::account_id.eq(accounts::id)),
        )
        .filter(federation_local_keys::misskey_id.eq(Some(id)))
        .filter(accounts::host.is_null())
        .filter(accounts::is_suspended.eq(false))
        .select((accounts::id, accounts::username))
        .first::<(String, String)>(conn)
        .await
        .optional()?;
    Ok(row)
}

#[cfg(test)]
mod source_link_tests {
    use super::source_url;

    #[test]
    fn source_link_uses_the_remote_objects_origin() {
        let host = "social.example";
        let object = "https://social.example/users/u/statuses/1";
        let web = "https://social.example/@u/1";
        assert_eq!(source_url(host, object, Some(web)).as_deref(), Some(web));
        for candidate in [
            None,
            Some("https://elsewhere.example/1"),
            Some("https://u@social.example/1"),
        ] {
            assert_eq!(source_url(host, object, candidate).as_deref(), Some(object));
        }
        assert!(source_url("other.example", object, None).is_none());
        assert!(source_url(host, "javascript:alert(1)", None).is_none());
    }
}
