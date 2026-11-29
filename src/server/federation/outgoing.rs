//! Immutable delivery intents inserted in the same transaction as local actions.
use super::super::schema::{
    accounts, blocks, federation_actors, federation_deliveries, federation_follows,
    federation_local_reactions, federation_object_recipients, federation_objects, follows, notes,
};
use super::super::{auth, db};
use super::super::sql::federation_contact_allowed;
use super::{identity, origin};
use diesel::{
    dsl::{exists, not},
    prelude::*,
    sql_types::{Array, Bool, Jsonb, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::{json, Value};
use uuid::Uuid;

mod activity;
mod audience;
pub(super) use activity::attachments;

#[derive(Queryable)]
struct Remote {
    actor_uri: String,
    inbox_uri: String,
}
#[diesel::dsl::auto_type]
pub(super) fn blocked_by_either<'a>(author: &'a str) -> _ {
    exists(
        blocks::table.filter(
            blocks::blocker_id.eq(author).and(blocks::blocked_id.eq(accounts::id))
                .or(blocks::blocker_id.eq(accounts::id).and(blocks::blocked_id.eq(author))),
        ).select(blocks::blocker_id),
    )
}

fn internal(e: diesel::result::Error) -> ServerFnError {
    db::internal(e)
}
async fn budget(conn: &mut AsyncPgConnection, requested: usize) -> Result<(), ServerFnError> {
    if requested == 0 {
        return Ok(());
    }
    db::advisory_lock(conn, 564365314525310).await.map_err(internal)?;
    let pending: i64 = federation_deliveries::table
        .filter(federation_deliveries::delivered_at.is_null())
        .filter(federation_deliveries::failed_at.is_null())
        .count()
        .get_result(conn)
        .await
        .map_err(internal)?;
    let requested = i64::try_from(requested)
        .map_err(|_| auth::error(503, "연합 전송 대기열이 가득 찼습니다."))?;
    if pending.saturating_add(requested) > super::super::config().outbox_limit {
        return Err(auth::error(503, "연합 전송 대기열이 가득 찼습니다."));
    }
    Ok(())
}
pub(crate) async fn delivery(
    conn: &mut AsyncPgConnection,
    id: &str,
    actor: &str,
    inbox: &str,
    payload: Value,
) -> Result<(), ServerFnError> {
    budget(conn, 1).await?;
    insert_deliveries(conn, id, actor, &[inbox], &payload, false).await
}

const INSERT_BATCH: usize = 256;

async fn insert_deliveries(
    conn: &mut AsyncPgConnection,
    activity_id: &str,
    actor: &str,
    inboxes: &[&str],
    payload: &Value,
    public_shared: bool,
) -> Result<(), ServerFnError> {
    for batch in inboxes.chunks(INSERT_BATCH) {
        #[expect(clippy::disallowed_methods, reason = "UNNEST expands only the inbox bind: one INSERT per batch without serializing the same activity JSON for every destination")]
        let _inserted = diesel::sql_query(
            "INSERT INTO federation_deliveries(id,activity_uri,actor_id,inbox_uri,activity,public_shared)
            SELECT uuidv7()::text, $1, $2, inbox, $4, $5 FROM unnest($3::text[]) AS target(inbox)
            ON CONFLICT (activity_uri,inbox_uri) DO NOTHING",
        )
        .bind::<Text, _>(activity_id)
        .bind::<Text, _>(actor)
        .bind::<Array<Text>, _>(batch)
        .bind::<Jsonb, _>(payload)
        .bind::<Bool, _>(public_shared)
        .execute(conn)
        .await
        .map_err(internal)?;
    }
    Ok(())
}

pub async fn enqueue_follow(
    conn: &mut AsyncPgConnection,
    follower_id: &str,
    followee_id: &str,
    following: bool,
) -> Result<bool, ServerFnError> {
    let remote = federation_actors::table
        .filter(federation_actors::account_id.eq(followee_id))
        .select((federation_actors::actor_uri, federation_actors::inbox_uri))
        .get_result::<Remote>(conn)
        .await
        .optional()
        .map_err(internal)?;
    let Some(remote) = remote else {
        let target = accounts::table
            .filter(accounts::id.eq(followee_id))
            .select(accounts::host)
            .first::<Option<String>>(conn)
            .await
            .map_err(internal)?;
        if target.is_some() {
            return Err(auth::error(
                409,
                "원격 계정의 연합 정보를 찾을 수 없습니다.",
            ));
        }
        return Ok(false);
    };

    if !super::super::config().federation_enabled {
        return Err(auth::error(503, "연합이 비활성화되어 있습니다."));
    }
    let existing = federation_follows::table
        .filter(federation_follows::follower_id.eq(follower_id))
        .filter(federation_follows::followee_id.eq(followee_id))
        .select(federation_follows::follow_uri.assume_not_null())
        .for_update()
        .first::<String>(conn)
        .await
        .optional()
        .map_err(internal)?;
    let actor = identity::actor(conn, follower_id)
        .await
        .map_err(internal)?
        .uri;
    let changed = following != existing.is_some();

    if following {
        if existing.is_some() {
            return Ok(false);
        }
        let follow_id = format!("{}/ap/activities/{}", origin(), Uuid::now_v7());
        let payload = json!({"@context":"https://www.w3.org/ns/activitystreams","id":follow_id,"type":"Follow","actor":actor,"object":remote.actor_uri});
        diesel::insert_into(federation_follows::table)
            .values((
                federation_follows::follower_id.eq(follower_id),
                federation_follows::followee_id.eq(followee_id),
                federation_follows::follow_uri.eq(Some(follow_id.as_str())),
                federation_follows::state.eq("pending"),
            ))
            .execute(conn)
            .await
            .map_err(internal)?;
        delivery(conn, &follow_id, follower_id, &remote.inbox_uri, payload).await?;
    } else if let Some(existing) = existing {
        let undo_id = format!("{}/ap/activities/{}", origin(), Uuid::now_v7());
        let payload = json!({"@context":"https://www.w3.org/ns/activitystreams","id":undo_id,"type":"Undo","actor":actor,
            "object":{"id":existing,"type":"Follow","actor":actor,"object":remote.actor_uri}});
        delivery(conn, &undo_id, follower_id, &remote.inbox_uri, payload).await?;
        diesel::delete(
            federation_follows::table
                .filter(federation_follows::follower_id.eq(follower_id))
                .filter(federation_follows::followee_id.eq(followee_id)),
        )
        .execute(conn)
        .await
        .map_err(internal)?;
    }
    Ok(changed)
}

pub async fn follow_response(
    conn: &mut AsyncPgConnection,
    follower: &str,
    followee: &str,
    approve: bool,
) -> Result<(), ServerFnError> {
    use federation_follows as request;

    let original = request::table
        .inner_join(federation_actors::table.on(federation_actors::account_id.eq(request::follower_id)))
        .filter(request::follower_id.eq(follower))
        .filter(request::followee_id.eq(followee))
        .filter(request::follow_uri.is_not_null())
        .select((request::follow_uri.assume_not_null(), federation_actors::actor_uri, federation_actors::inbox_uri))
        .get_result::<(String, String, String)>(conn)
        .await
        .optional()
        .map_err(internal)?;
    let Some((follow_uri, actor_uri, inbox_uri)) = original else {
        return Ok(());
    };
    if !super::super::config().federation_enabled {
        return Err(auth::error(503, "연합이 비활성화되어 있습니다."));
    }
    let target = identity::actor(conn, followee).await.map_err(internal)?.uri;
    let id = activity_id();
    let activity = json!({"@context":"https://www.w3.org/ns/activitystreams", "id":id,"type": if approve {"Accept"} else {"Reject"}, "actor":target,
        "object":{"type":"Follow","id":follow_uri,"actor":actor_uri,"object":target}});
    delivery(conn, &id, followee, &inbox_uri, activity).await
}

#[derive(Queryable)]
struct OutNote {
    pure_renote: bool,
    renote_of: Option<String>,
    author_id: String,
    misskey_id: Option<String>,
    audience_id: String,
    text: String,
    is_mfm: bool,
    cw: Option<String>,
    visibility: String,
    reply_to: Option<String>,
    created_at: chrono::DateTime<chrono::Utc>,
}
pub(super) fn html_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\n', "<br>")
}
fn activity_id() -> String {
    format!("{}/ap/activities/{}", origin(), Uuid::now_v7())
}
async fn read_note(conn: &mut AsyncPgConnection, note_id: &str) -> Result<OutNote, ServerFnError> {
    notes::table
        .find(note_id)
        .filter(notes::deleted_at.is_null())
        .select((
            notes::pure_renote,
            notes::renote_of,
            notes::author_id,
            notes::misskey_id,
            notes::audience_id,
            notes::text,
            notes::is_mfm,
            notes::cw,
            notes::visibility,
            notes::reply_to,
            notes::created_at,
        ))
        .get_result::<OutNote>(conn)
        .await
        .map_err(internal)
}
pub(crate) async fn enqueue_actor_updated(
    conn: &mut AsyncPgConnection,
    account: &str,
) -> Result<usize, ServerFnError> {
    if !super::super::config().federation_enabled {
        return Ok(0);
    }
    let recipients = follows::table
        .inner_join(federation_actors::table.on(federation_actors::account_id.eq(follows::follower_id)))
        .inner_join(accounts::table.on(accounts::id.eq(follows::follower_id)))
        .filter(follows::followee_id.eq(account))
        .filter(not(accounts::is_suspended))
        .filter(federation_contact_allowed(accounts::host, true))
        .filter(not(blocked_by_either(account)))
        .select(federation_actors::inbox_uri)
        .distinct()
        .load::<String>(conn)
        .await
        .map_err(internal)?;
    let count = recipients.len();
    if count == 0 {
        return Ok(0);
    }
    budget(conn, count).await?;

    let mut person = super::person(conn, account)
        .await
        .map_err(|status| auth::error(status.as_u16(), "연합 프로필을 준비할 수 없습니다."))?;
    let uri = identity::actor(conn, account).await.map_err(internal)?.uri;
    let id = format!(
        "{}/ap/activities/profile-update/{}",
        origin(),
        Uuid::now_v7()
    );
    let now = chrono::Utc::now().to_rfc3339();
    person["updated"] = json!(now);
    let snapshot = json!({"@context":["https://www.w3.org/ns/activitystreams","https://w3id.org/security/v1"],"type":"Update","id":id,
        "actor":uri,"published":now,"to":["https://www.w3.org/ns/activitystreams#Public"],"cc":[format!("{uri}/followers")],"object":person});
    let inboxes: Vec<_> = recipients.iter().map(String::as_str).collect();
    insert_deliveries(conn, &id, account, &inboxes, &snapshot, false).await?;
    Ok(count)
}

