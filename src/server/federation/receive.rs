//! Domain changes after the HTTP signature and actor have been verified.
mod edits;
mod follow;
mod note;
mod reaction;

use super::super::{notifications, outbox};
use super::{
    actor::FederatedActor,
    db, identity, quote_handshake,
    reference::{self, Missing, ReferenceKind, Resolution},
};
use crate::server::schema::{
    accounts, federation_objects, federation_pending_replies, federation_receipts, notes,
    reactions, remote_attachments,
};
use anyhow::{anyhow, ensure, Context};
use diesel::{prelude::*, sql_types::Text};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
pub(super) use note::{create_note, NoteSource};
use note::{locally_followed, note_body, text_from_html};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::Url;
use uuid::Uuid;

const AUDIENCE_RECIPIENT_LIMIT: usize = 256;

fn object_id(value: &Value) -> anyhow::Result<&str> {
    value
        .as_str()
        .or_else(|| value.get("id").and_then(Value::as_str))
        .ok_or_else(|| anyhow!("activity object lacks id"))
}
fn same_origin(a: &Url, b: &Url) -> bool {
    a.origin() == b.origin()
}

async fn record(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
    id: &str,
) -> anyhow::Result<bool> {
    // Hash the canonical serialization without materializing it: a valid
    // document can approach the wire cap and the bytes are never used again.
    struct HashWriter(Sha256);
    impl std::io::Write for HashWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.update(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut hasher = HashWriter(Sha256::new());
    serde_json::to_writer(&mut hasher, activity)?;
    let digest = data_encoding::HEXLOWER.encode(&hasher.0.finalize());
    let inserted = diesel::insert_into(federation_receipts::table)
        .values((
            federation_receipts::activity_uri.eq(id),
            federation_receipts::actor_id.eq(&actor.account_id),
            federation_receipts::digest.eq(&digest),
        ))
        .on_conflict(federation_receipts::activity_uri)
        .do_nothing()
        .execute(conn)
        .await?;
    if inserted == 0 {
        #[derive(Queryable)]
        struct Receipt {
            actor_id: String,
            digest: String,
        }
        let existing = federation_receipts::table
            .filter(federation_receipts::activity_uri.eq(id))
            .select((federation_receipts::actor_id, federation_receipts::digest))
            .get_result::<Receipt>(conn)
            .await?;
        ensure!(
            existing.actor_id == actor.account_id && existing.digest == digest,
            "activity id reused with different content"
        );
    }
    Ok(inserted != 0)
}

async fn live(
    conn: &mut AsyncPgConnection,
    kind: &str,
    id: &str,
    payload: Value,
) -> anyhow::Result<()> {
    outbox::ensure_outbox_budget(conn)
        .await
        .map_err(|_| anyhow!(super::inbox::Retryable))?;
    outbox::emit_event(conn, kind, id, 1, payload)
        .await
        .map_err(|_| anyhow!(super::inbox::Retryable))?;
    Ok(())
}

/// Must only be called after cryptographic verification has bound `actor` to
/// the request. Receipt and mutation commit atomically.
pub(super) async fn receive(
    raw_actor: &Value,
    actor_uri: &Url,
    activity: &Value,
    resolution: Resolution<'_>,
) -> anyhow::Result<Option<FederatedActor>> {
    super::context::validate(activity)?;
    let id: Url = activity
        .get("id")
        .and_then(Value::as_str)
        .context("missing activity id")?
        .parse()?;
    let claimed: Url = activity
        .get("actor")
        .and_then(Value::as_str)
        .context("missing actor")?
        .parse()?;
    ensure!(
        &claimed == actor_uri && same_origin(&id, actor_uri),
        "activity actor or id origin mismatch"
    );

    let kind = activity
        .get("type")
        .and_then(Value::as_str)
        .context("missing activity type")?
        .to_owned();
    let object = object_id(activity.get("object").context("missing object")?)?.to_owned();
    let mut conn = db::connection()
        .await
        .map_err(|_| anyhow!(super::inbox::Retryable))?;

    (*conn)
        .transaction::<Option<FederatedActor>, anyhow::Error, _>(async move |conn| {
            ensure!(
                super::policy::allowed(conn, actor_uri, false).await?,
                "instance is blocked"
            );
            let mut owners: Vec<_> = resolution
                .notes
                .iter()
                .map(|fetched| fetched.owner.as_str())
                .filter(|owner| *owner != actor_uri.as_str())
                .collect();
            owners.sort_unstable();
            owners.dedup();
            let (before, after) =
                owners.split_at(owners.partition_point(|owner| *owner < actor_uri.as_str()));
            for owner in before {
                super::actor::lock_person(conn, owner).await?;
            }
            let actor = super::actor::store_person_in(conn, raw_actor, actor_uri).await?;
            for owner in after {
                super::actor::lock_person(conn, owner).await?;
            }
            super::policy::resume_responsive_peer(conn, actor_uri).await?;
            let pair_undo = follow::misskey_pair_undo(&actor.uri, activity);
            if !record(conn, &actor, activity, id.as_str()).await? {
                return Ok(None);
            }

            if matches!(
                kind.as_str(),
                "Create"
                    | "Update"
                    | "Announce"
                    | "Like"
                    | "EmojiReact"
                    | "EmojiReaction"
                    | "Add"
                    | "Remove"
                    | "QuoteRequest"
                    | "https://w3id.org/fep/044f#QuoteRequest"
            ) {
                let signer = accounts::table
                    .find(&actor.account_id)
                    .select(accounts::is_suspended)
                    .for_share()
                    .get_result::<bool>(conn)
                    .await?;
                ensure!(!signer, "actor is suspended");
            }

            if kind == "Create" || !resolution.notes.is_empty() {
                reference::lock_objects(conn, activity, resolution).await?;
            }

            for fetched in resolution.notes {
                // A fetched quote instrument must pass the request's target, signer and
                // audience checks before retaining even a reference-only copy.
                if quote_handshake::is_request(&kind) {
                    continue;
                }
                let import = conn
                    .transaction::<(), anyhow::Error, _>(async |conn| {
                        reference::store(conn, &actor, fetched).await
                    })
                    .await;
                if let Err(error) = import {
                    if !matches!(kind.as_str(), "Create" | "Update")
                        || super::inbox::is_retryable(&error)
                    {
                        return Err(error);
                    }
                }
            }

            match kind.as_str() {
                "Follow" => follow::follow(conn, &actor, activity, id.as_str(), &object).await?,
                k if quote_handshake::is_request(k) => {
                    quote_handshake::incoming(conn, &actor, activity, &object, resolution).await?
                }
                "Accept" | "Reject" if quote_handshake::is_request_response(activity, &object) => {
                    quote_handshake::response(conn, &actor, activity, &object, resolution).await?
                }
                "Accept" => follow::accept(conn, &actor, &object).await?,
                "Reject" => follow::reject(conn, &actor, &object).await?,
                "Undo" => undo(conn, &actor, &activity["object"], &object, pair_undo).await?,

                "Create" => {
                    create_note(
                        conn,
                        &actor,
                        activity,
                        &activity["object"],
                        NoteSource::Delivery(resolution),
                    )
                    .await?
                }

                "Update"
                    if matches!(
                        activity["object"]["type"].as_str(),
                        Some("Person" | "Application" | "Service")
                    ) =>
                {
                    ensure!(
                        object == actor.uri.as_str(),
                        "updated actor must own its profile"
                    );
                }
                "Update" if activity["object"]["type"] == "Note" => {
                    edits::update(conn, &actor, activity, resolution).await?
                }
                "Update" if activity["object"]["type"] == "Question" => {
                    super::question::update(conn, &actor, activity).await?;
                    edits::update(conn, &actor, activity, resolution).await?;
                }

                "Announce" => {
                    announce(
                        conn,
                        &actor,
                        activity,
                        id.as_str(),
                        &object,
                        resolution.discover(ReferenceKind::AnnounceTarget),
                    )
                    .await?
                }
                "Delete" => {
                    if !quote_handshake::withdraw(conn, &actor, &object).await? {
                        delete_note(conn, &actor, &object).await?;
                    }
                }
                "Add" | "Remove" => {
                    super::featured::change(
                        conn,
                        &actor,
                        activity,
                        &object,
                        id.as_str(),
                        resolution,
                    )
                    .await?
                }
                "Like" | "EmojiReact" | "EmojiReaction" => {
                    reaction::like(
                        conn,
                        &actor,
                        activity,
                        id.as_str(),
                        &object,
                        resolution.discover(ReferenceKind::ReactionTarget),
                    )
                    .await?
                }
                _ => anyhow::bail!("unsupported activity"),
            }
            reference::attach_waiting(conn, activity, resolution).await?;
            Ok(Some(actor))
        })
        .await
}
async fn undo(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    object: &Value,
    undone: &str,
    pair_undo: bool,
) -> anyhow::Result<()> {
    let embedded_target = if object.is_object() {
        let inner_actor = object.get("actor").and_then(Value::as_str);
        ensure!(
            inner_actor.is_none_or(|value| value == actor.uri.as_str()),
            "undo actor mismatch"
        );
        let target = object.get("object").map(object_id).transpose()?;
        let owned_id: Url = undone.parse()?;
        if inner_actor.is_some() && same_origin(&owned_id, &actor.uri) {
            object.get("type").and_then(Value::as_str).zip(target)
        } else {
            None
        }
    } else {
        None
    };

    let share = federation_objects::table
        .inner_join(notes::table.on(notes::id.eq(federation_objects::note_id)))
        .filter(federation_objects::object_uri.eq(undone))
        .filter(federation_objects::actor_id.eq(&actor.account_id))
        .filter(notes::pure_renote.eq(true))
        .select(notes::renote_of.assume_not_null())
        .first::<String>(conn)
        .await
        .optional()?;
    if let Some(share) = share {
        if object.is_object() {
            ensure!(
                object.get("type").and_then(Value::as_str) == Some("Announce"),
                "undo type mismatch"
            );
            if let Some(target) = object.get("object") {
                ensure!(
                    identity::resolve_note(conn, object_id(target)?)
                        .await?
                        .as_deref()
                        == Some(&share),
                    "undo target mismatch"
                );
            }
        }
        return delete_note(conn, actor, undone).await;
    }

    let reaction_target = match embedded_target {
        Some(("Like" | "EmojiReact" | "EmojiReaction", target)) => Some(target),
        _ => None,
    };
    if reaction::undo(conn, actor, undone, reaction_target).await? {
        return Ok(());
    }

    let follow_target = match embedded_target {
        Some(("Follow", target)) => Some(target),
        _ => None,
    };
    follow::undo(conn, actor, undone, follow_target, pair_undo).await
}

pub(super) fn addressed(value: &Value, field: &str) -> anyhow::Result<Vec<String>> {
    match value.get(field) {
        None => Ok(vec![]),
        Some(Value::String(s)) => Ok(vec![s.clone()]),
        Some(Value::Array(v)) if v.len() <= AUDIENCE_RECIPIENT_LIMIT => v
            .iter()
            .map(|v| v.as_str().map(str::to_owned).context("invalid address"))
            .collect(),
        _ => anyhow::bail!("invalid address list"),
    }
}
pub(super) fn audience(value: &Value, followers: Option<&Url>) -> anyhow::Result<&'static str> {
    let to = addressed(value, "to")?;
    let cc = addressed(value, "cc")?;
    ensure!(
        addressed(value, "bto")?.is_empty() && addressed(value, "bcc")?.is_empty(),
        "private addressing unsupported"
    );
    const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";
    if to.iter().any(|v| v == PUBLIC) {
        return Ok("public");
    }
    if cc.iter().any(|v| v == PUBLIC) {
        return Ok("home");
    }
    if followers.is_some_and(|f| to.iter().any(|v| v == f.as_str())) {
        return Ok("followers");
    }
    ensure!(!to.is_empty() || !cc.is_empty(), "missing audience");
    Ok("specified")
}
pub(in crate::server) const NOTE_HTML_BYTE_LIMIT: usize = 100_000;
pub(in crate::server) const NOTE_HTML_WIDTH: usize = 10_000;

