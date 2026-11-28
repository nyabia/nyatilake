use super::{live, same_origin, FederatedActor, NOTE_HTML_BYTE_LIMIT, NOTE_HTML_WIDTH};
use crate::server::{
    direct,
    federation::{
        inbox, note_content, question, quotes,
        reference::{self, Missing, ReferenceKind},
    },
    posts,
    schema::{federation_objects, note_mentions, notes},
};
use anyhow::{anyhow, ensure, Context};
use diesel::{prelude::*, sql_types::{Jsonb, Text}};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use serde_json::{json, Map, Value};
use url::Url;
use uuid::Uuid;

diesel::define_sql_function! {
    fn capture_remote_attachments(note_id: Text, object: Jsonb);
}

pub(super) fn text_from_html(value: &str) -> anyhow::Result<String> {
    ensure!(value.len() <= NOTE_HTML_BYTE_LIMIT, "content too large");
    Ok(html2text::from_read(value.as_bytes(), NOTE_HTML_WIDTH)?
        .trim_end()
        .to_owned())
}

pub(super) fn note_body(note: &Map<String, Value>) -> anyhow::Result<(String, bool)> {
    let source = note.get("source").and_then(Value::as_object);
    let typed_body = source
        .filter(|source| source.contains_key("mediaType"))
        .unwrap_or(note);
    let mfm = typed_body
        .get("mediaType")
        .filter(|media_type| **media_type == note_content::MFM_MEDIA_TYPE)
        .and_then(|_| typed_body.get("content").and_then(Value::as_str));
    match mfm {
        Some(text) => Ok((text.to_owned(), true)),
        None => Ok((
            text_from_html(note.get("content").and_then(Value::as_str).unwrap_or(""))?,
            false,
        )),
    }
}

mod authority;
pub(super) use authority::locally_followed;

#[derive(Clone, Copy, PartialEq)]
pub(in crate::server::federation) enum NoteSource {
    Delivery { discover: bool },
    Reference,
}
#[derive(Queryable)]
struct Existing {
    actor_id: String,
    id: String,
    promotable: bool,
    quoted: Option<String>,
    same_structure: bool,
}

async fn existing_note(conn: &mut AsyncPgConnection, uri: &Url, raw: &Value) -> QueryResult<Option<Existing>> {
    let snapshot = federation_objects::raw_json;
    federation_objects::table
        .inner_join(notes::table)
        .filter(federation_objects::object_uri.eq(uri.as_str()))
        .select((
            federation_objects::actor_id,
            notes::id,
            notes::reference_only.and(notes::deleted_at.is_null()),
            notes::renote_of,
            snapshot.retrieve_as_text("type").nullable().is_not_distinct_from(raw["type"].as_str())
                .and(snapshot.retrieve_as_text("inReplyTo").nullable().is_not_distinct_from(raw["inReplyTo"].as_str())),
        ))
        .get_result(conn)
        .await
        .optional()
}