pub async fn enqueue_note_created(
    conn: &mut AsyncPgConnection,
    note_id: &str,
) -> Result<(), ServerFnError> {
    enqueue_note(conn, note_id, NoteChange::Create).await
}

pub(crate) async fn enqueue_question_update(
    conn: &mut AsyncPgConnection,
    note_id: &str,
) -> Result<(), ServerFnError> {
    enqueue_note(conn, note_id, NoteChange::Poll).await
}

pub(crate) async fn enqueue_ballot(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    voter: &str,
    vote_id: &str,
    label: &str,
) -> Result<(), ServerFnError> {
    if !super::super::config().federation_enabled {
        return Err(auth::error(
            409,
            "연합이 꺼져 있어 원격 투표를 전송할 수 없습니다.",
        ));
    }
    let remote = federation_actors::table
        .inner_join(notes::table.on(notes::author_id.eq(federation_actors::account_id)))
        .inner_join(accounts::table.on(accounts::id.eq(federation_actors::account_id)))
        .filter(notes::id.eq(note_id))
        .filter(federation_contact_allowed(accounts::host, true))
        .select((federation_actors::actor_uri, federation_actors::inbox_uri))
        .get_result::<Remote>(conn)
        .await
        .optional()
        .map_err(internal)?
        .ok_or_else(|| auth::error(409, "원격 투표 작성자에게 전송할 수 없습니다."))?;
    let actor = identity::actor(conn, voter).await.map_err(internal)?.uri;
    let question = identity::object_uri(conn, note_id)
        .await
        .map_err(internal)?;
    let object = format!("{}/ap/ballots/{vote_id}", origin());
    let id = format!("{object}/activity");
    let payload = json!({"@context":"https://www.w3.org/ns/activitystreams","type":"Create","id":id,"actor":actor,
        "to":[remote.actor_uri],"object":{"type":"Note","id":object,"attributedTo":actor,"to":[remote.actor_uri],"inReplyTo":question,"name":label}});
    delivery(conn, &id, voter, &remote.inbox_uri, payload).await
}

