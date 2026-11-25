//! Domain changes after the HTTP signature and actor have been verified.
use super::super::posts;
use super::{
    actor::FederatedActor,
    db, identity, origin,
    reference::{self, Missing, ReferenceKind, Resolution},
};
use anyhow::{anyhow, ensure, Context};
use diesel::{
    prelude::*,
    sql_types::{Bool, Jsonb, Text},
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::Url;
use uuid::Uuid;

#[derive(QueryableByName)]
struct Id {
    #[diesel(sql_type=Text)]
    id: String,
}

fn object_id(value: &Value) -> anyhow::Result<&str> {
    value
        .as_str()
        .or_else(|| value.get("id").and_then(Value::as_str))
        .ok_or_else(|| anyhow!("activity object lacks id"))
}
fn same_origin(a: &Url, b: &Url) -> bool {
    a.origin() == b.origin()
}
async fn local_id(conn: &mut AsyncPgConnection, uri: &str) -> anyhow::Result<String> {
    let base = origin();
    if let Some(old) = identity::path_id(uri, &base, "/users/") {
        return Ok(identity::imported_user(conn, old)
            .await?
            .context("not a migrated local actor")?
            .0);
    }
    let id = identity::path_id(uri, &base, "/ap/actors/").context("not a local actor")?;
    Ok(diesel::sql_query(
        "SELECT id FROM accounts WHERE id=$1 AND host IS NULL AND NOT is_suspended AND NOT EXISTS(SELECT 1 FROM federation_local_keys WHERE account_id=$1 AND misskey_id IS NOT NULL)",
    )
    .bind::<Text, _>(id)
    .get_result::<Id>(conn)
    .await?
    .id)
}
fn misskey_pair_undo(actor: &Url, activity: &Value) -> bool {
    let Some(object) = activity
        .get("object")
        .filter(|v| v["type"] == "Follow" && v["actor"].as_str() == Some(actor.as_str()))
    else {
        return false;
    };
    let Some(id) = object["id"].as_str() else {
        return false;
    };
    let origin = actor.origin().ascii_serialization();
    let Some(follower) = identity::path_id(actor.as_str(), &origin, "/users/") else {
        return false;
    };
    activity["type"] == "Undo"
        && identity::path_id(id, &origin, &format!("/follows/{follower}/")).is_some()
}

async fn record(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
    id: &str,
) -> anyhow::Result<bool> {
    let digest = data_encoding::HEXLOWER.encode(&Sha256::digest(serde_json::to_vec(activity)?));
    let inserted = diesel::sql_query("INSERT INTO federation_receipts(activity_uri,actor_id,digest) VALUES($1,$2,$3) ON CONFLICT(activity_uri) DO NOTHING")
        .bind::<Text,_>(id).bind::<Text,_>(&actor.account_id).bind::<Text,_>(&digest).execute(conn).await?;
    if inserted == 0 {
        #[derive(QueryableByName)]
        struct Owner {
            #[diesel(sql_type=Text)]
            actor_id: String,
            #[diesel(sql_type=Text)]
            digest: String,
        }
        let existing = diesel::sql_query(
            "SELECT actor_id, digest FROM federation_receipts WHERE activity_uri=$1",
        )
        .bind::<Text, _>(id)
        .get_result::<Owner>(conn)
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
    posts::ensure_outbox_budget(conn)
        .await
        .map_err(|_| anyhow!(super::inbox::Retryable))?;
    posts::emit_event(conn, kind, id, 1, payload)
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
) -> anyhow::Result<()> {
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
        .transaction::<(), anyhow::Error, _>(async move |conn| {
            ensure!(
                super::policy::allowed(conn, actor_uri, false).await?,
                "instance is blocked"
            );
            if let Resolution::Available(fetched) = resolution {
                if fetched.owner.as_str() < actor_uri.as_str() {
                    super::actor::lock_person(conn, fetched.owner.as_str()).await?;
                }
            }
            let actor = super::actor::store_person_in(conn, raw_actor.clone(), actor_uri).await?;
            super::policy::resume_responsive_peer(conn, actor_uri).await?;
            let pair_undo = misskey_pair_undo(&actor.uri, activity);
            if !record(conn, &actor, activity, id.as_str()).await? {
                return Ok(());
            }

            if matches!(
                kind.as_str(),
                "Create" | "Update" | "Announce" | "Like" | "EmojiReact"
            ) {
                #[derive(QueryableByName)]
                struct Active {
                    #[diesel(sql_type=Bool)]
                    is_suspended: bool,
                }
                let signer =
                    diesel::sql_query("SELECT is_suspended FROM accounts WHERE id=$1 FOR SHARE")
                        .bind::<Text, _>(&actor.account_id)
                        .get_result::<Active>(conn)
                        .await?;
                ensure!(!signer.is_suspended, "actor is suspended");
            }
            if let Resolution::Available(fetched) = resolution {
                if fetched.owner.as_str() > actor_uri.as_str() {
                    super::actor::lock_person(conn, fetched.owner.as_str()).await?;
                }
            }

            if kind == "Create" || matches!(resolution, Resolution::Available(_)) {
                reference::lock_objects(conn, activity, resolution).await?;
            }

            if let Resolution::Available(fetched) = resolution {
                let import = conn
                    .transaction::<(), anyhow::Error, _>(async |conn| {
                        reference::store(conn, &actor, fetched).await
                    })
                    .await;
                if let Err(error) = import {
                    if kind != "Create" || super::inbox::is_retryable(&error) {
                        return Err(error);
                    }
                }
            }

            match kind.as_str() {
                "Follow" => follow(conn, &actor, activity, id.as_str(), &object).await?,
                "Accept" => accept(conn, &actor, &object).await?,
                "Reject" => reject(conn, &actor, &object).await?,
                "Undo" => undo(conn, &actor, &activity["object"], &object, pair_undo).await?,

                "Create" => {
                    create_note(
                        conn,
                        &actor,
                        activity,
                        &activity["object"],
                        NoteSource::Delivery {
                            discover: matches!(resolution, Resolution::Discover),
                        },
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
                "Update" => super::question::update(conn, &actor, activity).await?,

                "Announce" => {
                    announce(
                        conn,
                        &actor,
                        activity,
                        id.as_str(),
                        &object,
                        matches!(resolution, Resolution::Discover),
                    )
                    .await?
                }
                "Delete" => delete_note(conn, &actor, &object).await?,
                "Like" | "EmojiReact" => like(conn, &actor, activity, id.as_str(), &object).await?,
                _ => anyhow::bail!("unsupported activity"),
            }
            reference::attach_waiting(conn, activity, resolution).await?;
            Ok(())
        })
        .await
}
async fn check_pair(conn: &mut AsyncPgConnection, first: &str, second: &str) -> anyhow::Result<()> {
    let accounts = diesel::sql_query(
        "SELECT id FROM accounts WHERE id IN ($1,$2) AND NOT is_suspended ORDER BY id FOR UPDATE",
    )
    .bind::<Text, _>(first)
    .bind::<Text, _>(second)
    .load::<Id>(conn)
    .await?;
    ensure!(accounts.len() == 2, "account unavailable");
    #[derive(QueryableByName)]
    struct Blocked {
        #[diesel(sql_type=Bool)]
        blocked: bool,
    }
    let blocked=diesel::sql_query("SELECT EXISTS(SELECT 1 FROM blocks WHERE (blocker_id=$1 AND blocked_id=$2) OR (blocker_id=$2 AND blocked_id=$1)) AS blocked")
        .bind::<Text,_>(first).bind::<Text,_>(second).get_result::<Blocked>(conn).await?;
    ensure!(!blocked.blocked, "follow denied");
    Ok(())
}
async fn follow(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
    id: &str,
    object: &str,
) -> anyhow::Result<()> {
    let target = local_id(conn, object).await?;
    check_pair(conn, &actor.account_id, &target).await?;
    let locked = crate::server::relationships::follow_approval_required(conn, &target).await?
        || super::policy::silenced(conn, &actor.uri).await?;
    if locked
        && !diesel::select(diesel::dsl::exists(
            crate::server::schema::follows::table.find((&actor.account_id, &target)),
        ))
        .get_result::<bool>(conn)
        .await?
    {
        let inserted = diesel::sql_query("INSERT INTO federation_follows(follower_id,followee_id,follow_uri,state) VALUES($1,$2,$3,'pending') ON CONFLICT (follower_id,followee_id) DO UPDATE SET follow_uri=EXCLUDED.follow_uri,request_id=DEFAULT WHERE federation_follows.state='pending' AND federation_follows.follow_uri IS DISTINCT FROM EXCLUDED.follow_uri")
            .bind::<Text,_>(&actor.account_id).bind::<Text,_>(&target).bind::<Text,_>(id).execute(conn).await?;
        if inserted > 0 {
            live(
                conn,
                "follow.request",
                &target,
                json!({"actor_id": actor.account_id,"target_id":target}),
            )
            .await?;
        }
        return Ok(());
    }

    let changed = diesel::sql_query("INSERT INTO federation_follows(follower_id,followee_id,follow_uri,state) VALUES($1,$2,$3,'accepted') ON CONFLICT (follower_id,followee_id) DO UPDATE SET state='accepted', follow_uri=EXCLUDED.follow_uri")
        .bind::<Text,_>(&actor.account_id).bind::<Text,_>(&target).bind::<Text,_>(id).execute(conn).await?;
    if changed == 0 {
        anyhow::bail!("duplicate follow with new activity id");
    }
    let inserted = diesel::sql_query(
        "INSERT INTO follows(follower_id,followee_id) VALUES($1,$2) ON CONFLICT DO NOTHING",
    )
    .bind::<Text, _>(&actor.account_id)
    .bind::<Text, _>(&target)
    .execute(conn)
    .await?;
    if inserted > 0 {
        posts::notify(conn, &target, &actor.account_id, "follow", None, "")
            .await
            .map_err(|_| anyhow!(super::inbox::Retryable))?;
    }

    let accept_id = format!("{}/ap/activities/{}", origin(), Uuid::now_v7());
    let local_actor = identity::actor(conn, &target).await?.uri;
    let response = json!({"@context":"https://www.w3.org/ns/activitystreams","id":accept_id,"type":"Accept","actor":local_actor,"object":activity});
    super::outgoing::delivery(conn, &accept_id, &target, actor.inbox.as_str(), response)
        .await
        .map_err(|_| anyhow!(super::inbox::Retryable))?;
    live(
        conn,
        "follow.changed",
        &target,
        json!({"actor_id":actor.account_id,"target_id":target,"following":true}),
    )
    .await
}
async fn accept(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    follow_uri: &str,
) -> anyhow::Result<()> {
    #[derive(QueryableByName)]
    struct Request {
        #[diesel(sql_type=Text)]
        follower_id: String,
    }
    let request = diesel::sql_query("SELECT f.follower_id FROM federation_follows f JOIN accounts a ON a.id=f.follower_id WHERE f.follow_uri=$1 AND f.followee_id=$2 AND f.state='pending' AND a.host IS NULL")
        .bind::<Text,_>(follow_uri).bind::<Text,_>(&actor.account_id).get_result::<Request>(conn).await.optional()?;
    let Some(request) = request else {
        return Ok(());
    };
    check_pair(conn, &request.follower_id, &actor.account_id).await?;
    let changed=diesel::sql_query("UPDATE federation_follows SET state='accepted' WHERE follow_uri=$1 AND followee_id=$2 AND state='pending'")
        .bind::<Text,_>(follow_uri).bind::<Text,_>(&actor.account_id).execute(conn).await?;
    ensure!(changed == 1, "follow no longer pending");
    diesel::sql_query(
        "INSERT INTO follows(follower_id,followee_id,with_replies) SELECT follower_id,followee_id,with_replies FROM federation_follows WHERE follower_id=$1 AND followee_id=$2 ON CONFLICT DO NOTHING",
    )
    .bind::<Text, _>(&request.follower_id)
    .bind::<Text, _>(&actor.account_id)
    .execute(conn)
    .await?;
    live(
        conn,
        "follow.changed",
        &request.follower_id,
        json!({"actor_id":request.follower_id,"target_id":actor.account_id,"following":true}),
    )
    .await
}
async fn reject(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    follow_uri: &str,
) -> anyhow::Result<()> {
    use crate::server::schema::{accounts, federation_follows as requests, follows};
    let filter = || {
        requests::table
            .filter(requests::follow_uri.eq(follow_uri))
            .filter(requests::followee_id.eq(&actor.account_id))
    };
    let Some(follower) = filter()
        .select(requests::follower_id)
        .first::<String>(conn)
        .await
        .optional()?
    else {
        return Ok(());
    };

    let local = accounts::table
        .find(&follower)
        .select(accounts::host.is_null())
        .first::<bool>(conn)
        .await?;
    ensure!(local, "request must originate locally");
    posts::lock_relationship(conn, &follower, &actor.account_id)
        .await
        .map_err(|_| anyhow!(super::inbox::Retryable))?;
    if diesel::delete(filter()).execute(conn).await? == 0 {
        return Ok(());
    }
    let affected = diesel::delete(follows::table.find((&follower, &actor.account_id)))
        .execute(conn)
        .await?;
    live(
        conn,
        if affected > 0 {
            "follow.changed"
        } else {
            "follow.request"
        },
        &follower,
        json!({"actor_id":follower,"target_id":actor.account_id}),
    )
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

    let share=diesel::sql_query("SELECT n.renote_of AS id FROM federation_objects o JOIN notes n ON n.id=o.note_id WHERE o.object_uri=$1 AND o.actor_id=$2 AND n.pure_renote")
        .bind::<Text,_>(undone).bind::<Text,_>(&actor.account_id).get_result::<Id>(conn).await.optional()?;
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
                        == Some(&share.id),
                    "undo target mismatch"
                );
            }
        }
        return delete_note(conn, actor, undone).await;
    }

    let imported_note = match embedded_target {
        Some(("Like" | "EmojiReact", target)) => identity::resolve_note(conn, target).await?,
        _ => None,
    };
    let reaction = diesel::sql_query("DELETE FROM federation_reactions WHERE actor_id=$2 AND (activity_uri=$1 AND ($3 IS NULL OR note_id=$3) OR activity_uri IS NULL AND note_id=$3 AND NOT EXISTS (SELECT FROM federation_reactions known WHERE known.activity_uri=$1)) RETURNING note_id AS id")
        .bind::<Text,_>(undone).bind::<Text,_>(&actor.account_id).bind::<diesel::sql_types::Nullable<Text>, _>(imported_note).get_result::<Id>(conn).await.optional()?;
    if let Some(reaction) = reaction {
        diesel::sql_query("DELETE FROM reactions WHERE note_id=$1 AND account_id=$2")
            .bind::<Text, _>(&reaction.id)
            .bind::<Text, _>(&actor.account_id)
            .execute(conn)
            .await?;
        return live(
            conn,
            "reaction.changed",
            &reaction.id,
            json!({"note_id":reaction.id,"actor_id":actor.account_id}),
        )
        .await;
    }

    let imported_followee = match embedded_target {
        Some(("Follow", target)) => Some(local_id(conn, target).await?),
        _ => None,
    };
    let row = revoke_follow_request(
        conn,
        &actor.account_id,
        undone,
        imported_followee.as_deref(),
        pair_undo,
    )
    .await?;
    if row.is_none() && pair_undo {
        return Ok(());
    }
    let followee = row.context("unknown activity to undo")?;
    diesel::sql_query("DELETE FROM follows WHERE follower_id=$1 AND followee_id=$2")
        .bind::<Text, _>(&actor.account_id)
        .bind::<Text, _>(&followee)
        .execute(conn)
        .await?;
    live(
        conn,
        "follow.changed",
        &followee,
        json!({"actor_id":actor.account_id,"target_id":followee,"following":false}),
    )
    .await
}