async fn announce(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
    uri: &str,
    original: &str,
    discover: bool,
) -> anyhow::Result<()> {
    let visibility = audience(activity, actor.followers.as_ref())?;
    ensure!(
        matches!(visibility, "public" | "home"),
        "unsupported Announce audience"
    );
    let target = match identity::resolve_note(conn, original).await? {
        Some(id) => id,
        None => {
            ensure!(
                discover && locally_followed(conn, actor).await?,
                "announced object unavailable"
            );
            return Err(Missing::remote(original, ReferenceKind::AnnounceTarget)
                .context("unknown announced object")?
                .into());
        }
    };

    #[derive(QueryableByName)]
    struct Original {
        #[diesel(sql_type=Text)]
        source_visibility: String,
        #[diesel(sql_type=Text)]
        author_id: String,
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "FOR SHARE OF n locks only notes; Diesel locks every joined table"
    )]
    let eligible = diesel::sql_query("SELECT n.visibility AS source_visibility, n.author_id FROM notes n JOIN accounts a ON n.author_id=a.id WHERE n.id=$1
        AND n.deleted_at IS NULL AND n.visibility IN ('public','home') AND NOT n.pure_renote AND NOT a.is_suspended
        AND NOT federation_has_rule(a.host,'blocked')
        AND NOT EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((a.id,$2),($2,a.id)))
        AND (a.host IS NULL OR EXISTS(SELECT FROM follows f JOIN accounts local ON local.id=f.follower_id
            WHERE f.followee_id=$2 AND local.host IS NULL AND NOT local.is_suspended
            AND NOT EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((local.id,$2),($2,local.id),(local.id,a.id),(a.id,local.id)))))
        FOR SHARE OF n").bind::<Text,_>(&target).bind::<Text,_>(&actor.account_id)
        .get_result::<Original>(conn).await.optional()?;
    let source = eligible.context("announced object unavailable")?;
    let visibility = if source.source_visibility == "home" {
        "home"
    } else {
        visibility
    };
    if let Some(existing_id) = federation_objects::table
        .inner_join(notes::table.on(notes::id.eq(federation_objects::note_id)))
        .filter(federation_objects::object_uri.eq(uri))
        .select(notes::id)
        .first::<String>(conn)
        .await
        .optional()?
    {
        let matches = notes::table
            .find(&existing_id)
            .filter(notes::author_id.eq(&actor.account_id))
            .filter(notes::renote_of.eq(&target))
            .filter(notes::pure_renote.eq(true))
            .select(notes::id)
            .first::<String>(conn)
            .await
            .optional()?;
        ensure!(matches.is_some(), "Announce identity conflict");
        return Ok(());
    }

    let id = Uuid::now_v7().to_string();
    let published = activity["published"]
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|v| v.with_timezone(&chrono::Utc))
        .unwrap_or_else(chrono::Utc::now);
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq(&id),
            notes::author_id.eq(&actor.account_id),
            notes::audience_id.eq(&actor.account_id),
            notes::text.eq(""),
            notes::visibility.eq(visibility),
            notes::request_id.eq(uri),
            notes::created_at.eq(published),
            notes::renote_of.eq(&target),
            notes::pure_renote.eq(true),
            notes::local_author.eq(false),
        ))
        .execute(conn)
        .await?;
    diesel::insert_into(federation_objects::table)
        .values((
            federation_objects::object_uri.eq(uri),
            federation_objects::note_id.eq(&id),
            federation_objects::actor_id.eq(&actor.account_id),
            federation_objects::raw_json.eq(activity),
        ))
        .execute(conn)
        .await?;
    notifications::write::notify(
        conn,
        &source.author_id,
        &actor.account_id,
        "renote",
        Some(&target),
        "",
    )
    .await
    .map_err(|_| anyhow!(super::inbox::Retryable))?;
    live(
        conn,
        "note.created",
        &id,
        json!({"note_id":id,"author_id":actor.account_id,"audience_id":actor.account_id,
        "visibility":visibility,"author_local":false,"pure_renote":true}),
    )
    .await
}