#[derive(Clone, Copy)]
enum NoteChange { Create, Poll, Edit(chrono::DateTime<chrono::Utc>) }

pub(crate) async fn enqueue_edited(conn: &mut AsyncPgConnection, id: &str, at: chrono::DateTime<chrono::Utc>) -> Result<(), ServerFnError> {
    enqueue_note(conn, id, NoteChange::Edit(at)).await
}

async fn enqueue_note(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    change: NoteChange,
) -> Result<(), ServerFnError> {
    if !super::super::config().federation_enabled {
        return Ok(());
    }
    let note = read_note(conn, note_id).await?;
    let recipients = audience::collect(conn, note_id, &note, change).await?;
    if recipients.is_empty() {
        return Ok(());
    }

    let (id, payload) = activity::compose(conn, note_id, &note, &recipients, change).await?;
    let use_shared = matches!(change, NoteChange::Create)
        && note.visibility == "public"
        && payload["object"]["type"] == "Note"
        && !recipients.iter().any(|recipient| recipient.explicit);
    let public_edit = matches!(change, NoteChange::Edit(_)) && note.visibility == "public";
    let mut destinations = std::collections::BTreeMap::new();
    let mut grants = Vec::with_capacity(recipients.len());
    for recipient in &recipients {
        let (inbox, shared) = recipient.destination(use_shared, public_edit);
        grants.push((recipient.account_id.as_str(), inbox));
        *destinations.entry(inbox).or_insert(false) |= shared;
    }
    budget(conn, destinations.len()).await?;
    for batch in grants.chunks(INSERT_BATCH) {
        use federation_object_recipients as sent;

        let rows: Vec<_> = batch.iter().map(|&(account, inbox)| (
            sent::note_id.eq(note_id),
            sent::account_id.eq(account),
            sent::inbox_uri.eq(inbox),
        )).collect();
        diesel::insert_into(sent::table)
            .values(rows)
            .on_conflict_do_nothing()
            .execute(conn)
            .await
            .map_err(internal)?;
    }

    let mut shared = Vec::new();
    let mut individual = Vec::new();
    for (inbox, via_shared) in destinations {
        if via_shared {
            shared.push(inbox);
        } else {
            individual.push(inbox);
        }
    }
    insert_deliveries(conn, &id, &note.author_id, &shared, &payload, true).await?;
    insert_deliveries(conn, &id, &note.author_id, &individual, &payload, false).await
}

