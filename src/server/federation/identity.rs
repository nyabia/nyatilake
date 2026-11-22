use super::origin;
use diesel::{
    prelude::*,
    sql_types::{Array, Nullable, Text},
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

pub(super) async fn actor(conn: &mut AsyncPgConnection, id: &str) -> QueryResult<ActorId> {
    #[derive(QueryableByName)]
    struct Imported {
        #[diesel(sql_type=Text)]
        misskey_id: String,
        #[diesel(sql_type=Text)]
        misskey_key_suffix: String,
    }
    let imported = diesel::sql_query("SELECT misskey_id, misskey_key_suffix FROM federation_local_keys WHERE account_id=$1 AND misskey_id IS NOT NULL")
        .bind::<Text,_>(id).get_result::<Imported>(conn).await.optional()?;
    let (uri, suffix) = match imported {
        Some(key) => (
            format!("{}/users/{}", origin(), key.misskey_id),
            key.misskey_key_suffix,
        ),
        None => (
            format!("{}/ap/actors/{id}", origin()),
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
    #[derive(QueryableByName)]
    struct Source {
        #[diesel(sql_type=Text)]
        note_id: String,
        #[diesel(sql_type=Text)]
        host: String,
        #[diesel(sql_type=Text)]
        object_uri: String,
        #[diesel(sql_type=Nullable<Text>)]
        web_url: Option<String>,
    }
    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let rows = diesel::sql_query(
        "SELECT f.note_id, a.host, f.object_uri,
            CASE WHEN jsonb_typeof(f.raw_json->'url')='string' THEN f.raw_json->>'url'
                 ELSE f.raw_json #>> '{url,href}' END AS web_url
         FROM federation_objects f JOIN accounts a ON a.id=f.actor_id
         WHERE f.note_id=ANY($1) AND a.host IS NOT NULL",
    )
    .bind::<Array<Text>, _>(ids)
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
    #[derive(QueryableByName)]
    struct Object {
        #[diesel(sql_type=Nullable<Text>)]
        object_uri: Option<String>,
        #[diesel(sql_type=Nullable<Text>)]
        misskey_id: Option<String>,
    }
    let row = diesel::sql_query("SELECT o.object_uri, n.misskey_id FROM notes n LEFT JOIN federation_objects o ON o.note_id=n.id WHERE n.id=$1")
        .bind::<Text,_>(id).get_result::<Object>(conn).await?;
    Ok(row
        .object_uri
        .unwrap_or_else(|| note_uri(id, row.misskey_id.as_deref())))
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
        diesel::sql_query("SELECT n.id FROM notes n JOIN accounts a ON a.id=n.author_id WHERE n.id=$1 AND n.misskey_id IS NULL AND a.host IS NULL")
            .bind::<Text,_>(id).get_result::<Id>(conn).await.optional()?
    } else if let Some(id) = path_id(uri, &origin, "/notes/") {
        diesel::sql_query("SELECT n.id FROM notes n JOIN accounts a ON a.id=n.author_id WHERE n.misskey_id=$1 AND a.host IS NULL")
            .bind::<Text,_>(id).get_result::<Id>(conn).await.optional()?
    } else {
        diesel::sql_query("SELECT note_id AS id FROM federation_objects WHERE object_uri=$1")
            .bind::<Text, _>(uri)
            .get_result::<Id>(conn)
            .await
            .optional()?
    };
    Ok(row.map(|r| r.id))
}

pub(super) async fn imported_user(
    conn: &mut AsyncPgConnection,
    id: &str,
) -> QueryResult<Option<(String, String)>> {
    #[derive(QueryableByName)]
    struct User {
        #[diesel(sql_type=Text)]
        id: String,
        #[diesel(sql_type=Text)]
        username: String,
    }
    let row=diesel::sql_query("SELECT a.id, a.username FROM accounts a JOIN federation_local_keys k ON k.account_id=a.id WHERE k.misskey_id=$1 AND a.host IS NULL AND NOT a.is_suspended")
        .bind::<Text,_>(id).get_result::<User>(conn).await.optional()?;
    Ok(row.map(|u| (u.id, u.username)))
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