async fn delete_note(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    object: &str,
) -> anyhow::Result<()> {
    let uri: Url = object.parse()?;
    ensure!(
        same_origin(&uri, &actor.uri),
        "delete object origin mismatch"
    );
    let id = federation_objects::table
        .filter(federation_objects::object_uri.eq(object))
        .filter(federation_objects::actor_id.eq(&actor.account_id))
        .select(federation_objects::note_id)
        .for_update()
        .first::<String>(conn)
        .await
        .optional()?
        .context("unknown or foreign object")?;

    #[derive(Queryable)]
    struct DeletedNote {
        pure_renote: bool,
        renote_of: Option<String>,
    }

    let deleted = diesel::update(
        notes::table
            .filter(notes::id.eq(&id))
            .filter(notes::deleted_at.is_null()),
    )
    .set((
        notes::deleted_at.eq(chrono::Utc::now()),
        notes::text.eq(""),
        notes::cw.eq(None::<String>),
        notes::version.eq(notes::version + 1),
    ))
    .returning((notes::pure_renote, notes::renote_of))
    .get_result::<DeletedNote>(conn)
    .await
    .optional()?;
    if let Some(deleted) = deleted {
        crate::server::profile_pins::note_deleted(conn, &actor.account_id, &id)
            .await
            .map_err(|_| super::inbox::Retryable)?;
        if let Some(original) = deleted.renote_of {
            notifications::write::retract_share_notice(
                conn,
                &id,
                &actor.account_id,
                deleted.pure_renote,
                &original,
            )
            .await
            .map_err(|_| anyhow!(super::inbox::Retryable))?;
        }
        diesel::delete(
            federation_pending_replies::table.filter(federation_pending_replies::note_id.eq(&id)),
        )
        .execute(conn)
        .await?;
        diesel::update(remote_attachments::table.filter(remote_attachments::note_id.eq(&id)))
            .set((
                remote_attachments::source_url.eq(None::<String>),
                remote_attachments::alt.eq(""),
            ))
            .execute(conn)
            .await?;

        let tombstone = json!({"id":object,"type":"Tombstone","formerType":"Note"});
        diesel::update(
            federation_objects::table
                .filter(federation_objects::object_uri.eq(object))
                .filter(federation_objects::actor_id.eq(&actor.account_id)),
        )
        .set(federation_objects::raw_json.eq(tombstone))
        .execute(conn)
        .await?;
        crate::server::note_history::clear(conn, &id).await?;
        diesel::delete(reactions::table.filter(reactions::note_id.eq(&id)))
            .execute(conn)
            .await?;
        live(
            conn,
            "note.deleted",
            &id,
            json!({"note_id":id,"author_id":actor.account_id}),
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod content_tests {
    use super::reaction::incoming_reaction;
    use super::*;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn announce_notice_survives_duplicates_until_the_last_undo() {
        use crate::server::schema::notifications as notices;
        use clap::Parser;

        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        diesel::insert_into(accounts::table)
            .values(
                [
                    ("announce_author", None),
                    ("announce_peer", Some("peer.example")),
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
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq("announce_original"),
                notes::author_id.eq("announce_author"),
                notes::audience_id.eq("announce_author"),
                notes::text.eq("original"),
                notes::visibility.eq("public"),
                notes::request_id.eq("original"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        let actor = FederatedActor {
            account_id: "announce_peer".into(),
            uri: "https://peer.example/actor".parse().unwrap(),
            inbox: "https://peer.example/inbox".parse().unwrap(),
            followers: None,
        };
        let original = identity::note_uri("announce_original", None);
        let [first, second] = ["https://peer.example/a/1", "https://peer.example/a/2"];
        let notices_for_author =
            || notices::table.filter(notices::account_id.eq("announce_author"));
        for uri in [first, first, second] {
            let activity = json!({"id":uri,"type":"Announce","actor":actor.uri,"object":original,
                "to":["https://www.w3.org/ns/activitystreams#Public"]});
            announce(&mut conn, &actor, &activity, uri, &original, false)
                .await
                .unwrap();
            let rows = notices_for_author()
                .select((notices::kind, notices::actor_id, notices::note_id))
                .load::<(String, String, Option<String>)>(&mut conn)
                .await
                .unwrap();
            assert_eq!(
                rows,
                [(
                    "renote".into(),
                    actor.account_id.clone(),
                    Some("announce_original".into())
                )]
            );
        }
        for (uri, remaining) in [(first, 1), (first, 1), (second, 0)] {
            undo(&mut conn, &actor, &json!(uri), uri, false)
                .await
                .unwrap();
            assert_eq!(
                notices_for_author()
                    .count()
                    .get_result::<i64>(&mut conn)
                    .await
                    .unwrap(),
                remaining
            );
        }
    }

    #[test]
    fn custom_reactions_scope_names_and_trust_only_the_issuer_icon() {
        let actor = Url::parse("https://one.example/users/cat").unwrap();
        let local = "https://lake.example";
        let mut emoji =
            super::super::super::emojis::tag("cat", "https://one.example", "image/webp");
        for kind in ["Like", "EmojiReact", "EmojiReaction"] {
            let activity = json!({"type":kind, "content":":cat:", "tag":[emoji]});
            let (key, icon) = incoming_reaction(&activity, &actor, local).unwrap();
            assert_eq!(key, ":cat@one.example:");
            assert_eq!(
                icon.unwrap().as_str(),
                "https://one.example/emoji-icons/cat"
            );
        }

        emoji["id"] = json!("https://another.example/emojis/cat");
        let activity = json!({"type":"Like", "content":":cat:", "tag":emoji});
        assert_eq!(
            incoming_reaction(&activity, &actor, local).unwrap(),
            (":cat@another.example:".into(), None)
        );
        let unknown = json!({"type":"Like", "_misskey_reaction":":cat:"});
        assert_eq!(
            incoming_reaction(&unknown, &actor, local).unwrap(),
            (":cat@one.example:".into(), None)
        );
        for (raw, expected) in [
            (json!({"type":"Like"}), "❤️"),
            (json!({"type":"EmojiReaction", "name":"👍"}), "👍"),
            (
                json!({"type":"Like", "_misskey_reaction":":cat@another.example:", "content":":cat:"}),
                ":cat@another.example:",
            ),
            (
                json!({"type":"EmojiReact", "content":":cat:"}),
                ":cat@one.example:",
            ),
        ] {
            assert_eq!(
                incoming_reaction(&raw, &actor, local).unwrap(),
                (expected.into(), None)
            );
        }
        assert!(incoming_reaction(
            &json!({"type":"Like", "content":":cat@one.example/path:"}),
            &actor,
            local,
        )
        .is_err());
        assert!(incoming_reaction(
            &json!({"type":"EmojiReact", "content":":dog:", "tag":[emoji]}),
            &actor,
            local
        )
        .is_err());
        let local_tag = super::super::super::emojis::tag("cat", local, "image/webp");
        let local_reaction = json!({"type":"Like", "content":":cat:", "tag":[local_tag]});
        assert_eq!(
            incoming_reaction(&local_reaction, &actor, local).unwrap(),
            (":cat:".into(), None)
        );
    }

    #[test]
    fn only_explicit_remote_mfm_is_parsed_as_markup() {
        let note = json!({"content": "<p>$[spin literal]</p>"});
        assert_eq!(
            note_body(note.as_object().unwrap()).unwrap(),
            ("$[spin literal]".to_owned(), false)
        );

        for media_type in ["text/markdown", "text/html", "text/plain"] {
            let note = json!({
                "content": "<p>$[spin literal] :cat:</p>",
                "source": {"mediaType":media_type,"content":"$[spin source]"},
                "_misskey_content": "$[spin legacy]",
                "tag":[{"type":"Emoji","name":":cat:"}]
            });
            assert_eq!(
                note_body(note.as_object().unwrap()).unwrap(),
                ("$[spin literal] :cat:".to_owned(), false)
            );
        }

        let note = json!({"content":"<p>fallback</p>", "_misskey_content":"$[spin legacy]"});
        assert_eq!(
            note_body(note.as_object().unwrap()).unwrap(),
            ("fallback".to_owned(), false)
        );
        let incomplete = json!({
            "source":{"mediaType":"text/x.misskeymarkdown"},
            "content":"<p>fallback</p>",
            "_misskey_content":"$[spin legacy]"
        });
        assert_eq!(
            note_body(incomplete.as_object().unwrap()).unwrap(),
            ("fallback".to_owned(), false)
        );

        let direct = json!({"mediaType":"text/x.misskeymarkdown","content":"$[spin direct]"});
        assert_eq!(
            note_body(direct.as_object().unwrap()).unwrap(),
            ("$[spin direct]".to_owned(), true)
        );
        let conflict = json!({
            "mediaType":"text/x.misskeymarkdown",
            "content":"<p>fallback</p>",
            "source":{"mediaType":"text/markdown","content":"$[spin source]"}
        });
        assert_eq!(
            note_body(conflict.as_object().unwrap()).unwrap(),
            ("fallback".to_owned(), false)
        );
        let note = json!({"source": {"mediaType": "text/x.misskeymarkdown", "content": "$[spin a]"}, "_misskey_content": "legacy"});
        assert_eq!(
            note_body(note.as_object().unwrap()).unwrap(),
            ("$[spin a]".to_owned(), true)
        );
    }
}
