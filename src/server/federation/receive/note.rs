use super::{live, same_origin, FederatedActor};
use crate::models::note_html::text;
use crate::server::{
    direct,
    federation::{
        inbox, note_content, parent_lookup, question, quotes,
        reference::{self, Missing, ReferenceKind},
    },
    note_access, notifications,
    schema::{federation_objects, note_mentions, notes},
};
use anyhow::{anyhow, ensure, Context};
use diesel::{
    prelude::*,
    sql_types::{Jsonb, Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use serde_json::{json, Map, Value};
use url::Url;
use uuid::Uuid;

diesel::define_sql_function! {
    fn capture_remote_attachments(note_id: Text, object: Jsonb);
}
diesel::define_sql_function! {
    fn federation_reply_uri(object: Jsonb) -> Nullable<Text>;
}

pub(super) fn content_warning(note: &Map<String, Value>) -> anyhow::Result<Option<String>> {
    note.get("summary")
        .and_then(Value::as_str)
        .filter(|summary| {
            !summary.trim().is_empty() || note.get("sensitive") == Some(&Value::Bool(true))
        })
        .map(text::warning)
        .transpose()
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
    if let Some(body) = mfm {
        note_content::check_remote_body_length(body)?;
        return Ok((body.to_owned(), true));
    }
    let body = text::note(note.get("content").and_then(Value::as_str).unwrap_or(""))?;
    note_content::check_remote_body_length(&body)?;
    Ok((body, false))
}

mod authority;
pub(super) use authority::locally_followed;

#[derive(Clone, Copy)]
pub(in crate::server::federation) enum NoteSource<'a> {
    Delivery(reference::Resolution<'a>),
    Reference(ReferenceKind),
}
#[derive(Queryable)]
struct Existing {
    actor_id: String,
    id: String,
    promotable: bool,
    cached: Option<Value>,
    same_structure: bool,
}

async fn existing_note(
    conn: &mut AsyncPgConnection,
    uri: &Url,
    raw: &Value,
) -> QueryResult<Option<Existing>> {
    let snapshot = federation_objects::raw_json;
    federation_objects::table
        .inner_join(notes::table)
        .filter(federation_objects::object_uri.eq(uri.as_str()))
        .select((
            federation_objects::actor_id,
            notes::id,
            notes::reference_only.and(notes::deleted_at.is_null()),
            diesel::dsl::case_when(notes::reference_only, snapshot),
            snapshot
                .retrieve_as_text("type")
                .nullable()
                .is_not_distinct_from(raw["type"].as_str())
                .and(
                    federation_reply_uri(snapshot).is_not_distinct_from(reference::reply_uri(raw)),
                ),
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
    source: NoteSource<'_>,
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

    if matches!(source, NoteSource::Delivery(_))
        && object["type"] == "Note"
        && question::receive_vote(conn, actor, activity).await?
    {
        return Ok(());
    }

    let resolution = match source {
        NoteSource::Delivery(resolution) => Some(resolution),
        NoteSource::Reference(_) => None,
    };
    let reference = resolution.is_none();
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

    let authorized = authority::collect(conn, actor, activity, object, reference).await?;
    let visibility = authorized.visibility;
    let body = existing
        .as_ref()
        .and_then(|row| row.cached.as_ref())
        .and_then(Value::as_object)
        .unwrap_or(note);
    let (mut text, is_mfm) = note_body(body)?;
    let cw = content_warning(body)?;

    let parent_uri = reference::reply_uri(object);
    ensure!(parent_uri != Some(uri.as_str()), "note replies to itself");
    let (parent, reply_author) = authority::reply_target(
        conn,
        actor,
        parent_uri,
        &authorized,
        existing.as_ref().map(|row| row.id.as_str()),
    )
    .await?;
    let quoted = match quotes::incoming(
        conn,
        object,
        &actor.account_id,
        &actor.uri,
        resolution,
        &mut text,
    )
    .await
    {
        Ok(quoted) => quoted,
        Err(error) if error.is::<Missing>() => {
            authority::ensure_eligible(conn, &authorized, reference, reply_author.as_deref(), None)
                .await?;
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    authority::ensure_eligible(
        conn,
        &authorized,
        reference,
        reply_author.as_deref(),
        quoted.as_deref(),
    )
    .await?;

    let pending = parent_uri
        .filter(|_| parent.is_none())
        .and_then(|v| Missing::remote(v, ReferenceKind::ReplyParent).map(|missing| (v, missing)));
    if resolution.is_some_and(|resolution| resolution.discover(ReferenceKind::ReplyParent))
        && reference::lookup_hint(&object["inReplyTo"]).is_some()
    {
        if let Some((_, missing)) = pending {
            return Err(missing.into());
        }
    }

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
        reference::mark_delivered(
            conn,
            &id,
            visibility,
            &text,
            quoted.as_deref(),
            parent.as_deref(),
        )
        .await?;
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
        if let NoteSource::Reference(kind) = source {
            parent_lookup::schedule(conn, &id, kind, &object["inReplyTo"]).await?;
        }
    }
    if !authorized.recipients.is_empty() {
        direct::store(conn, &id, &authorized.recipients).await?;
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
    let quoted = quoted.as_deref();
    let quote_author = if let Some(target) = quoted {
        let author = notes::table
            .find(target)
            .select(notes::author_id)
            .first::<String>(conn)
            .await?;
        note_access::can_view_note_with(conn, Some(&author), &id)
            .await
            .map_err(|_| anyhow!(inbox::Retryable))?
            .then_some(author)
    } else {
        None
    };
    finish_delivery(
        conn,
        &id,
        &actor.account_id,
        reply_author.as_deref(),
        quote_author.as_deref(),
        authorized.mentions,
    )
    .await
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
        notifications::write::notify(conn, author, actor_id, "quote", Some(id), "")
            .await
            .map_err(|_| anyhow!(inbox::Retryable))?;
    }
    if let Some(author) = reply_author.filter(|author| Some(*author) != quote_author) {
        notifications::write::notify(conn, author, actor_id, "reply", Some(id), "")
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
            notifications::write::notify(conn, &mention, actor_id, "mention", Some(id), "")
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
        note_row::NoteRow,
        schema::{
            accounts, blocks, federation_actors, federation_local_keys, follows, outbox,
            remote_attachments,
        },
    };
    use clap::Parser;
    use diesel_async::AsyncConnection;

    #[test]
    fn note_and_warning_share_plain_html_projection_without_rewriting_mfm() {
        let mut note = json!({"content": "<s>지난 소식</s>", "summary": "<del>지난 소식</del>"});
        let fields = note.as_object().unwrap();
        assert_eq!(note_body(fields).unwrap(), ("지난 소식".into(), false));
        assert_eq!(
            content_warning(fields).unwrap().as_deref(),
            Some("지난 소식")
        );

        note["source"] =
            json!({"mediaType": note_content::MFM_MEDIA_TYPE, "content": "~~지난 소식~~"});
        assert_eq!(
            note_body(note.as_object().unwrap()).unwrap(),
            ("~~지난 소식~~".into(), true)
        );
    }

    #[test]
    fn empty_summary_is_not_a_warning_unless_explicitly_sensitive() {
        let warning = |object: Value| content_warning(object.as_object().unwrap()).unwrap();
        assert_eq!(warning(json!({"summary": ""})), None);
        assert_eq!(warning(json!({"summary": "  ", "sensitive": false})), None);
        assert_eq!(
            warning(json!({"summary": "", "sensitive": true})),
            Some(String::new())
        );
        assert_eq!(
            warning(json!({"summary": "<p>spoiler</p>"})).as_deref(),
            Some("spoiler")
        );
    }

    #[test]
    fn article_length_notes_keep_non_ascii_paragraphs_and_ignore_source_markdown() {
        let prose =
            "새벽에 문을 열고 마을을 걸었다. 오래된 가게와 다시 쓰는 표지판을 사진으로 기록했다. ";
        let paragraph = format!("{}마지막 문장.", prose.repeat(4));
        let journal = "historic-district editorial original-photo notes-for-visitors ".repeat(8);
        let content_and_source = (0..145).map(|i| {
            let href = format!(
                "https://peer.example/places/{}{:03}",
                "old-town-historic-center-".repeat(3),
                i / 24
            );
            (
                format!("<p data-note=\"{journal}\">{paragraph} <a href=\"{href}\">사진</a></p>"),
                format!("{paragraph} [사진]({href})"),
            )
        });
        let (html, markdown): (Vec<_>, Vec<_>) = content_and_source.unzip();
        let tags: Vec<_> = (0..24)
            .map(|i| json!({"type":"Hashtag", "href":format!("https://peer.example/tags/travel-{i}"),"name":format!("#여행{i}")}))
            .collect();
        let attachments: Vec<_> = (0..4)
            .map(|i| json!({
                "type":"Image", "mediaType":"image/webp", "url":format!("https://peer.example/media/image{i}.webp"),
                "name":"사진에 나온 장소와 방문 날짜를 간단히 정리했다. ".repeat(4), "width":1920, "height":1080,
                "blurhash":"UBL_:rOpGG-oBUNG,qRj2so|=eE1w^n4S5NH"
            }))
            .collect();
        let note = json!({
            "@context":"https://www.w3.org/ns/activitystreams",
            "id":"https://peer.example/notes/long", "type":"Note",
            "attributedTo":"https://peer.example/users/writer",
            "to":["https://www.w3.org/ns/activitystreams#Public"],
            "content":html.concat(), "source":{"mediaType":"text/markdown","content":markdown.join("\n\n")},
            "tag":tags, "attachment":attachments,
        });

        let bytes = serde_json::to_vec(&note).unwrap();
        let parsed = crate::server::federation::context::parse(&bytes).unwrap();
        let (body, mfm) = note_body(parsed.as_object().unwrap()).unwrap();
        assert!(!mfm);
        assert_eq!(body.matches("마지막 문장.").count(), 145);
        assert!(body.contains("https://peer.example/places/"));
        assert!(!body.contains("[사진]("));
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn remote_note_size_boundaries_match_for_delivery_and_reference_storage() {
        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        let author = "long_note_author";
        let reader = "long_note_reader";
        let actor = FederatedActor {
            account_id: author.into(),
            uri: "https://long-note.example/users/writer".parse().unwrap(),
            inbox: "https://long-note.example/inbox".parse().unwrap(),
            followers: None,
        };
        diesel::insert_into(accounts::table)
            .values(
                [(author, Some("long-note.example")), (reader, None)].map(|(id, host)| {
                    (
                        accounts::id.eq(id),
                        accounts::username.eq(id),
                        accounts::display_name.eq(id),
                        accounts::password_hash.eq("!"),
                        accounts::host.eq(host),
                    )
                }),
            )
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(follows::table)
            .values((
                follows::follower_id.eq(reader),
                follows::followee_id.eq(author),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        let context = "https://www.w3.org/ns/activitystreams";
        let public = "https://www.w3.org/ns/activitystreams#Public";
        let last_line = "중간에서 자르지 않은 마지막 문장.";
        let text = format!(
            "{}{last_line}",
            "글".repeat(note_content::MAX_REMOTE_NOTE_BODY_CHARS - last_line.chars().count())
        );
        let head = format!("<p>{last_line}</p><!--");
        let tail = "-->";
        let html = format!(
            "{head}{}{tail}",
            "x".repeat(256 * 1024 - head.len() - tail.len())
        );
        let cases = [
            (
                "text-at",
                "<p>MFM fallback</p>".to_owned(),
                Some(text.clone()),
                Ok(text.as_str()),
            ),
            (
                "text-over",
                "<p>MFM fallback</p>".to_owned(),
                Some(format!("{text}글")),
                Err("note text too long"),
            ),
            (
                "quote-over",
                "<p>MFM fallback</p>".to_owned(),
                Some(text.clone()),
                Err("note text too long"),
            ),
            ("html-at", html.clone(), None, Ok(last_line)),
            (
                "html-over",
                format!("{html} "),
                None,
                Err("content too large"),
            ),
        ];

        for delivered in [true, false] {
            for (name, content, source, expected) in &cases {
                let uri = actor
                    .uri
                    .join(&format!("/notes/{delivered}-{name}"))
                    .unwrap();
                let mut object = json!({
                    "@context":context, "id":uri, "type":"Note", "attributedTo":actor.uri,
                    "content":content, "to":[public],
                });
                if let Some(mfm) = source {
                    object["source"] =
                        json!({"mediaType":note_content::MFM_MEDIA_TYPE,"content":mfm});
                }
                if *name == "quote-over" {
                    object["quoteUrl"] = json!("https://long-note.example/notes/unavailable-quote");
                }
                let parse = |doc: &Value| {
                    crate::server::federation::context::parse(&serde_json::to_vec(doc).unwrap())
                        .unwrap()
                };

                let stored = if delivered {
                    let activity = parse(&json!({
                        "@context":context, "id":format!("{uri}/create"), "type":"Create",
                        "actor":actor.uri, "to":[public], "object":object,
                    }));
                    create_note(
                        &mut conn,
                        &actor,
                        &activity,
                        &activity["object"],
                        NoteSource::Delivery(reference::Resolution {
                            attempted: &[ReferenceKind::QuoteTarget],
                            ..Default::default()
                        }),
                    )
                    .await
                } else {
                    let object = parse(&object);
                    let kind = ReferenceKind::AnnounceTarget;
                    let owner = reference::public_owner(&object, &uri, kind).unwrap();
                    reference::store(
                        &mut conn,
                        &actor,
                        &reference::Fetched {
                            kind,
                            object,
                            owner,
                            person: None,
                            featured_fence: None,
                        },
                    )
                    .await
                };

                let id = identity::resolve_note(&mut conn, uri.as_str())
                    .await
                    .unwrap();
                match expected {
                    Ok(expected) => {
                        stored.unwrap();
                        let (body, reference_only) = notes::table
                            .find(id.unwrap())
                            .select((notes::text, notes::reference_only))
                            .first::<(String, bool)>(&mut conn)
                            .await
                            .unwrap();
                        assert!(
                            body == *expected,
                            "body changed for {name}, delivered={delivered}"
                        );
                        assert_eq!(reference_only, !delivered);
                    }
                    Err(expected) => {
                        assert_eq!(stored.unwrap_err().to_string(), *expected);
                        assert!(id.is_none());
                    }
                }
            }
        }
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn misskey_followers_create_requires_explicit_addressing_and_links_embedded_replies() {
        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        let sender_id = "mk_addressed_sender";
        let replier_id = "mk_addressed_replier";
        let sender = FederatedActor {
            account_id: sender_id.into(),
            uri: "https://writer.example/users/author".parse().unwrap(),
            inbox: "https://writer.example/inbox".parse().unwrap(),
            followers: Some(
                "https://writer.example/users/author/followers"
                    .parse()
                    .unwrap(),
            ),
        };
        let replier = FederatedActor {
            account_id: replier_id.into(),
            uri: "https://replier.example/users/author".parse().unwrap(),
            inbox: "https://replier.example/inbox".parse().unwrap(),
            followers: Some(
                "https://replier.example/users/author/followers"
                    .parse()
                    .unwrap(),
            ),
        };
        let bot = "mk_addressed_bot";
        let stranger = "mk_addressed_stranger";
        diesel::insert_into(accounts::table)
            .values(
                [
                    (sender_id, Some("writer.example")),
                    (replier_id, Some("replier.example")),
                    (bot, None),
                    (stranger, None),
                ]
                .map(|(id, host)| {
                    (
                        accounts::id.eq(id),
                        accounts::username.eq(id),
                        accounts::display_name.eq(id),
                        accounts::password_hash.eq("!"),
                        accounts::host.eq(host),
                    )
                }),
            )
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_local_keys::table)
            .values((
                federation_local_keys::account_id.eq(bot),
                federation_local_keys::misskey_id.eq("legacy_bot"),
                federation_local_keys::misskey_key_suffix.eq("#main-key"),
                federation_local_keys::public_key.eq("unused"),
                federation_local_keys::private_key.eq("unused"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_actors::table)
            .values((
                federation_actors::account_id.eq(&replier.account_id),
                federation_actors::actor_uri.eq(replier.uri.as_str()),
                federation_actors::inbox_uri.eq(replier.inbox.as_str()),
                federation_actors::raw_json.eq(json!({})),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        let bot_uri = identity::local_actor_uri(bot, Some("legacy_bot"));
        let stranger_uri = identity::local_actor_uri(stranger, None);
        let parent_uri = "https://writer.example/notes/followers";
        let parent = json!({
            "id":parent_uri, "type":"Note", "attributedTo":sender.uri, "content":"original",
            "to":[sender.followers], "cc":[bot_uri,replier.uri],
            "tag":[{"type":"Mention","href":bot_uri},{"type":"Mention","href":replier.uri},
                {"type":"Mention","href":stranger_uri}]
        });
        let source = NoteSource::Delivery(Default::default());
        let mut activity =
            json!({"type":"Create","to":parent["to"],"cc":[replier.uri],"object":parent});
        assert!(create_note(&mut conn, &sender, &activity, &parent, source)
            .await
            .is_err());
        assert!(identity::resolve_note(&mut conn, parent_uri)
            .await
            .unwrap()
            .is_none());

        activity["cc"] = parent["cc"].clone();
        create_note(&mut conn, &sender, &activity, &parent, source)
            .await
            .unwrap();
        let parent_id = identity::resolve_note(&mut conn, parent_uri)
            .await
            .unwrap()
            .unwrap();
        assert!(
            note_access::can_view_note_with(&mut conn, Some(bot), &parent_id)
                .await
                .unwrap()
        );
        assert!(
            !note_access::can_view_note_with(&mut conn, Some(stranger), &parent_id)
                .await
                .unwrap()
        );
        assert!(
            !note_access::can_view_note_with(&mut conn, None, &parent_id)
                .await
                .unwrap()
        );

        let reply_uri = "https://replier.example/notes/reply";
        let mut reply = json!({
            "id":reply_uri,"type":"Note","attributedTo":replier.uri,"content":"reply",
            "to":[replier.followers],"cc":[bot_uri],"tag":[{"type":"Mention","href":bot_uri}],
            "inReplyTo":{"id":parent_uri,"type":"Note","attributedTo":"https://forged.example/actor","content":"forged"}
        });
        create_note(&mut conn, &replier, &reply, &reply, source)
            .await
            .unwrap();
        let id = identity::resolve_note(&mut conn, reply_uri)
            .await
            .unwrap()
            .unwrap();
        let stored_parent = notes::table
            .find(id)
            .select(notes::reply_to)
            .first::<Option<String>>(&mut conn)
            .await
            .unwrap();
        assert_eq!(stored_parent.as_deref(), Some(parent_id.as_str()));

        reply["id"] = json!("https://replier.example/notes/ineligible");
        reply["to"] = json!(["https://www.w3.org/ns/activitystreams#Public"]);
        assert!(create_note(&mut conn, &replier, &reply, &reply, source)
            .await
            .is_err());
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn reference_promotion_checks_shape_and_keeps_one_capture_and_event() {
        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        diesel::insert_into(accounts::table)
            .values(
                [
                    ("create_peer", Some("peer.example")),
                    ("create_reader", None),
                ]
                .map(|(id, host)| {
                    (
                        accounts::id.eq(id),
                        accounts::username.eq(id),
                        accounts::display_name.eq(id),
                        accounts::password_hash.eq("!"),
                        accounts::host.eq(host),
                    )
                }),
            )
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(follows::table)
            .values((
                follows::follower_id.eq("create_reader"),
                follows::followee_id.eq("create_peer"),
            ))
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
        let hash = "UBL_:rOpGG-oBUNG,qRj2so|=eE1w^n4S5NH";
        let object = json!({
            "@context": ["https://www.w3.org/ns/activitystreams", {"blurhash":"http://joinmastodon.org/ns#blurhash"}],
            "id":uri, "type":"Note", "attributedTo":actor.uri, "content":"original",
            "to":[public], "blurhash":"000000", "attachment":[
                {"type":"Unknown","url":"https://peer.example/skipped","blurhash":"000000"},
                {"type":"Image","url":image,"blurhash":hash,"sensitive":true,"name":"second"},
                {"type":"Image","url":"https://peer.example/b.png","name":"third"},
                {"type":"Image","url":"https://peer.example/c.png","blurhash":"00~~~~","name":"fourth"},
                {"type":"Image","url":"https://peer.example/d.png","blurhash":"000000"},
            ],
        });
        crate::server::federation::context::validate(&object).unwrap();
        let reference = NoteSource::Reference(ReferenceKind::AnnounceTarget);
        create_note(&mut conn, &actor, &object, &object, reference)
            .await
            .unwrap();
        let id = identity::resolve_note(&mut conn, uri)
            .await
            .unwrap()
            .unwrap();
        let mut different = object.clone();
        different["inReplyTo"] = json!("https://peer.example/notes/another");
        let delivery = NoteSource::Delivery(reference::Resolution {
            notes: &[],
            attempted: &[ReferenceKind::ReplyParent],
            authorization: None,
        });
        let err = create_note(&mut conn, &actor, &different, &different, delivery)
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "cached object type or reply target differs"
        );
        for _ in 0..2 {
            create_note(&mut conn, &actor, &object, &object, delivery)
                .await
                .unwrap();
        }
        assert_eq!(
            identity::resolve_note(&mut conn, uri)
                .await
                .unwrap()
                .as_deref(),
            Some(id.as_str())
        );
        assert!(!notes::table
            .find(&id)
            .select(notes::reference_only)
            .get_result::<bool>(&mut conn)
            .await
            .unwrap());
        assert_eq!(
            remote_attachments::table
                .filter(remote_attachments::note_id.eq(&id))
                .order(remote_attachments::position)
                .select(remote_attachments::source_url)
                .load::<Option<String>>(&mut conn)
                .await
                .unwrap(),
            [
                image,
                "https://peer.example/b.png",
                "https://peer.example/c.png"
            ]
            .map(|url| Some(url.to_owned())),
        );

        let sibling_uri = "https://peer.example/notes/sibling";
        let sibling = json!({
            "@context":"https://www.w3.org/ns/activitystreams",
            "id":sibling_uri, "type":"Note", "attributedTo":actor.uri, "content":"sibling",
            "to":[public], "sensitive":true, "attachment":{
                "type":"Image", "url":image, "http://joinmastodon.org/ns#blurhash":"000000",
            },
        });
        crate::server::federation::context::validate(&sibling).unwrap();
        create_note(&mut conn, &actor, &sibling, &sibling, reference)
            .await
            .unwrap();
        let sibling_id = identity::resolve_note(&mut conn, sibling_uri)
            .await
            .unwrap()
            .unwrap();

        let mut restricted = sibling;
        restricted["id"] = json!("https://peer.example/notes/restricted");
        restricted["to"] = json!(["https://peer.example/intended-reader"]);
        let err = create_note(&mut conn, &actor, &restricted, &restricted, reference)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "reference visibility restricted");

        let mut projected = std::collections::HashMap::new();
        crate::server::federation::attachments::append(
            &mut conn,
            vec![id.as_str(), sibling_id.as_str()],
            &mut projected,
        )
        .await
        .unwrap();
        let files = &projected[&id];
        assert_eq!(
            files
                .iter()
                .map(|file| (file.alt.as_str(), file.blurhash.as_deref(), file.sensitive))
                .collect::<Vec<_>>(),
            [
                ("second", Some(hash), true),
                ("third", None, false),
                ("fourth", None, false)
            ],
        );
        for file in files {
            assert_eq!(file.url, format!("/remote-media/{}", file.id));
            assert_eq!(
                uuid::Uuid::parse_str(&file.id).unwrap().get_version_num(),
                4
            );
        }
        let [sibling] = projected[&sibling_id].as_slice() else {
            unreachable!()
        };
        assert_eq!(sibling.blurhash.as_deref(), Some("000000"));
        assert!(sibling.sensitive);
        assert_eq!(
            outbox::table
                .filter(outbox::object_id.eq(&id))
                .filter(outbox::event_type.eq("note.created"))
                .count()
                .get_result::<i64>(&mut conn)
                .await
                .unwrap(),
            1,
        );
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn uncached_explicit_quote_resolves_and_reference_promotion_keeps_its_card() {
        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let author = FederatedActor {
            account_id: "quote_test_original".into(),
            uri: "https://original.example/users/writer".parse().unwrap(),
            inbox: "https://original.example/inbox".parse().unwrap(),
            followers: None,
        };
        let quoter = FederatedActor {
            account_id: "quote_test_issuer".into(),
            uri: "https://quoter.example/users/issuer".parse().unwrap(),
            inbox: "https://quoter.example/inbox".parse().unwrap(),
            followers: None,
        };
        for (id, host) in [
            (author.account_id.as_str(), author.uri.host_str()),
            (quoter.account_id.as_str(), quoter.uri.host_str()),
            ("quote_test_reader", None),
        ] {
            diesel::insert_into(accounts::table)
                .values((
                    accounts::id.eq(id),
                    accounts::username.eq(id),
                    accounts::display_name.eq(id),
                    accounts::password_hash.eq("!"),
                    accounts::host.eq(host),
                ))
                .execute(&mut conn)
                .await
                .unwrap();
        }
        for actor in [&author, &quoter] {
            diesel::insert_into(federation_actors::table)
                .values((
                    federation_actors::account_id.eq(&actor.account_id),
                    federation_actors::actor_uri.eq(actor.uri.as_str()),
                    federation_actors::inbox_uri.eq(actor.inbox.as_str()),
                    federation_actors::raw_json.eq(json!({})),
                ))
                .execute(&mut conn)
                .await
                .unwrap();
        }
        diesel::insert_into(follows::table)
            .values((
                follows::follower_id.eq("quote_test_reader"),
                follows::followee_id.eq(&quoter.account_id),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        let public = "https://www.w3.org/ns/activitystreams#Public";
        let original_uri = "https://original.example/notes/target";
        let quote_uri = "https://quoter.example/notes/quote";
        let original = json!({"id":original_uri,"type":"Note","attributedTo":author.uri,"content":"target",
            "summary":"", "sensitive":false, "source":{"mediaType":"text/plain","content":"target"},
            "to":[format!("{}/followers", author.uri)],"cc":[public]});
        // Misskey 2026.11.0 renderNote emits both legacy quote fields and Public in cc for HOME.
        let quote = json!({"id":quote_uri,"type":"Note","attributedTo":quoter.uri,"content":"comment",
            "to":[format!("{}/followers", quoter.uri)],"cc":[public],"_misskey_quote":original_uri,"quoteUrl":original_uri});
        let discover = NoteSource::Delivery(reference::Resolution {
            notes: &[],
            attempted: &[],
            authorization: None,
        });
        let error = create_note(&mut conn, &quoter, &quote, &quote, discover)
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<Missing>().unwrap().kind(),
            ReferenceKind::QuoteTarget
        );
        assert!(identity::resolve_note(&mut conn, quote_uri)
            .await
            .unwrap()
            .is_none());

        create_note(
            &mut conn,
            &quoter,
            &quote,
            &quote,
            NoteSource::Reference(ReferenceKind::AnnounceTarget),
        )
        .await
        .unwrap();
        let id = identity::resolve_note(&mut conn, quote_uri)
            .await
            .unwrap()
            .unwrap();
        let saved = notes::table
            .find(&id)
            .select((notes::renote_of, notes::text))
            .get_result::<(Option<String>, String)>(&mut conn)
            .await
            .unwrap();
        assert_eq!(saved, (None, format!("comment\n\n{original_uri}")));

        let retained_uri = "https://quoter.example/notes/already-delivered";
        let retained = json!({"id":retained_uri, "type":"Note", "attributedTo":quoter.uri, "content":"retained comment",
            "source":{"mediaType":note_content::MFM_MEDIA_TYPE,"content":"retained comment"},
            "to":[format!("{}/followers", quoter.uri)],"cc":[public],"tag":[{"type":"Link","href":original_uri,
                "rel":["https://misskey-hub.net/ns/#_misskey_quote"]}]});
        let without_target = NoteSource::Delivery(reference::Resolution {
            notes: &[],
            attempted: &[ReferenceKind::QuoteTarget],
            authorization: None,
        });
        create_note(&mut conn, &quoter, &retained, &retained, without_target)
            .await
            .unwrap();
        let retained_id = identity::resolve_note(&mut conn, retained_uri)
            .await
            .unwrap()
            .unwrap();
        let old = || notes::table.find(&retained_id).select(NoteRow::as_select());
        let old_row = old().first(&mut conn).await.unwrap();
        assert!(crate::server::posts::hydration::hydrate(
            &mut conn,
            vec![old_row],
            Some("quote_test_reader")
        )
        .await
        .unwrap()[0]
            .renote
            .is_none());

        create_note(
            &mut conn,
            &author,
            &original,
            &original,
            NoteSource::Reference(ReferenceKind::QuoteTarget),
        )
        .await
        .unwrap();
        let original_id = identity::resolve_note(&mut conn, original_uri)
            .await
            .unwrap()
            .unwrap();
        let original_scope: (String, bool) = notes::table
            .find(&original_id)
            .select((notes::visibility, notes::reference_only))
            .first(&mut conn)
            .await
            .unwrap();
        assert_eq!(original_scope, ("home".into(), true));

        let old_row = old().first(&mut conn).await.unwrap();
        let restored = crate::server::posts::hydration::hydrate(
            &mut conn,
            vec![old_row],
            Some("quote_test_reader"),
        )
        .await
        .unwrap()
        .pop()
        .unwrap();
        assert_eq!(restored.text, "retained comment");
        let restored = restored.renote.unwrap();
        assert_eq!(restored.id, original_id);
        assert!(!restored.warning_only);
        assert_eq!(restored.excerpt, "target");
        assert_eq!(
            old().first::<NoteRow>(&mut conn).await.unwrap().renote_of,
            None
        );

        let edge_block = blocks::table.filter(
            blocks::blocker_id
                .eq(&author.account_id)
                .and(blocks::blocked_id.eq(&quoter.account_id)),
        );
        diesel::insert_into(blocks::table)
            .values((
                blocks::blocker_id.eq(&author.account_id),
                blocks::blocked_id.eq(&quoter.account_id),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        let old_row = old().first(&mut conn).await.unwrap();
        assert!(crate::server::posts::hydration::hydrate(
            &mut conn,
            vec![old_row],
            Some("quote_test_reader")
        )
        .await
        .unwrap()[0]
            .renote
            .is_none());
        diesel::delete(edge_block).execute(&mut conn).await.unwrap();
        create_note(&mut conn, &quoter, &quote, &quote, discover)
            .await
            .unwrap();
        let saved = notes::table
            .find(&id)
            .select((notes::renote_of, notes::text))
            .get_result::<(Option<String>, String)>(&mut conn)
            .await
            .unwrap();
        assert_eq!(saved, (Some(original_id.clone()), "comment".into()));

        let local_id = "quote-local-home";
        let local_uri = identity::note_uri(local_id, None);
        let mut local_quote = quote.clone();
        local_quote["id"] = json!("https://quoter.example/notes/local-home-quote");
        local_quote["_misskey_quote"] = json!(local_uri);
        local_quote["quoteUrl"] = json!(local_uri);
        // Model a known HOME original and comment-only delivery retained by
        // the old guard. No replay or new notification is needed to render it.
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq(local_id),
                notes::author_id.eq("quote_test_reader"),
                notes::audience_id.eq("quote_test_reader"),
                notes::text.eq("unlisted local original"),
                notes::request_id.eq(local_id),
                notes::visibility.eq("home"),
                notes::allow_quotes.eq(false),
                notes::local_author.eq(true),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        create_note(&mut conn, &quoter, &local_quote, &local_quote, discover)
            .await
            .unwrap();
        let local_quote_id = identity::resolve_note(&mut conn, local_quote["id"].as_str().unwrap())
            .await
            .unwrap()
            .unwrap();
        let local_comment = || {
            notes::table
                .find(&local_quote_id)
                .select(NoteRow::as_select())
        };
        let old_local = local_comment().first::<NoteRow>(&mut conn).await.unwrap();
        assert_eq!(old_local.renote_of, None);
        assert!(crate::server::posts::hydration::hydrate(
            &mut conn,
            vec![old_local],
            Some("quote_test_reader")
        )
        .await
        .unwrap()[0]
            .renote
            .is_none());
        diesel::update(notes::table.find(local_id))
            .set(notes::allow_quotes.eq(true))
            .execute(&mut conn)
            .await
            .unwrap();
        let old_local = local_comment().first(&mut conn).await.unwrap();
        let rendered = crate::server::posts::hydration::hydrate(
            &mut conn,
            vec![old_local],
            Some("quote_test_reader"),
        )
        .await
        .unwrap()
        .pop()
        .unwrap();
        assert_eq!(rendered.renote.unwrap().id, local_id);
        assert_eq!(
            local_comment()
                .first::<NoteRow>(&mut conn)
                .await
                .unwrap()
                .renote_of,
            None
        );

        let plain_uri = "https://quoter.example/notes/plain";
        let plain = json!({"id":plain_uri,"type":"Note","attributedTo":quoter.uri,"content":original_uri,"to":[public]});
        create_note(&mut conn, &quoter, &plain, &plain, discover)
            .await
            .unwrap();
        let plain_id = identity::resolve_note(&mut conn, plain_uri)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            notes::table
                .find(plain_id)
                .select(notes::renote_of)
                .get_result::<Option<String>>(&mut conn)
                .await
                .unwrap(),
            None
        );

        let stamp_uri = "https://original.example/stamps/quote";
        let stamped_uri = "https://quoter.example/notes/stamped";
        let stamped = json!({"id":stamped_uri,"type":"Note","attributedTo":quoter.uri,"content":"with stamp",
            "to":[public],"published":"2025-01-01T00:00:00Z","quote":original_uri,"quoteAuthorization":stamp_uri});
        let mut original = original;
        original["interactionPolicy"] = json!({"canQuote":{"manualApproval":[public]}});
        diesel::update(federation_objects::table.find(original_uri))
            .set(federation_objects::raw_json.eq(original))
            .execute(&mut conn)
            .await
            .unwrap();
        let old_row = old().first(&mut conn).await.unwrap();
        assert!(crate::server::posts::hydration::hydrate(
            &mut conn,
            vec![old_row],
            Some("quote_test_reader")
        )
        .await
        .unwrap()[0]
            .renote
            .is_none());
        let error = create_note(&mut conn, &quoter, &stamped, &stamped, discover)
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<Missing>().unwrap().kind(),
            ReferenceKind::QuoteAuthorization
        );

        let stamp = json!({"id":stamp_uri,"type":"QuoteAuthorization","attributedTo":author.uri,
            "interactingObject":stamped_uri,"interactionTarget":original_uri});
        let resolved = NoteSource::Delivery(reference::Resolution {
            notes: &[],
            attempted: &[ReferenceKind::QuoteAuthorization],
            authorization: Some(&stamp),
        });
        create_note(&mut conn, &quoter, &stamped, &stamped, resolved)
            .await
            .unwrap();
        let stamped_id = identity::resolve_note(&mut conn, stamped_uri)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            notes::table
                .find(stamped_id)
                .select(notes::renote_of)
                .get_result::<Option<String>>(&mut conn)
                .await
                .unwrap()
                .as_deref(),
            Some(original_id.as_str())
        );

        let forged_uri = "https://quoter.example/notes/forged";
        let mut forged = stamped.clone();
        forged["id"] = json!(forged_uri);
        create_note(&mut conn, &quoter, &forged, &forged, resolved)
            .await
            .unwrap();
        let id = identity::resolve_note(&mut conn, forged_uri)
            .await
            .unwrap()
            .unwrap();
        let saved = notes::table
            .find(id)
            .select((notes::renote_of, notes::text))
            .get_result::<(Option<String>, String)>(&mut conn)
            .await
            .unwrap();
        assert_eq!(saved, (None, format!("with stamp\n\n{original_uri}")));

        let new_stamp_uri = "https://original.example/stamps/after-create";
        let mut update = json!({"type":"Update","to":[public],"object":forged});
        update["object"]["updated"] = json!("2025-01-02T00:00:00Z");
        update["object"]["quoteAuthorization"] = json!(new_stamp_uri);
        let error = super::super::edits::update(&mut conn, &quoter, &update, Default::default())
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<Missing>().unwrap().kind(),
            ReferenceKind::QuoteAuthorization
        );
        let after_create = json!({"id":new_stamp_uri,"type":"QuoteAuthorization","attributedTo":author.uri,
            "interactingObject":forged_uri,"interactionTarget":original_uri});
        let allowed = reference::Resolution {
            notes: &[],
            attempted: &[ReferenceKind::QuoteAuthorization],
            authorization: Some(&after_create),
        };
        super::super::edits::update(&mut conn, &quoter, &update, allowed)
            .await
            .unwrap();
        let id = identity::resolve_note(&mut conn, forged_uri)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            notes::table
                .find(&id)
                .select(notes::renote_of)
                .get_result::<Option<String>>(&mut conn)
                .await
                .unwrap()
                .as_deref(),
            Some(original_id.as_str())
        );

        update["object"]["updated"] = json!("2025-01-03T00:00:00Z");
        let tombstone = json!({"id":new_stamp_uri,"type":"Tombstone"});
        super::super::edits::update(
            &mut conn,
            &quoter,
            &update,
            reference::Resolution {
                authorization: Some(&tombstone),
                ..allowed
            },
        )
        .await
        .unwrap();
        assert_eq!(
            notes::table
                .find(id)
                .select(notes::renote_of)
                .get_result::<Option<String>>(&mut conn)
                .await
                .unwrap(),
            None
        );

        diesel::update(notes::table.find(&original_id))
            .set(notes::visibility.eq("followers"))
            .execute(&mut conn)
            .await
            .unwrap();
        let restricted_uri = "https://quoter.example/notes/restricted";
        let mut restricted = stamped;
        restricted["id"] = json!(restricted_uri);
        let mut stamp = stamp;
        stamp["interactingObject"] = json!(restricted_uri);
        let resolved = NoteSource::Delivery(reference::Resolution {
            notes: &[],
            attempted: &[ReferenceKind::QuoteAuthorization],
            authorization: Some(&stamp),
        });
        create_note(&mut conn, &quoter, &restricted, &restricted, resolved)
            .await
            .unwrap();
        let id = identity::resolve_note(&mut conn, restricted_uri)
            .await
            .unwrap()
            .unwrap();
        let saved = notes::table
            .find(id)
            .select((notes::renote_of, notes::text))
            .get_result::<(Option<String>, String)>(&mut conn)
            .await
            .unwrap();
        assert_eq!(saved, (None, "with stamp".into()));

        // Finish in the same read-only mode as timeline hydration; all fixture writes roll back.
        #[expect(
            clippy::disallowed_methods,
            reason = "exercise PostgreSQL's read-only transaction mode after setting up the fixture"
        )]
        diesel_async::SimpleAsyncConnection::batch_execute(&mut conn, "SET TRANSACTION READ ONLY")
            .await
            .unwrap();
        let allowed = local_comment().first(&mut conn).await.unwrap();
        let hidden = old().first(&mut conn).await.unwrap();
        let cards = crate::server::posts::hydration::hydrate(
            &mut conn,
            vec![allowed, hidden],
            Some("quote_test_reader"),
        )
        .await
        .unwrap();
        assert_eq!(cards[0].renote.as_ref().unwrap().id, local_id);
        assert!(cards[1].renote.is_none());
        assert_eq!(
            local_comment()
                .first::<NoteRow>(&mut conn)
                .await
                .unwrap()
                .renote_of,
            None
        );
    }
}