pub async fn enqueue_note_deleted(
    conn: &mut AsyncPgConnection,
    note_id: &str,
) -> Result<(), ServerFnError> {
    if !super::super::config().federation_enabled {
        return Ok(());
    }
    let note = read_note(conn, note_id).await?;
    if note.misskey_id.is_some() {
        #[expect(clippy::disallowed_methods, reason = "historical recipient UNION reuses one original-row snapshot across all indexed branches and inserts missing grants in that same statement")]
        let _inserted = diesel::sql_query(include_str!("imported_delete_recipients.sql"))
            .bind::<Text, _>(note_id)
            .execute(conn)
            .await
            .map_err(internal)?;
    }

    use federation_object_recipients as sent;

    let recipients = sent::table
        .inner_join(federation_actors::table)
        .filter(sent::note_id.eq(note_id))
        .select(sent::inbox_uri)
        .distinct()
        .load::<String>(conn)
        .await
        .map_err(internal)?;
    let id = activity_id();
    let actor = identity::actor(conn, &note.author_id)
        .await
        .map_err(internal)?
        .uri;
    let payload = if let Some(target) = note.renote_of.as_deref().filter(|_| note.pure_renote) {
        let announce = identity::activity_uri(note_id, note.misskey_id.as_deref(), true);
        let target = identity::object_uri(conn, target).await.map_err(internal)?;
        json!({"@context":"https://www.w3.org/ns/activitystreams","id":id,"type":"Undo","actor":actor,
            "object":{"id":announce,"type":"Announce","actor":actor,"object":target}})
    } else {
        json!({"@context":"https://www.w3.org/ns/activitystreams","id":id,"type":"Delete","actor":actor,"object":{"id":identity::note_uri(note_id, note.misskey_id.as_deref()),"type":"Tombstone"}})
    };
    let inboxes: Vec<_> = recipients.iter().map(String::as_str).collect();
    budget(conn, inboxes.len()).await?;
    insert_deliveries(conn, &id, &note.author_id, &inboxes, &payload, false).await
}

