//! Immutable delivery intents inserted in the same transaction as local actions.
use super::super::schema::{accounts, federation_follows};
use super::super::{auth, db};
use super::{identity, origin};
use diesel::{
    prelude::*,
    sql_types::{Array, BigInt, Jsonb, Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::{json, Value};
use uuid::Uuid;

#[derive(QueryableByName)]
struct Remote {
    #[diesel(sql_type=Text)]
    actor_uri: String,
    #[diesel(sql_type=Text)]
    inbox_uri: String,
}
#[derive(QueryableByName)]
struct Inbox {
    #[diesel(sql_type=Text)]
    inbox: String,
}
#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type=BigInt)]
    count: i64,
}
fn internal(e: diesel::result::Error) -> ServerFnError {
    db::internal(e)
}
async fn budget(conn: &mut AsyncPgConnection, requested: usize) -> Result<(), ServerFnError> {
    if requested == 0 {
        return Ok(());
    }
    diesel::sql_query("SELECT pg_advisory_xact_lock(564365314525310)")
        .execute(conn)
        .await
        .map_err(internal)?;
    let row = diesel::sql_query(
        "SELECT count(*) AS count FROM federation_deliveries WHERE delivered_at IS NULL AND failed_at IS NULL",
    )
    .get_result::<Count>(conn)
    .await
    .map_err(internal)?;
    let requested = i64::try_from(requested)
        .map_err(|_| auth::error(503, "연합 전송 대기열이 가득 찼습니다."))?;
    if row.count.saturating_add(requested) > super::super::config().outbox_limit {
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
        diesel::sql_query(
            "INSERT INTO federation_deliveries(id,activity_uri,actor_id,inbox_uri,activity,public_shared)
            SELECT uuidv7()::text, $1, $2, inbox, $4, $5 FROM unnest($3::text[]) AS target(inbox)
            ON CONFLICT (activity_uri,inbox_uri) DO NOTHING",
        )
        .bind::<Text, _>(activity_id)
        .bind::<Text, _>(actor)
        .bind::<Array<Text>, _>(batch)
        .bind::<Jsonb, _>(payload)
        .bind::<diesel::sql_types::Bool, _>(public_shared)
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
    let remote =
        diesel::sql_query("SELECT actor_uri,inbox_uri FROM federation_actors WHERE account_id=$1")
            .bind::<Text, _>(followee_id)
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
    #[derive(QueryableByName)]
    struct Original {
        #[diesel(sql_type=Text)]
        follow_uri: String,
        #[diesel(sql_type=Text)]
        actor_uri: String,
        #[diesel(sql_type=Text)]
        inbox_uri: String,
    }
    let request = diesel::sql_query("SELECT r.follow_uri,a.actor_uri,a.inbox_uri FROM federation_follows r JOIN federation_actors a ON a.account_id=r.follower_id WHERE r.follower_id=$1 AND r.followee_id=$2 AND r.follow_uri IS NOT NULL")
        .bind::<Text,_>(follower).bind::<Text,_>(followee).get_result::<Original>(conn).await.optional().map_err(internal)?;
    let Some(request) = request else {
        return Ok(());
    };
    if !super::super::config().federation_enabled {
        return Err(auth::error(503, "연합이 비활성화되어 있습니다."));
    }
    let target = identity::actor(conn, followee).await.map_err(internal)?.uri;
    let id = activity_id();
    let activity = json!({"@context":"https://www.w3.org/ns/activitystreams", "id":id,"type": if approve {"Accept"} else {"Reject"}, "actor":target,
        "object":{"type":"Follow","id":request.follow_uri,"actor":request.actor_uri,"object":target}});
    delivery(conn, &id, followee, &request.inbox_uri, activity).await
}

#[derive(QueryableByName)]
struct OutNote {
    #[diesel(sql_type=diesel::sql_types::Bool)]
    pure_renote: bool,
    #[diesel(sql_type=Nullable<Text>)]
    renote_of: Option<String>,
    #[diesel(sql_type=Text)]
    author_id: String,
    #[diesel(sql_type=Nullable<Text>)]
    misskey_id: Option<String>,
    #[diesel(sql_type=Text)]
    audience_id: String,
    #[diesel(sql_type=Text)]
    text: String,
    #[diesel(sql_type=diesel::sql_types::Bool)]
    is_mfm: bool,
    #[diesel(sql_type=Nullable<Text>)]
    cw: Option<String>,
    #[diesel(sql_type=Text)]
    visibility: String,
    #[diesel(sql_type=Nullable<Text>)]
    reply_to: Option<String>,
    #[diesel(sql_type=diesel::sql_types::Timestamptz)]
    created_at: chrono::DateTime<chrono::Utc>,
}
#[derive(QueryableByName)]
struct Recipient {
    #[diesel(sql_type=diesel::sql_types::Bool)]
    explicit: bool,
    #[diesel(sql_type=Text)]
    actor_uri: String,
    #[diesel(sql_type=Text)]
    account_id: String,
    #[diesel(sql_type=Text)]
    inbox_uri: String,
    #[diesel(sql_type=Nullable<Text>)]
    shared_inbox_uri: Option<String>,
    #[diesel(sql_type=Nullable<Text>)]
    previous_inbox: Option<String>,
}
impl Recipient {
    fn destination(&self, use_shared: bool) -> (&str, bool) {
        if !use_shared {
            return (&self.inbox_uri, false);
        }
        let shared = self.shared_inbox_uri.as_deref().filter(|value| {
            let (Ok(actor), Ok(endpoint)) =
                (url::Url::parse(&self.actor_uri), url::Url::parse(value))
            else {
                return false;
            };
            matches!(endpoint.scheme(), "https" | "http")
                && endpoint.origin() == actor.origin()
                && endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.fragment().is_none()
        });
        let inbox = self
            .previous_inbox
            .as_deref()
            .or(shared)
            .unwrap_or(&self.inbox_uri);
        (inbox, shared == Some(inbox))
    }
}
#[derive(QueryableByName)]
struct Attachment {
    #[diesel(sql_type=diesel::sql_types::Bool)]
    sensitive: bool,
    #[diesel(sql_type=Text)]
    id: String,
    #[diesel(sql_type=Text)]
    mime_type: String,
    #[diesel(sql_type=Text)]
    alt: String,
    #[diesel(sql_type=Text)]
    storage_key: String,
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
    diesel::sql_query("SELECT pure_renote,renote_of,author_id,misskey_id,audience_id,text,is_mfm,cw,visibility,reply_to,created_at FROM notes WHERE id=$1 AND deleted_at IS NULL")
        .bind::<Text,_>(note_id).get_result::<OutNote>(conn).await.map_err(internal)
}
async fn followers_uri(
    conn: &mut AsyncPgConnection,
    account_id: &str,
) -> Result<String, ServerFnError> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type=Nullable<Text>)]
        followers_uri: Option<String>,
        #[diesel(sql_type=Nullable<Text>)]
        host: Option<String>,
    }
    let row=diesel::sql_query("SELECT a.host,f.followers_uri FROM accounts a LEFT JOIN federation_actors f ON f.account_id=a.id WHERE a.id=$1")
        .bind::<Text,_>(account_id).get_result::<Row>(conn).await.map_err(internal)?;
    if row.host.is_none() {
        Ok(format!(
            "{}/followers",
            identity::actor(conn, account_id)
                .await
                .map_err(internal)?
                .uri
        ))
    } else {
        row.followers_uri
            .ok_or_else(|| auth::error(409, "팔로워 공개 범위를 확인할 수 없습니다."))
    }
}
pub(crate) async fn enqueue_actor_updated(
    conn: &mut AsyncPgConnection,
    account: &str,
) -> Result<usize, ServerFnError> {
    if !super::super::config().federation_enabled {
        return Ok(0);
    }
    let recipients=diesel::sql_query(
        "SELECT DISTINCT peer.inbox_uri AS inbox
         FROM follows f JOIN federation_actors peer ON peer.account_id=f.follower_id
         JOIN accounts a ON a.id=f.follower_id
         WHERE f.followee_id=$1 AND NOT a.is_suspended AND federation_contact_allowed(a.host,true)
           AND NOT EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN (($1,a.id),(a.id,$1)))")
        .bind::<Text,_>(account).load::<Inbox>(conn).await.map_err(internal)?;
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
    let inboxes: Vec<_> = recipients.iter().map(|peer| peer.inbox.as_str()).collect();
    insert_deliveries(conn, &id, account, &inboxes, &snapshot, false).await?;
    Ok(count)
}

