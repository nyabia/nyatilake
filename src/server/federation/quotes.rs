use super::{db, identity, origin};
use crate::server::{schema::{accounts, notes}, sql::federation_has_rule};
use diesel::{
    dsl::not,
    prelude::*,
    sql_types::{Bool, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::server::axum::{
    extract::Path,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};
use url::Url;

#[derive(QueryableByName)]
pub(crate) struct Target {
    #[diesel(sql_type = Text)]
    pub(crate) author: String,
    #[diesel(sql_type = Bool)]
    local: bool,
    #[diesel(sql_type = Bool)]
    allow_quotes: bool,
    #[diesel(sql_type = Text)]
    pub(crate) link: String,
}

impl Target {
    pub(crate) fn permits(&self, author: &str) -> bool {
        self.author == author || (self.local && self.allow_quotes)
    }
}

pub(crate) async fn target(
    conn: &mut AsyncPgConnection,
    id: &str,
    author: &str,
) -> QueryResult<Option<Target>> {
    #[expect(clippy::disallowed_methods, reason = "Diesel emits FOR SHARE without OF; only the note may be locked, not its author or nullable object join")]
    let target = diesel::sql_query("SELECT n.author_id AS author, a.host IS NULL AS local, n.allow_quotes,
        COALESCE(o.object_uri, $3 || '/notes/' || COALESCE(n.misskey_id,$4)) AS link
        FROM notes n JOIN accounts a ON a.id=n.author_id LEFT JOIN federation_objects o ON o.note_id=n.id
        WHERE n.id=$1 AND (a.host IS NULL OR o.object_uri IS NOT NULL) AND n.deleted_at IS NULL
        AND n.visibility='public' AND NOT n.pure_renote AND NOT a.is_suspended
        AND NOT federation_has_rule(a.host,'blocked') AND NOT EXISTS (SELECT FROM blocks b WHERE
            (b.blocker_id=$2 AND b.blocked_id=a.id) OR (b.blocker_id=a.id AND b.blocked_id=$2))
        FOR SHARE OF n")
        .bind::<Text,_>(id).bind::<Text,_>(author).bind::<Text,_>(origin()).bind::<Text,_>(crate::models::note_path_id(id))
        .get_result(conn).await.optional()?;
    Ok(target)
}

pub(crate) fn append_link(text: &mut String, uri: &str) {
    if !text.split_whitespace().any(|word| word == uri) {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(uri);
    }
}

fn reference<'a>(note: &'a Value, fixture_origins: &[String]) -> Option<&'a str> {
    let value = ["quote", "quoteUri", "quoteUrl", "_misskey_quote"]
        .into_iter()
        .find_map(|key| note.get(key))?;
    let uri = value.as_str()?;
    if uri.len() > 2048 {
        return None;
    }
    let url = Url::parse(uri).ok()?;
    let transport =
        url.scheme() == "https" || fixture_origins.contains(&url.origin().ascii_serialization());
    (transport && nyatilake_mfm::is_safe_url(uri)).then_some(uri)
}

pub(super) async fn incoming(
    conn: &mut AsyncPgConnection,
    note: &Value,
    author: &str,
    text: &mut String,
) -> QueryResult<Option<String>> {
    let Some(uri) = reference(note, &crate::server::config().federation_test_origins) else {
        return Ok(None);
    };
    if let Some(id) = identity::resolve_note(conn, uri).await? {
        if let Some(target) = target(conn, &id, author).await? {
            if target.permits(author) {
                return Ok(Some(id));
            }
            append_link(text, &target.link);
        }
    } else if Url::parse(uri)
        .ok()
        .zip(Url::parse(&origin()).ok())
        .is_some_and(|(url, local)| url.origin() != local.origin())
    {
        append_link(text, uri);
    }
    Ok(None)
}

fn proof_uri(id: &str) -> String {
    format!("{}/ap/quote-authorizations/{id}", origin())
}

pub(super) async fn decorate(
    conn: &mut AsyncPgConnection,
    id: &str,
    author: &str,
    target_id: Option<&str>,
    object: &mut Value,
) -> QueryResult<()> {
    let Some(target_id) = target_id else {
        return Ok(());
    };
    let Some(target) = target(conn, target_id, author).await? else {
        return Ok(());
    };
    if !target.permits(author) {
        let mut text = object["source"]["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        append_link(&mut text, &target.link);
        let document = (object["source"]["mediaType"] == super::note_content::MFM_MEDIA_TYPE)
            .then(|| nyatilake_mfm::parse(&text));
        super::note_content::set(object, &text, document.as_ref());
        return Ok(());
    }

    let uri = identity::object_uri(conn, target_id).await?;
    object["@context"] = json!(["https://www.w3.org/ns/activitystreams", {
        "misskey":"https://misskey-hub.net/ns#", "_misskey_content":"misskey:_misskey_content",
        "_misskey_quote":"misskey:_misskey_quote", "quoteUrl":"as:quoteUrl",
        "quote":{"@id":"https://w3id.org/fep/044f#quote","@type":"@id"},
        "quoteAuthorization":{"@id":"https://w3id.org/fep/044f#quoteAuthorization","@type":"@id"}
    }]);
    let link = super::outgoing::html_text(&target.link);
    let html = object["content"].as_str().unwrap_or_default();
    object["content"] = json!(format!(
        r#"{html}<p class="quote-inline">RE: <a href="{link}">{link}</a></p>"#
    ));
    object["quote"] = json!(uri);
    object["_misskey_quote"] = json!(uri);
    object["quoteUrl"] = json!(uri);
    if target.local {
        object["quoteAuthorization"] = json!(proof_uri(id));
    }
    Ok(())
}

async fn read_authorization(conn: &mut AsyncPgConnection, id: &str) -> QueryResult<Option<Value>> {
    let quote = notes::table
        .inner_join(accounts::table)
        .filter(notes::id.eq(id))
        .filter(notes::renote_of.is_not_null())
        .filter(not(notes::pure_renote))
        .filter(notes::deleted_at.is_null())
        .filter(notes::visibility.eq_any(["public", "home"]))
        .filter(not(accounts::is_suspended))
        .filter(not(federation_has_rule(accounts::host, "blocked")))
        .select((notes::author_id, notes::renote_of.assume_not_null()))
        .get_result::<(String, String)>(conn)
        .await
        .optional()?;
    let Some((author, original_id)) = quote else { return Ok(None) };
    let Some(grant) = target(conn, &original_id, &author)
        .await?
        .filter(|original| original.local && original.permits(&author))
    else {
        return Ok(None);
    };
    let actor = identity::actor(conn, &grant.author).await?;
    let object = identity::object_uri(conn, id).await?;
    let original = identity::object_uri(conn, &original_id).await?;
    Ok(Some(json!({
        "@context": ["https://www.w3.org/ns/activitystreams", {
            "gts": "https://gotosocial.org/ns#",
            "QuoteAuthorization": "https://w3id.org/fep/044f#QuoteAuthorization",
            "interactingObject": {"@id": "gts:interactingObject", "@type": "@id"},
            "interactionTarget": {"@id": "gts:interactionTarget", "@type": "@id"}
        }],
        "id": proof_uri(id),
        "type": "QuoteAuthorization",
        "attributedTo": actor.uri,
        "interactingObject": object,
        "interactionTarget": original
    })))
}

pub async fn authorization(Path(id): Path<String>) -> Response {
    let Ok(mut conn) = db::connection().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match read_authorization(&mut conn, &id).await {
        Ok(Some(value)) => super::public::response(value),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tombstone_precedes_legacy_quote_and_untrusted_fields_do_not_grant_consent() {
        let public = "https://example.invalid/notes/1";
        assert!(reference(
            &json!({"quote":{"type":"Tombstone"}, "_misskey_quote":public}),
            &[]
        )
        .is_none());
        assert!(reference(
            &json!({"quoteUrl":"https://user@example.invalid/notes/1"}),
            &[]
        )
        .is_none());
        assert_eq!(
            reference(&json!({"_misskey_quote":public}), &[]),
            Some(public)
        );
        let remote = Target {
            author: "original".into(),
            local: false,
            allow_quotes: true,
            link: public.into(),
        };
        assert!(!remote.permits("quoter"));
        assert!(remote.permits("original"));
    }
}