pub async fn enqueue_reaction(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    actor_id: &str,
    previous: Option<&str>,
    current: Option<&str>,
) -> Result<(), ServerFnError> {
    #[derive(Queryable)]
    struct Target {
        object_uri: String,
        actor_uri: String,
        inbox_uri: String,
    }

    let target = federation_objects::table
        .inner_join(notes::table)
        .inner_join(federation_actors::table.on(federation_actors::account_id.eq(notes::author_id)))
        .filter(federation_objects::note_id.eq(note_id))
        .select((federation_objects::object_uri, federation_actors::actor_uri, federation_actors::inbox_uri))
        .get_result::<Target>(conn)
        .await
        .optional()
        .map_err(internal)?;
    let Some(target) = target else { return Ok(()) };
    if !super::super::config().federation_enabled {
        return Err(auth::error(503, "연합이 비활성화되어 있습니다."));
    }
    let old = federation_local_reactions::table
        .filter(federation_local_reactions::note_id.eq(note_id))
        .filter(federation_local_reactions::account_id.eq(actor_id))
        .select((
            federation_local_reactions::activity_uri,
            federation_local_reactions::emoji,
        ))
        .for_update()
        .first::<(String, String)>(conn)
        .await
        .optional()
        .map_err(internal)?;
    let sender = identity::actor(conn, actor_id).await.map_err(internal)?.uri;

    if let Some((activity_uri, emoji)) = old {
        if previous != Some(emoji.as_str()) {
            return Err(auth::error(409, "리액션 연합 상태가 일치하지 않습니다."));
        }
        let undo_id = activity_id();
        let payload = json!({"@context":"https://www.w3.org/ns/activitystreams","id":undo_id,"type":"Undo","actor":sender,
            "object":{"id":activity_uri,"type":"Like","actor":sender,"object":target.object_uri}});
        delivery(conn, &undo_id, actor_id, &target.inbox_uri, payload).await?;
        diesel::delete(
            federation_local_reactions::table
                .filter(federation_local_reactions::note_id.eq(note_id))
                .filter(federation_local_reactions::account_id.eq(actor_id)),
        )
        .execute(conn)
        .await
        .map_err(internal)?;
    } else if previous.is_some() {
        return Err(auth::error(
            409,
            "기존 리액션의 연합 상태를 찾을 수 없습니다.",
        ));
    }

    if let Some(emoji) = current {
        let id = activity_id();
        let mut payload = json!({"@context":["https://www.w3.org/ns/activitystreams",{"misskey":"https://misskey-hub.net/ns#","_misskey_reaction":"misskey:_misskey_reaction","toot":super::super::emojis::EMOJI_CONTEXT,"Emoji":"toot:Emoji"}],
            "id":id,"type":"Like","actor":sender,"object":target.object_uri,"to":[target.actor_uri],
            "content":emoji,"_misskey_reaction":emoji});
        if let Some(name) = crate::models::local_emoji_name(emoji) {
            let tag = super::super::emojis::published_tag(conn, name)
                .await
                .map_err(|_| auth::error(500, "이모지 주소를 만들 수 없습니다."))?
                .ok_or_else(|| auth::error(404, "이모지를 찾을 수 없습니다."))?;
            let mut context = super::super::emojis::context();
            context["_misskey_reaction"] = json!("misskey:_misskey_reaction");
            payload["@context"][1] = context;
            payload["tag"] = json!([tag]);
        }
        delivery(conn, &id, actor_id, &target.inbox_uri, payload).await?;
        diesel::insert_into(federation_local_reactions::table)
            .values((
                federation_local_reactions::note_id.eq(note_id),
                federation_local_reactions::account_id.eq(actor_id),
                federation_local_reactions::activity_uri.eq(&id),
                federation_local_reactions::emoji.eq(emoji),
            ))
            .execute(conn)
            .await
            .map_err(internal)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "outgoing/tests.rs"]
mod tests;