pub(in crate::server::federation) async fn create_note(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
    object: &Value,
    source: NoteSource,
) -> anyhow::Result<()> {
    let note = object
        .as_object()
        .context("Create object must be embedded")?;
    ensure!(
        matches!(
            note.get("type").and_then(Value::as_str),
            Some("Note" | "Question")
        ),
        "unsupported note type"
    );
    ensure!(
        note.get("attributedTo").and_then(Value::as_str) == Some(actor.uri.as_str()),
        "note author differs from verified actor"
    );
    let uri: Url = note
        .get("id")
        .and_then(Value::as_str)
        .context("missing Note id")?
        .parse()?;
    ensure!(
        same_origin(&uri, &actor.uri),
        "note id is not owned by actor origin"
    );

    if source != NoteSource::Reference
        && object["type"] == "Note"
        && question::receive_vote(conn, actor, activity).await?
    {
        return Ok(());
    }

    let reference = source == NoteSource::Reference;
    let authorized = authority::collect(conn, actor, activity, object, reference).await?;
    let visibility = authorized.visibility;
    let (mut text, is_mfm) = note_body(note)?;
    let quoted = quotes::incoming(conn, object, &actor.account_id, &mut text).await?;
    ensure!(text.chars().count() <= 5000, "note text too long");
    let cw = note
        .get("summary")
        .and_then(Value::as_str)
        .map(text_from_html)
        .transpose()?;

    let existing = existing_note(conn, &uri, object).await?;
    if let Some(existing) = &existing {
        ensure!(
            existing.actor_id == actor.account_id,
            "object ownership mismatch"
        );
        if !existing.promotable || reference {
            return Ok(());
        }
        ensure!(
            existing.same_structure,
            "cached object type or reply target differs"
        );
    }

    let (parent, reply_author) = authority::reply_target(
        conn, actor, note.get("inReplyTo").and_then(Value::as_str),
        &authorized, existing.as_ref().map(|row| row.id.as_str()),
    ).await?;
    authority::ensure_eligible(
        conn, &authorized, reference, reply_author.as_deref(), quoted.as_deref(),
    ).await?;

    let pending = note
        .get("inReplyTo")
        .and_then(Value::as_str)
        .filter(|v| parent.is_none() && *v != uri.as_str())
        .and_then(|v| Missing::remote(v, ReferenceKind::ReplyParent).map(|missing| (v, missing)));
    if matches!(source, NoteSource::Delivery { discover: true }) {
        if let Some((_, missing)) = pending {
            return Err(missing.into());
        }
    }

    let quote_matches_storage = existing.as_ref().is_none_or(|row| row.quoted == quoted);
    let promoted = existing.is_some();
    let id = existing
        .map(|r| r.id)
        .unwrap_or_else(|| Uuid::now_v7().to_string());
    let published = note
        .get("published")
        .and_then(Value::as_str)
        .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
        .map(|v| v.with_timezone(&chrono::Utc))
        .unwrap_or_else(chrono::Utc::now);
    if promoted {
        reference::mark_delivered(conn, &id, visibility).await?;
    } else {
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq(&id),
                notes::author_id.eq(&actor.account_id),
                notes::audience_id.eq(&actor.account_id),
                notes::text.eq(&text),
                notes::cw.eq(cw.as_deref()),
                notes::visibility.eq(visibility),
                notes::reply_to.eq(parent.as_deref()),
                notes::request_id.eq(uri.as_str()),
                notes::created_at.eq(published),
                notes::is_mfm.eq(is_mfm),
                notes::renote_of.eq(quoted.as_deref()),
                notes::local_author.eq(false),
                notes::reference_only.eq(reference),
            ))
            .execute(conn)
            .await?;
        diesel::insert_into(federation_objects::table)
            .values((
                federation_objects::object_uri.eq(uri.as_str()),
                federation_objects::note_id.eq(&id),
                federation_objects::actor_id.eq(&actor.account_id),
                federation_objects::raw_json.eq(object),
            ))
            .execute(conn)
            .await?;
    }

    if let Some((parent_uri, _)) = pending {
        reference::waiting(conn, &id, parent_uri).await?;
    }
    if !authorized.direct.is_empty() {
        direct::store(conn, &id, &authorized.direct).await?;
    }
    if !promoted {
        if object["type"] == "Question" {
            question::create(conn, &id, object).await?;
        }
        diesel::select(capture_remote_attachments(&id, object))
            .execute(conn)
            .await?;
    }

    if reference {
        return Ok(());
    }
    let quoted = quoted.as_deref().filter(|_| quote_matches_storage);
    let quote_author = if let Some(target) = quoted {
        let author = notes::table.find(target).select(notes::author_id).first::<String>(conn).await?;
        posts::can_view_note_with(conn, Some(&author), &id)
            .await
            .map_err(|_| anyhow!(inbox::Retryable))?
            .then_some(author)
    } else {
        None
    };
    finish_delivery(
        conn, &id, &actor.account_id, reply_author.as_deref(), quote_author.as_deref(),
        authorized.mentions,
    ).await
}