async fn revoke_follow_request(
    conn: &mut AsyncPgConnection,
    follower: &str,
    undone: &str,
    followee: Option<&str>,
    pair_undo: bool,
) -> anyhow::Result<Option<String>> {
    #[derive(QueryableByName)]
    struct Follow {
        #[diesel(sql_type=Text)]
        followee_id: String,
    }
    let row = diesel::sql_query(
        "DELETE FROM federation_follows f WHERE f.follower_id=$2 AND (
            f.follow_uri=$1 AND ($3 IS NULL OR f.followee_id=$3)
            OR f.followee_id=$3 AND (f.follow_uri IS NULL AND f.state='accepted' OR $4)
                AND NOT EXISTS (SELECT FROM federation_follows known WHERE known.follow_uri=$1)
                AND NOT EXISTS (SELECT FROM federation_receipts known WHERE known.activity_uri=$1)
        ) RETURNING followee_id",
    )
    .bind::<Text, _>(undone)
    .bind::<Text, _>(follower)
    .bind::<diesel::sql_types::Nullable<Text>, _>(followee)
    .bind::<Bool, _>(pair_undo)
    .get_result::<Follow>(conn)
    .await
    .optional()?;
    Ok(row.map(|follow| follow.followee_id))
}

pub(super) fn addressed(value: &Value, field: &str) -> anyhow::Result<Vec<String>> {
    match value.get(field) {
        None => Ok(vec![]),
        Some(Value::String(s)) => Ok(vec![s.clone()]),
        Some(Value::Array(v)) if v.len() <= 256 => v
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

fn text_from_html(value: &str) -> anyhow::Result<String> {
    ensure!(value.len() <= NOTE_HTML_BYTE_LIMIT, "content too large");
    Ok(html2text::from_read(value.as_bytes(), NOTE_HTML_WIDTH)?
        .trim_end()
        .to_owned())
}
fn note_body(note: &serde_json::Map<String, Value>) -> anyhow::Result<(String, bool)> {
    let source = note.get("source").and_then(Value::as_object);
    let typed_body = source
        .filter(|source| source.contains_key("mediaType"))
        .unwrap_or(note);
    let mfm = typed_body
        .get("mediaType")
        .filter(|media_type| **media_type == super::note_content::MFM_MEDIA_TYPE)
        .and_then(|_| typed_body.get("content").and_then(Value::as_str));
    match mfm {
        Some(text) => Ok((text.to_owned(), true)),
        None => Ok((
            text_from_html(note.get("content").and_then(Value::as_str).unwrap_or(""))?,
            false,
        )),
    }
}

#[derive(QueryableByName)]
struct Present {
    #[diesel(sql_type=Bool)]
    present: bool,
}

async fn locally_followed(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
) -> anyhow::Result<bool> {
    Ok(diesel::sql_query("SELECT EXISTS(SELECT 1 FROM follows f JOIN accounts a ON a.id=f.follower_id WHERE f.followee_id=$1 AND a.host IS NULL AND NOT a.is_suspended AND NOT EXISTS(SELECT 1 FROM blocks b WHERE (b.blocker_id=a.id AND b.blocked_id=$1) OR (b.blocker_id=$1 AND b.blocked_id=a.id))) AS present")
        .bind::<Text,_>(&actor.account_id).get_result::<Present>(conn).await?.present)
}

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
    }
    let eligible = diesel::sql_query("SELECT n.visibility AS source_visibility FROM notes n JOIN accounts a ON n.author_id=a.id WHERE n.id=$1
        AND n.deleted_at IS NULL AND n.visibility IN ('public','home') AND NOT n.pure_renote AND NOT a.is_suspended
        AND NOT federation_has_rule(a.host,'blocked')
        AND NOT EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((a.id,$2),($2,a.id)))
        AND (a.host IS NULL OR EXISTS(SELECT FROM follows f JOIN accounts local ON local.id=f.follower_id
            WHERE f.followee_id=$2 AND local.host IS NULL AND NOT local.is_suspended
            AND NOT EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((local.id,$2),($2,local.id),(local.id,a.id),(a.id,local.id)))))
        FOR SHARE OF n").bind::<Text,_>(&target).bind::<Text,_>(&actor.account_id)
        .get_result::<Original>(conn).await.optional()?;
    let visibility = match eligible {
        Some(source) if source.source_visibility == "home" => "home",
        Some(_) => visibility,
        None => anyhow::bail!("announced object unavailable"),
    };
    if let Some(existing) = diesel::sql_query("SELECT n.id FROM federation_objects o JOIN notes n ON n.id=o.note_id WHERE o.object_uri=$1")
        .bind::<Text,_>(uri).get_result::<Id>(conn).await.optional()? {
        let matches=diesel::sql_query("SELECT id FROM notes WHERE id=$1 AND author_id=$2 AND renote_of=$3 AND pure_renote")
            .bind::<Text,_>(&existing.id).bind::<Text,_>(&actor.account_id).bind::<Text,_>(&target).get_result::<Id>(conn).await.optional()?;
        ensure!(matches.is_some(),"Announce identity conflict");
        return Ok(());
    }

    let id = Uuid::now_v7().to_string();
    let published = activity["published"]
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|v| v.with_timezone(&chrono::Utc))
        .unwrap_or_else(chrono::Utc::now);
    diesel::sql_query("INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id,created_at,renote_of,pure_renote,local_author)
        VALUES($1,$2,$2,'',$3,$4,$5,$6,true,false)")
        .bind::<Text,_>(&id).bind::<Text,_>(&actor.account_id).bind::<Text,_>(visibility)
        .bind::<Text,_>(uri).bind::<diesel::sql_types::Timestamptz,_>(published).bind::<Text,_>(&target).execute(conn).await?;
    diesel::sql_query(
        "INSERT INTO federation_objects(object_uri,note_id,actor_id,raw_json) VALUES ($1,$2,$3,$4)",
    )
    .bind::<Text, _>(uri)
    .bind::<Text, _>(&id)
    .bind::<Text, _>(&actor.account_id)
    .bind::<Jsonb, _>(activity)
    .execute(conn)
    .await?;
    live(
        conn,
        "note.created",
        &id,
        json!({"note_id":id,"author_id":actor.account_id,"audience_id":actor.account_id,
        "visibility":visibility,"author_local":false,"pure_renote":true}),
    )
    .await
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum NoteSource {
    Delivery { discover: bool },
    Reference,
}

pub(super) async fn create_note(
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
        && super::question::receive_vote(conn, actor, activity).await?
    {
        return Ok(());
    }

    let object_visibility = audience(object, actor.followers.as_ref())?;
    let activity_visibility = audience(activity, actor.followers.as_ref())?;
    let visibility = if object_visibility == "specified" || activity_visibility == "specified" {
        "specified"
    } else if object_visibility == "followers" || activity_visibility == "followers" {
        "followers"
    } else if object_visibility == "home"
        || activity_visibility == "home"
        || super::policy::silenced(conn, &actor.uri).await?
    {
        "home"
    } else {
        "public"
    };

    let reference = source == NoteSource::Reference;
    ensure!(
        !reference || matches!(visibility, "public" | "home"),
        "reference visibility restricted"
    );
    let followed = !reference && locally_followed(conn, actor).await?;
    let object_addresses = [addressed(object, "to")?, addressed(object, "cc")?].concat();
    let activity_addresses = [addressed(activity, "to")?, addressed(activity, "cc")?].concat();
    let direct = if visibility == "specified" {
        let shared = object_addresses
            .iter()
            .filter(|a| activity_addresses.contains(a))
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        ensure!(shared.len() <= 32, "too many specified recipients");
        let accounts = crate::server::direct::addressed_accounts(
            conn,
            &shared.into_iter().collect::<Vec<_>>(),
            &actor.account_id,
        )
        .await?;
        ensure!(
            accounts.iter().any(|a| a.local),
            "no addressed local account"
        );
        accounts.into_iter().map(|a| a.id).collect::<Vec<_>>()
    } else {
        vec![]
    };

    let mut mention_ids = Vec::<String>::new();
    let mut legacy_mentions = Vec::<String>::new();
    if let Some(tags) = note.get("tag").and_then(Value::as_array) {
        ensure!(tags.len() <= 256, "too many tags");
        let base = origin();
        for tag in tags {
            if tag.get("type").and_then(Value::as_str) != Some("Mention") {
                continue;
            }
            if let Some(href) = tag.get("href").and_then(Value::as_str) {
                if object_addresses.iter().any(|v| v == href)
                    && activity_addresses.iter().any(|v| v == href)
                {
                    if let Some(id) = identity::path_id(href, &base, "/ap/actors/") {
                        mention_ids.push(id.to_owned());
                    } else if let Some(id) = identity::path_id(href, &base, "/users/") {
                        legacy_mentions.push(id.to_owned());
                    }
                }
            }
        }
    }

    mention_ids.sort();
    mention_ids.dedup();
    legacy_mentions.sort();
    legacy_mentions.dedup();
    ensure!(
        mention_ids.len() + legacy_mentions.len() <= 32,
        "too many local mentions"
    );

    let mut mentions=diesel::sql_query("SELECT a.id FROM accounts a LEFT JOIN federation_local_keys k ON k.account_id=a.id WHERE ((k.misskey_id IS NULL AND a.id=ANY($1)) OR k.misskey_id=ANY($4)) AND a.host IS NULL AND NOT a.is_suspended AND NOT EXISTS(SELECT 1 FROM blocks b WHERE (b.blocker_id=a.id AND b.blocked_id=$2) OR (b.blocker_id=$2 AND b.blocked_id=a.id)) AND ($3<>'followers' OR EXISTS(SELECT 1 FROM follows WHERE follower_id=a.id AND followee_id=$2))")
        .bind::<diesel::sql_types::Array<Text>,_>(&mention_ids).bind::<Text,_>(&actor.account_id).bind::<Text,_>(visibility).bind::<diesel::sql_types::Array<Text>,_>(&legacy_mentions).load::<Id>(conn).await?;
    if visibility == "specified" {
        mentions.retain(|m| direct.contains(&m.id));
        for recipient in &direct {
            if !mentions.iter().any(|m| m.id == *recipient) {
                mentions.push(Id {
                    id: recipient.clone(),
                });
            }
        }
    }

    let (mut text, is_mfm) = note_body(note)?;
    let quoted = super::quotes::incoming(conn, object, &actor.account_id, &mut text).await?;
    ensure!(text.chars().count() <= 5000, "note text too long");
    let cw = note
        .get("summary")
        .and_then(Value::as_str)
        .map(text_from_html)
        .transpose()?;
    #[derive(QueryableByName)]
    struct Existing {
        #[diesel(sql_type=Text)]
        actor_id: String,
        #[diesel(sql_type=Text)]
        id: String,
        #[diesel(sql_type=Bool)]
        promotable: bool,
        #[diesel(sql_type=Bool)]
        same_structure: bool,
    }

    let existing = diesel::sql_query(
        "SELECT o.actor_id, n.id, n.reference_only AND n.deleted_at IS NULL AS promotable,
        (o.raw_json->>'type') IS NOT DISTINCT FROM $2
            AND (o.raw_json->>'inReplyTo') IS NOT DISTINCT FROM $3 AS same_structure
        FROM federation_objects o JOIN notes n ON n.id=o.note_id WHERE o.object_uri=$1",
    )
    .bind::<Text, _>(uri.as_str())
    .bind::<diesel::sql_types::Nullable<Text>, _>(object["type"].as_str())
    .bind::<diesel::sql_types::Nullable<Text>, _>(object["inReplyTo"].as_str())
    .get_result::<Existing>(conn)
    .await
    .optional()?;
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

    let parent = match note.get("inReplyTo").and_then(Value::as_str) {
        Some(parent) => identity::resolve_note(conn, parent).await?,
        None => None,
    };
    if let Some(id) = &parent {
        use crate::server::schema::notes;
        let parent_visibility = notes::table
            .find(id)
            .select(notes::visibility)
            .first::<String>(conn)
            .await?;
        ensure!(
            existing.as_ref().is_none_or(|n| &n.id != id)
                && posts::can_view_note_with(conn, Some(&actor.account_id), id)
                    .await
                    .map_err(|_| anyhow!(super::inbox::Retryable))?,
            "reply parent unavailable"
        );

        if parent_visibility == "specified" {
            let members = crate::server::direct::participants(conn, id).await?;
            ensure!(
                visibility == "specified"
                    && members.contains(&actor.account_id)
                    && direct.iter().all(|a| members.contains(a)),
                "reply exceeds original audience"
            );
        }
        ensure!(
            parent_visibility != "followers" || visibility == "followers",
            "unsupported reply audience"
        );
    }

    let mut reply_author = if let Some(parent_id) = &parent {
        diesel::sql_query("SELECT a.id FROM notes n JOIN accounts a ON a.id=n.author_id WHERE n.id=$1 AND a.host IS NULL AND NOT a.is_suspended AND n.deleted_at IS NULL AND (n.visibility<>'followers' OR n.author_id=$2 OR n.audience_id=$2 OR EXISTS(SELECT 1 FROM follows WHERE follower_id=$2 AND followee_id=n.audience_id)) AND ($3<>'followers' OR EXISTS(SELECT 1 FROM follows WHERE follower_id=a.id AND followee_id=$2)) AND NOT EXISTS(SELECT 1 FROM blocks b WHERE (b.blocker_id=a.id AND b.blocked_id=$2) OR (b.blocker_id=$2 AND b.blocked_id=a.id))")
            .bind::<Text,_>(parent_id).bind::<Text,_>(&actor.account_id).bind::<Text,_>(visibility).get_result::<Id>(conn).await.optional()?.map(|r|r.id)
    } else {
        None
    };
    if visibility == "specified" {
        reply_author = reply_author.filter(|a| direct.contains(a));
    }

    let local_quote = if let Some(id) = quoted
        .as_ref()
        .filter(|_| matches!(visibility, "public" | "home"))
    {
        diesel::sql_query("SELECT EXISTS(SELECT FROM notes n JOIN accounts a ON a.id=n.author_id WHERE n.id=$1 AND a.host IS NULL) AS present")
            .bind::<Text,_>(id).get_result::<Present>(conn).await?.present
    } else {
        false
    };
    ensure!(
        reference || followed || !mentions.is_empty() || reply_author.is_some() || local_quote,
        "no eligible local recipient"
    );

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
        diesel::sql_query("INSERT INTO notes(id,author_id,audience_id,text,cw,visibility,reply_to,request_id,created_at,is_mfm,renote_of,local_author,reference_only) VALUES($1,$2,$2,$3,$4,$5,$6,$7,$8,$9,$10,false,$11)")
        .bind::<Text,_>(&id).bind::<Text,_>(&actor.account_id).bind::<Text,_>(&text).bind::<diesel::sql_types::Nullable<Text>,_>(&cw)
        .bind::<Text,_>(visibility).bind::<diesel::sql_types::Nullable<Text>,_>(&parent).bind::<Text,_>(uri.as_str())
        .bind::<diesel::sql_types::Timestamptz,_>(published).bind::<Bool,_>(is_mfm).bind::<diesel::sql_types::Nullable<Text>,_>(&quoted)
            .bind::<Bool,_>(reference).execute(conn).await?;
        diesel::sql_query("INSERT INTO federation_objects(object_uri,note_id,actor_id,raw_json) VALUES($1,$2,$3,$4)")
            .bind::<Text,_>(uri.as_str()).bind::<Text,_>(&id)
            .bind::<Text,_>(&actor.account_id).bind::<Jsonb,_>(object).execute(conn).await?;
    }

    if let Some((parent_uri, _)) = pending {
        reference::waiting(conn, &id, parent_uri).await?;
    }
    if !direct.is_empty() {
        crate::server::direct::store(conn, &id, &direct).await?;
    }
    if !promoted {
        if object["type"] == "Question" {
            super::question::create(conn, &id, object).await?;
        }
        diesel::sql_query("SELECT capture_remote_attachments($1, $2)")
            .bind::<Text, _>(&id)
            .bind::<Jsonb, _>(object)
            .execute(conn)
            .await?;
    }

    if reference {
        return Ok(());
    }

    if let Some(author) = reply_author.as_deref() {
        posts::notify(conn, author, &actor.account_id, "reply", Some(&id), "")
            .await
            .map_err(|_| anyhow!(super::inbox::Retryable))?;
    }

    for mention in mentions {
        diesel::sql_query(
            "INSERT INTO note_mentions(note_id,account_id) VALUES($1,$2) ON CONFLICT DO NOTHING",
        )
        .bind::<Text, _>(&id)
        .bind::<Text, _>(&mention.id)
        .execute(conn)
        .await?;
        if reply_author.as_deref() != Some(mention.id.as_str()) {
            posts::notify(
                conn,
                &mention.id,
                &actor.account_id,
                "mention",
                Some(&id),
                "",
            )
            .await
            .map_err(|_| anyhow!(super::inbox::Retryable))?;
        }
    }
    live(
        conn,
        "note.created",
        &id,
        json!({"note_id":id,"author_id":actor.account_id}),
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
    let id=diesel::sql_query("SELECT note_id AS id FROM federation_objects WHERE object_uri=$1 AND actor_id=$2 FOR UPDATE")
        .bind::<Text,_>(object).bind::<Text,_>(&actor.account_id).get_result::<Id>(conn).await.optional()?.context("unknown or foreign object")?.id;

    let changed=diesel::sql_query("UPDATE notes SET deleted_at=now(),text='',cw=NULL,version=version+1 WHERE id=$1 AND deleted_at IS NULL")
        .bind::<Text,_>(&id).execute(conn).await?;
    if changed > 0 {
        diesel::sql_query("DELETE FROM federation_pending_replies WHERE note_id=$1")
            .bind::<Text, _>(&id)
            .execute(conn)
            .await?;
        diesel::sql_query("UPDATE remote_attachments SET source_url=NULL, alt='' WHERE note_id=$1")
            .bind::<Text, _>(&id)
            .execute(conn)
            .await?;

        let tombstone = json!({"id":object,"type":"Tombstone","formerType":"Note"});
        diesel::sql_query(
            "UPDATE federation_objects SET raw_json=$2 WHERE object_uri=$1 AND actor_id=$3",
        )
        .bind::<Text, _>(object)
        .bind::<Jsonb, _>(tombstone)
        .bind::<Text, _>(&actor.account_id)
        .execute(conn)
        .await?;
        crate::server::note_history::clear(conn, &id).await?;
        diesel::sql_query("DELETE FROM reactions WHERE note_id=$1")
            .bind::<Text, _>(&id)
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
async fn like(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
    activity_id: &str,
    object: &str,
) -> anyhow::Result<()> {
    let id = identity::resolve_note(conn, object)
        .await?
        .context("unknown reaction object")?;
    #[derive(QueryableByName)]
    struct Visible {
        #[diesel(sql_type=Bool)]
        visible: bool,
    }
    let visible=diesel::sql_query("SELECT EXISTS(SELECT 1 FROM notes n JOIN accounts a ON a.id=n.author_id WHERE n.id=$1 AND n.deleted_at IS NULL AND NOT a.is_suspended AND n.visibility<>'specified' AND (n.visibility <> 'followers' OR n.author_id=$2 OR n.audience_id=$2 OR EXISTS (SELECT 1 FROM follows WHERE follower_id=$2 AND followee_id=n.audience_id)) AND NOT EXISTS(SELECT 1 FROM blocks WHERE (blocker_id=$2 AND blocked_id=n.author_id) OR (blocker_id=n.author_id AND blocked_id=$2))) AS visible")
        .bind::<Text,_>(&id).bind::<Text,_>(&actor.account_id).get_result::<Visible>(conn).await?;
    ensure!(visible.visible, "note is not visible to actor");

    let (emoji, icon) = incoming_reaction(activity, &actor.uri, &origin())?;
    if let Some(name) = crate::models::local_emoji_name(&emoji) {
        ensure!(
            super::super::emojis::registered(conn, name).await?,
            "unknown local Emoji"
        );
    }
    if let Some(url) = icon {
        use super::super::schema::remote_reaction_emojis as remote;
        diesel::insert_into(remote::table)
            .values((
                remote::reaction_key.eq(&emoji),
                remote::icon_id.eq(Uuid::new_v4().to_string()),
                remote::icon_url.eq(url.as_str()),
            ))
            .on_conflict(remote::reaction_key)
            .do_update()
            .set(remote::icon_url.eq(url.as_str()))
            .execute(conn)
            .await?;
    }
    diesel::sql_query("INSERT INTO reactions(note_id,account_id,emoji) VALUES($1,$2,$3) ON CONFLICT(note_id,account_id) DO UPDATE SET emoji=EXCLUDED.emoji")
        .bind::<Text,_>(&id).bind::<Text,_>(&actor.account_id).bind::<Text,_>(&emoji).execute(conn).await?;
    diesel::sql_query("INSERT INTO federation_reactions(note_id,actor_id,activity_uri) VALUES($1,$2,$3) ON CONFLICT(note_id,actor_id) DO UPDATE SET activity_uri=EXCLUDED.activity_uri")
        .bind::<Text,_>(&id).bind::<Text,_>(&actor.account_id).bind::<Text,_>(activity_id).execute(conn).await?;

    let author = diesel::sql_query("SELECT author_id AS id FROM notes WHERE id=$1")
        .bind::<Text, _>(&id)
        .get_result::<Id>(conn)
        .await?;
    posts::notify(
        conn,
        &author.id,
        &actor.account_id,
        "reaction",
        Some(&id),
        &emoji,
    )
    .await
    .map_err(|_| anyhow!(super::inbox::Retryable))?;
    live(
        conn,
        "reaction.changed",
        &id,
        json!({"note_id":id,"actor_id":actor.account_id}),
    )
    .await
}

fn incoming_reaction(
    activity: &Value,
    actor: &Url,
    local_origin: &str,
) -> anyhow::Result<(String, Option<Url>)> {
    let value = activity
        .get("content")
        .or_else(|| activity.get("_misskey_reaction"))
        .and_then(Value::as_str);
    let Some(value) = value else {
        ensure!(activity["type"] == "Like", "missing reaction content");
        return Ok(("❤️".into(), None));
    };
    ensure!(!value.is_empty() && value.len() <= 512, "invalid reaction");

    if let Some(name) = crate::models::local_emoji_name(value) {
        let emoji = match activity.get("tag") {
            None if activity["type"] == "Like"
                && activity["_misskey_reaction"].as_str() == Some(value) =>
            {
                let authority = &actor[url::Position::BeforeHost..url::Position::AfterPort];
                return Ok((format!(":{name}@{authority}:"), None));
            }
            Some(Value::Array(tags)) if tags.len() == 1 => &tags[0],
            Some(tag @ Value::Object(_)) => tag,
            _ => anyhow::bail!("missing Emoji tag"),
        };
        let label = emoji["name"].as_str().context("missing Emoji name")?;
        ensure!(
            emoji["type"] == "Emoji" && (label == name || label == value),
            "reaction tag mismatch"
        );
        ensure!(emoji["icon"]["type"] == "Image", "invalid Emoji icon");

        let icon: Url = emoji["icon"]["url"]
            .as_str()
            .context("missing icon")?
            .parse()?;
        ensure!(
            matches!(icon.scheme(), "http" | "https") && icon.host().is_some(),
            "invalid icon URL"
        );
        let identity: Option<Url> = emoji
            .get("id")
            .map(|id| {
                id.as_str()
                    .context("invalid Emoji identity")?
                    .parse()
                    .context("invalid Emoji identity")
            })
            .transpose()?;
        if let Some(id) = &identity {
            ensure!(
                id.host().is_some()
                    && matches!(id.scheme(), "https" | "http")
                    && id.username().is_empty()
                    && id.password().is_none(),
                "invalid Emoji authority"
            );
            if id.as_str() == format!("{local_origin}/emojis/{name}") {
                return Ok((value.to_owned(), None));
            }
        }

        let issuer = identity.as_ref().unwrap_or(actor);
        let authority = &issuer[url::Position::BeforeHost..url::Position::AfterPort];
        let trusted_icon = same_origin(issuer, actor).then_some(icon);
        return Ok((format!(":{name}@{authority}:"), trusted_icon));
    }
    let parsed = nyatilake_mfm::parse(value);
    ensure!(
        matches!(parsed.nodes.as_slice(), [nyatilake_mfm::Node::UnicodeEmoji(emoji)] if emoji == value),
        "expected a single emoji"
    );
    Ok((value.to_owned(), None))
}

#[cfg(test)]
mod content_tests {
    use super::*;

    #[test]
    fn custom_reactions_scope_names_and_trust_only_the_issuer_icon() {
        let actor = Url::parse("https://one.example/users/cat").unwrap();
        let local = "https://lake.example";
        let mut emoji =
            super::super::super::emojis::tag("cat", "https://one.example", "image/webp");
        for kind in ["Like", "EmojiReact"] {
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

#[cfg(test)]
mod follow_tests {
    use super::*;

    #[test]
    fn legacy_pair_undo_keeps_the_outer_id_opaque() {
        let actor = Url::parse("https://peer.test/users/source").unwrap();
        let pair = "https://peer.test/follows/source/target";
        let mut undo = json!({"type":"Undo","id":"https://peer.test/events/revoke?sequence=42","actor":actor.as_str(),
            "object":{"type":"Follow","id":pair,"actor":actor.as_str(),"object":"https://local.test/ap/actors/target"}});
        assert!(misskey_pair_undo(&actor, &undo));
        undo["object"]["id"] = json!("https://peer.test/follows/another/target");
        assert!(!misskey_pair_undo(&actor, &undo));
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn revoke_follow_keeps_opaque_ids_distinct_from_legacy_pair_ids() {
        use diesel_async::SimpleAsyncConnection;
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        conn.batch_execute(
            "INSERT INTO accounts(id,username,display_name,password_hash,host) VALUES
                ('follower','follower','Follower','!','peer.test'),
                ('target','target','Target','!',NULL),
                ('legacy','legacy','Legacy','!',NULL),
                ('imported','imported','Imported','!',NULL);
             INSERT INTO federation_follows(follower_id,followee_id,follow_uri,state) VALUES
                ('follower','target','https://peer.test/log;revision=9','accepted'),
                ('follower','legacy','https://peer.test/?event=current','pending'),
                ('follower','imported',NULL,'accepted');
             INSERT INTO federation_receipts(activity_uri,actor_id,digest)
                VALUES ('https://peer.test/follows/follower/old','follower','old');",
        )
        .await
        .unwrap();

        for (id, followee, pair_undo, expected) in [
            (
                "https://peer.test/log;revision=8",
                Some("target"),
                false,
                None,
            ),
            (
                "https://peer.test/log;revision=9",
                Some("target"),
                false,
                Some("target"),
            ),
            (
                "https://peer.test/follows/follower/old",
                Some("legacy"),
                true,
                None,
            ),
            (
                "https://peer.test/follows/follower/legacy",
                Some("legacy"),
                true,
                Some("legacy"),
            ),
            (
                "https://peer.test/import?id=4",
                Some("imported"),
                false,
                Some("imported"),
            ),
        ] {
            let revoked = revoke_follow_request(&mut conn, "follower", id, followee, pair_undo)
                .await
                .unwrap();
            assert_eq!(revoked.as_deref(), expected, "{id}");
        }
    }
}