pub async fn enqueue_note_created(
    conn: &mut AsyncPgConnection,
    note_id: &str,
) -> Result<(), ServerFnError> {
    enqueue_note(conn, note_id, false).await
}

pub(crate) async fn enqueue_question_update(
    conn: &mut AsyncPgConnection,
    note_id: &str,
) -> Result<(), ServerFnError> {
    enqueue_note(conn, note_id, true).await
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
    let remote=diesel::sql_query("SELECT f.actor_uri,f.inbox_uri FROM federation_actors f JOIN notes n ON n.author_id=f.account_id JOIN accounts a ON a.id=f.account_id WHERE n.id=$1 AND federation_contact_allowed(a.host,true)")
        .bind::<Text,_>(note_id).get_result::<Remote>(conn).await.optional().map_err(internal)?.ok_or_else(||auth::error(409,"원격 투표 작성자에게 전송할 수 없습니다."))?;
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

async fn enqueue_note(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    update: bool,
) -> Result<(), ServerFnError> {
    if !super::super::config().federation_enabled {
        return Ok(());
    }
    let note = read_note(conn, note_id).await?;
    if note.visibility == "followers" && note.audience_id != note.author_id {
        #[derive(QueryableByName)]
        struct Audience {
            #[diesel(sql_type=Nullable<Text>)]
            host: Option<String>,
        }
        let audience = diesel::sql_query("SELECT host FROM accounts WHERE id=$1")
            .bind::<Text, _>(&note.audience_id)
            .get_result::<Audience>(conn)
            .await
            .map_err(internal)?;
        if audience.host.is_some() {
            return Err(auth::error(
                409,
                "원격 팔로워 전용 답글의 수신자를 확인할 수 없습니다.",
            ));
        }
    }

    let mut recipients = if note.visibility == "specified" {
        diesel::sql_query("SELECT f.account_id,f.inbox_uri,f.actor_uri,true AS explicit,NULL::text AS shared_inbox_uri,NULL::text AS previous_inbox FROM misskey_note_recipients r JOIN federation_actors f USING(account_id) JOIN accounts a ON a.id=r.account_id WHERE r.note_id=$1 AND NOT a.is_suspended AND federation_contact_allowed(a.host,true) AND NOT EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((a.id,$2),($2,a.id)))")
            .bind::<Text,_>(note_id).bind::<Text,_>(&note.author_id).load::<Recipient>(conn).await.map_err(internal)?
    } else {
        diesel::sql_query(include_str!("note_delivery_targets.sql"))
            .bind::<Text, _>(&note.audience_id)
            .bind::<Text, _>(&note.author_id)
            .bind::<Text, _>(note_id)
            .bind::<Nullable<Text>, _>(note.reply_to.as_deref().or(note.renote_of.as_deref()))
            .bind::<Text, _>(&note.visibility)
            .load::<Recipient>(conn)
            .await
            .map_err(internal)?
    };
    if update && note.visibility != "specified" {
        let voters=diesel::sql_query("SELECT DISTINCT f.account_id,f.inbox_uri,f.actor_uri,false AS explicit,NULL::text AS shared_inbox_uri,NULL::text AS previous_inbox FROM note_poll_votes v JOIN federation_actors f ON f.account_id=v.account_id JOIN accounts a ON a.id=f.account_id WHERE v.note_id=$1 AND NOT a.is_suspended AND federation_contact_allowed(a.host,true) AND NOT EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((a.id,$2),($2,a.id))) AND ($3 IN ('public','home') OR EXISTS(SELECT FROM misskey_note_recipients WHERE note_id=$1 AND account_id=a.id) OR ($3='followers' AND EXISTS(SELECT FROM follows WHERE follower_id=a.id AND followee_id=$4)))")
            .bind::<Text,_>(note_id).bind::<Text,_>(&note.author_id).bind::<Text,_>(&note.visibility).bind::<Text,_>(&note.audience_id).load::<Recipient>(conn).await.map_err(internal)?;
        let mut seen: std::collections::HashSet<_> =
            recipients.iter().map(|r| r.account_id.clone()).collect();
        recipients.extend(
            voters
                .into_iter()
                .filter(|r| seen.insert(r.account_id.clone())),
        );
    }
    if recipients.is_empty() {
        return Ok(());
    }

    let followers = followers_uri(conn, &note.audience_id).await?;
    const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";
    let (mut to, mut cc) = match note.visibility.as_str() {
        "public" => (vec![PUBLIC.to_owned()], vec![followers]),
        "home" => (vec![followers], vec![PUBLIC.to_owned()]),
        "followers" => (vec![followers], vec![]),
        "specified" => (vec![], vec![]),
        _ => return Err(auth::error(400, "지원하지 않는 공개 범위입니다.")),
    };
    for recipient in &recipients {
        if !recipient.explicit {
            continue;
        }
        let addresses = if matches!(note.visibility.as_str(), "followers" | "specified") {
            &mut to
        } else {
            &mut cc
        };
        if !addresses.contains(&recipient.actor_uri) {
            addresses.push(recipient.actor_uri.clone());
        }
    }

    if note.visibility == "specified" {
        #[derive(QueryableByName)]
        struct Local {
            #[diesel(sql_type=Text)]
            id: String,
        }
        let local = diesel::sql_query("SELECT a.id FROM misskey_note_recipients r JOIN accounts a ON a.id=r.account_id WHERE r.note_id=$1 AND a.host IS NULL AND NOT a.is_suspended AND NOT EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((a.id,$2),($2,a.id)))")
            .bind::<Text,_>(note_id).bind::<Text,_>(&note.author_id).load::<Local>(conn).await.map_err(internal)?;
        for account in local {
            to.push(
                identity::actor(conn, &account.id)
                    .await
                    .map_err(internal)?
                    .uri,
            );
        }
    }
    let actor = identity::actor(conn, &note.author_id)
        .await
        .map_err(internal)?
        .uri;
    let id = if update {
        format!("{}/ap/activities/poll-update/{}", origin(), Uuid::now_v7())
    } else {
        identity::activity_uri(note_id, note.misskey_id.as_deref(), note.pure_renote)
    };

    let payload = if note.pure_renote {
        let target = note
            .renote_of
            .as_deref()
            .ok_or_else(|| auth::error(500, "리노트 원문이 없습니다."))?;
        json!({"@context":"https://www.w3.org/ns/activitystreams","id":id,"type":"Announce","actor":actor,
               "object":identity::object_uri(conn,target).await.map_err(internal)?,
               "published":note.created_at.to_rfc3339(),"to":to,"cc":cc})
    } else {
        let attachments =
        diesel::sql_query("SELECT m.id,m.mime_type,m.alt,m.sensitive,m.storage_key FROM media m LEFT JOIN misskey_note_attachments a ON a.media_id=m.id WHERE m.note_id=$1 ORDER BY a.position NULLS LAST,m.id")
            .bind::<Text, _>(note_id)
            .load::<Attachment>(conn)
            .await
            .map_err(internal)?;
        let sensitive = attachments.iter().any(|a| a.sensitive);
        // Only notes every visitor may read (the same pair `public.rs`
        // dereferences) may carry the direct bucket address, and it then
        // matches the address a later dereference hands out. A restricted
        // note keeps the canonical `/media/{id}` in the stored intent,
        // because `private_media::address` parses exactly that route to
        // rewrite per-recipient grant URLs; a plain public URL must never
        // ride along in a private delivery.
        let open = matches!(note.visibility.as_str(), "public" | "home");
        let attachments:Vec<_>=attachments.into_iter().map(|m|Ok(json!({"type":"Document","mediaType":m.mime_type,"url":if open {super::ap_media_url(&m.id,&m.storage_key).map_err(|_| auth::error(500, "첨부 주소를 만들 수 없습니다."))?} else {format!("{}/media/{}",origin(),m.id)},"name":m.alt,"sensitive":m.sensitive}))).collect::<Result<Vec<_>,ServerFnError>>()?;
        let reply = if let Some(parent) = note.reply_to {
            Some(
                identity::object_uri(conn, &parent)
                    .await
                    .map_err(internal)?,
            )
        } else {
            None
        };

        let document = note.is_mfm.then(|| nyatilake_mfm::parse(&note.text));
        let mut object = json!({"id":identity::note_uri(note_id, note.misskey_id.as_deref()),"type":"Note","attributedTo":actor,"published":note.created_at.to_rfc3339(),
        "url":format!("{}/notes/{}",origin(), note.misskey_id.clone().unwrap_or_else(|| crate::models::note_path_id(note_id))),"to":to,"cc":cc,
        "summary":note.cw.map(|s| html_text(&s)),"inReplyTo":reply,"attachment":attachments,"sensitive":sensitive});
        super::note_content::set(&mut object, &note.text, document.as_ref());
        if note.visibility == "specified" {
            object["tag"] = json!(to
                .iter()
                .map(|uri| json!({"type":"Mention","href":uri}))
                .collect::<Vec<_>>());
        }

        let mut history = super::super::note_history::read(conn, &[note_id.to_owned()], None)
            .await
            .map_err(internal)?;
        if let Some(content) = history.remove(note_id) {
            if let Some(title) = content.title {
                object["name"] = json!(title);
            }
            if let Some(poll) = content.poll {
                super::super::polls::render(&mut object, poll);
            }
        }

        super::quotes::decorate(
            conn,
            note_id,
            &note.author_id,
            note.renote_of.as_deref(),
            &mut object,
        )
        .await
        .map_err(internal)?;
        if let Some(document) = &document {
            super::super::emojis::add_note_tags(conn, document, &mut object)
                .await
                .map_err(|_| auth::error(500, "본문 이모지 주소를 만들 수 없습니다."))?;
        }
        if update {
            object["updated"] = json!(chrono::Utc::now().to_rfc3339());
        }
        json!({"@context":["https://www.w3.org/ns/activitystreams",{"misskey":"https://misskey-hub.net/ns#","_misskey_content":"misskey:_misskey_content"}],"id":id,"type":if update {"Update"}else{"Create"},"actor":actor,"to":to,"cc":cc,"object":object})
    };

    let use_shared = !update
        && note.visibility == "public"
        && payload["object"]["type"] == "Note"
        && !recipients.iter().any(|recipient| recipient.explicit);
    let mut destinations = std::collections::BTreeMap::new();
    let mut grants = Vec::with_capacity(recipients.len());
    for recipient in &recipients {
        let (inbox, shared) = recipient.destination(use_shared);
        grants.push((recipient.account_id.as_str(), inbox));
        *destinations.entry(inbox).or_insert(false) |= shared;
    }
    budget(conn, destinations.len()).await?;
    for batch in grants.chunks(INSERT_BATCH) {
        let (accounts, destinations): (Vec<_>, Vec<_>) = batch.iter().copied().unzip();
        diesel::sql_query(
            "INSERT INTO federation_object_recipients(note_id,account_id,inbox_uri)
            SELECT $1, account, inbox FROM unnest($2::text[], $3::text[]) AS target(account,inbox)
            ON CONFLICT DO NOTHING",
        )
        .bind::<Text, _>(note_id)
        .bind::<Array<Text>, _>(&accounts)
        .bind::<Array<Text>, _>(&destinations)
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
        diesel::sql_query(include_str!("imported_delete_recipients.sql"))
            .bind::<Text, _>(note_id)
            .execute(conn)
            .await
            .map_err(internal)?;
    }

    let recipients = diesel::sql_query(
        "SELECT DISTINCT r.inbox_uri AS inbox FROM federation_object_recipients r JOIN federation_actors f ON f.account_id=r.account_id WHERE r.note_id=$1",
    )
    .bind::<Text, _>(note_id)
    .load::<Inbox>(conn)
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
    let inboxes: Vec<_> = recipients.iter().map(|peer| peer.inbox.as_str()).collect();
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
    #[derive(QueryableByName)]
    struct Target {
        #[diesel(sql_type=Text)]
        object_uri: String,
        #[diesel(sql_type=Text)]
        actor_uri: String,
        #[diesel(sql_type=Text)]
        inbox_uri: String,
    }
    #[derive(QueryableByName)]
    struct Existing {
        #[diesel(sql_type=Text)]
        activity_uri: String,
        #[diesel(sql_type=Text)]
        emoji: String,
    }

    let target=diesel::sql_query("SELECT o.object_uri,f.inbox_uri,f.actor_uri FROM federation_objects o JOIN notes n ON n.id=o.note_id JOIN federation_actors f ON f.account_id=n.author_id WHERE o.note_id=$1")
        .bind::<Text,_>(note_id).get_result::<Target>(conn).await.optional().map_err(internal)?;
    let Some(target) = target else { return Ok(()) };
    if !super::super::config().federation_enabled {
        return Err(auth::error(503, "연합이 비활성화되어 있습니다."));
    }
    let old=diesel::sql_query("SELECT activity_uri,emoji FROM federation_local_reactions WHERE note_id=$1 AND account_id=$2 FOR UPDATE")
        .bind::<Text,_>(note_id).bind::<Text,_>(actor_id).get_result::<Existing>(conn).await.optional().map_err(internal)?;
    let sender = identity::actor(conn, actor_id).await.map_err(internal)?.uri;

    if let Some(old) = old {
        if previous != Some(old.emoji.as_str()) {
            return Err(auth::error(409, "리액션 연합 상태가 일치하지 않습니다."));
        }
        let undo_id = activity_id();
        let payload = json!({"@context":"https://www.w3.org/ns/activitystreams","id":undo_id,"type":"Undo","actor":sender,
            "object":{"id":old.activity_uri,"type":"Like","actor":sender,"object":target.object_uri}});
        delivery(conn, &undo_id, actor_id, &target.inbox_uri, payload).await?;
        diesel::sql_query(
            "DELETE FROM federation_local_reactions WHERE note_id=$1 AND account_id=$2",
        )
        .bind::<Text, _>(note_id)
        .bind::<Text, _>(actor_id)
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
        diesel::sql_query("INSERT INTO federation_local_reactions(note_id,account_id,activity_uri,emoji) VALUES($1,$2,$3,$4)")
            .bind::<Text,_>(note_id).bind::<Text,_>(actor_id).bind::<Text,_>(&id).bind::<Text,_>(emoji).execute(conn).await.map_err(internal)?;
    }
    Ok(())
}