async fn finish_delivery(
    conn: &mut AsyncPgConnection,
    id: &str,
    actor_id: &str,
    reply_author: Option<&str>,
    quote_author: Option<&str>,
    mentions: Vec<String>,
) -> anyhow::Result<()> {
    if let Some(author) = quote_author {
        posts::notify(conn, author, actor_id, "quote", Some(id), "")
            .await
            .map_err(|_| anyhow!(inbox::Retryable))?;
    }
    if let Some(author) = reply_author.filter(|author| Some(*author) != quote_author) {
        posts::notify(conn, author, actor_id, "reply", Some(id), "")
            .await
            .map_err(|_| anyhow!(inbox::Retryable))?;
    }

    for mention in mentions {
        diesel::insert_into(note_mentions::table)
            .values((
                note_mentions::note_id.eq(id),
                note_mentions::account_id.eq(&mention),
            ))
            .on_conflict((note_mentions::note_id, note_mentions::account_id))
            .do_nothing()
            .execute(conn)
            .await?;
        if quote_author != Some(mention.as_str()) && reply_author != Some(mention.as_str()) {
            posts::notify(
                conn,
                &mention,
                actor_id,
                "mention",
                Some(id),
                "",
            )
            .await
            .map_err(|_| anyhow!(inbox::Retryable))?;
        }
    }
    live(
        conn,
        "note.created",
        id,
        json!({"note_id":id,"author_id":actor_id}),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{
        db,
        federation::identity,
        schema::{accounts, follows, outbox, remote_attachments},
    };
    use clap::Parser;
    use diesel_async::AsyncConnection;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn reference_promotion_checks_shape_and_keeps_one_capture_and_event() {
        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        diesel::insert_into(accounts::table)
            .values([("create_peer", Some("peer.example")), ("create_reader", None)].map(|(id, host)| (
                accounts::id.eq(id),
                accounts::username.eq(id),
                accounts::display_name.eq(id),
                accounts::password_hash.eq("!"),
                accounts::host.eq(host),
            )))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(follows::table)
            .values((follows::follower_id.eq("create_reader"), follows::followee_id.eq("create_peer")))
            .execute(&mut conn)
            .await
            .unwrap();
        let actor = FederatedActor {
            account_id: "create_peer".into(),
            uri: "https://peer.example/alice".parse().unwrap(),
            inbox: "https://peer.example/inbox".parse().unwrap(),
            followers: None,
        };
        let uri = "https://peer.example/notes/promotion";
        let image = "https://peer.example/image.png";
        let public = "https://www.w3.org/ns/activitystreams#Public";
        let object = json!({"id":uri,"type":"Note","attributedTo":actor.uri,"content":"original",
            "to":[public],"attachment":{"type":"Image","url":image}});
        create_note(&mut conn, &actor, &object, &object, NoteSource::Reference).await.unwrap();
        let id = identity::resolve_note(&mut conn, uri).await.unwrap().unwrap();
        let mut different = object.clone();
        different["inReplyTo"] = json!("https://peer.example/notes/another");
        let delivery = NoteSource::Delivery { discover: false };
        let err = create_note(&mut conn, &actor, &different, &different, delivery).await.unwrap_err();
        assert_eq!(err.to_string(), "cached object type or reply target differs");
        for _ in 0..2 {
            create_note(&mut conn, &actor, &object, &object, delivery).await.unwrap();
        }
        assert_eq!(identity::resolve_note(&mut conn, uri).await.unwrap().as_deref(), Some(id.as_str()));
        assert!(!notes::table.find(&id).select(notes::reference_only).get_result::<bool>(&mut conn).await.unwrap());
        assert_eq!(
            remote_attachments::table.filter(remote_attachments::note_id.eq(&id))
                .select(remote_attachments::source_url).load::<Option<String>>(&mut conn).await.unwrap(),
            [Some(image.to_owned())],
        );
        assert_eq!(
            outbox::table.filter(outbox::object_id.eq(&id)).filter(outbox::event_type.eq("note.created"))
                .count().get_result::<i64>(&mut conn).await.unwrap(),
            1,
        );
    }
}
